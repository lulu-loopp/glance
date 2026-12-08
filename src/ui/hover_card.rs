//! The card beside a panel or a widget, of what on it the pointer rests on that has one (see `Hit::carded`): of a spot
//! of the AI component's dock, a source's ring (the source's lane, all it tells: its limit's windows, what it spent
//! today by model and by kind, its sessions), what every source spent today, or the sessions at work (see
//! `view::ai::card`); of a folder in the storage lane, what it holds (see `view::folders::card`). On a sheet of its skin
//! as a menu opened there is (glass's a piece of the glass, frosted as what it is of is), beside it (a folder's beside
//! its lane, see `beside`), its middle by that spot's (the weather's kept by the panel, see `along`), on its screen. A window of its own, one for this thread, that goes as the window it is beside is hidden or
//! destroyed. A dock's takes the pointer on its sheet alone, and stays while the pointer is on the spot, on the card or
//! on its way between them (see `holds`); a folder's lets the pointer through, and goes as it leaves the folder's row.
//! The weather's is kept so too, and held as its spot is pressed (see `hold`): up wherever the pointer goes, till a
//! press away from it, Esc, or the window it is of going.

use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

use super::gfx::{self, Gfx};
use super::life::{Lives, Showing};
use super::menu::{Drawn, Look};
use super::prefs::Prefs;
use super::text::Lang;
use super::theme::Theme;
use super::view::{self, Hit, Layout, Scene};
use super::backdrop::Capture;
use super::window::Window;

/// Which side of what it is of the card is on: away from the screen's edge that is at.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Side {
    Left,
    Right,
    Below,
    Above,
}

struct Card {
    window: Window,
    /// The device it draws with, and what it draws with there, made for a look (see `menu::Drawn`).
    gfx: Rc<Gfx>,
    surface: Option<(Drawn, Look)>,
    /// What is written on it, kept while it shows the same (see `menu::Drawn::draw`).
    words: gfx::Layer,
    /// Where the pointer keeps it (see `holds`), while it shows: the spot it is of and its sheet, on the screen.
    holds: Option<(RECT, RECT)>,
    /// The pointer's way from that spot to it (see `outputs::Way`), begun anew for another spot.
    way: super::outputs::Way,
    /// Glass's, while it shows: where the card of each spot on the dock shows (see `reach`), and what is behind there
    /// as last seen with no card over it; the windows behind it put together (see `scene`) to see that again, and when
    /// it last asked for them; how frosted it was last drawn.
    reach: Option<RECT>,
    seen: Option<Capture>,
    behind: Option<super::scene::Scene>,
    asked: Option<Instant>,
    frost: f32,
    /// Counted as shown on its device while it is (see `life`).
    showing: Option<Showing>,
    /// What it shows where, as last drawn (none: away), not drawn again for the same.
    shown: Option<u64>,
    /// What is written on it where it is not frosted, kept as `words` is where it is, while it shows the same: drawn
    /// from there again as it goes (see `going_on`), what it showed being gone by then.
    plain_words: gfx::Layer,
    /// How it was last drawn, to be drawn so again as it goes back the way it came (see `going_on`).
    last: Option<Last>,
}

/// How a card was last drawn (see `Card::last`): its window's size (px), how many px a DIP is, the room round its sheet
/// (DIPs), its sheet's size and how round it is (DIPs), what it showed, and where what it is of is from it.
#[derive(Clone, Copy)]
struct Last {
    size: (u32, u32),
    scale: f32,
    room: f32,
    plate: (f32, f32),
    radius: f32,
    key: u64,
    toward: super::appear::Toward,
    along: f32,
}

impl Lives for Card {
    fn device(&self) -> &Rc<Gfx> {
        &self.gfx
    }

    fn showing(&mut self) -> &mut Option<Showing> {
        &mut self.showing
    }

    fn let_go_of_shown(&mut self) {
        match &mut self.surface {
            Some((Drawn::Plain(surface), _)) => surface.release(&self.gfx),
            Some((Drawn::Frosted(frosted), _)) => frosted.release(),
            None => {}
        }
        self.words.release();
        self.plain_words.release();
    }

    fn let_go_of_kept(&mut self) {
        self.surface = None;
        self.seen = None;
        self.behind = None;
    }
}

impl Card {
    /// Drawn with `gfx` from now on: where that is another device, what it drew with on the one before goes with it
    /// (see `life`), what is written on it among that (made there, it cannot be drawn on another).
    fn moved_to(&mut self, gfx: &Rc<Gfx>) {
        if !Rc::ptr_eq(&self.gfx, gfx) {
            self.gone();
            self.gfx = gfx.clone();
        }
    }

    /// Whether it shows what is known by `key` as it is, drawn: not where what it drew with went (moved to another
    /// device), though it shows the same.
    fn drawn_as(&self, key: u64) -> bool {
        self.shown == Some(key) && self.surface.is_some()
    }
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// The window the dock it is beside is drawn in: hidden or gone, the card goes with it (see `went`). Kept apart from
    /// the card, which is borrowed as its own window hides.
    static OWNER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// What the card shows of, how far its list is scrolled (DIPs) and how far that goes: back at its top for another.
    static SCROLLED: Cell<(Option<Hit>, f32, f32)> = const { Cell::new((None, 0.0, 0.0)) };
    /// Where its sheet's top was last put on the screen (px), while it shows; and, moving to another spot's, since when
    /// it glides from where it was to where that one's is (see `GLIDE`).
    static PLACED: Cell<Option<i32>> = const { Cell::new(None) };
    static GLIDING: Cell<Option<(Instant, i32, i32)>> = const { Cell::new(None) };
    /// Since when it is coming in, first shown (see `appear`), till it is in.
    static CAME: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Since when it is going back the way it came, hidden (see `going_on`), till it is gone.
    static GOING: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Held (see `hold`): the window that was in front before it, given the front back as Esc lets it go.
    static HELD: Cell<Option<HWND>> = const { Cell::new(None) };
    /// Let go (see `let_go`): beside which window, and of what, kept away while the pointer stays there.
    static LET_GO: Cell<Option<(HWND, Hit)>> = const { Cell::new(None) };
    /// The window last in front as it was held (none of its own: see `hold`).
    static FRONT: Cell<Option<HWND>> = const { Cell::new(None) };
    /// The press under way let it go (see `pressed`).
    static PRESS_LET_GO: Cell<bool> = const { Cell::new(false) };
}

/// How long it glides from one spot's place to another's, shown of one and then of the other.
const GLIDE: Duration = Duration::from_millis(140);

/// Whether it is gliding to another spot's place now, or coming in (what it is beside shows it again every frame till it
/// is there).
pub fn gliding() -> bool {
    GLIDING.get().is_some_and(|(since, _, _)| since.elapsed() < GLIDE) || CAME.get().is_some()
}

/// Where what it is of is, from the card on `side` of it (see `appear`).
fn toward_of(side: Side) -> super::appear::Toward {
    use super::appear::Toward;
    match side {
        Side::Right => Toward::Left,
        Side::Left => Toward::Right,
        Side::Below => Toward::Up,
        Side::Above => Toward::Down,
    }
}

/// The top its sheet is put at now, its place's `to` (px), shown before of `before` and now of `hit` (motion not
/// reduced): gliding there from where it was put, shown of another; there at once, first shown, or shown of the same.
fn glided(before: Option<Hit>, hit: Hit, to: i32, now: Instant) -> i32 {
    let placed = PLACED.get();
    match (before, placed) {
        (Some(before), Some(from)) if before != hit && from != to && !crate::panel::reduced_motion() => GLIDING.set(Some((now, from, to))),
        _ => {}
    }
    let at = match GLIDING.get() {
        Some((since, from, end)) if end == to && now.saturating_duration_since(since) < GLIDE => {
            let t = now.saturating_duration_since(since).as_secs_f32() / GLIDE.as_secs_f32();
            let eased = 1.0 - (1.0 - t).powi(3);
            from + ((to - from) as f32 * eased).round() as i32
        }
        _ => {
            GLIDING.set(None);
            to
        }
    };
    PLACED.set(Some(at));
    at
}

/// The wheel turned `delta` (`across` or not) over `under` (what is under the pointer, the topmost first): where that is
/// a day whose card shows, its card's list scrolled (see `wheel`), and whether it moved (the card to be shown again, by
/// what it is beside). None where it is not, for what is under it to take.
pub fn wheel_over(under: &[Hit], delta: i16, across: bool) -> Option<bool> {
    let day = under.first().filter(|hit| matches!(hit, Hit::Calendar(view::calendar::CalendarHit::Day(_))))?;
    (!across && showing() == Some(*day)).then(|| wheel(delta))
}

/// The wheel turned `delta` over a day whose card shows (a notch is 120, toward the reader below 0): its list scrolled,
/// `panel::WHEEL_ROWS` rows a notch, within its ends. Whether it moved.
fn wheel(delta: i16) -> bool {
    let (of, at, most) = SCROLLED.get();
    let to = (at - delta as f32 / 120.0 * crate::panel::WHEEL_ROWS * view::calendar::DAY_ITEM).clamp(0.0, most);
    SCROLLED.set((of, to, most));
    to != at
}

/// How far from the dock it shows (DIPs).
const GAP: f32 = 8.0;

/// How long what is behind it stands before it is taken again, while it shows.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

impl Card {
    /// How frosted glass is drawn over what is behind `sheet` (physical px, `px` to a DIP), `dark` or light, a card
    /// beside the dock showing within `reach` wherever it shows: as the panel's glass is over what is behind it (see
    /// `frost_over`), not as the dock's is (what is behind the dock may be calm, and what is behind the card busy).
    /// Known as it first shows, and as it moves from spot to spot: what is behind all of `reach` is taken at once while
    /// no card is over it (a few milliseconds: it is no larger than the cards). While one is, the windows behind it are
    /// put together and taken instead (the screen has the card in it), every `LOOK_AGAIN` and as `reach` moves. Where
    /// none of that holds the sheet, as frosted as it was.
    fn frost(&mut self, sheet: RECT, reach: RECT, px: f32, dark: bool) -> f32 {
        let holds = |seen: &Option<Capture>| seen.as_ref().is_some_and(|seen| within_area(sheet, seen.rect));
        if self.shown.is_none() {
            if !holds(&self.seen) {
                self.seen = Capture::take(reach);
            }
        } else {
            if self.behind.is_none() {
                // (Read on another thread: what draws the dock draws again, and the card with it.)
                let wake: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(|| crate::app().controller.wake());
                self.behind = super::scene::Scene::new(reach, wake, &self.gfx);
            }
            if let Some(scene) = &mut self.behind {
                let arranged = scene.arrange(reach, self.window.hwnd);
                if arranged || self.asked.is_none_or(|at| at.elapsed() >= LOOK_AGAIN) {
                    scene.want();
                    self.asked = Some(Instant::now());
                }
                if let Some(capture) = scene.ready() {
                    self.seen = Some(capture);
                }
            }
        }
        let tone = self.seen.as_ref().filter(|_| holds(&self.seen)).map(|seen| seen.luminance(sheet, px));
        self.frost = frost_over(tone, dark, self.frost);
        self.frost
    }
}

/// How frosted glass is drawn, `dark` or light, over what is behind it read as `tone` (its luminance's mean and
/// spread): as the panel's glass is (see `skins::frost`), in twentieths (not drawn again for less). Not read, as it
/// `was`.
fn frost_over(tone: Option<(f32, f32)>, dark: bool, was: f32) -> f32 {
    match tone {
        Some((mean, spread)) => (super::skins::frost(mean, spread, dark) * 20.0).round() / 20.0,
        None => was,
    }
}

/// How frosted the glass of a card at `sheet` is: as what is behind it asks (`read`), and all it can be where it lies over
/// what it is of (`whole`), the words there (few in all that is behind it, and clear glass over them has them read through
/// its own).
fn frost_at(sheet: RECT, whole: RECT, read: f32) -> f32 {
    if overlap(sheet, whole, 0) { 1.0 } else { read }
}

/// Where the cards at `sheets` (on the screen) show between them: the least that holds all of them.
fn reach(sheets: impl IntoIterator<Item = RECT>) -> Option<RECT> {
    sheets.into_iter().reduce(|all, sheet| RECT { left: all.left.min(sheet.left), top: all.top.min(sheet.top), right: all.right.max(sheet.right), bottom: all.bottom.max(sheet.bottom) })
}

/// The middle of `rect`.
fn middle(rect: RECT) -> POINT {
    POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 }
}

/// Where a card `plate` large (physical px) shows beside `by` on `side`, `gap` from it: along it, its middle by `at`'s
/// (its ring's middle), all of it in `work` (`gap` in from its edges), and clear of `clear` (the dock's buttons outside
/// it, on the screen): where it would lie over them, slid along the dock past them (the nearer way that keeps it in
/// `work`), `gap` from them, as near the dock as every other card. (Placed beside the buttons too, every card stood off
/// the dock by their row, far from the ring it tells of.)
fn placed(by: RECT, at: POINT, side: Side, (plate_w, plate_h): (i32, i32), gap: i32, work: RECT, clear: Option<RECT>) -> RECT {
    let along = |middle: i32, length: i32, low: i32, high: i32| (middle - length / 2).min(high - gap - length).max(low + gap);
    let (left, top) = match side {
        Side::Left => (by.left - gap - plate_w, along(at.y, plate_h, work.top, work.bottom)),
        Side::Right => (by.right + gap, along(at.y, plate_h, work.top, work.bottom)),
        Side::Below => (along(at.x, plate_w, work.left, work.right), by.bottom + gap),
        Side::Above => (along(at.x, plate_w, work.left, work.right), by.top - gap - plate_h),
    };
    let sheet = RECT { left, top, right: left + plate_w, bottom: top + plate_h };
    let Some(clear) = clear.filter(|clear| overlap(sheet, *clear, gap)) else { return sheet };
    // (Along the dock: across it for a card under or over it, down it for one beside it.)
    let (at, length, before, after, low, high) = match side {
        Side::Below | Side::Above => (left, plate_w, clear.left - gap - plate_w, clear.right + gap, work.left + gap, work.right - gap),
        Side::Left | Side::Right => (top, plate_h, clear.top - gap - plate_h, clear.bottom + gap, work.top + gap, work.bottom - gap),
    };
    let fits = |start: i32| start >= low && start + length <= high;
    let to = match (fits(before), fits(after)) {
        (true, true) => if at - before <= after - at { before } else { after },
        (true, false) => before,
        (false, true) => after,
        // (No room past them either way: over them, as near its ring as it may be.)
        (false, false) => at,
    };
    match side {
        Side::Below | Side::Above => RECT { left: to, right: to + plate_w, ..sheet },
        Side::Left | Side::Right => RECT { top: to, bottom: to + plate_h, ..sheet },
    }
}

/// What the card of `hit` shows beside, drawn in `whole` (all of a panel or a widget, on the screen), on `side` of it:
/// all of that for a dock's spot; for a folder, the lane it is in (`lane`, where it is on the screen), with lanes between
/// that and the edge of `whole` on that side (the card stood past all of them, columns away from its row), and the edge
/// itself with none.
pub fn beside(hit: Hit, whole: RECT, lane: Option<RECT>, side: Side) -> RECT {
    let Some(lane) = lane.filter(|_| matches!(hit, Hit::Folder(_))) else { return whole };
    // (A lane lies there where there is room for another such as it.)
    let (across, down) = (lane.right - lane.left, lane.bottom - lane.top);
    match side {
        Side::Left => RECT { left: if lane.left - whole.left >= across { lane.left } else { whole.left }, ..whole },
        Side::Right => RECT { right: if whole.right - lane.right >= across { lane.right } else { whole.right }, ..whole },
        Side::Below => RECT { bottom: if whole.bottom - lane.bottom >= down { lane.bottom } else { whole.bottom }, ..whole },
        Side::Above => RECT { top: if lane.top - whole.top >= down { lane.top } else { whole.top }, ..whole },
    }
}

/// Where along `by` the middle of `hit`'s card `plate` large goes, beside it on `side`: by its spot's (at `about`),
/// but the weather's kept by `by` as far as it may be, all of it along `by` where it is no longer than that, else from
/// `by`'s top (or its left, over or under it). Its spot high in the time module, the weather's tall forecast stood by
/// its middle stood half of it out past the panel's top, by nothing on the screen.
fn along(hit: Hit, by: RECT, about: RECT, side: Side, (plate_w, plate_h): (i32, i32)) -> POINT {
    let at = middle(about);
    if hit != Hit::Weather {
        return at;
    }
    let within = |middle: i32, length: i32, low: i32, high: i32| {
        let first = low + length / 2;
        middle.clamp(first, (high - length + length / 2).max(first))
    };
    match side {
        Side::Left | Side::Right => POINT { y: within(at.y, plate_h, by.top, by.bottom), ..at },
        Side::Below | Side::Above => POINT { x: within(at.x, plate_w, by.left, by.right), ..at },
    }
}

/// Where the card of `hit`, the spot at `about` in `by`, stands: beside `by` on `side` (see `placed`, `along`), or,
/// where the screen has no room for it there, by the spot itself, under it, else over it, all of it in `work`.
fn stood(hit: Hit, by: RECT, about: RECT, side: Side, plate: (i32, i32), gap: i32, work: RECT, clear: Option<RECT>) -> RECT {
    let sheet = placed(by, along(hit, by, about, side, plate), side, plate, gap, work, clear);
    let room = match side {
        Side::Left => sheet.left >= work.left,
        Side::Right => sheet.right <= work.right,
        Side::Below => sheet.bottom <= work.bottom,
        Side::Above => sheet.top >= work.top,
    };
    if room {
        return sheet;
    }
    let left = (middle(about).x - plate.0 / 2).min(work.right - gap - plate.0).max(work.left + gap);
    let under = about.bottom + gap;
    let top = if under + plate.1 <= work.bottom { under } else { (about.top - gap - plate.1).max(work.top) };
    RECT { left, top, right: left + plate.0, bottom: top + plate.1 }
}

/// The work area of the screen `about` is on, and the gap a card keeps from what it stands by there (`GAP`, in its px).
pub fn work_and_gap(about: RECT) -> (RECT, i32) {
    let monitor = unsafe { MonitorFromPoint(middle(about), MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut unused) = (96, 96);
    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
    }
    (info.rcWork, (GAP * dpi as f32 / 96.0).round() as i32)
}

/// Whether `a` and `b` lie nearer than `gap` to each other, or over each other.
fn overlap(a: RECT, b: RECT, gap: i32) -> bool {
    a.left < b.right + gap && b.left < a.right + gap && a.top < b.bottom + gap && b.top < a.bottom + gap
}

/// Whether all of `inner` is in `outer`.
fn within_area(inner: RECT, outer: RECT) -> bool {
    inner.left >= outer.left && inner.top >= outer.top && inner.right <= outer.right && inner.bottom <= outer.bottom
}

/// What the card of `hit` tells, laid out as a lane: none where it has none now (a folder not counted yet). A folder's
/// is of those another PC told of (`there`), or this one's.
fn told(scene: &Scene, hit: Hit, there: Option<&Vec<crate::folders::Folder>>) -> Option<view::Lane> {
    match hit {
        Hit::Weather => view::weather::card(scene),
        Hit::AiSlot(spot) => view::ai::card(scene, spot),
        Hit::Folder(number) => match there {
            Some(there) => view::folders::card(scene, there, number),
            None => view::folders::card(scene, &crate::folders::shown(), number),
        },
        Hit::Calendar(view::calendar::CalendarHit::Event(key)) => view::calendar::card(scene, key),
        Hit::Calendar(view::calendar::CalendarHit::Problem) => view::calendar::problem_card(scene),
        Hit::Calendar(view::calendar::CalendarHit::Day(number)) => view::calendar::day_card(scene, number),
        _ => None,
    }
}

/// Whether the pointer may go from `hit` onto its card (a dock's: see `holds`). A day's is not: it is glanced at beside
/// the panel as the pointer goes from day to day, its events scrolled by the wheel over the day.
fn reached(hit: Hit) -> bool {
    matches!(hit, Hit::AiSlot(_) | Hit::Weather)
}

/// How long the pointer rests on `hit` before its card shows, with none up: on a day less than on a folder or an event
/// (the pointer goes over the month to look at days, and over a list on its way elsewhere).
fn rest_of(hit: Hit) -> Duration {
    match hit {
        Hit::Calendar(view::calendar::CalendarHit::Day(_)) => Duration::from_millis(120),
        _ => Duration::from_millis(260),
    }
}

/// What the pointer rests on that has a card, since when, and whether its card was shown since (or found to have none).
#[derive(Default)]
pub struct Resting(Option<(Hit, Instant, bool)>);

impl Resting {
    /// The pointer is on `hit`, a card `up` already or not: when its card shows (a dock's at once, and any other while
    /// one is up: it follows the pointer from day to day, row to row).
    pub fn on(&mut self, hit: Hit, up: bool, now: Instant) -> Instant {
        let (since, shown) = match self.0 {
            Some((on, since, shown)) if on == hit => (since, shown),
            _ => (now, false),
        };
        self.0 = Some((hit, since, shown));
        if matches!(hit, Hit::AiSlot(_)) || up { now } else { since + rest_of(hit) }
    }

    /// Its card shown (or found to have none): not due again while the pointer rests there.
    pub fn shown(&mut self) {
        if let Some(resting) = &mut self.0 {
            resting.2 = true;
        }
    }

    /// The pointer is on nothing that has one.
    pub fn off(&mut self) {
        self.0 = None;
    }

    /// When the card of what it rests on shows, till it has.
    pub fn due(&self) -> Option<Instant> {
        self.0.filter(|(_, _, shown)| !shown).map(|(hit, since, _)| since + rest_of(hit))
    }
}

/// What the card shows of, while it shows.
pub fn showing() -> Option<Hit> {
    let shows = CARD.with(|kept| kept.borrow().as_ref().is_some_and(|card| card.shown.is_some()));
    SCROLLED.get().0.filter(|_| shows)
}

/// What the card shows of: `hit`, in `theme`, as `prefs` show the components (their modules held: see
/// `Prefs::holding`), in `lang`, on a sheet that looks as a menu opened there does (`look`), in `whole` of a panel or a
/// widget (on the screen), of another PC the panel shows (`there`: the folders it told of) or of this one (none).
pub struct Of<'a> {
    pub hit: Hit,
    pub theme: &'a Theme,
    pub prefs: &'a Prefs,
    pub lang: Lang,
    pub look: Look,
    pub whole: RECT,
    pub there: Option<Arc<Vec<crate::folders::Folder>>>,
}

/// Shows `of`'s card beside `by` (what it is drawn in, on the screen) on `side`, its middle by its spot's (among `spots`,
/// every spot there that has a card and where it is), all of it on that screen (see `stood`), clear of `clear` (the
/// buttons outside `by`), till `hide` or till `owner` (the window it is drawn in) is hidden or destroyed. Shown again as
/// it is, nothing is drawn. Its spot there no longer (an AI source turned away from by a dot), the card goes.
pub fn show(owner: HWND, of: Of, by: RECT, spots: &[(Hit, RECT)], side: Side, clear: Option<RECT>) {
    let Some(&(_, about)) = spots.iter().find(|(spot, _)| *spot == of.hit) else { return hide() };
    let before = showing();
    let _timed = crate::perf::Timed::start("card", || format!("{:?}", of.hit));
    // (Not sized by hand, whatever the dock it is shown from is: what is written on it is kept, see `gfx::sizing`.)
    let _at_rest = gfx::sizing(false);
    let controller = &crate::app().controller;
    let (info, history) = (controller.info(), controller.history.samples());
    // (Nothing read of the machine yet: the lanes are drawn from its last sample.)
    if history.is_empty() {
        return;
    }
    let seen = Default::default();
    let scene = Scene {
        info: &info,
        prefs: of.prefs,
        theme: of.theme,
        lang: of.lang,
        history: &history,
        seen: &seen,
        pen_ms: 0.0,
        scrolls: view::Scrolls::default(),
        tab: view::Tab::default(),
        hover: None,
        hint: None,
        thumbs: &view::RESTING,
        pinned: false,
        overlay: false,
        buttons: false,
        newer: false,
        settings_lit: None,
        sound_open: false,
        music_apart: false,
        naming: None, pcs: None,
    };
    let Some(lane) = told(&scene, of.hit, of.there.as_deref()) else { return hide() };
    // Its list as far as it was scrolled while it showed this, else at its top.
    let most = lane.card_scrolls();
    let scrolled = match SCROLLED.get() {
        (Some(was), at, _) if was == of.hit => at.min(most),
        _ => 0.0,
    };
    SCROLLED.set((Some(of.hit), scrolled, most));
    let mut scene = scene;
    scene.scrolls.set(view::List::DayCard, scrolled);
    let laid = |lane: &view::Lane| Layout::with_columns(vec![lane.height(of.theme)], 1, of.theme);
    let area = narrowed(of.theme, laid(&lane).lanes()[0], lane.card_width());
    let (plate, shift) = sheet_of(of.theme, area);
    let at = middle(about);
    // Its screen, and how many pixels a DIP is there.
    let monitor = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut unused) = (96, 96);
    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
    }
    // (As large as the dock is drawn on that screen.)
    let (scale, work) = (of.look.px(dpi as f32 / 96.0), info.rcWork);
    let px = |dips: f32| (dips * scale).round() as i32;
    let (plate_w, plate_h, gap) = (px(plate.0), px(plate.1), px(GAP));
    // Beside it; along it, its middle by the spot's, all of it in the work area.
    let sheet = stood(of.hit, by, about, side, (plate_w, plate_h), gap, work, clear);
    let (left, top) = (sheet.left, glided(before, of.hit, sheet.top, Instant::now()));
    let holds = reached(of.hit).then_some((about, sheet));
    // (On the device for the screen it shows on: see `gfx::on_screen`.)
    let Ok(gfx) = gfx::for_area(sheet) else { return };
    CARD.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.is_none() {
            let Ok(window) = Window::new() else { return };
            // (Never part of what is behind a glass of Glance's, as a tip is not: see `tip::show`.)
            crate::ui::scene::leave_out(window.hwnd, true);
            *kept = Some(Card { window, gfx: gfx.clone(), surface: None, words: gfx::Layer::default(), holds: None, way: Default::default(), reach: None, seen: None, behind: None, asked: None, frost: 1.0, showing: None, shown: None, plain_words: gfx::Layer::default(), last: None });
        }
        let card = kept.as_mut().unwrap();
        // (Going as it is shown again: it comes in again, from where it went.)
        GOING.set(None);
        // (Opened: the accounts' limits read again now where they were read a while ago, as the card shows them. It
        // comes in, as the sound's page does: see `appear`.)
        if card.shown.is_none() {
            crate::ai::refresh();
            CAME.set((!crate::panel::reduced_motion()).then(Instant::now));
        }
        // (From the middle of what it is of: see `appear`.)
        let along = match side {
            Side::Left | Side::Right => (at.y - top) as f32 / scale,
            Side::Above | Side::Below => (at.x - left) as f32 / scale,
        };
        let appear = super::appear::Appear::at(CAME.get().map(|came| came.elapsed()), toward_of(side), plate, along);
        if appear.done() {
            CAME.set(None);
        }
        OWNER.set(owner);
        card.moved_to(&gfx);
        // (Of another spot, or shown anew, the way to it begins again; its spot drawn a little elsewhere, it goes on.)
        if before != Some(of.hit) || card.shown.is_none() {
            card.way = Default::default();
        }
        card.holds = holds;
        // (The room round the sheet for its shadows is over the dock: the pointer there is the dock's. A card not
        // reached lets the pointer through, all of it.)
        card.window.set_click_through(!reached(of.hit));
        card.window.take_pointer_within(Some(sheet));
        // Glass frosted as what is behind the card asks (see `Card::frost`), what is behind every spot's card taken
        // (where they show found again as the dock or what a card tells moves this one out of it).
        let look = match of.theme.skin {
            super::theme::Skin::Glass => {
                if card.reach.is_none_or(|reach| !within_area(sheet, reach)) {
                    let sheets = spots.iter().filter(|(spot, _)| reached(*spot) == reached(of.hit)).filter_map(|&(spot, about)| {
                        let (plate, _) = sheet_of(of.theme, laid(&told(&scene, spot, of.there.as_deref())?).lanes()[0]);
                        Some(stood(spot, by, about, side, (px(plate.0), px(plate.1)), gap, work, clear))
                    });
                    card.reach = reach(sheets.chain([sheet]));
                }
                let read = card.frost(sheet, card.reach.unwrap_or(sheet), scale, of.theme.dark);
                of.look.frosted(frost_at(sheet, of.whole, read), true)
            }
            _ => of.look,
        };
        let mut key = std::hash::DefaultHasher::new();
        (&lane, scrolled.to_bits(), of.theme.skin, of.theme.dark, look.frost.to_bits(), look.zoom.to_bits(), left, top, plate_w, plate_h).hash(&mut key);
        let key = key.finish();
        // (Drawn again as it comes in; what is written on it is kept by what it shows alone.)
        let mut drawn_key = std::hash::DefaultHasher::new();
        (key, appear.opacity.to_bits(), appear.size.to_bits(), appear.by.0.to_bits(), appear.by.1.to_bits()).hash(&mut drawn_key);
        let drawn_key = drawn_key.finish();
        if card.drawn_as(drawn_key) {
            return;
        }
        // (Made anew for another look: the dock's skin, its light, or how large it is drawn changed. Frosted otherwise
        // as it is now.)
        let made = match card.surface.take().filter(|(_, made)| (made.skin, made.dark, made.zoom) == (look.skin, look.dark, look.zoom)) {
            Some((mut drawn, _)) => {
                drawn.frost_as(look);
                Ok((drawn, look))
            }
            None => Drawn::new(&gfx, card.window.hwnd, look).map(|drawn| (drawn, look)),
        };
        let Ok((mut surface, look)) = made else { return };
        card.shown();
        // The sheet with the room round it for its shadows.
        let room = surface.room(look);
        let margin = px(room);
        let rect = RECT { left: left - margin, top: top - margin, right: left + plate_w + margin, bottom: top + plate_h + margin };
        let size = ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32);
        let plain_words = &mut card.plain_words;
        let drawn = surface.draw(&gfx, size, scale, look, room, plate, round(of.theme, plate), &mut card.words, key, appear, |_, _| {}, |frame, frosted| {
            if frosted {
                write(frame, &scene, &lane, area, shift);
            } else {
                // (Kept, as a frosted one's are, to be drawn again as it goes.)
                let laid = plain_words.draw(frame, key, windows_numerics::Matrix3x2::identity(), (0.0, 0.0, plate.0, plate.1), scale, None, |frame| {
                    write(frame, &scene, &lane, area, shift);
                    Ok(())
                });
                if let Err(error) = laid {
                    gfx::failed("card", &gfx, Some(&error));
                }
            }
        });
        // (The device gone, its surface is made anew on the next.)
        if let Err(error) = &drawn {
            if !gfx::failed("card", &card.gfx, Some(error)) {
                card.surface = Some((surface, look));
            }
            return;
        }
        card.surface = Some((surface, look));
        card.last = Some(Last { size, scale, room, plate, radius: round(of.theme, plate), key, toward: toward_of(side), along });
        card.window.place(rect);
        card.window.show();
        card.shown = Some(drawn_key);
    });
}

/// Held, as its spot was pressed (the weather's: see `Hit::Weather`), where it shows: in front with the keys, kept up
/// wherever the pointer goes (what it is of not putting it away: see `held_for`), till something else comes in front
/// (a press away from it, see `left`), Esc (see `let_go`), or the window it is of going. Whether it is (not let to the
/// front, it is not).
pub fn hold() -> bool {
    CARD.with(|kept| {
        let kept = kept.borrow();
        let Some(card) = kept.as_ref().filter(|card| card.shown.is_some()) else { return false };
        let hwnd = card.window.hwnd;
        // (Itself in front, held again as it went: the window in front before it was held the first time.)
        let before = Some(unsafe { GetForegroundWindow() }).filter(|&before| before != hwnd).or(FRONT.get()).unwrap_or_default();
        card.window.take_keys(true);
        if unsafe { GetForegroundWindow() } != hwnd && !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
            crate::journal::note("hover card: not let to the front; not held");
            card.window.take_keys(false);
            return false;
        }
        HELD.set(Some(before));
        FRONT.set(Some(before));
        true
    })
}

/// The window it is held beside (see `hold`), where it is held.
pub fn held() -> Option<HWND> {
    HELD.get().map(|_| OWNER.get())
}

/// Whether it is held (see `hold`), beside the window `owner`.
pub fn held_for(owner: HWND) -> bool {
    held() == Some(owner)
}

/// A press begun on window `on` of this thread: held, it is let go by one on any but its own, the front given back
/// (Glance's windows take no front as they are pressed). Whether this press did is kept till the next (see
/// `press_let_go`).
pub fn pressed(on: HWND) {
    let away = HELD.get().is_some() && !owns(on);
    PRESS_LET_GO.set(away);
    if away {
        let_go(true);
    }
}

/// Whether the press under way let it go (see `pressed`): its spot pressed so, it is not to be opened again as that
/// press ends. Asked once.
pub fn press_let_go() -> bool {
    PRESS_LET_GO.take()
}

/// Whether it is held and something else came in front of it since (a press away from it): to be let go.
pub fn left() -> bool {
    HELD.get().is_some() && CARD.with(|kept| kept.borrow().as_ref().is_some_and(|card| unsafe { GetForegroundWindow() } != card.window.hwnd))
}

/// Whether the card beside `owner` was let go (see `let_go`) of what the pointer is still `on` there: not to be shown
/// again till the pointer has been on something else.
pub fn kept_away(owner: HWND, on: Option<Hit>) -> bool {
    match LET_GO.get() {
        Some((of, hit)) if of == owner && on == Some(hit) => true,
        Some((of, _)) if of == owner => {
            LET_GO.set(None);
            false
        }
        _ => false,
    }
}

/// What was let go (see `let_go`) asked for again (its spot pressed): no longer kept away.
pub fn ask_again() {
    LET_GO.set(None);
}

/// Whether `hwnd` is its window.
pub fn owns(hwnd: HWND) -> bool {
    CARD.with(|kept| kept.borrow().as_ref().is_some_and(|card| card.window.hwnd == hwnd))
}

/// Held, let go of and put away: the window in front before it given the front back where it was let go by Esc
/// (`give_back`), not where something else came in front.
pub fn let_go(give_back: bool) {
    let Some(before) = HELD.get() else { return };
    LET_GO.set(showing().map(|hit| (OWNER.get(), hit)));
    hide();
    if give_back && !before.is_invalid() {
        let _ = unsafe { SetForegroundWindow(before) };
    }
}

/// A window of this thread hidden or destroyed (told by `Window`): the one the dock is drawn in, the card goes with it.
pub fn went(hwnd: HWND) {
    if OWNER.get() == hwnd {
        hide();
        gone_now();
    }
}

/// Puts it over the windows again, while it shows: the dock puts itself above all each time it is drawn.
pub fn above() {
    CARD.with(|kept| {
        if let Some(card) = kept.borrow().as_ref().filter(|card| card.shown.is_some()) {
            card.window.show();
        }
    });
}

/// The screens changed: a card not shown, on a device no screen would be drawn for any longer, let go of with all it
/// draws with (see `tip::screens_changed`).
pub fn screens_changed() {
    let gone = CARD.with(|kept| kept.borrow_mut().take_if(|card| card.shown.is_none() && !gfx::needed(&card.gfx)));
    drop(gone);
}


/// Writes on its sheet what `lane` shows, laid out in `area` and moved on the sheet by `shift` (see `sheet_of`).
pub(super) fn write(frame: &gfx::Frame, scene: &Scene, lane: &view::Lane, area: view::Rect, shift: (f32, f32)) {
    frame.within(windows_numerics::Matrix3x2::translation(shift.0, shift.1), |frame| view::paint_alone(frame, scene, lane, area));
}

/// Its sheet in `theme` for a lane laid out at `lane` (DIPs), and how far what is laid out is moved on it: what the lane
/// shows as far in from every edge as the sheet's corners are round (their arcs' centres), the same all round, and no
/// less than a sheet's least (see `look`).
pub(super) fn sheet_of(theme: &Theme, lane: view::Rect) -> ((f32, f32), (f32, f32)) {
    let inset = theme.radius.clamp(super::look::INSET_LEAST, CARD_ROUND);
    let plate = (lane.w - 2.0 * theme.pad_x + 2.0 * inset, lane.h - theme.pad_top - theme.pad_bottom + 2.0 * inset);
    (plate, (inset - theme.pad_x - lane.x, inset - theme.pad_top - lane.y))
}

/// A lane laid out at `lane` (as wide as a column) made as narrow as its sheet is to be `width` wide (see
/// `Lane::card_width`, `sheet_of`), where it is to be.
fn narrowed(theme: &Theme, lane: view::Rect, width: Option<f32>) -> view::Rect {
    let Some(width) = width else { return lane };
    let inset = theme.radius.clamp(super::look::INSET_LEAST, CARD_ROUND);
    view::Rect { w: width - 2.0 * inset + 2.0 * theme.pad_x, ..lane }
}

/// How round its sheet `plate` large (DIPs) is in `theme`: as the dock's pieces are, and the panel's, for it shows what
/// they do (not as a menu's, which are rounder in no skin).
pub(super) fn round(theme: &Theme, plate: (f32, f32)) -> f32 {
    theme.radius.min(CARD_ROUND).min(plate.0.min(plate.1) / 2.0)
}

/// How round a card's corners are at the most, in the roundest skins: a card is small beside what it is of, and so
/// is the room round what it tells, which is as wide as they are round (owner, 2026-12-03).
const CARD_ROUND: f32 = 16.0;

/// Whether it shows, and the pointer at `at` (on the screen) keeps it: on the spot it is of, on the card, or on its
/// way between them.
pub fn holds(at: POINT) -> bool {
    CARD.with(|kept| {
        let mut kept = kept.borrow_mut();
        let Some(card) = kept.as_mut().filter(|card| card.shown.is_some()) else { return false };
        card.holds.is_some_and(|(about, sheet)| super::outputs::on_way(at, sheet, about, &mut card.way))
    })
}

/// Shows nothing more: goes back the way it came first, as the sound's page does (see `going_on`), letting the pointer
/// through meanwhile.
pub fn hide() {
    CARD.with(|kept| {
        if HELD.take().is_some() {
            if let Some(card) = kept.borrow().as_ref() {
                card.window.take_keys(false);
            }
        }
        if let Some(card) = kept.borrow_mut().as_mut().filter(|card| card.shown.is_some()) {
            if card.last.is_some() && card.surface.is_some() && !crate::panel::reduced_motion() {
                GOING.set(Some(Instant::now()));
                card.window.set_click_through(true);
            } else {
                card.window.hide();
            }
            card.shown = None;
            PLACED.set(None);
            GLIDING.set(None);
            CAME.set(None);
            card.holds = None;
            // (Where it shows found, and what is behind there seen, again as it next shows, as they are then.)
            card.reach = None;
            card.seen = None;
            if let Some(scene) = &mut card.behind {
                scene.rest();
            }
            if GOING.get().is_none() {
                card.hidden();
            }
        }
    });
}

/// The card going back the way it came (see `hide`), a frame on: gone once it has gone back as far as it came. When
/// to be asked again, while it is going.
pub fn going_on() -> Option<Duration> {
    let since = GOING.get()?;
    let left = super::appear::SETTLE.saturating_sub(since.elapsed());
    let drawn = (!left.is_zero()).then(|| {
        CARD.with(|kept| {
            let mut kept = kept.borrow_mut();
            let card = kept.as_mut()?;
            let last = card.last?;
            let (surface, look) = card.surface.as_mut()?;
            let appear = super::appear::Appear::at(Some(left), last.toward, last.plate, last.along);
            let plain_words = &mut card.plain_words;
            // (What is written on it drawn from what was kept: what it showed may be gone.)
            surface
                .draw(&card.gfx, last.size, last.scale, *look, last.room, last.plate, last.radius, &mut card.words, last.key, appear, |_, _| {}, |frame, frosted| {
                    if !frosted {
                        let _ = plain_words.draw(frame, last.key, windows_numerics::Matrix3x2::identity(), (0.0, 0.0, last.plate.0, last.plate.1), last.scale, None, |_| Ok(()));
                    }
                })
                .ok()
        })
    });
    if drawn.flatten().is_none() {
        gone_now();
        return None;
    }
    Some(Duration::from_millis(8))
}

/// The card gone back the way it came (see `going_on`), or at once: not shown, what it draws with let go of.
fn gone_now() {
    if GOING.take().is_none() {
        return;
    }
    CARD.with(|kept| {
        if let Some(card) = kept.borrow_mut().as_mut().filter(|card| card.shown.is_none()) {
            card.window.hide();
            card.hidden();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card moved to another device (its screen driven by another adapter, or its device lost) lets go of what it
    /// drew with on the one before, what is written on it among that, and is drawn again there though it shows the
    /// same: what was written on it is written again on its new device, not drawn there from the old one's.
    #[test]
    fn a_card_moved_to_another_device_draws_its_words_again_there() {
        let _device = gfx::held().unwrap();
        let window = Window::new().expect("a window");
        let mut card = Card { window, gfx: gfx::for_main_screen().expect("graphics"), surface: None, words: gfx::Layer::default(), holds: None, way: Default::default(), reach: None, seen: None, behind: None, asked: None, frost: 1.0, showing: None, shown: None, plain_words: gfx::Layer::default(), last: None };
        let painted = Cell::new(0);
        let draw = |card: &mut Card| {
            let device = card.gfx.clone();
            gfx::Frame::whole(&device, (32, 32), 1.0, |frame| {
                card.words.draw(frame, 7, windows_numerics::Matrix3x2::identity(), (0.0, 0.0, 16.0, 16.0), 1.0, None, |_| {
                    painted.set(painted.get() + 1);
                    Ok(())
                })
                .expect("drawn");
            })
            .expect("frame");
            painted.get()
        };
        assert_eq!(draw(&mut card), 1);
        assert_eq!(draw(&mut card), 1, "the same: drawn from what was kept");
        let look = Look::of(super::super::theme::Skin::Paper, false);
        card.surface = Some((Drawn::new(&card.gfx, card.window.hwnd, look).expect("a surface"), look));
        card.shown = Some(7);
        assert!(card.drawn_as(7));
        card.moved_to(&gfx::in_software());
        assert!(!card.drawn_as(7), "moved to another device: drawn again there though it shows the same");
        assert_eq!(draw(&mut card), 2, "what is written on it written again on its new device");
    }

    /// The spot a card is of no longer there (an AI source's page turned away from by a dot, the pointer on its way to
    /// the card), the card goes.
    #[test]
    fn a_card_goes_with_its_spot() {
        let _device = gfx::held().unwrap();
        let window = Window::new().expect("a window");
        let card = Card { window, gfx: gfx::for_main_screen().expect("graphics"), surface: None, words: gfx::Layer::default(), holds: None, way: Default::default(), reach: None, seen: None, behind: None, asked: None, frost: 1.0, showing: None, shown: Some(7), plain_words: gfx::Layer::default(), last: None };
        CARD.with(|kept| *kept.borrow_mut() = Some(card));
        let (theme, prefs) = (Theme::new(super::super::theme::Skin::Paper, false), Prefs::default());
        let of = Of { hit: Hit::AiSlot(view::ai::Spot::Today), theme: &theme, prefs: &prefs, lang: Lang::En, look: Look::system(), whole: RECT::default(), there: None };
        show(HWND::default(), of, RECT::default(), &[(Hit::AiSlot(view::ai::Spot::Sessions), RECT::default())], Side::Below, None);
        let card = CARD.with(|kept| kept.borrow_mut().take()).unwrap();
        assert_eq!(card.shown, None);
    }

    /// What the lane shows is as far in from every edge of the sheet as the sheet's corners are round, in every skin.
    #[test]
    fn what_the_card_shows_is_as_far_in_as_its_corners_are_round() {
        use super::super::theme::Skin;
        for skin in [Skin::Glass, Skin::Paper, Skin::Fluent] {
            let theme = Theme::new(skin, true);
            let lane = view::Rect { x: 6.0, y: 10.0, w: 300.0, h: 400.0 };
            let ((width, height), (dx, dy)) = sheet_of(&theme, lane);
            // (Where what it shows begins and ends, on the sheet.)
            let (left, top) = (lane.x + dx + theme.pad_x, lane.y + dy + theme.pad_top);
            let (right, bottom) = (lane.x + dx + lane.w - theme.pad_x, lane.y + dy + lane.h - theme.pad_bottom);
            let insets = [left, top, width - right, height - bottom];
            let round = round(&theme, (width, height)).max(super::super::look::INSET_LEAST);
            assert!(insets.iter().all(|inset| (inset - round).abs() < 1e-4), "{skin:?} {insets:?} round {round}");
        }
    }

    /// The card's glass is frosted as what is behind it asks, not as what is behind the dock does: clear over a calm
    /// dark ground under dark glass, frosted over text, and as it was while what is behind it is not read.
    #[test]
    fn the_cards_glass_is_frosted_as_what_is_behind_it_asks() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        // (Over what it is of, all it can be, beside it or by the spot: its words are behind it.)
        let whole = rect(1000, 100, 1700, 700);
        for (sheet, frost) in [(rect(660, 200, 990, 500), 0.1), (rect(1708, 200, 2000, 500), 0.1), (rect(1200, 200, 1450, 500), 1.0), (rect(900, 600, 1200, 800), 1.0)] {
            assert_eq!(frost_at(sheet, whole, 0.1), frost, "{sheet:?}");
        }
        let (calm, text) = ((0.05, 0.01), (0.12, 0.3));
        assert_eq!(frost_over(Some(calm), true, 1.0), 0.0);
        assert_eq!(frost_over(Some(text), true, 0.0), 1.0);
        assert_eq!(frost_over(None, true, 0.4), 0.4);
    }

    /// What is taken of what is behind before any card shows holds the card of every ring on the dock, however tall
    /// each is, on every side, by the screen's edges too (the first card and each next one frosted as what is behind
    /// them asks from their first frame), and no more than they cover between them (taken at once, it is no larger).
    #[test]
    fn what_is_seen_before_a_card_shows_holds_every_card_beside_the_dock_and_no_more() {
        let (work, gap, plate_w) = (RECT { left: 0, top: 0, right: 3440, bottom: 1400 }, 12, 640);
        let docks = [
            (RECT { left: 1400, top: 0, right: 2060, bottom: 140 }, Side::Below),
            (RECT { left: 10, top: 0, right: 700, bottom: 140 }, Side::Below),
            (RECT { left: 2900, top: 0, right: 3430, bottom: 140 }, Side::Below),
            (RECT { left: 2900, top: 1260, right: 3430, bottom: 1400 }, Side::Above),
            (RECT { left: 0, top: 400, right: 160, bottom: 1000 }, Side::Right),
            (RECT { left: 3280, top: 20, right: 3440, bottom: 700 }, Side::Left),
        ];
        for (by, side) in docks {
            // (Four rings along the dock, their cards of four heights.)
            let (w, h) = (by.right - by.left, by.bottom - by.top);
            let sheets: Vec<RECT> = (0..4)
                .map(|i| {
                    let ring = match side {
                        Side::Below | Side::Above => RECT { left: by.left + w * i / 4, top: by.top, right: by.left + w * (i + 1) / 4, bottom: by.bottom },
                        _ => RECT { left: by.left, top: by.top + h * i / 4, right: by.right, bottom: by.top + h * (i + 1) / 4 },
                    };
                    placed(by, middle(ring), side, (plate_w, [300, 1100, 200, 700][i as usize]), gap, work, None)
                })
                .collect();
            let area = reach(sheets.iter().copied()).unwrap();
            for sheet in &sheets {
                assert!(within_area(*sheet, area), "{side:?} by {by:?}: {sheet:?} not in {area:?}");
            }
            // (Each of its edges is one of the cards'.)
            let edges = [|r: &RECT| r.left, |r: &RECT| r.top, |r: &RECT| r.right, |r: &RECT| r.bottom];
            for edge in edges {
                assert!(sheets.iter().any(|sheet| edge(sheet) == edge(&area)), "{side:?} by {by:?}: {area:?}");
            }
        }
    }

    /// Its sheet is as round as the dock's pieces in every skin, but no rounder than 16 (glass's 16, not its 24), and no
    /// rounder than half its side. What it tells is 16 in from its edges in every skin.
    #[test]
    fn the_card_is_as_round_as_the_dock_up_to_16() {
        use super::super::theme::Skin;
        for skin in [Skin::Glass, Skin::Paper, Skin::Fluent] {
            let theme = Theme::new(skin, true);
            assert_eq!(round(&theme, (420.0, 460.0)), theme.radius.min(16.0), "{skin:?}");
            let lane = view::Rect { x: theme.pad_x, y: theme.pad_top, w: 300.0, h: 200.0 };
            let (_, shift) = sheet_of(&theme, lane);
            // (What the lane shows starts its padding in from its corner: moved by `shift`, 16 in from the sheet's.)
            assert_eq!((lane.x + theme.pad_x + shift.0, lane.y + theme.pad_top + shift.1), (16.0, 16.0), "{skin:?}");
        }
        assert_eq!(round(&Theme::new(Skin::Glass, true), (420.0, 30.0)), 15.0);
    }

    /// A card whose side of what it is beside has no room for it on the screen (a widget nearly as wide as that) stands
    /// by its spot: under it, or over it where there is no room under it, all of it on the screen.
    #[test]
    fn a_card_with_no_room_beside_stands_by_its_spot() {
        let (work, gap, plate) = (RECT { left: 0, top: 0, right: 1920, bottom: 1040 }, 12, (500, 400));
        let wide = RECT { left: 100, top: 40, right: 1800, bottom: 1000 };
        let row = |top: i32| RECT { left: 120, top, right: 600, bottom: top + 40 };
        let inside = |sheet: RECT| within_area(sheet, work);
        for side in [Side::Left, Side::Right, Side::Below, Side::Above] {
            let under = stood(Hit::Folder(1), wide, row(100), side, plate, gap, work, None);
            assert!(inside(under) && under.top == 140 + gap, "{side:?} {under:?}");
            let over = stood(Hit::Folder(1), wide, row(900), side, plate, gap, work, None);
            assert!(inside(over) && over.bottom == 900 - gap, "{side:?} {over:?}");
        }
        // With room there, beside it as ever.
        let narrow = RECT { left: 100, top: 40, right: 800, bottom: 1000 };
        assert_eq!(stood(Hit::Folder(1), narrow, row(100), Side::Right, plate, gap, work, None), placed(narrow, middle(row(100)), Side::Right, plate, gap, work, None));
    }

    /// The weather's card stands by the panel's top, not half past it, its spot high in the time module; all of it by
    /// the panel where it is no taller, from its top where it is; along the top edge, by the panel's left. Every
    /// other card stands by its spot's middle as ever.
    #[test]
    fn the_weather_s_card_stands_by_the_panel() {
        let (work, gap, plate) = (RECT { left: 0, top: 0, right: 2560, bottom: 1400 }, 8, (350, 500));
        let panel = RECT { left: 1840, top: 260, right: 2560, bottom: 1180 };
        let spot = RECT { left: 2110, top: 310, right: 2180, bottom: 345 };
        let sheet = stood(Hit::Weather, panel, spot, Side::Left, plate, gap, work, None);
        assert_eq!((sheet.top, sheet.right), (panel.top, panel.left - gap));
        // (Low in a tall panel, still by its spot; by the panel's foot past that.)
        let low = RECT { top: 700, bottom: 735, ..spot };
        assert_eq!(stood(Hit::Weather, panel, low, Side::Left, plate, gap, work, None).top, 717 - plate.1 / 2);
        let lowest = RECT { top: 1150, bottom: 1175, ..spot };
        assert_eq!(stood(Hit::Weather, panel, lowest, Side::Left, plate, gap, work, None).bottom, panel.bottom);
        // (A widget shorter than the card: from its top.)
        let widget = RECT { left: 1840, top: 600, right: 2200, bottom: 800 };
        let on_it = RECT { top: 640, bottom: 675, ..spot };
        assert_eq!(stood(Hit::Weather, widget, on_it, Side::Left, plate, gap, work, None).top, widget.top);
        // (Along the top edge, by the panel's left where the spot is near it.)
        let bar = RECT { left: 300, top: 0, right: 1800, bottom: 400 };
        let near = RECT { left: 330, top: 40, right: 400, bottom: 75 };
        assert_eq!(stood(Hit::Weather, bar, near, Side::Below, plate, gap, work, None).left, bar.left);
        // (Every other card by its spot's middle.)
        let ai = stood(Hit::AiSlot(view::ai::Spot::Today), panel, spot, Side::Left, plate, gap, work, None);
        assert_eq!(ai, placed(panel, middle(spot), Side::Left, plate, gap, work, None));
    }

    /// A folder's card stands beside the lane it is in where columns lie between that and the panel's edge, past the
    /// edge where none does; a dock's past the dock, whatever it is in.
    #[test]
    fn a_folders_card_stands_beside_its_lane() {
        let (work, gap, plate) = (RECT { left: 0, top: 0, right: 2560, bottom: 1400 }, 8, (450, 290));
        // (A panel of three columns at the right edge, the lane in each of them.)
        let whole = RECT { left: 1180, top: 20, right: 2540, bottom: 1300 };
        let lane = |column: i32| RECT { left: 1192 + column * 448, top: 600, right: 1192 + column * 448 + 438, bottom: 820 };
        let row = |column: i32| RECT { left: lane(column).left + 12, top: 780, right: lane(column).right - 12, bottom: 808 };
        let card = |column, side| stood(Hit::Folder(1), beside(Hit::Folder(1), whole, Some(lane(column)), side), row(column), side, plate, gap, work, None);
        for column in [1, 2] {
            let sheet = card(column, Side::Left);
            assert_eq!(sheet.right, lane(column).left - gap);
            assert!(sheet.top < row(column).top && sheet.bottom > row(column).bottom);
        }
        assert_eq!(card(0, Side::Left).right, whole.left - gap);
        assert_eq!((card(0, Side::Right).left, card(2, Side::Right).right <= work.right), (lane(0).right + gap, true));
        // (Along the top edge: under the lane, lanes under it.)
        assert_eq!(card(1, Side::Below).top, lane(1).bottom + gap);
        assert_eq!(beside(Hit::AiSlot(view::ai::Spot::Today), whole, Some(lane(2)), Side::Left), whole);
        assert_eq!(beside(Hit::Folder(1), whole, None, Side::Left), whole);
    }

    /// A folder's card shows once the pointer has rested on it, at once while another's is up; a dock's at once.
    #[test]
    fn a_folder_s_card_waits_for_the_pointer_to_rest() {
        let rest = Duration::from_millis(260);
        let now = Instant::now();
        let mut resting = Resting::default();
        assert_eq!(resting.on(Hit::Folder(1), false, now), now + rest);
        assert_eq!(resting.due(), Some(now + rest));
        let later = now + Duration::from_millis(100);
        assert_eq!(resting.on(Hit::Folder(1), false, later), now + rest);
        assert_eq!(resting.on(Hit::Folder(2), false, later), later + rest);
        assert_eq!(resting.on(Hit::Folder(3), true, later), later);
        resting.off();
        assert_eq!(resting.due(), None);
        assert_eq!(resting.on(Hit::AiSlot(view::ai::Spot::Today), false, now), now);
    }

    /// A day's card shows once the pointer has rested on the day a little (less than on a folder), and follows it from
    /// day to day at once while it is up. Shown, it is not due again while the pointer rests there. It is never gone onto:
    /// it shows beside the panel, not over the month, its list scrolled by the wheel over the day.
    #[test]
    fn a_day_s_card_follows_the_pointer_from_day_to_day() {
        use view::calendar::CalendarHit::Day;
        let rest = Duration::from_millis(120);
        let now = Instant::now();
        let mut resting = Resting::default();
        assert_eq!(resting.on(Hit::Calendar(Day(1)), false, now), now + rest);
        assert_eq!(resting.due(), Some(now + rest));
        resting.shown();
        assert_eq!(resting.due(), None);
        let on = now + Duration::from_millis(400);
        assert_eq!(resting.on(Hit::Calendar(Day(2)), true, on), on);
        assert!(!reached(Hit::Calendar(Day(2))));
        // Its list scrolled by the wheel within its ends, a notch three rows.
        SCROLLED.set((Some(Hit::Calendar(Day(1))), 0.0, 2.0 * view::calendar::DAY_ITEM));
        assert!(!wheel(120));
        assert!(wheel(-120));
        assert_eq!(SCROLLED.get().1, 2.0 * view::calendar::DAY_ITEM);
        assert!(wheel(60));
        assert_eq!(SCROLLED.get().1, 0.5 * view::calendar::DAY_ITEM);
        SCROLLED.set((None, 0.0, 0.0));
    }

    /// Shown of another spot, the card glides from where it was put to that one's place, eased, for `GLIDE`; first shown,
    /// or shown again of the same, it is there at once.
    #[test]
    fn the_card_glides_to_another_spot_s_place() {
        use view::calendar::CalendarHit::Day;
        let (one, two) = (Hit::Calendar(Day(1)), Hit::Calendar(Day(2)));
        let now = Instant::now();
        PLACED.set(None);
        GLIDING.set(None);
        assert_eq!(glided(None, one, 100, now), 100);
        assert_eq!(glided(Some(one), one, 100, now), 100);
        assert_eq!(glided(Some(one), two, 200, now), 100);
        assert!(gliding());
        let halfway = glided(Some(two), two, 200, now + GLIDE / 2);
        assert!(halfway > 150 && halfway < 200, "{halfway}");
        assert_eq!(glided(Some(two), two, 200, now + GLIDE), 200);
        PLACED.set(None);
        GLIDING.set(None);
    }

    /// A card that would lie over the dock's buttons outside it slides along the dock past them, as near the dock as
    /// every other card: under a dock across the top, its buttons under its right end, the last ring's card slides left
    /// of them (to their right, where the screen ends there), the first ring's stays over its ring; beside a dock down
    /// the right edge, its buttons in a column on its left from its top, the first ring's card slides under them.
    #[test]
    fn a_card_slides_past_the_docks_buttons() {
        let (work, gap, plate) = (RECT { left: 0, top: 0, right: 3440, bottom: 1400 }, 16, (1100, 900));
        let (dock, buttons) = (RECT { left: 1400, top: 10, right: 2200, bottom: 140 }, RECT { left: 2080, top: 140, right: 2200, bottom: 200 });
        let plain = placed(dock, POINT { x: 2140, y: 75 }, Side::Below, plate, gap, work, None);
        assert!(overlap(plain, buttons, gap));
        let slid = placed(dock, POINT { x: 2140, y: 75 }, Side::Below, plate, gap, work, Some(buttons));
        assert_eq!((slid.top, slid.right), (plain.top, buttons.left - gap));
        let first = placed(dock, POINT { x: 1450, y: 75 }, Side::Below, plate, gap, work, Some(buttons));
        assert_eq!(first, placed(dock, POINT { x: 1450, y: 75 }, Side::Below, plate, gap, work, None));
        // (No room left of them: to their right.)
        let narrow = RECT { left: 1400, right: 3440, ..work };
        let right = placed(dock, POINT { x: 2140, y: 75 }, Side::Below, (800, 900), gap, narrow, Some(buttons));
        assert_eq!(right.left, buttons.right + gap);
        assert!(!overlap(right, buttons, gap) && right.top == plain.top);
        // (Beside a dock down the right edge, its buttons on its left from its top.)
        let (dock, buttons) = (RECT { left: 3300, top: 300, right: 3430, bottom: 1000 }, RECT { left: 3240, top: 300, right: 3300, bottom: 420 });
        let slid = placed(dock, POINT { x: 3360, y: 340 }, Side::Left, (500, 300), gap, work, Some(buttons));
        assert!(!overlap(slid, buttons, gap) && slid.right == dock.left - gap && slid.top == buttons.bottom + gap);
    }

    /// The pointer keeps the card up on the ring, on the card, and on its way from one to the other (over the rest of
    /// the dock, across the gap), and nowhere past them: a dock down the left edge, its card to its right, taller.
    #[test]
    fn the_pointer_keeps_the_card_on_its_way_from_the_ring() {
        let ring = RECT { left: 10, top: 300, right: 74, bottom: 380 };
        let card = RECT { left: 92, top: 100, right: 512, bottom: 560 };
        // (Not past the way straight across: over what is above or under the ring, beside the card.)
        for (at, kept) in [((40, 340), true), ((80, 340), true), ((88, 340), true), ((300, 120), true), ((511, 559), true), ((5, 340), false), ((300, 90), false), ((520, 340), false), ((300, 570), false), ((40, 150), false), ((80, 500), false), ((40, 280), false), ((40, 400), false), ((80, 299), false)] {
            assert_eq!(super::super::outputs::between(POINT { x: at.0, y: at.1 }, card, ring), kept, "{at:?}");
        }
    }
}
