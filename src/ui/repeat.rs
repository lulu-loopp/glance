//! The plate how an event repeats is set on, opened from its row on the event's card, or from the chip of the calendar's
//! form. At its top what is chosen, said, and when it comes next or ends. Under that the unit it repeats by, or that it
//! does not, how many of them there are between its times, the weekdays or the day of the month it comes on, and when it
//! ends: never, with a day (chosen on a month whose days it comes on are dotted), or after so many times.
//!
//! What is chosen shows at once: the card says it, the calendar's month dots the days (see `store::preview`). It is made
//! of the event as the plate is put away, by Enter or a press away from it. Esc puts back what it was. Run as the picker
//! of a time is (see `pick`, which hands it what is its): in front, the mouse its own, one of the two up at a time.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_0, VK_9, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_NUMPAD0, VK_NUMPAD9, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PostMessageW, SetForegroundWindow, MSG, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN};
use windows_numerics::Matrix3x2;

use crate::calendar::repeat::{day_said, in_month_said, Ends, InMonth, Repeat, Unit, COUNT_MOST, EVERY_MOST};
use crate::calendar::{edit, store};
use crate::todo::Day;
use crate::ui::calendar::Grid;
use crate::ui::canvas::{fitted, Align, Canvas, Color, Font, Point};
use crate::ui::gfx::{self, Frame};
use crate::ui::icons::Icon;
use crate::ui::menu::{self, Look};
use crate::ui::motion::{reduced, Easing, Pages, Swap, Swapping, LARGE, MOVE, QUICK, STANDARD};
use crate::ui::pick::Handled;
use crate::ui::plate::{self, Area, Choice, Drawing, Leaving, Moves, Opened, Switch, TRACK_PAD};
use crate::ui::text::Lang;
use crate::ui::theme::{Skin, Theme};
use crate::ui::window::{Window, CAPTURE_LOST};

/// Its measures (DIPs), as the agreed design has them: its width and the room round what is on it, what is chosen said
/// on two lines, a row of buttons, a number's box, a weekday, a way of coming in a month, the month's head, its
/// weekdays and a day of it, a line of small words, and the gaps between them.
const WIDTH: f32 = 312.0;
const PAD: f32 = 16.0;
const INNER: f32 = WIDTH - 2.0 * PAD;
const MAIN: f32 = 26.0;
const UNDER: f32 = 18.0;
const SEG: f32 = plate::LINE;
const STEP: f32 = 32.0;
const NUMBER: f32 = 40.0;
const WEEKDAY: f32 = 36.0;
const WAY: f32 = 32.0;
const HEAD: f32 = 30.0;
const NAMES: f32 = 20.0;
const CELL: f32 = 31.0;
const COLUMN: f32 = INNER / 7.0;
const NOTE: f32 = 18.0;
const GAP: f32 = 12.0;
const NEAR: f32 = 9.0;

/// How long a button of a number is held before it goes on by itself, and how often it does then.
const HOLD: Duration = Duration::from_millis(420);
const AGAIN: Duration = Duration::from_millis(70);
/// The wheel turns no more than a month in as long.
const WHEEL_MONTHS: Duration = Duration::from_millis(280);

/// How long its parts take to move, and how (as the picker's: see `pick`), and how far down of its place what is chosen
/// comes in from as it takes the place of other (DIPs).
const THUMB: (Duration, Easing) = (STANDARD, MOVE);
const GROW: (Duration, Easing) = (LARGE, MOVE);
const ROLL: (Duration, Easing) = (STANDARD, MOVE);
const TICK: (Duration, Easing) = (QUICK, MOVE);
const RISE: f32 = 8.0;
/// How far apart the months are as one slides after the other (DIPs from the one's left to the other's).
const PAGE: f32 = INNER + 12.0;
const FADE: (Duration, Easing) = (STANDARD, MOVE);

/// What it is opened with: the first day the event comes on (of the times it is set for), the day of the time it was
/// opened from as its series has it, and as it is (moved on its own, another), how it repeats now (none: not, or, `custom`, by a rule that says more than can be set here), the days it
/// comes on next, how many days long it is (see `repeat::days_long`), and whether its calendar has a month without its
/// date have it on its last day (see `Repeat::clamped`).
#[derive(Clone, PartialEq, Debug)]
pub struct Asked {
    pub first: Day,
    pub shown: Day,
    pub on: Day,
    pub repeat: Option<Repeat>,
    pub custom: bool,
    pub next: Vec<Day>,
    pub long: i64,
    pub clamped: bool,
}

/// What it is set for: an event, on its card, or what the calendar's form adds.
#[derive(Clone, Copy, PartialEq, Debug)]
enum For {
    Event,
    Form,
}

/// Which number is set: how many units between two times, how many times.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Number {
    Every,
    Count,
}

/// Which way of ending is chosen (see `Ends`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    Never,
    Until,
    Count,
}

/// What is under its unit: nothing (it does not repeat), what is said of another app's rule, what a rule is set on.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Under {
    Nothing,
    Custom,
    Rule,
}

/// What it shows of what is chosen: under its unit, the unit's own part, how it ends. Each gives way to another alone.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Shape {
    under: Under,
    unit: Unit,
    end: End,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    /// By this unit, or not at all.
    Unit(Option<Unit>),
    /// One more or less of a number, and the number itself, to be typed.
    By(Number, i32),
    Number(Number),
    /// Less where it can be no less, an event as long as this one.
    Least,
    Weekday(u32),
    /// One that would have the event run into its own next time.
    Closed(u32),
    Workdays,
    Way(InMonth),
    End(End),
    Month(i32),
    Day(Day),
}

pub struct Plate {
    gfx: Rc<gfx::Gfx>,
    window: Window,
    surface: Option<menu::Drawn>,
    room: f32,
    words: gfx::Layer,
    drawn: u64,
    theme: Theme,
    look: Look,
    lang: Lang,
    scale: f32,
    rect: RECT,
    /// Whether it is above what it was opened by, and how far down its window its sheet was last drawn (see
    /// `pick::Picker::above`), and how tall it was.
    above: bool,
    lifted: Cell<f32>,
    tall: Cell<f32>,
    owner: isize,
    of: For,
    week_start: u32,
    asked: Asked,
    /// What is chosen: whether it repeats, by a rule of another app's still (`custom`), else as `repeat` says (whose
    /// parts for other units are kept while it is up), and whether anything was chosen.
    on: bool,
    custom: bool,
    repeat: Repeat,
    edited: bool,
    /// The last day and the number of times last chosen, for when that way of ending is chosen again.
    until: Option<Day>,
    count: u32,
    /// The month its last day is chosen in, and the months as they slide.
    month: (i32, u32),
    pages: Option<Pages<(i32, u32)>>,
    /// The number typed in, and what is typed.
    typing: Option<(Number, String)>,
    /// A number's button held since when, and when it last went on.
    held: Option<(Number, i32, Instant, bool)>,
    shaken: Option<(u32, Instant)>,
    wheeled: Option<Instant>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    lights: crate::ui::motion::Lights<Hit>,
    lighting: bool,
    hits: Hits,
    before: HWND,
    moves: Moves,
    rolls: RefCell<HashMap<&'static str, (String, Option<Instant>)>>,
    /// How it came in, what it showed as last drawn, and what of that is giving way to other (see `turn`).
    opened: Opened,
    shape: Option<Shape>,
    under: Option<Swap<Under>>,
    unit: Option<Swap<Unit>>,
    end: Option<Swap<End>>,
    /// The days it comes on of the months asked of, as last told, and what for (the first day, the rule).
    #[allow(clippy::type_complexity)]
    dots: RefCell<Option<(Day, Repeat, HashMap<(i32, u32), Vec<Day>>)>>,
    _showing: crate::ui::life::Showing,
}

thread_local! {
    static PLATE: RefCell<Option<Plate>> = const { RefCell::new(None) };
}

/// Opened for the event of the card whose window is `owner`, by its row at `anchor` beside the card at `card` (both on
/// the screen). Whether it is up.
#[allow(clippy::too_many_arguments)]
pub fn open_event(owner: HWND, asked: Asked, anchor: RECT, card: RECT, look: Look, lang: Lang, grid: Grid) -> bool {
    open(owner, For::Event, asked, anchor, card, look, lang, grid)
}

/// Opened for what the calendar's form adds, from the window `owner` (at `whole` on the screen), by its chip at
/// `anchor`. Whether it is up.
pub fn open_form(owner: HWND, anchor: RECT, whole: RECT, look: Look, lang: Lang, grid: Grid) -> bool {
    let Some(asked) = crate::ui::todo::form().filter(|adding| adding.event).map(|adding| adding.asked()) else { return false };
    open(owner, For::Form, asked, anchor, whole, look, lang, grid)
}

#[allow(clippy::too_many_arguments)]
fn open(owner: HWND, of: For, asked: Asked, anchor: RECT, beside: RECT, look: Look, lang: Lang, grid: Grid) -> bool {
    crate::ui::pick::close(false);
    let Some(plate) = Plate::new(owner, of, asked, anchor, beside, look, lang, grid) else { return false };
    PLATE.with_borrow_mut(|kept| *kept = Some(plate));
    true
}

pub fn is_up() -> bool {
    PLATE.with_borrow(Option::is_some)
}

pub fn up_for(owner: HWND) -> bool {
    PLATE.with_borrow(|plate| plate.as_ref().is_some_and(|plate| plate.owner == owner.0 as isize))
}

pub fn owns(hwnd: HWND) -> bool {
    PLATE.with_borrow(|plate| plate.as_ref().is_some_and(|plate| plate.window.hwnd == hwnd))
}

/// The window whose calendar's form it is up for, where it is.
pub fn form_of() -> Option<HWND> {
    PLATE.with_borrow(|plate| plate.as_ref().filter(|plate| plate.of == For::Form).map(|plate| HWND(plate.owner as *mut _)))
}

pub fn left() -> bool {
    PLATE.with_borrow(|plate| plate.as_ref().is_some_and(|plate| unsafe { GetForegroundWindow() } != plate.window.hwnd))
}

/// A message for its window.
pub fn handle(msg: &MSG) -> Handled {
    // (A press on which times the card's changes are made to, while it is up: those chosen, it staying up.)
    if msg.message == WM_LBUTTONDOWN && owns(msg.hwnd) && PLATE.with_borrow(|plate| plate.as_ref().is_some_and(|plate| plate.of == For::Event && !plate.inside(plate.at(msg)))) {
        use crate::ui::calendar::edit::Rescoped;
        match crate::ui::calendar::edit::rescoped(msg.pt) {
            Rescoped::To(asked) => {
                PLATE.with_borrow_mut(|plate| plate.as_mut().expect("up").again(*asked));
                told();
                redraw();
                return Handled::Chosen;
            }
            // (On those it is for, or on one time alone, which repeats by nothing: nothing done, it staying up.)
            Rescoped::No => return Handled::Taken,
            Rescoped::Elsewhere => {}
        }
    }
    let (handled, changed) = PLATE.with_borrow_mut(|plate| match plate.as_mut() {
        Some(plate) if plate.window.hwnd == msg.hwnd => plate.handle(msg),
        _ => (Handled::Not, false),
    });
    if !changed {
        return handled;
    }
    told();
    redraw();
    match handled {
        Handled::Taken => Handled::Chosen,
        handled => handled,
    }
}

fn redraw() {
    PLATE.with_borrow_mut(|plate| {
        if let Some(plate) = plate.as_mut() {
            plate.draw();
        }
    });
}

/// What is chosen told where it is for: the card saying it, the form's chip, the days it comes on seen in the calendar.
/// (The plate not held meanwhile: what is told may ask of it.)
fn told() {
    let Some((of, chosen)) = PLATE.with_borrow(|plate| plate.as_ref().map(|plate| (plate.of, plate.edited().map(|()| plate.chosen())))) else { return };
    match of {
        For::Event => crate::ui::calendar::edit::repeating(chosen),
        For::Form => {
            let asked = PLATE.with_borrow(|plate| plate.as_ref().map(|plate| plate.asked.repeat)).flatten();
            let adding = crate::ui::todo::change_form(|adding| {
                adding.set_repeat(chosen.unwrap_or(asked));
                adding.clone()
            });
            match adding {
                Some(adding) => adding.preview(),
                None => store::preview_none(),
            }
        }
    }
}

/// What it was first put back (Esc, as a shortcut has it).
pub fn revert() {
    PLATE.with_borrow_mut(|plate| {
        if let Some(plate) = plate.as_mut() {
            let asked = plate.asked.clone();
            plate.load(asked);
        }
    });
    told();
}

/// Moved on to `now`: when it is due next (none where nothing moves), and whether anything was chosen meanwhile (a
/// button held).
pub fn tick(now: Instant) -> (Option<Duration>, bool) {
    let changed = PLATE.with_borrow_mut(|plate| plate.as_mut().is_some_and(|plate| plate.step(now)));
    if changed {
        told();
    }
    PLATE.with_borrow_mut(|plate| {
        let Some(plate) = plate.as_mut() else { return (None, false) };
        let moving = plate.is_moving(now);
        if moving || changed {
            plate.draw();
        }
        (moving.then(crate::ui::motion::until_refresh), changed)
    })
}

/// Put away, if it is up, what is chosen made of the event: the front given back to what had it, where it still has it.
pub fn close(asked: bool) {
    let Some(plate) = PLATE.with_borrow_mut(Option::take) else { return };
    crate::ui::tip::hide();
    let held = unsafe { GetForegroundWindow() } == plate.window.hwnd;
    crate::ui::window::let_go_of_capture(plate.window.hwnd);
    let (owner, of, before) = (HWND(plate.owner as *mut _), plate.of, plate.before);
    let chosen = plate.edited().map(|()| plate.chosen());
    plate.go();
    // (The form's field written in again, where it was put away by Enter or Esc.)
    let resumes = of == For::Form && asked;
    if held && !before.is_invalid() && !resumes {
        let _ = unsafe { SetForegroundWindow(before) };
        plate::keep_over();
    }
    match of {
        For::Event => crate::ui::calendar::edit::repeated(chosen),
        For::Form => {
            store::preview_none();
            if resumes {
                let _ = unsafe { PostMessageW(Some(owner), crate::ui::todo::RESUME, WPARAM(0), LPARAM(0)) };
            }
        }
    }
}

/// Where everything on it goes, down its plate (DIPs): each part's top, none where it is not there.
#[derive(Clone, Copy, Default, Debug)]
struct Laid {
    custom: Option<f32>,
    every: Option<f32>,
    weekdays: Option<f32>,
    ways: Option<f32>,
    missing: Option<f32>,
    rule: Option<f32>,
    ends: Option<f32>,
    count: Option<f32>,
    head: Option<f32>,
    tall: f32,
}

/// The most ways an event may come in a month (its date, the last day, which of its weekday, the last of it).
const MOST_WAYS: usize = 4;

const UNITS_Y: f32 = PAD + MAIN + UNDER + GAP;

/// Where everything goes, `repeat` chosen of an event first on `first`, which may come in a month in as many `ways` (none: not repeating, or, `custom` the lines what
/// is said of it takes, by another app's rule), its month as many `weeks` long.
fn laid(repeat: Option<&Repeat>, custom: Option<usize>, first: Day, ways: usize, weeks: u32) -> Laid {
    let mut laid = Laid::default();
    let mut y = UNITS_Y + SEG;
    if let Some(lines) = custom {
        y += GAP;
        laid.custom = Some(y);
        y += lines as f32 * NOTE;
    } else if let Some(repeat) = repeat {
        let mut part = |gap: f32, tall: f32| {
            y += gap;
            let top = y;
            y += tall;
            Some(top)
        };
        laid.every = part(GAP, STEP);
        match repeat.unit {
            Unit::Week => laid.weekdays = part(NEAR, WEEKDAY),
            Unit::Month => laid.ways = part(NEAR, ways_tall(ways)),
            _ => {}
        }
        if repeat.missing_said(first, Lang::Zh).is_some() {
            laid.missing = part(6.0, NOTE);
        }
        laid.rule = part(GAP, 1.0);
        laid.ends = part(GAP, SEG);
        match repeat.ends {
            Ends::Never => {}
            Ends::Count(_) => laid.count = part(NEAR, STEP),
            Ends::Until(_) => laid.head = part(6.0, HEAD + NAMES + weeks as f32 * CELL),
        }
    }
    laid.tall = y + PAD;
    laid
}

fn ways_tall(ways: usize) -> f32 {
    2.0 * TRACK_PAD + ways as f32 * WAY + (ways as f32 - 1.0) * plate::TRACK_GAP
}

impl Plate {
    #[allow(clippy::too_many_arguments)]
    fn new(owner: HWND, of: For, asked: Asked, anchor: RECT, beside: RECT, look: Look, lang: Lang, grid: Grid) -> Option<Plate> {
        let contact = crate::mouse::monitor_at(POINT { x: anchor.left, y: anchor.top })?;
        let gfx = gfx::for_area(contact.monitor).ok()?;
        let window = Window::activating().ok()?;
        let look = look.over_what_opened_it();
        let surface = match menu::Drawn::new(&gfx, window.hwnd, look) {
            Ok(surface) => surface,
            Err(error) => {
                window.destroy();
                gfx::failed("repeat", &gfx, Some(&error));
                return None;
            }
        };
        let mut plate = Plate::made(gfx, window, surface, of, asked, look, lang, grid);
        plate.owner = owner.0 as isize;
        plate.scale = look.px(contact.scale);
        let (rect, above) = crate::ui::pick::placed(WIDTH, anchor, Some(beside), contact.work, plate.scale, plate.room, plate.most());
        (plate.rect, plate.above) = (rect, above);
        plate.opened = Opened::from(anchor, crate::ui::pick::sheet_of(rect, plate.room, plate.scale), plate.scale);
        if !plate.draw() {
            plate.window.destroy();
            return None;
        }
        plate.window.place(plate.rect);
        plate.window.show();
        crate::widget::own_window_changed(plate.rect);
        plate.before = unsafe { GetForegroundWindow() };
        if !unsafe { SetForegroundWindow(plate.window.hwnd) }.as_bool() {
            crate::journal::note("repeat: not let to the front, not shown");
            plate.window.destroy();
            return None;
        }
        plate.window.hold_mouse();
        Some(plate)
    }

    #[allow(clippy::too_many_arguments)]
    fn made(gfx: Rc<gfx::Gfx>, window: Window, surface: menu::Drawn, of: For, asked: Asked, look: Look, lang: Lang, grid: Grid) -> Plate {
        let theme = Theme::new(look.skin.unwrap_or(Skin::Fluent), look.dark);
        let showing = crate::ui::life::Showing::of(&gfx);
        let now = Instant::now();
        let mut plate = Plate {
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
            above: false,
            lifted: Cell::new(0.0),
            tall: Cell::new(0.0),
            owner: 0,
            of,
            week_start: grid.week_start,
            repeat: Repeat::every(Unit::Week, asked.first, asked.clamped),
            asked: asked.clone(),
            on: false,
            custom: false,
            edited: false,
            until: None,
            count: 10,
            month: (asked.first.year, asked.first.month),
            pages: None,
            typing: None,
            held: None,
            shaken: None,
            wheeled: None,
            hover: None,
            pressed: None,
            lights: Default::default(),
            lighting: false,
            hits: Vec::new(),
            before: HWND::default(),
            moves: Moves::default(),
            rolls: RefCell::new(HashMap::new()),
            opened: Opened::long_ago(now),
            shape: None,
            under: None,
            unit: None,
            end: None,
            dots: RefCell::new(None),
            _showing: showing,
        };
        plate.load(asked);
        plate
    }

    /// What `asked` says shown as it is, nothing chosen.
    fn load(&mut self, asked: Asked) {
        let mut repeat = asked.repeat.unwrap_or_else(|| Repeat { week_start: self.week_start, ..Repeat::every(Unit::Week, asked.first, asked.clamped) });
        // (One there keeps its own way with a month without its date.)
        repeat.clamped |= asked.clamped;
        (self.on, self.custom, self.repeat) = (asked.repeat.is_some() || asked.custom, asked.custom, repeat);
        match repeat.ends {
            Ends::Until(day) => {
                self.until = Some(day);
                self.month = (day.year, day.month);
            }
            Ends::Count(count) => self.count = count,
            Ends::Never => {}
        }
        self.edited = false;
        self.typing = None;
        self.asked = asked;
    }

    /// Set for other times of the event (see `calendar::edit::rescoped`): what was chosen kept, told of those.
    fn again(&mut self, asked: Asked) {
        if self.edited().is_none() {
            self.load(asked);
            return;
        }
        // (What was not chosen of it is as it is for those times: how it ends, of the later ones alone, is not how all of
        // them do.)
        if let (Some(was), Some(now)) = (self.asked.repeat.filter(|_| self.on), asked.repeat) {
            let repeat = &mut self.repeat;
            if repeat.unit == was.unit && repeat.every == was.every {
                (repeat.unit, repeat.every) = (now.unit, now.every);
            }
            if repeat.weekdays == was.weekdays {
                (repeat.weekdays, repeat.week_start) = (now.weekdays, now.week_start);
            }
            if repeat.in_month == was.in_month {
                (repeat.in_month, repeat.clamped) = (now.in_month, now.clamped || asked.clamped);
            }
            if repeat.ends == was.ends {
                repeat.ends = now.ends;
                match now.ends {
                    Ends::Until(day) => self.until = Some(day),
                    Ends::Count(count) => self.count = count,
                    Ends::Never => {}
                }
            }
        }
        self.asked = asked;
        self.fit();
    }

    /// What is chosen: how it repeats, or that it does not.
    fn chosen(&self) -> Option<Repeat> {
        self.on.then_some(self.repeat)
    }

    /// Whether what is chosen is other than what it was (Some).
    fn edited(&self) -> Option<()> {
        let same = match (self.chosen(), self.asked.repeat) {
            (Some(chosen), Some(asked)) => chosen.same(&asked, self.asked.first),
            (chosen, asked) => chosen.is_none() && asked.is_none(),
        };
        (self.edited && !self.custom && (self.asked.custom || !same)).then_some(())
    }

    /// The first day it comes on as it is chosen.
    fn first(&self) -> Day {
        self.repeat.first_from(self.asked.first)
    }

    /// What is chosen made to fit the event: a way of coming in a month its day has, no end before it begins.
    fn fit(&mut self) {
        if !self.ways().contains(&self.repeat.in_month) {
            self.repeat.in_month = InMonth::Date;
        }
        if let Ends::Until(day) = self.repeat.ends {
            let day = day.max(self.first());
            self.repeat.ends = Ends::Until(day);
            self.until = Some(day);
        }
    }

    /// The ways the event may come in a month: those of its day, and the one it comes by now (its fifth Friday, which
    /// some months have not, is set by other apps alone).
    fn ways(&self) -> Vec<InMonth> {
        let mut ways = Repeat::in_months(self.asked.first);
        if let Some(own) = self.asked.repeat.filter(|repeat| repeat.unit == Unit::Month && !ways.contains(&repeat.in_month)) {
            ways.push(own.in_month);
        }
        ways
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

    fn small(&self) -> Font {
        Font { size: 12.5, weight: 400.0, ..self.theme.body }
    }

    fn weeks(&self, (year, month): (i32, u32)) -> u32 {
        Day::weeks_of(year, month, self.week_start)
    }

    fn first_shown(&self, (year, month): (i32, u32)) -> Day {
        Day { year, month, day: 1 }.week_from(self.week_start)
    }

    fn custom_lines(&self) -> Vec<String> {
        let said = self.pick("此规则由其他应用设定。选择上方任意一项后，将替换为新的规则。", "Another app set this rule. Choosing an option above replaces it.");
        crate::ui::calendar::edit::wrapped(&self.gfx, said, self.small(), INNER - 8.0)
    }

    /// What it shows of what is chosen.
    fn shape(&self) -> Shape {
        let under = if self.custom { Under::Custom } else if self.on { Under::Rule } else { Under::Nothing };
        Shape { under, unit: self.repeat.unit, end: self.ending() }
    }

    fn laid(&self) -> Laid {
        self.laid_as(self.shape())
    }

    /// Where everything goes, what is chosen shown as `shape` (as it is, or was: see `turn`).
    fn laid_as(&self, shape: Shape) -> Laid {
        let ends = match shape.end {
            End::Never => Ends::Never,
            End::Count => Ends::Count(self.count),
            End::Until => Ends::Until(self.last()),
        };
        let repeat = Repeat { unit: shape.unit, ends, ..self.repeat };
        let custom = (shape.under == Under::Custom).then(|| self.custom_lines().len());
        laid((shape.under == Under::Rule).then_some(&repeat), custom, self.asked.first, self.ways().len(), self.weeks(self.month))
    }

    /// Its last day, as chosen, or as last chosen.
    fn last(&self) -> Day {
        match self.repeat.ends {
            Ends::Until(day) => day,
            _ => self.until.unwrap_or_else(|| self.first()),
        }
    }

    /// What it shows turned to what is chosen now, at `now`: what differs of it giving way (see `motion::Swap`), what is
    /// the same left in its place.
    fn turn(&mut self, now: Instant) {
        let shape = self.shape();
        let Some(was) = self.shape.replace(shape).filter(|was| *was != shape) else { return };
        if was.under != shape.under {
            self.under = Some(Swap::after(self.under.as_ref(), was.under, shape.under, now));
            // (Come in whole, as it is.)
            if shape.under == Under::Rule {
                (self.unit, self.end) = (None, None);
                self.moves.forget("ends");
            }
        } else if shape.under == Under::Rule {
            if was.unit != shape.unit {
                self.unit = Some(Swap::after(self.unit.as_ref(), was.unit, shape.unit, now));
            }
            if was.end != shape.end {
                self.end = Some(Swap::after(self.end.as_ref(), was.end, shape.end, now));
            }
        }
    }

    /// As tall as it can be, whatever is chosen on it, and whichever of the event's times it is set for (each of which
    /// may begin on another day: on one with the most ways of coming in a month, and one some months have not).
    fn most(&self) -> f32 {
        [Unit::Day, Unit::Week, Unit::Month, Unit::Year].into_iter().map(|unit| laid(Some(&Repeat { unit, in_month: InMonth::Date, ends: Ends::Until(self.asked.first), ..self.repeat }), None, Day { year: 2027, month: 1, day: 31 }, MOST_WAYS, 6).tall).fold(0.0, f32::max)
    }

    // What is chosen, and how it changes.

    /// The least and the most `number` may be.
    fn bounds(&self, number: Number) -> (u32, u32) {
        match number {
            Number::Every => (Repeat::least(self.repeat.unit, self.asked.long), EVERY_MOST.max(self.repeat.every)),
            Number::Count => (2, COUNT_MOST.max(self.count)),
        }
    }

    fn number(&self, number: Number) -> u32 {
        match number {
            Number::Every => self.repeat.every,
            Number::Count => self.count,
        }
    }

    /// `number` set to `to`, as near as it may be: whether it changed.
    fn set_number(&mut self, number: Number, to: u32) -> bool {
        let (least, most) = self.bounds(number);
        let to = to.clamp(least, most);
        if to == self.number(number) {
            return false;
        }
        match number {
            Number::Every => {
                self.repeat.every = to;
                // (Weeks nearer to each other than its weekdays allow: the first of them alone.)
                if self.repeat.overlaps(self.asked.long) {
                    self.only_weekday(self.first());
                }
            }
            Number::Count => {
                self.count = to;
                self.repeat.ends = Ends::Count(to);
            }
        }
        self.change()
    }

    /// The number typed in left: one that may not be, as near as may be. Whether what is chosen changed.
    fn typed(&mut self) -> bool {
        let Some((number, typed)) = self.typing.take() else { return false };
        typed.parse::<u32>().is_ok_and(|value| self.set_number(number, value))
    }

    fn only_weekday(&mut self, day: Day) {
        self.repeat.weekdays = [false; 7];
        self.repeat.weekdays[day.weekday() as usize] = true;
    }

    fn change(&mut self) -> bool {
        self.edited = true;
        self.fit();
        true
    }

    /// `end` chosen: with the day or the number last chosen, else one as far off as such an event is likely to end.
    fn end(&mut self, end: End) -> bool {
        let first = self.first();
        self.repeat.ends = match end {
            End::Never => Ends::Never,
            End::Count => Ends::Count(self.count),
            End::Until => {
                let months = match self.repeat.unit {
                    Unit::Day => 1,
                    Unit::Week => 3,
                    Unit::Month => 12,
                    Unit::Year => 60,
                };
                let day = self.until.filter(|day| *day >= first).unwrap_or_else(|| months_on(first, months));
                self.month = (day.year, day.month);
                self.pages = None;
                Ends::Until(day)
            }
        };
        self.change()
    }

    /// A press on `hit`, let go on it: whether what is chosen changed.
    fn press(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::Unit(unit) => {
                let now = self.on.then_some(self.repeat.unit).filter(|_| !self.custom);
                if !self.custom && unit == now {
                    return false;
                }
                (self.on, self.custom) = (unit.is_some(), false);
                if let Some(unit) = unit {
                    self.repeat.unit = unit;
                    self.repeat.every = Repeat::least(unit, self.asked.long);
                    if self.repeat.overlaps(self.asked.long) {
                        self.only_weekday(self.asked.first);
                    }
                }
                self.change()
            }
            Hit::By(number, by) => {
                // (Held, it went on by itself: let go, no more.)
                self.set_number(number, (self.number(number) as i64 + i64::from(by)).max(0) as u32)
            }
            Hit::Number(number) => {
                self.typing = Some((number, String::new()));
                false
            }
            Hit::Weekday(weekday) => {
                let n = weekday as usize;
                if self.repeat.weekdays[n] && self.repeat.weekdays.iter().filter(|on| **on).count() == 1 {
                    self.shaken = Some((weekday, Instant::now()));
                    self.tell(hit, self.pick("至少保留一天", "Keep at least one day").to_string());
                    return false;
                }
                self.repeat.weekdays[n] = !self.repeat.weekdays[n];
                self.change()
            }
            Hit::Workdays => {
                self.repeat.weekdays = [true, true, true, true, true, false, false];
                self.change()
            }
            Hit::Way(way) => {
                if self.repeat.in_month == way {
                    return false;
                }
                self.repeat.in_month = way;
                self.change()
            }
            Hit::End(end) => {
                if self.ending() == end {
                    return false;
                }
                self.end(end)
            }
            Hit::Month(by) => {
                self.shift_month(by);
                false
            }
            Hit::Day(day) => {
                if self.repeat.ends == Ends::Until(day) {
                    return false;
                }
                self.repeat.ends = Ends::Until(day);
                self.until = Some(day);
                self.change()
            }
            Hit::Least | Hit::Closed(_) => false,
        }
    }

    fn ending(&self) -> End {
        match self.repeat.ends {
            Ends::Never => End::Never,
            Ends::Until(_) => End::Until,
            Ends::Count(_) => End::Count,
        }
    }

    fn shift_month(&mut self, by: i32) {
        // (None before the month it begins in.)
        let first = self.first();
        if by < 0 && self.month <= (first.year, first.month) {
            return;
        }
        let months = self.month.0 * 12 + self.month.1 as i32 - 1 + by;
        self.show_month((months.div_euclid(12), months.rem_euclid(12) as u32 + 1));
    }

    /// `month` shown, slid to from the one shown before.
    fn show_month(&mut self, month: (i32, u32)) {
        if month != self.month {
            self.pages = Some(Pages::after(self.pages.as_ref(), self.month, month, month > self.month, Instant::now(), LARGE, |a, b| a == b));
            self.month = month;
        }
    }

    /// Its last day `by` days on (none before it begins), its month shown: whether it changed.
    fn shift_last(&mut self, by: i64) -> bool {
        let day = self.last().plus(by).max(self.first());
        self.show_month((day.year, day.month));
        if self.repeat.ends == Ends::Until(day) {
            return false;
        }
        self.repeat.ends = Ends::Until(day);
        self.until = Some(day);
        self.change()
    }

    /// Whether adding `weekday` would have the event run into its own next time.
    fn closed(&self, weekday: u32) -> bool {
        let mut with = self.repeat;
        with.weekdays[weekday as usize] = true;
        !self.repeat.weekdays[weekday as usize] && with.overlaps(self.asked.long)
    }

    /// `said` of what is at `hit`, over it.
    fn tell(&self, hit: Hit, said: String) {
        let Some(&(x, y, w, h, _)) = self.hits.iter().find(|one| one.4 == hit) else { return };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (left, top) = (self.rect.left + px(self.room + x), self.rect.top + px(self.room + self.lifted.get() + y));
        crate::ui::tip::show(self.window.hwnd, &said, RECT { left, top, right: left + px(w), bottom: top + px(h) }, self.look.dark);
    }

    /// Why what the pointer is on cannot be chosen, said.
    fn tell_why(&self) {
        let long = self.asked.long;
        let said = match self.hover {
            Some(Hit::Closed(_)) if self.zh() => format!("日程共 {long} 天，会与自身重叠"),
            Some(Hit::Closed(_)) => format!("The event lasts {long} days and would overlap itself"),
            Some(Hit::Least) if self.zh() => format!("日程共 {long} 天，间隔不能更短"),
            Some(Hit::Least) => format!("The event lasts {long} days, so it can't repeat sooner"),
            _ => {
                crate::ui::tip::hide();
                return;
            }
        };
        self.tell(self.hover.expect("told above"), said);
    }

    // What comes to it.

    /// Where `msg` (of the pointer's) is on its plate (DIPs from its corner).
    fn at(&self, msg: &MSG) -> (f32, f32) {
        let (x, y) = ((msg.lParam.0 & 0xFFFF) as i16 as i32, ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32);
        // (The wheel's on the screen, the rest's in its window.)
        let (x, y) = if msg.message == WM_MOUSEWHEEL { (x - self.rect.left, y - self.rect.top) } else { (x, y) };
        self.opened.appear(Instant::now(), (WIDTH, self.tall.get())).back((x as f32 / self.scale - self.room, y as f32 / self.scale - self.room - self.lifted.get()))
    }

    /// `msg` for it: what it came to, and whether what is chosen changed.
    fn handle(&mut self, msg: &MSG) -> (Handled, bool) {
        let at = self.at(msg);
        let changed = match msg.message {
            WM_MOUSEMOVE => {
                let hover = self.hit_at(at);
                use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_HAND};
                self.window.point(if hover.is_some_and(|hit| !matches!(hit, Hit::Closed(_) | Hit::Least)) { IDC_HAND } else { IDC_ARROW });
                if hover != self.hover {
                    self.hover = hover;
                    self.tell_why();
                    self.draw();
                }
                return (Handled::Taken, false);
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if !self.inside(at) => return (Handled::Done { asked: false }, self.typed()),
            WM_LBUTTONDOWN => {
                self.pressed = self.hit_at(at);
                if let Some(Hit::By(number, by)) = self.pressed {
                    self.held = Some((number, by, Instant::now() + HOLD, false));
                }
                if matches!(self.pressed, Some(Hit::Number(_))) { false } else { self.typed() }
            }
            WM_LBUTTONUP => {
                let went_on = self.held.take().is_some_and(|(.., on)| on);
                let pressed = self.pressed.take().filter(|pressed| self.hit_at(at) == Some(*pressed) && !went_on);
                pressed.is_some_and(|hit| self.press(hit))
            }
            WM_MOUSEWHEEL => self.wheel(at, ((msg.wParam.0 >> 16) as u16 as i16) < 0),
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONUP => return (Handled::Taken, false),
            WM_KEYDOWN => match VIRTUAL_KEY(msg.wParam.0 as u16) {
                VK_RETURN => return (Handled::Done { asked: true }, self.typed()),
                VK_ESCAPE => {
                    let asked = self.asked.clone();
                    self.load(asked);
                    // (Told as it was: what it is for has it as it was being chosen.)
                    return (Handled::Done { asked: true }, true);
                }
                key => self.key(key),
            },
            WM_SYSKEYDOWN | CAPTURE_LOST => return (Handled::Done { asked: false }, self.typed()),
            _ => return (Handled::Not, false),
        };
        self.draw();
        (Handled::Taken, changed)
    }

    /// The wheel turned at `at` (`down`: toward the hand): over a number, one less or more, over the month, the next or
    /// the one before. Whether what is chosen changed.
    fn wheel(&mut self, (x, y): (f32, f32), down: bool) -> bool {
        let laid = self.laid();
        let on = |top: Option<f32>, tall: f32| top.is_some_and(|top| y >= top && y < top + tall && x >= PAD && x < PAD + INNER);
        let by: i64 = if down { -1 } else { 1 };
        for (number, top) in [(Number::Every, laid.every), (Number::Count, laid.count)] {
            if on(top, STEP) {
                self.typing = None;
                return self.set_number(number, (i64::from(self.number(number)) + by).max(0) as u32);
            }
        }
        if on(laid.head, laid.tall) && self.wheeled.is_none_or(|was| was.elapsed() >= WHEEL_MONTHS) {
            self.wheeled = Some(Instant::now());
            self.shift_month(if down { 1 } else { -1 });
        }
        false
    }

    /// `key` pressed: a digit of the number typed in, or one more or less of it (the times it comes, where those are
    /// chosen, else the units between). While its last day is chosen on the month, and no number is typed in, the arrows
    /// move that day and Page Up and Page Down turn the month, as on the picker's. Whether what is chosen changed.
    fn key(&mut self, key: VIRTUAL_KEY) -> bool {
        if !self.on || self.custom {
            return false;
        }
        let digit = match key.0 {
            key if (VK_0.0..=VK_9.0).contains(&key) => Some(key - VK_0.0),
            key if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&key) => Some(key - VK_NUMPAD0.0),
            _ => None,
        };
        let number = self.typing.as_ref().map_or(if self.ending() == End::Count { Number::Count } else { Number::Every }, |(number, _)| *number);
        if self.ending() == End::Until && self.typing.is_none() {
            let by = match key {
                VK_LEFT => Some(-1),
                VK_RIGHT => Some(1),
                VK_UP => Some(-7),
                VK_DOWN => Some(7),
                _ => None,
            };
            if let Some(by) = by {
                return self.shift_last(by);
            }
            if key == VK_PRIOR || key == VK_NEXT {
                self.shift_month(if key == VK_NEXT { 1 } else { -1 });
                return false;
            }
        }
        match key {
            VK_UP | VK_DOWN => {
                self.typing = None;
                let by = if key == VK_UP { 1 } else { -1 };
                self.set_number(number, (i64::from(self.number(number)) + by).max(0) as u32)
            }
            VK_BACK | _ if key == VK_BACK || digit.is_some() => {
                let (_, mut typed) = self.typing.take().unwrap_or((number, String::new()));
                match digit {
                    Some(digit) if typed.len() < 3 => typed.push(char::from(b'0' + digit as u8)),
                    Some(_) => {}
                    None => {
                        typed.pop();
                    }
                }
                let value = typed.parse::<u32>().ok();
                // (More than it may be: the most, as it is said.)
                let (least, most) = self.bounds(number);
                self.typing = Some((number, value.filter(|value| *value > most).map_or(typed, |_| most.to_string())));
                // (Set as it is typed, where it may be that: "1" of "12" times is not one yet.)
                value.filter(|value| *value >= least).is_some_and(|value| self.set_number(number, value))
            }
            _ => false,
        }
    }

    /// Moved on to `now`: a number's button held going on. Whether what is chosen changed.
    fn step(&mut self, now: Instant) -> bool {
        let Some((number, by, due, _)) = self.held.filter(|(_, _, due, _)| now >= *due) else { return false };
        self.held = Some((number, by, due.max(now - AGAIN) + AGAIN, true));
        self.set_number(number, (i64::from(self.number(number)) + i64::from(by)).max(0) as u32)
    }

    fn is_moving(&self, now: Instant) -> bool {
        let within = |since: Instant, long: Duration| now.saturating_duration_since(since) < long;
        self.lighting
            || self.held.is_some()
            || self.moves.moving(now)
            || self.rolls.borrow().values().any(|(_, since)| since.is_some_and(|since| within(since, ROLL.0)))
            || self.pages.as_ref().is_some_and(|pages| !pages.settled(now))
            || self.shaken.is_some_and(|(_, since)| within(since, super::motion::SHAKE))
            || !self.opened.appear(now, (WIDTH, self.tall.get())).done()
            || self.under.is_some_and(|swap| swap.at(now).is_some())
            || self.unit.is_some_and(|swap| swap.at(now).is_some())
            || self.end.is_some_and(|swap| swap.at(now).is_some())
    }

    fn inside(&self, (x, y): (f32, f32)) -> bool {
        (0.0..=WIDTH).contains(&x) && (0.0..=self.tall.get()).contains(&y)
    }

    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h).map(|hit| hit.4)
    }

    // How it is drawn.

    fn draw(&mut self) -> bool {
        let now = Instant::now();
        let held = self.pressed.filter(|&pressed| self.hover == Some(pressed));
        self.lighting = self.lights.light(now, self.hover.as_ref(), held.as_ref());
        self.turn(now);
        let tall = self.moves.to("tall", self.laid().tall, GROW, now, reduced());
        self.tall.set(tall);
        let lifted = if self.above { self.most() - tall } else { 0.0 };
        self.lifted.set(lifted);
        let mut appear = self.opened.appear(now, (WIDTH, tall));
        appear.by.1 += lifted;
        let size = ((self.rect.right - self.rect.left).max(1) as u32, (self.rect.bottom - self.rect.top).max(1) as u32);
        let Some(mut surface) = self.surface.take() else { return false };
        let mut words = std::mem::take(&mut self.words);
        self.drawn += 1;
        let mut hits = Vec::new();
        let drawn = surface.draw(&self.gfx.clone(), size, self.scale, self.look, self.room, (WIDTH, tall), menu::sheet_radius(self.look, true, tall), &mut words, self.drawn, appear, |_, _| {}, |frame, frosted| self.paint(frame, frosted, now, &mut hits));
        (self.surface, self.words) = (Some(surface), words);
        self.hits = hits;
        if let Err(error) = &drawn {
            gfx::failed("repeat", &self.gfx, Some(error));
        }
        drawn.is_ok()
    }

    /// Put away: going back to what it opened from, as it was last drawn.
    fn go(self) {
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
            area: (WIDTH, self.tall.get()),
            lifted: self.lifted.get(),
            opened: self.opened,
            _showing: self._showing,
        }
        .go();
    }

    fn lit(&self, hit: Hit) -> f32 {
        self.lights.lit(&hit, self.hover == Some(hit))
    }

    /// What of it `swap` has giving way at `now`, drawn by `paint`: what it showed going, pressed nowhere, then `shown`
    /// coming in, rising to its place.
    #[allow(clippy::too_many_arguments)]
    fn giving_way<K: Copy + PartialEq>(&self, frame: &Frame, swap: &Option<Swap<K>>, shown: K, now: Instant, hits: &mut Hits, paint: impl Fn(&Frame, K, &mut Hits)) {
        match swap.and_then(|swap| swap.at(now)) {
            Some(Swapping::Out { from, opacity }) => {
                let _seen = frame.seen_through(opacity.clamp(0.0, 1.0));
                paint(frame, from, &mut Vec::new());
            }
            Some(Swapping::In { opacity, shift, .. }) => {
                let _seen = frame.seen_through(opacity.clamp(0.0, 1.0));
                moved(frame, (0.0, RISE * shift), hits, |frame, hits| paint(frame, shown, hits));
            }
            None => paint(frame, shown, hits),
        }
    }

    /// `text` in the box `(x, y, width, tall)`, rolling in as it changes: up from under, or a little where it only
    /// `ticks` (a number stepped).
    #[allow(clippy::too_many_arguments)]
    fn rolled(&self, frame: &Frame, key: &'static str, text: &str, font: Font, ink: Color, (x, y, width, tall): Area, ticks: bool, now: Instant) {
        let since = {
            let mut rolls = self.rolls.borrow_mut();
            let rolled = rolls.entry(key).or_insert_with(|| (text.to_string(), None));
            if rolled.0 != text {
                *rolled = (text.to_string(), Some(now));
            }
            rolled.1
        };
        let (long, easing) = if ticks { TICK } else { ROLL };
        let t = since.map_or(1.0, |since| easing.at((now.saturating_duration_since(since).as_secs_f32() / long.as_secs_f32()).min(1.0)));
        let _seen = frame.seen_through(if ticks { 0.4 + 0.6 * t } else { t }.clamp(0.0, 1.0));
        let dy = if reduced() { 0.0 } else { (if ticks { 0.2 } else { 0.4 }) * tall * (1.0 - t) };
        frame.within(Matrix3x2::translation(0.0, dy), |frame| frame.text(&fitted(frame, text, font, width), font, ink, x, frame.line_in(font, y, tall), width + 1.0, Align::Start));
    }

    fn paint(&self, frame: &Frame, frosted: bool, now: Instant, hits: &mut Hits) {
        let highlight = menu::Colours::new(self.look, frosted).highlight;
        self.paint_said(frame, now);
        let units: Vec<(Hit, String)> = [(None, "不重复", "Never"), (Some(Unit::Day), "天", "Day"), (Some(Unit::Week), "周", "Week"), (Some(Unit::Month), "月", "Month"), (Some(Unit::Year), "年", "Year")]
            .into_iter()
            .map(|(unit, zh, en)| (Hit::Unit(unit), self.pick(zh, en).to_string()))
            .collect();
        let unit = Hit::Unit(self.on.then_some(self.repeat.unit));
        let chosen = units.iter().position(|(hit, _)| *hit == unit).filter(|_| !self.custom);
        self.segmented(frame, "unit", (PAD, UNITS_Y, INNER, SEG), &units, chosen, false, highlight, now, hits);
        frame.clip(0.0, UNITS_Y + SEG, WIDTH, (self.tall.get() - UNITS_Y - SEG).max(0.0));
        let shape = self.shape();
        self.giving_way(frame, &self.under, shape.under, now, hits, |frame, under, hits| match under {
            Under::Nothing => {}
            Under::Custom => {
                let Some(y) = self.laid_as(Shape { under, ..shape }).custom else { return };
                for (n, line) in self.custom_lines().iter().enumerate() {
                    frame.text(line, self.small(), self.theme.text3, PAD + 4.0, frame.line_in(self.small(), y + n as f32 * NOTE, NOTE), INNER, Align::Start);
                }
            }
            Under::Rule => self.paint_rule(frame, Shape { under, ..shape }, highlight, now, hits),
        });
        frame.unclip();
    }

    /// What a rule is set on, shown as `shape`: how many units between its times, the unit's own part, and how it ends.
    fn paint_rule(&self, frame: &Frame, shape: Shape, highlight: Color, now: Instant, hits: &mut Hits) {
        let laid = self.laid_as(shape);
        let (Some(every), Some(rule), Some(ends)) = (laid.every, laid.rule, laid.ends) else { return };
        self.paint_every(frame, every, highlight, now, hits);
        self.giving_way(frame, &self.unit, shape.unit, now, hits, |frame, unit, hits| self.paint_unit(frame, unit, &self.laid_as(Shape { unit, ..shape }), highlight, now, hits));
        // (Moved down or up as what is over it grows or shrinks.)
        let by = self.moves.to("ends", ends, GROW, now, reduced()) - ends;
        moved(frame, (0.0, by), hits, |frame, hits| {
            frame.fill(self.theme.rule, PAD, rule, INNER, 1.0);
            self.paint_ends(frame, ends, highlight, now, hits);
            self.giving_way(frame, &self.end, shape.end, now, hits, |frame, end, hits| {
                let laid = self.laid_as(Shape { end, ..shape });
                if let Some(y) = laid.count {
                    self.paint_number(frame, Number::Count, y, (self.pick("共", ""), self.pick("次", "times")), highlight, now, hits);
                }
                if let Some(y) = laid.head {
                    self.paint_month(frame, y, highlight, now, hits);
                }
            });
        });
    }

    /// What is chosen, said, and when it comes next, or ends.
    fn paint_said(&self, frame: &Frame, now: Instant) {
        let theme = &self.theme;
        let (first, lang, zh) = (self.first(), self.lang, self.zh());
        let bold = Font { size: 19.0, weight: 700.0, ..theme.body };
        let listed = |days: &[Day]| -> String {
            // (The year said once for days of one.)
            let short = |day: Day| day_said(Day { year: Day::today().year, ..day }, lang);
            let said: Vec<String> = days.iter().enumerate().map(|(n, day)| if n > 0 && day.year == days[0].year { short(*day) } else { day_said(*day, lang) }).collect();
            said.join(self.pick("、", ", "))
        };
        let (main, under) = if self.custom {
            (self.pick("自定义规则", "Custom rule").to_string(), format!("{} {}", self.pick("接下来", "Next:"), listed(&self.asked.next)))
        } else if !self.on {
            // (That it does not repeat is said by the unit chosen under it.)
            let day = self.asked.on;
            let weekday = day.weekday() as usize;
            let said = if zh { format!("{} 周{}", day_said(day, lang), ["一", "二", "三", "四", "五", "六", "日"][weekday]) } else { format!("{}, {}", ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][weekday], day_said(day, lang)) };
            (said, self.pick("仅一次", "Once").to_string())
        } else {
            let under = match self.repeat.ends {
                Ends::Never => {
                    let after = first.max(self.asked.shown);
                    let to = after.plus(366 * i64::from(self.repeat.every) * if self.repeat.unit == Unit::Year { 9 } else { 2 });
                    let next: Vec<Day> = self.repeat.days(first, to).into_iter().filter(|day| *day > after).take(2).collect();
                    format!("{}{}", self.pick("一直重复，接下来 ", "Forever, next "), listed(&next))
                }
                Ends::Until(day) => {
                    let times = self.repeat.all_days(first).map_or(0, |days| days.len());
                    match (zh, times) {
                        (true, _) => format!("到 {}，共 {times} 次", day_said(day, lang)),
                        (false, 1) => format!("Until {}, once", day_said(day, lang)),
                        (false, _) => format!("Until {}, {times} times", day_said(day, lang)),
                    }
                }
                Ends::Count(_) => self.repeat.ends_said(first, lang).unwrap_or_default(),
            };
            (self.repeat.said(first, lang), under)
        };
        // (Smaller where it would not fit, never cut: "Every 2 weeks on Wednesday".)
        let bold = Font { size: (bold.size * (INNER - 8.0) / frame.measure(&main, bold)).clamp(13.0, bold.size), ..bold };
        self.rolled(frame, "main", &main, bold, theme.text, (PAD + 4.0, PAD, INNER - 8.0, MAIN), false, now);
        self.rolled(frame, "under", &under, self.small(), theme.text3, (PAD + 4.0, PAD + MAIN, INNER - 8.0, UNDER), false, now);
    }

    /// A switch on its track `area` (see `plate::switch`), its choices side by side as wide as their words want, or one
    /// under another (`down`).
    #[allow(clippy::too_many_arguments)]
    fn segmented(&self, frame: &Frame, key: &str, area: Area, items: &[(Hit, String)], chosen: Option<usize>, down: bool, highlight: Color, now: Instant, hits: &mut Hits) {
        let font = self.font();
        let spans = if down { plate::one_under_another(area, items.len(), WAY) } else { plate::side_by_side(area, &items.iter().map(|(_, words)| frame.measure(words, font) + 16.0).collect::<Vec<_>>()) };
        let choices: Vec<Choice<Hit>> = items.iter().map(|(hit, words)| Choice::new(*hit, words.as_str())).collect();
        let by = Drawing { theme: &self.theme, font, highlight, moves: &self.moves, lights: &self.lights, hover: self.hover, now };
        plate::switch(frame, &by, &Switch { key, track: area, choices: &choices, spans: &spans, chosen, inset: down.then_some(12.0) }, hits);
    }

    /// A number and its buttons, `words` before and after it. Where it ends across.
    #[allow(clippy::too_many_arguments)]
    fn paint_number(&self, frame: &Frame, number: Number, y: f32, (before, after): (&str, &str), highlight: Color, now: Instant, hits: &mut Hits) {
        let theme = &self.theme;
        let font = self.font();
        let mut x = PAD + 4.0;
        if !before.is_empty() {
            let wide = frame.measure(before, font);
            frame.text(before, font, theme.text, x, frame.line_in(font, y, STEP), wide + 1.0, Align::Start);
            x += wide + 8.0;
        }
        frame.fill_rounded(theme.track, x, y, 2.0 * STEP + NUMBER, STEP, theme.plate_round(STEP));
        let (value, (least, most)) = (self.number(number), self.bounds(number));
        for (by, icon, left, open) in [(-1, Icon::Minus, x, value > least), (1, Icon::Add, x + STEP + NUMBER, value < most)] {
            let hit = Hit::By(number, by);
            if open {
                let lit = self.lit(hit);
                if lit > 0.0 {
                    frame.fill_rounded(highlight.alpha(lit), left, y, STEP, STEP, theme.plate_round(STEP));
                }
                hits.push((left, y, STEP, STEP, hit));
            } else if number == Number::Every && by < 0 && least > 1 {
                hits.push((left, y, STEP, STEP, Hit::Least));
            }
            let ink = if open { theme.text } else { theme.text3.alpha(0.5) };
            frame.within(scaled_about(self.lights.pressed(&hit), left + STEP / 2.0, y + STEP / 2.0), |frame| frame.icon(icon, Point { x: left + STEP / 2.0, y: y + STEP / 2.0 }, 14.0, ink));
        }
        let bold = Font { size: 15.0, weight: 600.0, ..theme.body };
        let typed = self.typing.as_ref().filter(|(of, _)| *of == number).map(|(_, typed)| typed.clone());
        let on = Hit::Number(number);
        let lit = if typed.is_some() { 1.0 } else { self.lit(on) };
        if lit > 0.0 {
            frame.fill_rounded(highlight.alpha(lit), x + STEP, y + 3.0, NUMBER, STEP - 6.0, theme.plate_round(STEP - 6.0));
        }
        let typing = typed.is_some();
        let said = typed.filter(|typed| !typed.is_empty()).unwrap_or_else(|| value.to_string());
        let wide = frame.measure(&said, bold);
        let key = if number == Number::Every { "every" } else { "count" };
        // (Typed, it is there at once.)
        if typing {
            self.rolls.borrow_mut().insert(key, (said.clone(), None));
        }
        self.rolled(frame, key, &said, bold, theme.text, (x + STEP + (NUMBER - wide) / 2.0, y, wide, STEP), true, now);
        hits.push((x + STEP, y, NUMBER, STEP, on));
        x += 2.0 * STEP + NUMBER + 8.0;
        frame.text(after, font, theme.text, x, frame.line_in(font, y, STEP), INNER, Align::Start);
    }

    /// How many units there are between its times, from `y` down, and, by weeks, the five days of work together.
    fn paint_every(&self, frame: &Frame, y: f32, highlight: Color, now: Instant, hits: &mut Hits) {
        let theme = &self.theme;
        let one = self.repeat.every == 1;
        let after = match (self.repeat.unit, self.zh()) {
            (Unit::Day, true) => "天",
            (Unit::Week, true) => "周",
            (Unit::Month, true) => "个月",
            (Unit::Year, true) => "年",
            (Unit::Day, false) => if one { "day" } else { "days" },
            (Unit::Week, false) => if one { "week" } else { "weeks" },
            (Unit::Month, false) => if one { "month" } else { "months" },
            (Unit::Year, false) => if one { "year" } else { "years" },
        };
        self.paint_number(frame, Number::Every, y, (self.pick("每", "Every"), after), highlight, now, hits);
        // The five days of work together, where they are not chosen and may be: coming and going as that changes.
        let workdays = Repeat { weekdays: [true, true, true, true, true, false, false], ..self.repeat };
        let there = self.repeat.unit == Unit::Week && self.repeat.weekdays != workdays.weekdays && !workdays.overlaps(self.asked.long);
        let seen = self.moves.each_way("workdays", if there { 1.0 } else { 0.0 }, crate::ui::motion::HOVERING, now, false);
        if seen > 0.0 {
            let _seen = frame.seen_through(seen);
            let (said, small) = (self.pick("周一至周五", "Mon to Fri"), self.small());
            let (w, h) = (frame.measure(said, small) + 18.0, 26.0);
            let (bx, by) = (PAD + INNER - w, y + (STEP - h) / 2.0);
            frame.within(scaled_about(self.lights.pressed(&Hit::Workdays), bx + w / 2.0, by + h / 2.0), |frame| {
                frame.fill_rounded(theme.track.mix(highlight, self.lit(Hit::Workdays)), bx, by, w, h, theme.plate_round(h));
                frame.text(said, small, theme.text, bx + 9.0, frame.line_in(small, by, h), w, Align::Start);
            });
            if there {
                hits.push((bx, by, w, h, Hit::Workdays));
            }
        }
    }

    /// `unit`'s own part, where `laid` has it: the weekdays, or the ways of coming in a month, and what is said of a
    /// month without its date.
    fn paint_unit(&self, frame: &Frame, unit: Unit, laid: &Laid, highlight: Color, now: Instant, hits: &mut Hits) {
        let theme = &self.theme;
        let font = self.font();
        if let Some(y) = laid.weekdays {
            let names = if self.zh() { ["一", "二", "三", "四", "五", "六", "日"] } else { ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] };
            let (wash, edge) = self.wash();
            let gap = 4.0;
            let w = (INNER - 6.0 * gap) / 7.0;
            for n in 0..7u32 {
                let weekday = (n + self.week_start) % 7;
                let chosen = self.repeat.weekdays[weekday as usize];
                let closed = self.closed(weekday);
                let hit = if closed { Hit::Closed(weekday) } else { Hit::Weekday(weekday) };
                let shake = self.shaken.filter(|(of, _)| *of == weekday).map_or(0.0, |(_, since)| super::motion::shaken(now.saturating_duration_since(since)));
                let x = PAD + n as f32 * (w + gap) + shake;
                let on = self.moves.to(&format!("weekday-{weekday}"), if chosen { 1.0 } else { 0.0 }, FADE, now, false);
                let lit = if closed { 0.0 } else { self.lit(hit) };
                let round = theme.plate_round(WEEKDAY);
                frame.within(scaled_about(self.lights.pressed(&hit), x + w / 2.0, y + WEEKDAY / 2.0), |frame| {
                    let fade = if closed { 0.35 } else { 1.0 };
                    frame.fill_rounded(theme.track.mix(highlight, lit).alpha(fade * (1.0 - on)), x, y, w, WEEKDAY, round);
                    if on > 0.0 {
                        frame.fill_rounded(wash.alpha(on), x, y, w, WEEKDAY, round);
                        frame.stroke_rounded(crate::ui::canvas::Fill::Solid(edge.alpha(on)), x, y, w, WEEKDAY, round, 1.0);
                    }
                    let font = if chosen { Font { weight: 600.0, ..font } } else { font };
                    let wide = frame.measure(names[weekday as usize], font);
                    frame.text(names[weekday as usize], font, theme.text2.mix(theme.text, on.max(lit)).alpha(fade), x + (w - wide) / 2.0, frame.line_in(font, y, WEEKDAY), wide + 1.0, Align::Start);
                });
                hits.push((x, y, w, WEEKDAY, hit));
            }
        }
        if let Some(y) = laid.ways {
            let ways = self.ways();
            let items: Vec<(Hit, String)> = ways.iter().map(|&way| (Hit::Way(way), in_month_said(way, self.asked.first, self.lang))).collect();
            let chosen = ways.iter().position(|way| *way == self.repeat.in_month);
            self.segmented(frame, "way", (PAD, y, INNER, ways_tall(ways.len())), &items, chosen, true, highlight, now, hits);
        }
        if let (Some(y), Some(said)) = (laid.missing, Repeat { unit, ..self.repeat }.missing_said(self.asked.first, self.lang)) {
            frame.text(said, self.small(), theme.text3, PAD + 4.0, frame.line_in(self.small(), y, NOTE), INNER, Align::Start);
        }
    }

    fn accent(&self) -> Color {
        crate::ui::view::calendar::accent(&self.theme)
    }

    /// What a weekday chosen is washed in, and its edge (as the picker's range of days).
    fn wash(&self) -> (Color, Color) {
        let accent = self.accent();
        if self.theme.dark { (accent.alpha(0.24), accent.alpha(0.55)) } else { (accent.alpha(0.14), accent.alpha(0.42)) }
    }

    /// How it ends, on its line from `y` down.
    fn paint_ends(&self, frame: &Frame, y: f32, highlight: Color, now: Instant, hits: &mut Hits) {
        let theme = &self.theme;
        let font = self.font();
        let label = self.pick("结束", "Ends");
        let wide = frame.measure(label, font);
        frame.text(label, font, theme.text, PAD + 4.0, frame.line_in(font, y, SEG), wide + 1.0, Align::Start);
        let items: Vec<(Hit, String)> = [(End::Never, "一直重复", "Never"), (End::Until, "到某天", "On a date"), (End::Count, "次数", "After")].into_iter().map(|(end, zh, en)| (Hit::End(end), self.pick(zh, en).to_string())).collect();
        let chosen = items.iter().position(|(hit, _)| *hit == Hit::End(self.ending()));
        // (As wide as its words: at the plate's right.)
        let w = items.iter().map(|(_, words)| frame.measure(words, font) + 20.0).sum::<f32>() + 2.0 * TRACK_PAD + 4.0;
        let w = w.min(INNER - wide - 16.0);
        self.segmented(frame, "end", (PAD + INNER - w, y, w, SEG), &items, chosen, false, highlight, now, hits);
    }

    /// The month its last day is chosen in, from `y` down: its name, the months before and after, its days.
    fn paint_month(&self, frame: &Frame, y: f32, highlight: Color, now: Instant, hits: &mut Hits) {
        let theme = &self.theme;
        let bold = Font { size: 14.0, weight: 600.0, ..theme.body };
        let (year, month) = self.month;
        let title = if self.zh() { format!("{year}年{month}月") } else { format!("{} {year}", ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][month as usize - 1]) };
        self.rolled(frame, "month", &title, bold, theme.text, (PAD + 4.0, y, 180.0, HEAD), false, now);
        // (None before the month it begins in.)
        let first = self.first();
        let mut x = PAD + INNER - 2.0 * HEAD - 2.0;
        for (by, icon) in [(-1, Icon::ChevronLeft), (1, Icon::ChevronRight)] {
            let hit = Hit::Month(by);
            let open = by > 0 || (year, month) > (first.year, first.month);
            if open {
                if self.lit(hit) > 0.0 {
                    frame.fill_rounded(highlight.alpha(self.lit(hit)), x, y, HEAD, HEAD, theme.plate_round(HEAD));
                }
                hits.push((x, y, HEAD, HEAD, hit));
            }
            let ink = if open { theme.text } else { theme.text3.alpha(0.5) };
            frame.within(scaled_about(self.lights.pressed(&hit), x + HEAD / 2.0, y + HEAD / 2.0), |frame| frame.icon(icon, Point { x: x + HEAD / 2.0, y: y + HEAD / 2.0 }, 16.0, ink));
            x += HEAD + 2.0;
        }
        let small = Font { size: 11.5, weight: 400.0, ..theme.body };
        let names = crate::ui::calendar::weekdays_from(if self.zh() { ["一", "二", "三", "四", "五", "六", "日"] } else { ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] }, self.week_start);
        for (n, name) in names.iter().enumerate() {
            let wide = frame.measure(name, small);
            frame.text(name, small, theme.text3, PAD + COLUMN * n as f32 + (COLUMN - wide) / 2.0, frame.line_in(small, y + HEAD, NAMES), wide + 1.0, Align::Start);
        }
        let top = y + HEAD + NAMES;
        let tall = self.weeks(self.month) as f32 * CELL;
        frame.clip(PAD - 4.0, top, INNER + 8.0, tall);
        let shown = self.pages.as_ref().filter(|pages| !pages.settled(now)).map(|pages| pages.shown(now));
        match shown {
            // (Pressed where they are drawn as they slide, within the grid.)
            Some(shown) => {
                for page in shown {
                    let _seen = frame.seen_through(page.opacity);
                    let mut drawn = Vec::new();
                    let front = (page.key == self.month).then_some((now, true));
                    moved(frame, (page.off * PAGE, 0.0), &mut drawn, |frame, hits| self.paint_days(frame, page.key, top, highlight, hits, front));
                    if front.is_some() {
                        hits.extend(drawn.into_iter().filter(|hit| hit.0 >= PAD - 1.0 && hit.0 + hit.2 <= PAD + INNER + 1.0));
                    }
                }
            }
            None => self.paint_days(frame, self.month, top, highlight, hits, Some((now, false))),
        }
        frame.unclip();
    }

    /// The days of `month` from `top` down: those it comes on dotted (faintly past its last), its last day on a disc
    /// (that slides, where this is the month in front, `front`: now, and at once where it says so), those before it
    /// begins dimmed.
    fn paint_days(&self, frame: &Frame, month: (i32, u32), top: f32, highlight: Color, hits: &mut Hits, front: Option<(Instant, bool)>) {
        let theme = &self.theme;
        let last = self.last();
        let (first, start, count) = (self.first(), self.first_shown(month), self.weeks(month) as i64 * 7);
        let dotted = self.dots_of(month);
        let font = Font { size: 13.0, weight: 500.0, ..theme.body };
        let cell = |n: i64| (PAD + COLUMN * (n % 7) as f32, top + CELL * (n / 7) as f32);
        if (last.year, last.month) == month {
            let (x, y) = cell(last.number() - start.number());
            let (x, y) = match front {
                Some((now, jump)) => (self.moves.to("disc-x", x, THUMB, now, jump || reduced()), top + self.moves.to("disc-y", y - top, THUMB, now, jump || reduced())),
                None => (x, y),
            };
            crate::ui::pick::thumb(frame, theme, (x + 2.0, y, COLUMN - 4.0, CELL), day_round(theme), 0.0);
        } else if front.is_some() {
            // (Come back to its month, it is there, not slid from where it was.)
            self.moves.forget("disc-x");
            self.moves.forget("disc-y");
        }
        for n in 0..count {
            let day = start.plus(n);
            if (day.year, day.month) != month {
                continue;
            }
            let (x, y) = cell(n);
            let hit = Hit::Day(day);
            let open = day >= first;
            if open && day != last && self.lit(hit) > 0.0 {
                frame.fill_rounded(highlight.alpha(self.lit(hit)), x + 2.0, y, COLUMN - 4.0, CELL, day_round(theme));
            }
            let said = day.day.to_string();
            let font = if day == last { Font { weight: 700.0, ..font } } else { font };
            let wide = frame.measure(&said, font);
            let ink = if open { theme.text } else { theme.text3.alpha(0.5) };
            frame.within(scaled_about(self.lights.pressed(&hit), x + COLUMN / 2.0, y + CELL / 2.0), |frame| {
                frame.text(&said, font, ink, x + (COLUMN - wide) / 2.0, frame.line_in(font, y + 1.0, CELL - 7.0), wide + 1.0, Align::Start);
                if dotted.contains(&day) {
                    frame.fill_circle(self.accent().alpha(if day > last { 0.25 } else { 1.0 }), Point { x: x + COLUMN / 2.0, y: y + CELL - 6.0 }, 2.0);
                }
            });
            if open {
                hits.push((x, y, COLUMN, CELL, hit));
            }
        }
    }

    /// The days of `month` it comes on by its rule, whenever it ends.
    fn dots_of(&self, month: (i32, u32)) -> Vec<Day> {
        let repeat = Repeat { ends: Ends::Never, ..self.repeat };
        let first = self.first();
        let mut dots = self.dots.borrow_mut();
        let (.., told) = match dots.take() {
            Some(kept) if kept.0 == first && kept.1 == repeat => dots.insert(kept),
            _ => dots.insert((first, repeat, HashMap::new())),
        };
        if let Some(days) = told.get(&month) {
            return days.clone();
        }
        let last = Day { year: month.0, month: month.1, day: Day::month_days(month.0, month.1) };
        let days: Vec<Day> = repeat.days(first, last).into_iter().filter(|day| (day.year, day.month) == month).collect();
        told.insert(month, days.clone());
        days
    }
}

/// How round the plate under a day of its month is: within the month's own corners on glass, else the skin's.
fn day_round(theme: &Theme) -> f32 {
    if theme.skin == Skin::Glass { 11.0 } else { theme.plate_round(CELL) }
}

/// `day`, `months` months on, or the last day of that month where it has none such.
fn months_on(day: Day, months: i32) -> Day {
    let at = day.year * 12 + day.month as i32 - 1 + months;
    let (year, month) = (at.div_euclid(12), at.rem_euclid(12) as u32 + 1);
    Day { year, month, day: day.day.min(Day::month_days(year, month)) }
}

/// Where what may be pressed on it is, and what each does.
type Hits = Vec<(f32, f32, f32, f32, Hit)>;

/// Drawn by `paint` moved by (`dx`, `dy`), and pressed there.
fn moved(frame: &Frame, (dx, dy): (f32, f32), hits: &mut Hits, paint: impl FnOnce(&Frame, &mut Hits)) {
    let before = hits.len();
    frame.within(Matrix3x2::translation(dx, dy), |frame| paint(frame, hits));
    for hit in &mut hits[before..] {
        hit.0 += dx;
        hit.1 += dy;
    }
}

fn scaled_about(scale: f32, x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: x * (1.0 - scale), M32: y * (1.0 - scale) }
}

/// What the event `when` is, and how it repeats, asked of it on the plate: for the calendar's form.
pub fn asked_new(first: Day, long: i64, repeat: Option<Repeat>, clamped: bool) -> Asked {
    Asked { first, shown: first, on: first, repeat, custom: false, next: Vec::new(), long, clamped }
}

/// The event being added as `calendar` would have it, seen there (see `store::preview_new`).
pub fn preview_new(calendar: &str, when: crate::calendar::events::When, repeat: Option<Repeat>) {
    match repeat {
        Some(repeat) => store::preview_new(calendar, edit::new_repeating(store::DRAFT, "", when, Some(repeat))),
        None => store::preview_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    /// (Its device held by the test, let go of after it: see `gfx::held`.)
    fn plate(gfx: &gfx::Held, asked: Asked) -> Plate {
        let look = Look { skin: Some(Skin::Glass), dark: true, frost: 1.0, zoom: 1.0 };
        let window = Window::activating().unwrap();
        let surface = menu::Drawn::new(gfx, window.hwnd, look).unwrap();
        Plate::made((*gfx).clone(), window, surface, For::Form, asked, look, Lang::Zh, Grid { lunar: false, week_start: 0 })
    }

    fn asked(first: Day, long: i64, repeat: Option<Repeat>) -> Asked {
        asked_new(first, long, repeat, false)
    }

    /// Chosen by weeks, it comes on its own weekday, the last of them not to be left out. A day before it began left
    /// out of its weekdays, it begins on the next. Its end is no sooner than that.
    #[test]
    fn weeks_are_chosen_by_their_days() {
        let gfx = gfx::held().unwrap();
        let wednesday = day(2026, 12, 23);
        let mut plate = plate(&gfx, asked(wednesday, 1, None));
        assert!(plate.edited().is_none() && plate.chosen().is_none());
        assert!(plate.press(Hit::Unit(Some(Unit::Week))));
        assert_eq!(plate.chosen(), Some(Repeat::every(Unit::Week, wednesday, false)));
        assert!(!plate.press(Hit::Weekday(2)), "its only day stays");
        assert!(plate.press(Hit::Weekday(4)) && plate.press(Hit::Weekday(2)));
        assert_eq!(plate.first(), day(2026, 12, 25));
        assert!(plate.press(Hit::End(End::Until)));
        assert_eq!(plate.chosen().unwrap().ends, Ends::Until(day(2027, 3, 25)));
        assert!(plate.press(Hit::Day(day(2026, 12, 25))));
        assert!(plate.press(Hit::Weekday(0)) && plate.press(Hit::Weekday(4)));
        assert_eq!(plate.chosen().unwrap().ends, Ends::Until(day(2026, 12, 28)), "not over before its first Monday");
        assert!(plate.press(Hit::Unit(None)));
        assert!(plate.chosen().is_none() && plate.edited().is_none(), "as it was");
        plate.window.destroy();
    }

    /// An event of three days comes no sooner than every third, nor on a weekday it would run into.
    #[test]
    fn an_event_of_days_is_not_let_run_into_itself() {
        let gfx = gfx::held().unwrap();
        let friday = day(2026, 12, 25);
        let mut plate = plate(&gfx, asked(friday, 3, None));
        plate.press(Hit::Unit(Some(Unit::Day)));
        assert_eq!(plate.chosen().unwrap().every, 3);
        assert!(!plate.press(Hit::By(Number::Every, -1)));
        plate.press(Hit::Unit(Some(Unit::Week)));
        assert_eq!((0..7).filter(|&n| plate.closed(n)).collect::<Vec<_>>(), [2, 3, 5, 6]);
        plate.window.destroy();
    }

    /// Put away, it is drawn going back to what it opened from till it has gone.
    #[test]
    fn it_goes_as_it_came() {
        let gfx = gfx::held().unwrap();
        let mut plate = plate(&gfx, asked(day(2026, 12, 23), 1, None));
        plate.rect = RECT { left: 0, top: 0, right: 400, bottom: 800 };
        assert!(plate.draw());
        plate.go();
        let now = Instant::now();
        assert!(plate::going_on(now), "going");
        assert!(plate::going_on(now + crate::ui::appear::takes_out() / 2), "half gone");
        assert!(!plate::going_on(now + crate::ui::appear::takes_out() * 2), "gone");
    }

    /// Set for other times of the event as something is chosen, only what was chosen is carried to them: a count of the
    /// later ones is not all of theirs. What was chosen and taken back is nothing chosen.
    #[test]
    fn only_what_was_chosen_goes_to_other_times() {
        let gfx = gfx::held().unwrap();
        let (first, ninth) = (day(2026, 12, 23), day(2027, 2, 17));
        let weekly = |on, count| Repeat { ends: Ends::Count(count), ..Repeat::every(Unit::Week, on, false) };
        let mut plate = plate(&gfx, asked(ninth, 1, Some(weekly(ninth, 2))));
        plate.press(Hit::By(Number::Every, 1));
        plate.press(Hit::By(Number::Every, -1));
        plate.again(asked(first, 1, Some(weekly(first, 10))));
        assert!(plate.edited().is_none() && plate.chosen() == Some(weekly(first, 10)));
        plate.press(Hit::By(Number::Every, 1));
        plate.again(asked(ninth, 1, Some(weekly(ninth, 2))));
        assert_eq!(plate.chosen(), Some(Repeat { every: 2, ..weekly(ninth, 2) }));
        plate.window.destroy();
    }

    /// How a rule comes in a month stays as it was as something else of it is chosen: the last day of a month without its
    /// date, and a fifth Friday, which is offered as it is one.
    #[test]
    fn what_is_not_chosen_of_a_rule_stays() {
        let gfx = gfx::held().unwrap();
        let last = day(2027, 1, 31);
        let clamped = Repeat { clamped: true, ..Repeat::every(Unit::Month, last, false) };
        let mut held = plate(&gfx, asked(last, 1, Some(clamped)));
        held.press(Hit::End(End::Count));
        assert!(held.chosen().unwrap().clamped);
        held.window.destroy();
        // (Chosen from February on, where its last day is the month's, then for all of them.)
        let february = Repeat { in_month: InMonth::End, ..Repeat::every(Unit::Month, day(2027, 2, 28), false) };
        let mut held = plate(&gfx, asked(day(2027, 2, 28), 1, Some(february)));
        held.press(Hit::End(End::Count));
        held.again(asked(last, 1, Some(clamped)));
        assert_eq!(held.chosen(), Some(Repeat { ends: Ends::Count(10), ..clamped }));
        held.window.destroy();
        let friday = day(2027, 1, 29);
        let fifth = Repeat { in_month: InMonth::Nth, ..Repeat::every(Unit::Month, friday, false) };
        let mut plate = plate(&gfx, asked(friday, 1, Some(fifth)));
        plate.press(Hit::End(End::Count));
        assert_eq!(plate.chosen().unwrap().in_month, InMonth::Nth);
        assert!(plate.ways().contains(&InMonth::Nth) && plate.laid().tall <= plate.most());
        plate.window.destroy();
    }

    /// While its last day is chosen on the month, the arrows move it, its month shown with it, no sooner than it begins,
    /// and Page Down turns the month alone.
    #[test]
    fn the_arrows_move_its_last_day() {
        let gfx = gfx::held().unwrap();
        let wednesday = day(2026, 12, 23);
        let mut plate = plate(&gfx, asked(wednesday, 1, Some(Repeat { ends: Ends::Until(day(2026, 12, 30)), ..Repeat::every(Unit::Week, wednesday, false) })));
        assert!(plate.key(VK_DOWN));
        assert_eq!((plate.chosen().unwrap().ends, plate.month), (Ends::Until(day(2027, 1, 6)), (2027, 1)));
        assert!(plate.key(VK_LEFT) && plate.key(VK_UP) && plate.key(VK_UP));
        assert_eq!((plate.chosen().unwrap().ends, plate.month), (Ends::Until(wednesday), (2026, 12)));
        assert!(!plate.key(VK_LEFT), "not over before it begins");
        assert!(!plate.key(VK_NEXT) && plate.month == (2027, 1) && plate.chosen().unwrap().ends == Ends::Until(wednesday));
        // (A number typed in, they are the number's.)
        plate.press(Hit::Number(Number::Every));
        assert!(plate.key(VK_UP) && plate.chosen().unwrap().every == 2);
        plate.window.destroy();
    }

    /// Another unit chosen, only what is that unit's gives way: how it ends stays. Not repeating, all under it goes.
    #[test]
    fn only_what_differs_gives_way() {
        let gfx = gfx::held().unwrap();
        let wednesday = day(2026, 12, 23);
        let mut plate = plate(&gfx, asked(wednesday, 1, Some(Repeat::every(Unit::Week, wednesday, false))));
        plate.rect = RECT { left: 0, top: 0, right: 400, bottom: 800 };
        assert!(plate.draw());
        assert!(plate.under.is_none() && plate.unit.is_none() && plate.end.is_none(), "there at once");
        plate.press(Hit::Unit(Some(Unit::Month)));
        assert!(plate.draw());
        assert!(plate.unit.is_some_and(|swap| swap.to() == Unit::Month) && plate.end.is_none() && plate.under.is_none());
        plate.press(Hit::Unit(None));
        assert!(plate.draw());
        assert!(plate.under.is_some_and(|swap| swap.to() == Under::Nothing));
        // (Nothing of what goes is pressed.)
        assert!(plate.hits.iter().all(|hit| matches!(hit.4, Hit::Unit(_))));
        plate.window.destroy();
    }

    /// A number is typed, a digit at a time, set where it may be that.
    #[test]
    fn a_number_is_typed() {
        let gfx = gfx::held().unwrap();
        let wednesday = day(2026, 12, 23);
        let mut plate = plate(&gfx, asked(wednesday, 1, Some(Repeat::every(Unit::Week, wednesday, false))));
        plate.press(Hit::End(End::Count));
        assert_eq!(plate.chosen().unwrap().ends, Ends::Count(10));
        plate.press(Hit::Number(Number::Count));
        assert!(!plate.key(VIRTUAL_KEY(VK_0.0 + 1)), "one is not yet a number of times");
        assert!(plate.key(VIRTUAL_KEY(VK_NUMPAD0.0 + 5)));
        assert_eq!(plate.chosen().unwrap().ends, Ends::Count(15));
        assert!(plate.key(VK_UP) && plate.count == 16);
        // One left as it may not be is as near as it may be, more than the most the most.
        plate.press(Hit::Number(Number::Count));
        plate.key(VIRTUAL_KEY(VK_0.0 + 1));
        assert!(plate.typed() && plate.chosen().unwrap().ends == Ends::Count(2));
        plate.press(Hit::Number(Number::Every));
        (0..3).for_each(|_| {
            plate.key(VIRTUAL_KEY(VK_0.0 + 9));
        });
        assert_eq!((plate.chosen().unwrap().every, plate.typing.clone()), (99, Some((Number::Every, "99".into()))));
        // Put back by Esc, it is told as it was.
        let escape = MSG { message: WM_KEYDOWN, wParam: WPARAM(VK_ESCAPE.0 as usize), ..Default::default() };
        assert!(matches!(plate.handle(&escape), (Handled::Done { asked: true }, true)));
        assert!(plate.edited().is_none());
        // What was chosen of a unit it does not come by is no change. No month before it begins.
        plate.press(Hit::Unit(Some(Unit::Month)));
        plate.press(Hit::Unit(Some(Unit::Week)));
        assert!(plate.edited().is_none());
        plate.press(Hit::End(End::Until));
        plate.month = (2026, 12);
        plate.shift_month(-1);
        assert_eq!(plate.month, (2026, 12));
        plate.window.destroy();
    }

    /// A rule of another app's is kept till a unit is chosen, and is then one of these.
    #[test]
    fn another_app_s_rule_is_kept_till_another_is_chosen() {
        let gfx = gfx::held().unwrap();
        let last = day(2026, 12, 31);
        let mut plate = plate(&gfx, Asked { custom: true, next: vec![day(2027, 1, 29)], ..asked(last, 1, None) });
        assert!(plate.custom && plate.edited().is_none());
        assert!(plate.press(Hit::Unit(Some(Unit::Month))));
        assert!(plate.edited().is_some());
        assert_eq!(plate.chosen().unwrap().said(last, Lang::Zh), "每月 31 日");
        plate.window.destroy();
    }

    /// Every place drawn answers the pointer where it is, and nothing is drawn past its plate.
    #[test]
    fn what_is_on_it_is_within_it() {
        let gfx = gfx::held().unwrap();
        let last = day(2026, 12, 31);
        for unit in [Unit::Day, Unit::Week, Unit::Month, Unit::Year] {
            for ends in [Ends::Never, Ends::Count(5), Ends::Until(day(2027, 5, 31))] {
                let mut plate = plate(&gfx, asked(last, 1, Some(Repeat { ends, ..Repeat::every(unit, last, false) })));
                plate.rect = RECT { left: 0, top: 0, right: 400, bottom: 800 };
                assert!(plate.draw());
                let tall = plate.laid().tall;
                assert!(tall <= plate.most());
                assert!(plate.hits.iter().all(|(x, y, w, h, _)| *x >= 0.0 && x + w <= WIDTH + 0.1 && *y >= 0.0 && y + h <= tall + 0.1), "{unit:?} {ends:?}");
                assert!(plate.hits.iter().any(|hit| hit.4 == Hit::Unit(None)) && plate.hits.iter().any(|hit| hit.4 == Hit::End(End::Never)));
                plate.window.destroy();
            }
        }
    }

    /// The plate in each skin, light and dark, in both languages (in `target/calendar`).
    #[cfg(feature = "studio")]
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_plate() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let out = std::path::PathBuf::from(format!("{}/target/calendar", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let (wednesday, friday, last) = (day(2026, 12, 23), day(2026, 12, 25), day(2026, 12, 31));
        let weekly = Repeat::every(Unit::Week, wednesday, false);
        let cases = [
            ("once", asked(wednesday, 1, None)),
            ("weekly", asked(wednesday, 1, Some(Repeat { weekdays: [false, false, true, false, true, false, false], ..weekly }))),
            ("until", asked(wednesday, 1, Some(Repeat { ends: Ends::Until(day(2027, 3, 24)), every: 2, ..weekly }))),
            ("monthly", asked(last, 1, Some(Repeat { ends: Ends::Count(10), ..Repeat::every(Unit::Month, last, false) }))),
            ("days", asked(friday, 3, Some(Repeat::every(Unit::Week, friday, false)))),
            ("custom", Asked { custom: true, next: vec![day(2027, 1, 29), day(2027, 2, 26)], ..asked(last, 1, None) }),
        ];
        let gfx = gfx::held().unwrap();
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [true, false] {
                for lang in [Lang::Zh, Lang::En] {
                    let look = Look { skin: Some(skin), dark, frost: 1.0, zoom: 1.0 };
                    let scale = 2.0;
                    let tall = cases.len() as f32;
                    let mut plates: Vec<Plate> = cases
                        .iter()
                        .map(|(_, asked)| {
                            let window = Window::activating().unwrap();
                            let surface = menu::Drawn::new(&gfx, window.hwnd, look).unwrap();
                            let mut plate = Plate::made(gfx.clone(), window, surface, For::Form, asked.clone(), look, lang, Grid { lunar: false, week_start: 0 });
                            plate.tall.set(plate.laid().tall);
                            plate
                        })
                        .collect();
                    let most = plates.iter().map(|plate| plate.tall.get()).fold(0.0, f32::max);
                    let (w, h) = (tall * (WIDTH + 20.0), most);
                    let sheet = menu::Colours::new(look, false).sheet;
                    let pixels = gfx
                        .draw_offscreen(((w * scale) as u32, (h * scale) as u32), scale, |frame| {
                            for (n, plate) in plates.iter().enumerate() {
                                frame.within(Matrix3x2::translation(n as f32 * (WIDTH + 20.0), 0.0), |frame| {
                                    frame.fill_rounded(sheet, 0.0, 0.0, WIDTH, plate.tall.get(), 16.0);
                                    plate.paint(frame, false, Instant::now(), &mut Vec::new());
                                });
                            }
                        })
                        .unwrap();
                    let file = format!("repeat-{skin:?}-{}-{}.png", if dark { "dark" } else { "light" }, if lang == Lang::Zh { "zh" } else { "en" });
                    crate::studio::save_png(&out.join(file), (w * scale) as u32, (h * scale) as u32, &pixels).unwrap();
                    plates.drain(..).for_each(|plate| plate.window.destroy());
                }
            }
        }
    }
}
