//! The outputs and the programs' sound, opened beside the panel (or a widget) from the output its volume row names (see
//! `beside::Page::Sound`): the outputs the sound may play on, the one it plays on now ticked (another pressed, it plays
//! there from then on); then each program that plays on that one or did lately, how loud it is there, dragged along
//! its track as the panel's volume is, muted by its button, a line under its track as loud as it sounds this moment.
//! A program that does not sound now is drawn greyed, and may be set all the same. Windows' own sounds come last.
//!
//! The programs stay in the order they were first listed in while it is up (one that starts or stops sounding is not
//! moved from under the pointer); one come since goes after them, before Windows' own sounds.
//!
//! It shows this PC's sound, or a paired PC's as the panel shows that PC (see `pcs::sound`): read from there, and set
//! there only where that PC lets this one control what plays and how loud (else shown alone, nothing on it pressed).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::canvas::{Align, Canvas, Point};
use super::icons::Icon;
use super::motion::Transition;
use super::text::Lang;
use super::theme::{Skin, Theme};
use super::view::{knob_reach, slider, LABEL, LABEL_GAP, MEDIA_GAP, MEDIA_ROW};
use crate::audio::{Form, Mixer, Via};

/// How wide it is (as a column of the panel), and the room in from its sides, over its first line and under its last.
pub const WIDTH: f32 = super::view::COLUMN_WIDTH;
const SIDE: f32 = 18.0;
const TOP: f32 = 10.0;
const BOTTOM: f32 = 14.0;
/// A group's heading, an output's row, a program's (its gap over it and its row), and the room between the groups.
const HEADING: f32 = 24.0;
const OUTPUT_ROW: f32 = 40.0;
const APP_ROW: f32 = MEDIA_GAP + MEDIA_ROW;
const GROUP_GAP: f32 = 4.0;
/// An output's round mark, and how far its row's plate reaches past the sides of what is listed.
const MARK: f32 = 28.0;
/// The ring of a wireless output's charge round its mark: across, and its line (clear of the mark).
const CHARGE_RING: (f32, f32) = (34.0, 2.2);
const ROW_OUT: f32 = 6.0;
/// A program's picture, and the room after it.
const FACE: f32 = 16.0;
const FACE_GAP: f32 = 8.0;
/// How far a program's level moves for each notch of the wheel over its track.
const WHEEL_STEP: f32 = 2.0;
/// How quickly the line under a program's track follows how loud it sounds (the time it takes to come about two thirds
/// of the way): up at once, as a meter's needle jumps, down slower, as it falls back.
const METER_UP: f32 = 0.03;
const METER_DOWN: f32 = 0.25;

/// What is pressed on it: an output (by its place among them), a program's track or its mute (by its place as shown).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Output(u16),
    Level(u16),
    Mute(u16),
}

/// What is kept of it while it is up: whose sound it shows (this PC's, or the paired PC `of`, by its fingerprint), the
/// programs' order (see the top) and the output it is of, a program's track held (by its key), and its tracks' knobs
/// as they ease (see `thumb::Dots`).
#[derive(Default)]
pub struct Sound {
    of: Option<String>,
    order: Vec<String>,
    order_of: Option<String>,
    /// What each row stands for as last drawn, by its place: the programs' keys and the outputs' ids. A press is
    /// done on what was drawn where it was, not on what is in that place now (one gone between, every row after it
    /// stood for the next one's program or output).
    shown: Vec<String>,
    outputs_shown: Vec<String>,
    held: Option<String>,
    pub dots: super::thumb::Dots<Hit>,
    /// The programs' rows as they are drawn (see `Row`), each output's mark as far as it is chosen (by its id), how
    /// loud each program's line under its track is drawn (by its key) and when that was last stepped.
    rows: Vec<Row>,
    chosen: Vec<(String, Transition)>,
    meters: HashMap<String, f32>,
    metered: Option<Instant>,
    /// Whether anything on it was on its way still as it was drawn (drawn again a frame on).
    moving: bool,
    /// What was drawn last (what is read, and how loud each program sounded, to the hundredth): drawn again only as
    /// that changes, or a knob eases.
    drawn: Option<Drawn>,
}

/// A program's row as it is drawn: the program as last read (drawn so as it goes), where it is among the rows (from
/// the first, gliding there as rows before it come and go: see `motion::opening`), how much of it shows (coming in
/// as it is listed, going as it is no longer), how muted it is drawn.
struct Row {
    app: crate::audio::App,
    at: Transition,
    seen: Transition,
    muted: Transition,
}

/// How tall it is with `outputs` outputs and `apps` programs listed (DIPs): none listed, a line saying so in their room.
pub fn height(outputs: usize, apps: usize) -> f32 {
    TOP + HEADING + OUTPUT_ROW * outputs as f32 + GROUP_GAP + HEADING + APP_ROW * apps.max(1) as f32 + BOTTOM
}

/// How tall it is for `mixer` (see `height`).
pub fn height_of(mixer: &Mixer) -> f32 {
    height(mixer.outputs.len(), mixer.apps.len())
}

/// The sound of this PC (`of` none) or of the paired PC `of`, as its page shows it now (see `pcs::sound::heard`).
pub fn heard(of: Option<&str>) -> crate::pcs::sound::Heard {
    match of {
        None => crate::pcs::sound::Heard { mixer: crate::audio::mixer(), peaks: crate::audio::peaks(), devices: crate::devices::latest(), control: true, unread: false },
        Some(pc) => crate::pcs::sound::heard(pc),
    }
}

/// The output's name rested on and left (see `Rest`): how long the pointer rests on it before the page opens (as a
/// card beside the dock does), and how long it may be off the name and the page and their way between before it closes.
pub const REST: Duration = Duration::from_millis(260);
pub const LEAVE: Duration = Duration::from_millis(300);

/// Whether the pointer at `at` (on the screen) keeps what opened from `about` up, `page` (both on the screen): on it, on
/// what it opened from, or on its way between them. That way is the gap between their facing edges alone, as far along
/// them as both reach (as far as what it opened from reaches, where they do not face each other); where the page is off
/// both its sides (a card slid along past the dock's buttons), from what it opened from to the page's nearest corner.
/// Nothing past either of them, beside what it opened from or beside the page (owner, 2026-12-04: a band wider than what
/// the list of the PCs opened from kept it up with the pointer beside the name, under the list).
///
/// And, as it heads for the page from there, wherever it goes on its way (see `Way`, `way` the page's own, kept by what
/// opened it while it is up): a page reached over what is beside what it opened from (an event's card, over the rows
/// under its own) is kept as the pointer crosses them.
pub fn on_way(at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT, way: &mut Way) -> bool {
    way.keeps(at, page, about, Instant::now())
}

/// As `on_way`, the pointer on another such as `about` (see `Way::passes`).
pub fn passing(at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT, way: &mut Way) -> bool {
    way.passes(at, page, about, Instant::now())
}

/// When the pointer, stopped on its way to a page, is no longer on its way (see `Way`), the latest such moment of any
/// page: what is lit as the pointer stands still is looked at again then, though it has not moved.
static WAY_DUE: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// What lights what the pointer is on, looking again as the pointer's way to a page runs out (see `WAY_DUE`): which of
/// those moments it has looked again after.
#[derive(Default)]
pub struct WayLook(Option<Instant>);

impl WayLook {
    /// Whether what the pointer lights is to be looked at again now, though it has not moved, and when next: a page
    /// kept up only as the pointer was on its way to it, till it has been looked at once after that ran out (however
    /// late that is).
    pub fn due(&mut self, now: Instant) -> Option<Instant> {
        let due = (*WAY_DUE.lock().unwrap()).filter(|due| self.0 != Some(*due))?;
        if now > due {
            self.0 = Some(due);
        }
        Some(due)
    }

    /// When what the pointer lights is next to be looked at again (see `due`), not marking it looked at.
    pub fn pending(&self) -> Option<Instant> {
        (*WAY_DUE.lock().unwrap()).filter(|due| self.0 != Some(*due))
    }
}

/// The pointer on its way from what a page opened from to the page, followed: kept up as the pointer goes on from where
/// it left what it opened from (or the gap between) toward the page, inside the shape spanned by that spot and the page,
/// as long as it comes nearer to the page; not where it stops on the way, or goes along beside the page, for `STOP`,
/// nor where it turns back further than a hand wavers. As menus keep a submenu up as the pointer crosses the items under
/// the one it opened from (owner, 2026-12-04, after a mockup of an event's card). Each page keeps its own, made anew as
/// it opens.
#[derive(Default, Clone, Copy, Debug)]
pub struct Way {
    /// Where the pointer left what the page opened from, or the gap between: none where it is not on its way.
    from: Option<windows::Win32::Foundation::POINT>,
    /// How near the page it has come on its way (px), and when it last came nearer.
    nearest: f64,
    since: Option<Instant>,
}

impl Way {
    /// How long the pointer may come no nearer the page before it is not on its way any more.
    pub const STOP: Duration = Duration::from_millis(400);
    /// How far back from the nearest it came the pointer may waver (px).
    const WAVER: f64 = 3.0;

    /// Whether the pointer at `at` keeps `page`, opened from `about`, up at `now`: on either, on the gap between
    /// (`between`), or on its way from there to the page.
    pub fn keeps(&mut self, at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT, now: Instant) -> bool {
        self.kept_at(at, page, about, false, now)
    }

    /// As `keeps`, the pointer on another such as what the page opened from (another event's row, under the one whose
    /// card is up): what the page opened from and the gap to it are only the way there then, kept as the pointer heads
    /// on over them, not where it stops on them (that other one's own page opens as the pointer rests on it).
    pub fn passes(&mut self, at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT, now: Instant) -> bool {
        self.kept_at(at, page, about, true, now)
    }

    fn kept_at(&mut self, at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT, passing: bool, now: Instant) -> bool {
        let off = distance(at, page);
        // (On either or the gap straight between, the way begins where it leaves them. Where the page is off both
        // sides of what it opened from, the box between them, toward the page's nearest corner, is the way itself:
        // kept as the pointer heads on over it, not where it stops there. Passing over another such as what it opened
        // from, all but the page is.)
        let (on, across) = rests(at, page, about);
        let within_page = at.x >= page.left && at.x < page.right && at.y >= page.top && at.y < page.bottom;
        let (on, across) = if passing { (within_page, across || (on && !within_page)) } else { (on, across) };
        if on {
            *self = Way { from: Some(at), nearest: off, since: Some(now) };
            return true;
        }
        let Some((from, since)) = self.from.zip(self.since) else { return false };
        let since = if off < self.nearest - 0.5 {
            self.nearest = off;
            self.since = Some(now);
            now
        } else {
            since
        };
        let kept = (toward(at, from, page) || across) && off <= self.nearest + Self::WAVER && now < since + Self::STOP;
        if kept {
            let mut due = WAY_DUE.lock().unwrap();
            *due = Some(due.map_or(since + Self::STOP, |due| due.max(since + Self::STOP)));
        } else {
            *self = Way::default();
        }
        kept
    }
}

/// How far `at` is from `page` (px): none on it.
fn distance(at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT) -> f64 {
    let dx = (page.left - at.x).max(at.x - (page.right - 1)).max(0) as f64;
    let dy = (page.top - at.y).max(at.y - (page.bottom - 1)).max(0) as f64;
    dx.hypot(dy)
}

/// Whether `at` is between `from` and `page`: inside the shape spanned by the point and the page's pixels (the page,
/// and each triangle from the point to one of its edges: not past its right or bottom pixels).
fn toward(at: windows::Win32::Foundation::POINT, from: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT) -> bool {
    let (right, bottom) = (page.right - 1, page.bottom - 1);
    let corners = [(page.left, page.top), (right, page.top), (right, bottom), (page.left, bottom)];
    let (x, y, fx, fy) = (at.x as i64, at.y as i64, from.x as i64, from.y as i64);
    let side = |(ax, ay): (i64, i64), (bx, by): (i64, i64)| (bx - ax) * (y - ay) - (by - ay) * (x - ax);
    let inside_page = at.x >= page.left && at.x < page.right && at.y >= page.top && at.y < page.bottom;
    inside_page || (0..4).any(|edge| {
        let (a, b) = (corners[edge], corners[(edge + 1) % 4]);
        let (a, b) = ((a.0 as i64, a.1 as i64), (b.0 as i64, b.1 as i64));
        let (d1, d2, d3) = (side((fx, fy), a), side(a, b), side(b, (fx, fy)));
        let negative = d1 < 0 || d2 < 0 || d3 < 0;
        let positive = d1 > 0 || d2 > 0 || d3 > 0;
        // (A triangle flat as a line, the point on one of the page's own edges' line, holds nothing.)
        !(negative && positive) && (d1, d2, d3) != (0, 0, 0)
    })
}

/// Whether `at` is on `page`, on `about`, or on the gap between their facing edges (see `on_way`).
pub(super) fn between(at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT) -> bool {
    let (on, across) = rests(at, page, about);
    on || across
}

/// Whether `at` is on `page`, on `about` or on the gap straight between their facing edges: where the pointer keeps the
/// page up however long it stays (see `Way` for the rest of the way).
pub(super) fn resting(at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT) -> bool {
    rests(at, page, about).0
}

/// Whether `at` is on `page`, on `about` or on the gap straight between their facing edges; and, where the page is off
/// both sides of `about`, whether it is on the box between them (see `on_way`).
fn rests(at: windows::Win32::Foundation::POINT, page: windows::Win32::Foundation::RECT, about: windows::Win32::Foundation::RECT) -> (bool, bool) {
    use windows::Win32::Foundation::RECT;
    let within = |area: RECT| at.x >= area.left && at.x < area.right && at.y >= area.top && at.y < area.bottom;
    // (As far along both as both reach; where they do not, as far as what it opened from does.)
    let along = |(from, to): (i32, i32), (start, end): (i32, i32)| if from.max(start) < to.min(end) { (from.max(start), to.min(end)) } else { (from, to) };
    let across = page.right <= about.left || page.left >= about.right;
    let down = page.bottom <= about.top || page.top >= about.bottom;
    let way = if across && down {
        // (Its nearest corner, just past it: what is between is the way.)
        let x = if page.right <= about.left { page.right - 1 } else { page.left };
        let y = if page.bottom <= about.top { page.bottom - 1 } else { page.top };
        RECT { left: about.left.min(x), top: about.top.min(y), right: about.right.max(x + 1), bottom: about.bottom.max(y + 1) }
    } else if across {
        let (left, right) = if page.right <= about.left { (page.right, about.left) } else { (about.right, page.left) };
        let (top, bottom) = along((about.top, about.bottom), (page.top, page.bottom));
        RECT { left, top, right, bottom }
    } else if down {
        let (top, bottom) = if page.bottom <= about.top { (page.bottom, about.top) } else { (about.bottom, page.top) };
        let (left, right) = along((about.left, about.right), (page.left, page.right));
        RECT { left, top, right, bottom }
    } else {
        // (Over each other: nothing between.)
        RECT::default()
    };
    let on = within(page) || within(about);
    if across && down {
        (on, !on && within(way))
    } else {
        (on || within(way), false)
    }
}

/// What the pointer on the output's name asks of the sound's page (see `Rest::follow`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Open,
    Close,
    /// Nothing yet: looked at again then.
    Wait(Instant),
    Nothing,
}

/// The pointer on the output's name of a panel or a widget, as it rests there and leaves: the page opened as it has
/// rested, closed as it has been off the name, the page and their way between a moment (a hand wavering does not close
/// it). Pressed, the name opens or closes it at once, and resting on it then opens it no more till the pointer has left.
#[derive(Default)]
pub struct Rest {
    on_since: Option<Instant>,
    away_since: Option<Instant>,
    /// Opened or closed while the pointer is on the name: not opened by its resting there again till it leaves.
    held_off: bool,
}

impl Rest {
    /// The pointer is on the name (`on_name`) or not, where it keeps the page up (`holds`: see `beside::sound_holds`),
    /// the page `up` from here or not: what is to be done.
    pub fn follow(&mut self, on_name: bool, holds: bool, up: bool, now: Instant) -> Act {
        if !on_name {
            self.on_since = None;
            self.held_off = false;
        }
        if up {
            self.on_since = None;
            if on_name || holds {
                self.away_since = None;
                return Act::Nothing;
            }
            let since = *self.away_since.get_or_insert(now);
            if now >= since + LEAVE {
                self.away_since = None;
                return Act::Close;
            }
            return Act::Wait(since + LEAVE);
        }
        self.away_since = None;
        if !on_name || self.held_off {
            return Act::Nothing;
        }
        let since = *self.on_since.get_or_insert(now);
        if now >= since + REST {
            self.on_since = None;
            self.held_off = true;
            return Act::Open;
        }
        Act::Wait(since + REST)
    }

    /// When the page is due to open or close, the pointer staying where it is: looked at again then.
    pub fn due(&self) -> Option<Instant> {
        self.on_since.map(|since| since + REST).or(self.away_since.map(|since| since + LEAVE))
    }

    /// The name pressed: the page opened or closed by it, not by resting there again till the pointer leaves.
    pub fn pressed(&mut self) {
        self.held_off = true;
        self.on_since = None;
        self.away_since = None;
    }
}

/// How far down its first line is from its top, and how far in from its side what it lists is: what it is placed by,
/// level with the row it opened from (beside the top edge's panel, under it, in line with it).
pub const FIRST_LINE: f32 = TOP;
pub const FIRST_COLUMN: f32 = SIDE;

impl Sound {
    /// The programs of `mixer` in the order they show in (see the top), the order kept updated: on another output,
    /// begun again; at first, those sounding first.
    fn ordered<'a>(&mut self, mixer: &'a Mixer) -> Vec<&'a crate::audio::App> {
        if self.order_of != mixer.current {
            self.order_of = mixer.current.clone();
            self.order.clear();
        }
        if self.order.is_empty() {
            let mut first: Vec<&crate::audio::App> = mixer.apps.iter().collect();
            first.sort_by_key(|app| (app.system, !app.sounding));
            self.order = first.iter().map(|app| app.key.clone()).collect();
        }
        for app in &mixer.apps {
            if !self.order.contains(&app.key) {
                let at = if app.system { self.order.len() } else { self.order.iter().position(|key| key == crate::audio::SYSTEM).unwrap_or(self.order.len()) };
                self.order.insert(at, app.key.clone());
            }
        }
        let apps: Vec<&crate::audio::App> = self.order.iter().filter_map(|key| mixer.apps.iter().find(|app| app.key == *key)).collect();
        self.shown = apps.iter().map(|app| app.key.clone()).collect();
        self.outputs_shown = mixer.outputs.iter().map(|output| output.id.clone()).collect();
        apps
    }

    /// Whether it is to be drawn again: what is read or how loud the programs sound changed since it was drawn, or a
    /// knob eases (stepped on to `now`, the pointer over `over`).
    pub fn changed(&mut self, now: Instant, over: Option<Hit>) -> bool {
        let held = self.held.as_ref().and_then(|key| self.shown.iter().position(|of| of == key)).map(|at| Hit::Level(at as u16));
        let easing = self.dots.step(now, over.filter(|hit| matches!(hit, Hit::Level(_))), held);
        let heard = self.heard();
        let now = (heard.mixer, sounded(&heard.peaks), heard.devices, heard.control, heard.unread);
        let changed = self.drawn.as_ref() != Some(&now);
        easing || changed || self.moving
    }

    /// Whether anything on it was on its way still as it was last drawn (a row coming, going or gliding, a mark being
    /// chosen, a program muted or not, the line under a track following its sound): drawn again each frame till none is.
    pub fn moving(&self) -> bool {
        self.moving
    }

    /// The page of the sound of this PC (`of` none), or of the paired PC `of`.
    pub fn of(of: Option<String>) -> Sound {
        Sound { of, ..Sound::default() }
    }

    /// The sound it shows, as now read (see `heard`).
    pub fn heard(&self) -> crate::pcs::sound::Heard {
        heard(self.of.as_deref())
    }

    /// The program `key` made as loud as `level` and muted or not as `muted` (each where it is said): on this PC, or
    /// on the PC it shows.
    fn set_app(&self, key: &str, level: Option<u8>, muted: Option<bool>) {
        match &self.of {
            None => crate::audio::set_app(key, level, muted),
            Some(pc) => crate::pcs::sound::set_app(pc, key, level, muted),
        }
    }

    /// The picture of `app` (of the PC it shows), where it is made or came.
    fn picture(&self, app: &crate::audio::App) -> Option<super::canvas::Picture> {
        match &self.of {
            None => crate::station::thumbs::icon(app.file.as_ref()?, super::view::APP_PIXELS),
            Some(pc) => crate::pcs::sound::picture(pc, &app.key),
        }
    }

    /// Drawn in `frame`, `width` wide, in `theme` and `lang`, the pointer at `pointer` (DIPs on it), each part as lit as
    /// `lit` says (by what it is, and whether the pointer is on it: see `motion::Lights`), as large as `press` says as it is
    /// pressed: what it shows, as now read.
    /// Where each part is pressed. Whether a program's picture is not ready yet (drawn again soon).
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, frame: &dyn Canvas, theme: &Theme, lang: Lang, width: f32, pointer: Option<(f32, f32)>, (lit, press): (&dyn Fn(Hit, bool) -> f32, &dyn Fn(Hit) -> f32), accent: super::canvas::Color, hits: &mut Vec<(f32, f32, f32, f32, Hit)>) -> bool {
        // (A wireless output's charge, where its device's is read: see `devices`.)
        let crate::pcs::sound::Heard { mixer, peaks, devices, control, unread } = self.heard();
        let inner = width - 2.0 * SIDE;
        // (Where it may not be set, nothing on it is lit or pressed.)
        let pointer = pointer.filter(|_| control);
        let over = |(x, y, w, h): (f32, f32, f32, f32)| pointer.is_some_and(|(px, py)| px >= x && px < x + w && py >= y && py < y + h);
        let mut pressed = |hit: (f32, f32, f32, f32, Hit)| {
            if control {
                hits.push(hit);
            }
        };
        // (Its plates as the page beside draws its own: round-ended in glass.)
        let round = |tall: f32| theme.plate_round(tall);
        let mut y = TOP;
        let heading = |text: &str, y: f32| frame.text(text, theme.small, theme.text3, SIDE, frame.line_in(theme.small, y + 4.0, HEADING - 4.0), inner, Align::Start);
        // (What moves on it stepped on to now: as the first drawn, each in place at once, as it comes in whole.)
        let now = Instant::now();
        let first = self.drawn.is_none();
        let mut moving = false;

        // The outputs, the one played on ticked, on its round mark in the accent (the mark and the tick coming over as
        // another is chosen, as a hover's ground does).
        heading(lang.pick("输出设备", "Output devices"), y);
        y += HEADING;
        self.chosen.retain(|(id, _)| mixer.outputs.iter().any(|output| output.id == *id));
        for (at, output) in mixer.outputs.iter().enumerate() {
            let place = (SIDE - ROW_OUT, y, inner + 2.0 * ROW_OUT, OUTPUT_ROW);
            let is_current = mixer.current.as_deref() == Some(output.id.as_str());
            let chosen = match self.chosen.iter_mut().find(|(id, _)| *id == output.id) {
                Some((_, way)) => {
                    moving |= way.toward(if is_current { 1.0 } else { 0.0 }, now, super::motion::HOVER_IN, super::motion::HOVER_OUT);
                    way.value(now)
                }
                None => {
                    self.chosen.push((output.id.clone(), Transition::settled(if is_current { 1.0 } else { 0.0 })));
                    if is_current { 1.0 } else { 0.0 }
                }
            };
            let hover = lit(Hit::Output(at as u16), over(place));
            if hover > 0.0 {
                frame.fill_rounded(theme.hover.alpha(hover), place.0, place.1, place.2, place.3, round(OUTPUT_ROW));
            }
            let centre = Point { x: SIDE + MARK / 2.0, y: y + OUTPUT_ROW / 2.0 };
            // (Pressed, its mark goes down: a row as wide as the page made smaller moves its words.)
            let size = press(Hit::Output(at as u16));
            frame.zoomed(centre.x, centre.y, size, &mut || frame.fill_circle(theme.hover.mix(accent, chosen), centre, MARK / 2.0));
            let charged = crate::devices::in_container(&devices, output.container.as_deref());
            if let Some(device) = charged {
                super::view::device_charge(frame, theme, theme.ink("devices"), device, centre, CHARGE_RING);
            }
            let on_accent = if theme.skin == Skin::Paper { theme.paper } else { super::view::ink_on(accent) };
            frame.icon(icon_of(output.form), centre, 15.0 * size, theme.text2.mix(on_accent, chosen));
            let words_x = SIDE + MARK + 10.0;
            let tick = 15.0;
            let words_w = SIDE + inner - tick - 8.0 - words_x;
            frame.text(&output.name, theme.body, theme.text, words_x, frame.line_in(theme.body, y + 4.0, 16.0), words_w, Align::Start);
            let via = match &output.via {
                Via::Bluetooth => lang.pick("蓝牙", "Bluetooth").to_string(),
                Via::Usb => "USB".to_string(),
                Via::Card(card) => card.clone(),
            };
            let small_y = frame.line_in(theme.small, y + 20.0, 16.0);
            frame.text(&via, theme.small, theme.text3, words_x, small_y, words_w, Align::Start);
            // Its charge after it.
            if let Some(level) = charged.and_then(|device| device.level) {
                let after = words_x + frame.measure(&via, theme.small) + 8.0;
                frame.text(&format!("{level}%"), theme.small, theme.text2, after, small_y, (words_x + words_w - after).max(0.0), Align::Start);
            }
            if chosen > 0.0 {
                frame.icon(Icon::Check, Point { x: SIDE + inner - tick / 2.0, y: centre.y }, tick, accent.alpha(chosen));
            }
            pressed((place.0, place.1, place.2, place.3, Hit::Output(at as u16)));
            y += OUTPUT_ROW;
        }

        // The programs on it, each as the panel's volume is: its name, its track, its figure, its mute.
        y += GROUP_GAP;
        heading(lang.pick("应用音量", "App volume"), y);
        y += HEADING;
        let apps = self.ordered(&mixer);
        // Each program's row: one listed since coming in, its place taken, one no longer listed going from where it
        // was, the rest gliding to where they are now (as an output is chosen, its programs' rows in place of the
        // last's).
        let (rise, fall) = super::motion::opening();
        let reduced = super::motion::reduced();
        for row in &mut self.rows {
            if !apps.iter().any(|app| app.key == row.app.key) {
                moving |= row.seen.toward(0.0, now, rise, fall);
            }
        }
        for (at, app) in apps.iter().enumerate() {
            let place = at as f32;
            match self.rows.iter_mut().find(|row| row.app.key == app.key) {
                Some(row) => {
                    row.app = (*app).clone();
                    if reduced {
                        row.at.jump(place);
                    } else {
                        moving |= row.at.toward(place, now, rise, rise);
                    }
                    moving |= row.seen.toward(1.0, now, rise, fall);
                    moving |= row.muted.toward(if app.muted { 1.0 } else { 0.0 }, now, super::motion::HOVER_IN, super::motion::HOVER_OUT);
                }
                None => {
                    let mut seen = Transition::settled(if first { 1.0 } else { 0.0 });
                    moving |= seen.toward(1.0, now, rise, fall);
                    self.rows.push(Row { app: (*app).clone(), at: Transition::settled(place), seen, muted: Transition::settled(if app.muted { 1.0 } else { 0.0 }) });
                }
            }
        }
        self.rows.retain(|row| apps.iter().any(|app| app.key == row.app.key) || row.seen.value(now) > 0.0);
        if self.rows.is_empty() {
            let said = match (mixer.read, unread) {
                (true, _) => lang.pick("暂无应用播放声音", "No apps are playing sound"),
                (false, false) => lang.pick("正在读取", "Reading"),
                (false, true) => lang.pick("无法读取", "Cannot be read"),
            };
            frame.text(said, theme.small, theme.text3, SIDE, frame.line_top(theme.small, y + MEDIA_GAP + MEDIA_ROW / 2.0), inner, Align::Start);
        }
        let ink = theme.ink("time").trace;
        let said_width = frame.measure("100%", theme.small);
        let mute_x = SIDE + inner - MEDIA_ROW;
        let plot_left = SIDE + LABEL + LABEL_GAP;
        let track = (mute_x - 6.0 - said_width - LABEL_GAP - knob_reach(theme) - plot_left).max(0.0);
        let mut waiting = false;
        // (How loud each sounds, followed: up at once, down slower. Stepped by the time since it was last drawn.)
        let since = self.metered.map_or(0.0, |was| now.saturating_duration_since(was).as_secs_f32());
        self.metered = Some(now);
        self.meters.retain(|key, _| peaks.contains_key(key));
        for (key, peak) in &peaks {
            let to = peak.clamp(0.0, 1.0);
            let shown = self.meters.entry(key.clone()).or_insert(to);
            let tau = if to > *shown { METER_UP } else { METER_DOWN };
            *shown += (to - *shown) * (1.0 - (-since / tau).exp());
            if (to - *shown).abs() * track >= 0.25 {
                moving = true;
            } else {
                *shown = to;
            }
        }
        let top = y;
        // (Each row's parts pressed as they are drawn over each other, the last drawn first, as rows glide past each
        // other: put in after them all, so.)
        let mut rows_pressed = Vec::new();
        for row in &self.rows {
            let app = &row.app;
            let listed = apps.iter().position(|shown| shown.key == app.key);
            let (seen, muted) = (row.seen.value(now), row.muted.value(now));
            let y = top + row.at.value(now) * APP_ROW;
            if seen < 1.0 {
                frame.fade(seen);
            }
            // (One going is pressed nowhere.)
            let mut own = Vec::new();
            let mut pressed = |hit: (f32, f32, f32, f32, Hit)| {
                if listed.is_some() {
                    own.push(hit);
                }
            };
            let at = listed.unwrap_or_default();
            let (row, middle) = (y + MEDIA_GAP, y + MEDIA_GAP + MEDIA_ROW / 2.0);
            let quiet = !app.sounding && !app.system;
            // Its picture (Windows' own sounds: the volume's mark), greyed where it does not sound now; its name.
            let face = (SIDE, middle - FACE / 2.0);
            let faded = if quiet { 0.6 } else { 1.0 };
            match app.file.as_ref().filter(|_| !app.system) {
                Some(_) => match self.picture(app) {
                    Some(picture) => frame.picture(&picture, face.0, face.1, FACE, FACE, 4.0, faded),
                    None => {
                        waiting = true;
                        frame.icon(Icon::AppWindow, Point { x: face.0 + FACE / 2.0, y: middle }, 13.0, theme.text3);
                    }
                },
                None => frame.icon(if app.system { Icon::Volume } else { Icon::AppWindow }, Point { x: face.0 + FACE / 2.0, y: middle }, 13.0, if quiet { theme.text3 } else { theme.text2 }),
            }
            let name = if app.system { lang.pick("系统声音", "System sounds") } else { app.name.as_str() };
            frame.text(name, theme.small, if quiet { theme.text3 } else { theme.text2 }, SIDE + FACE + FACE_GAP, frame.line_top(theme.small, middle), LABEL - FACE - FACE_GAP, Align::Start);
            // Its track (in the panel's ink for the volume, grey where it is muted or does not sound), and under it how
            // loud it sounds this moment.
            // (Every program's track as it can be moved, as Windows' own mixer draws it: grey only where it is muted, going
            // grey as it is muted.)
            let colour = ink.mix(theme.text3, muted);
            let level_hit = Hit::Level(at as u16);
            let dot = if listed.is_some() { self.dots.of(level_hit) } else { 0.0 };
            slider(frame, theme, colour, plot_left, middle, track, app.level as f32 / 100.0, Some(dot));
            if let Some(peak) = self.meters.get(&app.key).filter(|_| app.sounding && !app.muted) {
                let under = middle + theme.meter_height / 2.0 + 3.0;
                frame.fill_rounded(colour.alpha(0.5), plot_left, under, track * peak, 2.0, 1.0);
            }
            pressed((plot_left, row, track, MEDIA_ROW, level_hit));
            let said = format!("{}%", app.level);
            frame.text(&said, theme.small, theme.text2.mix(theme.text3, muted), mute_x - 6.0 - said_width, frame.line_top(theme.small, middle), said_width, Align::End);
            // Its mute, as the panel's: on a plate under the pointer, or while it is muted (the plate and the mark
            // coming over as it is muted or not).
            let mute = (mute_x, row, MEDIA_ROW, MEDIA_ROW);
            let plate = muted.max(if listed.is_some() { lit(Hit::Mute(at as u16), over(mute)) } else { 0.0 });
            let mark = Point { x: mute_x + MEDIA_ROW / 2.0, y: middle };
            let ink = theme.text2.mix(theme.text, plate);
            frame.zoomed(mark.x, mark.y, if listed.is_some() { press(Hit::Mute(at as u16)) } else { 1.0 }, &mut || {
                if plate > 0.0 {
                    frame.fill_rounded(theme.hover.alpha(plate), mute.0, mute.1, mute.2, mute.3, round(MEDIA_ROW));
                }
                for (icon, shown) in [(Icon::Volume, 1.0 - muted), (Icon::Muted, muted)] {
                    if shown > 0.0 {
                        frame.icon(icon, mark, 15.0, ink.alpha(ink.a * shown));
                    }
                }
            });
            pressed((mute.0, mute.1, mute.2, mute.3, Hit::Mute(at as u16)));
            rows_pressed.push(own);
            if seen < 1.0 {
                frame.unfade();
            }
        }
        for hit in rows_pressed.into_iter().rev().flatten() {
            pressed(hit);
        }
        // (An output's charge going to what was read last too: see `view::eased`.)
        self.moving = moving || super::view::gliding_drawn();
        self.drawn = Some((mixer, sounded(&peaks), devices, control, unread));
        waiting
    }

    /// A press on `hit` at `x` (DIPs) begun: a track held, set to where it is pressed (see `drag`).
    pub fn hold(&mut self, hit: Hit, x: f32, hits: &[(f32, f32, f32, f32, Hit)]) {
        if let Hit::Level(at) = hit {
            self.held = self.order_key(at);
            self.drag(x, hits);
        }
    }

    /// The track held dragged to `x` (DIPs): its program as loud as that is along it.
    pub fn drag(&mut self, x: f32, hits: &[(f32, f32, f32, f32, Hit)]) {
        let Some(key) = self.held.clone() else { return };
        let Some(at) = self.order.iter().position(|of| *of == key) else { return };
        let Some((from, _, track, _, _)) = hits.iter().find(|hit| hit.4 == Hit::Level(at as u16)) else { return };
        let level = if *track > 0.0 { ((x - from) / track).clamp(0.0, 1.0) * 100.0 } else { 0.0 };
        self.set_app(&key, Some(level.round() as u8), None);
    }

    /// Whether a track is held.
    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// The track held let go.
    pub fn let_go(&mut self) {
        self.held = None;
    }

    /// A press on `hit` let go on it: done.
    pub fn pressed(&mut self, hit: Hit) {
        match hit {
            Hit::Output(at) => {
                if let Some(id) = self.outputs_shown.get(at as usize) {
                    match &self.of {
                        None => crate::audio::choose(id),
                        Some(pc) => crate::pcs::sound::choose(pc, id),
                    }
                }
            }
            Hit::Mute(at) => {
                if let Some(key) = self.order_key(at) {
                    let muted = self.heard().mixer.apps.iter().find(|app| app.key == key).is_some_and(|app| app.muted);
                    self.set_app(&key, None, Some(!muted));
                }
            }
            Hit::Level(_) => {}
        }
    }

    /// The wheel turned `turns` notches over `hit`: a program's level moved by it.
    pub fn wheel(&mut self, hit: Hit, turns: f32) {
        let Hit::Level(at) = hit else { return };
        let Some(key) = self.order_key(at) else { return };
        let Some(level) = self.heard().mixer.apps.iter().find(|app| app.key == key).map(|app| app.level) else { return };
        let level = (level as f32 + turns * WHEEL_STEP).round().clamp(0.0, 100.0) as u8;
        self.set_app(&key, Some(level), None);
    }

    /// The program shown at `at`, by its key.
    fn order_key(&self, at: u16) -> Option<String> {
        self.shown.get(at as usize).cloned()
    }
}

/// How loud each program sounds, to the hundredth (as it is drawn: what changes it, it is drawn again for).
fn sounded(peaks: &HashMap<String, f32>) -> Vec<(String, u8)> {
    let mut sounded: Vec<(String, u8)> = peaks.iter().map(|(key, peak)| (key.clone(), (peak.clamp(0.0, 1.0) * 100.0).round() as u8)).collect();
    sounded.sort();
    sounded
}

/// What the plate was last drawn from: what is read, how loud each program sounded, the wireless devices' charges,
/// whether it may be set, whether it could not be read.
type Drawn = (Mixer, Vec<(String, u8)>, Vec<crate::reading::DeviceSample>, bool, bool);

/// What an output is drawn as.
pub fn icon_of(form: Form) -> Icon {
    match form {
        Form::Speakers => Icon::Speaker,
        Form::Headphones => Icon::Headphones,
        Form::Headset => Icon::Headset,
        Form::Handset => Icon::Smartphone,
        Form::Screen => Icon::Monitor,
        Form::Line => Icon::AudioOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page is kept up on itself, on what it opened from and on the gap between their facing edges as far along them
    /// as both reach, nothing past them: a list over the name it opened from and wider than it (the pointer beside the
    /// name, under the list, kept it up, owner 2026-12-04), one under it, a page beside it each way, narrower than it.
    #[test]
    fn a_page_is_kept_on_the_gap_to_what_it_opened_from_alone() {
        use windows::Win32::Foundation::{POINT, RECT};
        let kept = |page: RECT, about: RECT, at: (i32, i32)| between(POINT { x: at.0, y: at.1 }, page, about);
        let name = RECT { left: 100, top: 380, right: 260, bottom: 410 };
        // (Over it, 4 px apart: the strip beside the name under the list is not the way.)
        let over = RECT { left: 100, top: 100, right: 400, bottom: 376 };
        for (at, want) in [((200, 250), true), ((150, 395), true), ((180, 378), true), ((259, 378), true), ((260, 378), false), ((260, 395), false), ((270, 395), false), ((299, 395), false), ((320, 378), false), ((99, 378), false), ((200, 410), false)] {
            assert_eq!(kept(over, name, at), want, "over {at:?}");
        }
        // (Under it, 4 px apart.)
        let under = RECT { left: 60, top: 414, right: 200, bottom: 600 };
        for (at, want) in [((150, 412), true), ((100, 412), true), ((90, 412), false), ((210, 412), false), ((70, 500), true), ((250, 500), false)] {
            assert_eq!(kept(under, name, at), want, "under {at:?}");
        }
        // (Beside it, right and left, taller and shorter than it.)
        let ring = RECT { left: 10, top: 300, right: 74, bottom: 380 };
        let right = RECT { left: 92, top: 100, right: 512, bottom: 560 };
        for (at, want) in [((80, 340), true), ((80, 299), false), ((80, 380), false), ((40, 280), false), ((40, 400), false), ((300, 120), true)] {
            assert_eq!(kept(right, ring, at), want, "right {at:?}");
        }
        let left = RECT { left: -200, top: 320, right: 0, bottom: 360 };
        for (at, want) in [((5, 330), true), ((5, 310), false), ((5, 365), false), ((-100, 340), true)] {
            assert_eq!(kept(left, ring, at), want, "left {at:?}");
        }
        // (Off both its sides, a card slid along past the dock's buttons: the way to its nearest corner, over the rest
        // of the dock, and nothing past the ring away from it.)
        let (ring, card) = (RECT { left: 3328, top: 300, right: 3392, bottom: 380 }, RECT { left: 2784, top: 436, right: 3284, bottom: 736 });
        for (at, want) in [((3310, 400), true), ((3350, 430), true), ((3284, 436), true), ((3283, 436), true), ((3400, 400), false), ((3350, 290), false), ((3310, 740), false)] {
            assert_eq!(kept(card, ring, at), want, "corner {at:?}");
        }
    }

    /// An event's card below a panel at the top of the screen, its row the first: the gap straight down to the card
    /// crosses the rows under it. On one of those, it keeps the card only as the pointer heads on down toward it, not
    /// where it stops there (that row's card opens then), and the card's own row so too where another event came under
    /// the pointer as the list moved. On the card itself, as long as it stays.
    #[test]
    fn another_row_on_the_way_keeps_the_card_only_as_the_pointer_heads_on() {
        use windows::Win32::Foundation::{POINT, RECT};
        let row = RECT { left: 40, top: 100, right: 360, bottom: 144 };
        let card = RECT { left: 40, top: 420, right: 360, bottom: 700 };
        let t0 = Instant::now();
        let ms = |ms: u64| t0 + Duration::from_millis(ms);
        let p = |x: i32, y: i32| POINT { x, y };
        let mut way = Way::default();
        assert!(way.keeps(p(200, 130), card, row, ms(0)));
        // (Resting on the gap, it holds, as ever, where nothing else is under the pointer.)
        assert!(way.keeps(p(200, 160), card, row, ms(10) + Way::STOP));
        let mut way = Way::default();
        assert!(way.keeps(p(200, 130), card, row, ms(0)));
        assert!(way.passes(p(200, 170), card, row, ms(16)));
        assert!(way.passes(p(200, 200), card, row, ms(32)));
        assert!(!way.passes(p(200, 200), card, row, ms(32) + Way::STOP));
        // (The card's own row, another event in its place.)
        let mut way = Way::default();
        assert!(way.keeps(p(200, 130), card, row, ms(0)));
        assert!(!way.passes(p(200, 130), card, row, ms(0) + Way::STOP));
        // (On the card: kept.)
        assert!(way.passes(p(200, 500), card, row, ms(0) + Way::STOP * 3));
    }

    /// An event's card beside the row it opened from, the pointer gone from the row toward the card's lower part over
    /// the rows under it: kept on its way as it comes nearer the card, a hand's wavering aside; not where it stops a
    /// moment on the way or goes along beside the card, turns back, goes past the card, or came from elsewhere than
    /// the row.
    #[test]
    fn the_pointer_keeps_a_page_as_it_heads_for_it() {
        use windows::Win32::Foundation::{POINT, RECT};
        let row = RECT { left: 40, top: 100, right: 360, bottom: 144 };
        let card = RECT { left: 370, top: 80, right: 670, bottom: 400 };
        let t0 = Instant::now();
        let ms = |ms: u64| t0 + Duration::from_millis(ms);
        let p = |x: i32, y: i32| POINT { x, y };
        let walk = |steps: &[(i32, i32)]| {
            let mut way = Way::default();
            steps.iter().enumerate().map(|(step, at)| way.keeps(p(at.0, at.1), card, row, ms(16 * step as u64))).collect::<Vec<bool>>()
        };
        // On its way down across the rows under its own, into the card: kept all the way.
        assert_eq!(walk(&[(200, 130), (230, 165), (260, 200), (300, 250), (340, 300), (380, 340)]), [true; 6]);
        // A hand wavering a little off its line (Codex's sample, 2026-12-04): kept still.
        assert_eq!(walk(&[(200, 130), (220, 160), (230, 177), (240, 190), (250, 205)]), [true; 5]);
        // Turned back, gone below the card's bottom, or straight down the panel: not on its way.
        assert_eq!(walk(&[(200, 130), (240, 180), (220, 170)]), [true, true, false]);
        assert_eq!(walk(&[(300, 140), (330, 420)]), [true, false]);
        assert_eq!(walk(&[(200, 130), (200, 200)]), [true, false]);
        // Just past the card's bottom from on it, to and fro along it: not on its way.
        assert_eq!(walk(&[(500, 399), (500, 400), (510, 400)]), [true, false, false]);
        // Come from elsewhere than the row, the same spot is not on its way.
        assert_eq!(walk(&[(260, 240)]), [false]);
        // Stopped on the way: kept a moment, then not, and not again as it goes on from there.
        let mut way = Way::default();
        assert!(way.keeps(p(200, 130), card, row, ms(0)));
        assert!(way.keeps(p(240, 180), card, row, ms(30)));
        assert!(way.keeps(p(240, 180), card, row, ms(30) + Way::STOP - Duration::from_millis(1)));
        assert!(!way.keeps(p(240, 180), card, row, ms(30) + Way::STOP));
        assert!(!way.keeps(p(280, 230), card, row, ms(60) + Way::STOP));
        // Going along beside the way, no nearer the card, for as long: the same.
        let mut way = Way::default();
        assert!(way.keeps(p(200, 130), card, row, ms(0)));
        assert!(way.keeps(p(240, 180), card, row, ms(16)));
        for step in 1..6 {
            assert!(way.keeps(p(240, 180 - step % 2), card, row, ms(16 + 60 * step as u64)));
        }
        assert!(!way.keeps(p(240, 180), card, row, ms(16) + Way::STOP));
        // A card slid along past the dock's buttons, off both sides of its ring: the box between them is the way, kept
        // as the pointer heads on over it, not where it stops there (Codex, 2026-12-04: it stayed up for good, and the
        // next ring under the pointer was never lit).
        let (ring, slid) = (RECT { left: 3328, top: 300, right: 3392, bottom: 380 }, RECT { left: 2784, top: 436, right: 3284, bottom: 736 });
        let mut way = Way::default();
        assert!(way.keeps(p(3360, 340), slid, ring, ms(0)));
        assert!(way.keeps(p(3350, 430), slid, ring, ms(16)));
        assert!(way.keeps(p(3350, 430), slid, ring, ms(16) + Way::STOP - Duration::from_millis(1)));
        assert!(!way.keeps(p(3350, 430), slid, ring, ms(16) + Way::STOP));
        assert!(!Way::default().keeps(p(3350, 430), slid, ring, ms(0)));
        // Rested long on the row first, it is still followed from where it leaves it.
        let mut way = Way::default();
        assert!(way.keeps(p(200, 130), card, row, ms(0)));
        assert!(way.keeps(p(200, 130), card, row, ms(5000)));
        assert!(way.keeps(p(240, 180), card, row, ms(5030)));
    }

    /// The page opens once the pointer has rested on the output's name, and not as it only passes; it stays while the
    /// pointer is on the name, on the page or on its way between, and closes once it has been off them a moment (back
    /// within that, it stays). Pressed, the name opens or closes it at once, and resting there then opens it no more
    /// till the pointer has left the name.
    #[test]
    fn the_page_opens_as_the_name_is_rested_on_and_closes_as_it_is_left() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut rest = Rest::default();
        // (Passing over it.)
        assert_eq!(rest.follow(true, false, false, at(0)), Act::Wait(at(0) + REST));
        assert_eq!(rest.follow(false, false, false, at(100)), Act::Nothing);
        assert_eq!(rest.follow(true, false, false, at(200)), Act::Wait(at(200) + REST));
        // (Rested on.)
        assert_eq!(rest.follow(true, false, false, at(200) + REST), Act::Open);
        // (Off the name, on its way and on the page: kept; off them all a while: closed, unless it came back.)
        assert_eq!(rest.follow(false, true, true, at(600)), Act::Nothing);
        assert_eq!(rest.follow(false, false, true, at(700)), Act::Wait(at(700) + LEAVE));
        assert_eq!(rest.follow(false, true, true, at(800)), Act::Nothing);
        assert_eq!(rest.follow(false, false, true, at(900)), Act::Wait(at(900) + LEAVE));
        assert_eq!(rest.follow(false, false, true, at(900) + LEAVE), Act::Close);
        // (Pressed to close as it rests there: not opened again by resting, till it has left and rested again.)
        let mut rest = Rest::default();
        rest.pressed();
        assert_eq!(rest.follow(true, false, false, at(0)), Act::Nothing);
        assert_eq!(rest.follow(true, false, false, at(1000)), Act::Nothing);
        assert_eq!(rest.follow(false, false, false, at(1100)), Act::Nothing);
        assert_eq!(rest.follow(true, false, false, at(1200)), Act::Wait(at(1200) + REST));
        assert_eq!(rest.follow(true, false, false, at(1200) + REST), Act::Open);
    }
    use crate::audio::App;

    fn app(key: &str, sounding: bool, system: bool) -> App {
        App { key: key.into(), name: key.into(), file: None, level: 50, muted: false, sounding, system }
    }

    #[test]
    fn what_sounds_comes_first_and_stays_in_place() {
        let mut sound = Sound::default();
        let mut mixer = Mixer { outputs: Vec::new(), current: Some("out".into()), apps: vec![app("a", false, false), app(crate::audio::SYSTEM, false, true), app("b", true, false)], read: true };
        let keys = |apps: Vec<&App>| apps.iter().map(|app| app.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(sound.ordered(&mixer)), ["b", "a", "system"]);
        // (One stops sounding, another starts: nothing moves.)
        mixer.apps = vec![app("a", true, false), app(crate::audio::SYSTEM, false, true), app("b", false, false)];
        assert_eq!(keys(sound.ordered(&mixer)), ["b", "a", "system"]);
        // (One come since: after them, before Windows' own sounds.)
        mixer.apps.push(app("c", true, false));
        assert_eq!(keys(sound.ordered(&mixer)), ["b", "a", "c", "system"]);
        // (One gone: not shown, and each row after it stands for its own program still, not the one before it.)
        mixer.apps.retain(|app| app.key != "a");
        assert_eq!(keys(sound.ordered(&mixer)), ["b", "c", "system"]);
        assert_eq!([0, 1, 2, 3].map(|at| sound.order_key(at)), [Some("b".into()), Some("c".into()), Some("system".into()), None]);
        // (Another output: begun again.)
        mixer.current = Some("other".into());
        mixer.apps = vec![app("c", false, false), app("d", true, false)];
        assert_eq!(keys(sound.ordered(&mixer)), ["d", "c"]);
    }

    /// A press on an output is done on the output drawn there, though one before it is gone since.
    #[test]
    fn an_output_pressed_is_the_one_drawn_there() {
        let output = |id: &str| crate::audio::Output { id: id.into(), name: id.into(), via: crate::audio::Via::Usb, form: crate::audio::Form::Speakers, container: None };
        let mut sound = Sound::default();
        let mut mixer = Mixer { outputs: vec![output("A"), output("B"), output("C")], current: Some("A".into()), apps: Vec::new(), read: true };
        sound.ordered(&mixer);
        mixer.outputs.remove(0);
        assert_eq!(sound.outputs_shown.get(1).map(String::as_str), Some("B"));
    }

    /// Another PC's page shows its outputs and programs, and offers them to be pressed (an output, a program's track,
    /// its mute) only where that PC lets this one control it: else nothing on it is pressed.
    #[test]
    fn another_pc_s_page_is_pressed_only_where_it_may_be_set() {
        let _device = super::super::gfx::held().unwrap();
        let gfx = super::super::gfx::Gfx::new().expect("graphics");
        let output = |id: &str| crate::audio::Output { id: id.into(), name: id.into(), via: crate::audio::Via::Usb, form: crate::audio::Form::Speakers, container: None };
        let mixer = Mixer { outputs: vec![output("A"), output("B")], current: Some("A".into()), apps: vec![app("a", true, false), app(crate::audio::SYSTEM, false, true)], read: true };
        let theme = Theme::new(Skin::Glass, false);
        for control in [true, false] {
            let pc = format!("{:064X}", control as u8 + 0x5D);
            crate::pcs::sound::pretend(&pc, crate::pcs::sound::Heard { mixer: mixer.clone(), control, ..Default::default() });
            let mut sound = Sound::of(Some(pc));
            let mut hits = Vec::new();
            gfx.draw_offscreen((WIDTH as u32, height_of(&mixer) as u32), 1.0, |frame| {
                sound.paint(frame, &theme, Lang::Zh, WIDTH, Some((40.0, 40.0)), (&|_, over| if over { 1.0 } else { 0.0 }, &|_| 1.0), theme.text, &mut hits);
            })
            .unwrap();
            let pressed: Vec<Hit> = hits.iter().map(|hit| hit.4).collect();
            // (The programs' rows the last drawn first: see `Sound::paint`.)
            let all = [Hit::Output(0), Hit::Output(1), Hit::Level(1), Hit::Mute(1), Hit::Level(0), Hit::Mute(0)];
            assert_eq!(pressed, if control { all.to_vec() } else { Vec::new() }, "control {control}");
            assert_eq!(sound.heard().mixer, mixer);
        }
    }

    /// A program no longer listed goes from where it was, pressed nowhere meanwhile, the rows after it gliding up: the
    /// rows' places pressed are those listed now.
    #[test]
    fn a_program_gone_fades_from_its_row_as_the_rest_glide_up() {
        let _device = super::super::gfx::held().unwrap();
        let gfx = super::super::gfx::Gfx::new().expect("graphics");
        let output = crate::audio::Output { id: "A".into(), name: "A".into(), via: crate::audio::Via::Usb, form: crate::audio::Form::Speakers, container: None };
        let listing = |keys: &[&str]| Mixer { outputs: vec![output.clone()], current: Some("A".into()), apps: keys.iter().map(|key| app(key, true, false)).collect(), read: true };
        let theme = Theme::new(Skin::Glass, false);
        let pc = format!("{:064X}", 0x7Au8);
        let mut sound = Sound::of(Some(pc.clone()));
        let mut drawn = |sound: &mut Sound, mixer: &Mixer| {
            crate::pcs::sound::pretend(&pc, crate::pcs::sound::Heard { mixer: mixer.clone(), control: true, ..Default::default() });
            let mut hits = Vec::new();
            gfx.draw_offscreen((WIDTH as u32, height(1, 3) as u32), 1.0, |frame| {
                sound.paint(frame, &theme, Lang::Zh, WIDTH, None, (&|_, over| if over { 1.0 } else { 0.0 }, &|_| 1.0), theme.text, &mut hits);
            })
            .unwrap();
            hits
        };
        drawn(&mut sound, &listing(&["a", "b", "c"]));
        assert!(!sound.moving(), "the first drawn is in place at once");
        let hits = drawn(&mut sound, &listing(&["a", "c"]));
        assert_eq!(sound.rows.len(), 3, "the one gone still drawn as it goes");
        assert!(sound.moving());
        let levels: Vec<Hit> = hits.iter().map(|hit| hit.4).filter(|hit| matches!(hit, Hit::Level(_))).collect();
        assert_eq!(levels, [Hit::Level(1), Hit::Level(0)]);
        let c = sound.rows.iter().find(|row| row.app.key == "c").unwrap();
        assert_eq!(c.at.target(), 1.0);
    }

    #[test]
    fn it_is_as_tall_as_what_it_lists() {
        assert_eq!(height(2, 3) - height(1, 3), OUTPUT_ROW);
        assert_eq!(height(2, 3) - height(2, 2), APP_ROW);
        // (None listed: a line saying so in a program's room.)
        assert_eq!(height(2, 0), height(2, 1));
    }
}
