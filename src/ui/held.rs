//! The card of a file in use: the programs holding it open (see `holders`), each with a button that asks it to quit
//! ("关闭程序", as its own close button does), and, where it has not in 5 seconds, ends it ("结束进程", what it had not
//! saved lost). A handle in another process is never closed from here. Its rows go as the programs let go of the file,
//! looked at again every second; with none left it says so.
//!
//! Opened three ways: by itself beside File Explorer's "文件正在使用" dialog (see `watch`), the file found as the dialog
//! names it in the folders open; from a file dropped on "查看占用" in the workbench, beside the drop; and from a file's
//! menu (the station's, search's, Disk Organizer's), beside what it was opened from. A plate in the skin the panel is,
//! that never takes the keyboard, on a thread of its own: up till a press elsewhere (while no program asked is still
//! being waited on), or, beside the dialog, as long as the dialog is.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowRect, IsWindow, IsWindowVisible, KillTimer, PostThreadMessageW, SetTimer, TranslateMessage, IDC_ARROW, IDC_HAND, MSG, WM_APP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_TIMER,
};

use super::appear::{Appear, Toward};
use super::canvas::{fitted, fitted_middle, Align, Canvas, Font};
use super::menu::{self, Look};
use super::text::Lang;
use super::theme::{Skin, Theme};
use crate::holders::{Holder, Kind, NotEnded};

/// Its measures (DIPs): its width, the room in from its edge, its title's line and the one under it, a program's row,
/// the program's picture, a button's height, and the gap between it and what it is beside.
const WIDTH: f32 = 380.0;
const PAD: f32 = 16.0;
const TITLE: f32 = 20.0;
const UNDER: f32 = 18.0;
const ROW: f32 = 48.0;
const PICTURE: f32 = 22.0;
const BUTTON: f32 = 28.0;
const BESIDE: f32 = 12.0;
/// The line saying the dialog may be answered now, under the rest.
const OK_LINE: f32 = 22.0;

/// How long a program asked to quit is waited on before it may be ended.
const WAITED: Duration = Duration::from_secs(5);
/// How often the programs holding it are looked at again.
const LOOKED_EVERY: Duration = Duration::from_secs(1);
/// How long a row takes to go.
const GOING: Duration = Duration::from_millis(300);
/// How often it looks at the pointer, the dialog, and what moves on it.
const TICK_MS: u32 = 16;

/// A message to its thread: a card asked for (see `ASKS`), what holds its file read again (see `READ`).
const ASKED: u32 = WM_APP + 71;
const READ: u32 = WM_APP + 72;
const DIALOG_FOUND: u32 = WM_APP + 73;

/// What it is opened beside: File Explorer's dialog (gone with it), or what it was opened from (screen px).
#[derive(Clone, Copy, Debug)]
pub enum Beside {
    Dialog(isize),
    Rect(RECT),
}

impl Beside {
    /// Beside the window `hwnd`, level with the pointer.
    pub fn at_pointer_beside(hwnd: HWND) -> Beside {
        let at = crate::mouse::cursor_position().unwrap_or_default();
        let mut around = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut around) }.is_ok() {
            return Beside::Rect(RECT { top: at.y, bottom: at.y + 1, ..around });
        }
        Beside::Rect(RECT { left: at.x, top: at.y, right: at.x + 1, bottom: at.y + 1 })
    }
}

/// `file`'s card, beside `beside`: any up before put away.
pub fn show(file: PathBuf, beside: Beside) {
    let Some(thread) = thread() else { return };
    ASKS.lock().unwrap().push((file, beside));
    let _ = unsafe { PostThreadMessageW(thread, ASKED, WPARAM(0), LPARAM(0)) };
}

/// The cards asked for, last last.
static ASKS: Mutex<Vec<(PathBuf, Beside)>> = Mutex::new(Vec::new());
/// What was read of who holds a file: the card's reading it was (see `Card::reading`), and who.
static READ_OUT: Mutex<Option<(u64, Vec<Holder>)>> = Mutex::new(None);
/// A dialog's file found (see `watch`): the dialog, the file.
static FOUND: Mutex<Option<(isize, PathBuf)>> = Mutex::new(None);

/// Its thread, started the first time asked (and File Explorer's dialogs watched from then on).
fn thread() -> Option<u32> {
    static THREAD: OnceLock<Option<u32>> = OnceLock::new();
    *THREAD.get_or_init(|| {
        let (sender, made) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("glance: file in use".into()).spawn(move || run(sender)).ok()?;
        made.recv().ok()
    })
}

/// Its thread started, as Glance starts: File Explorer's dialogs watched from then.
pub fn start() {
    let _ = thread();
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

fn run(made: Sender<u32>) {
    let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
    let _ = made.send(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() });
    let _watching = watch::start();
    let mut timer = 0usize;
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        match msg.message {
            ASKED if msg.hwnd.is_invalid() => {
                let asked = ASKS.lock().unwrap().pop();
                ASKS.lock().unwrap().clear();
                if let Some((file, beside)) = asked {
                    open(file, beside);
                }
            }
            DIALOG_FOUND if msg.hwnd.is_invalid() => {
                if let Some((dialog, file)) = FOUND.lock().unwrap().take() {
                    // (Still up, and no card beside it already.)
                    let shown = CARD.with_borrow(|card| card.as_ref().is_some_and(|card| matches!(card.beside, Beside::Dialog(of) if of == dialog)));
                    if !shown && unsafe { IsWindowVisible(HWND(dialog as *mut _)) }.as_bool() {
                        open(file, Beside::Dialog(dialog));
                    }
                }
            }
            READ if msg.hwnd.is_invalid() => {
                let read = READ_OUT.lock().unwrap().take();
                if let Some((reading, holders)) = read {
                    with(|card| card.read(reading, holders));
                }
            }
            WM_TIMER if msg.hwnd.is_invalid() => {
                if !tick() {
                    let _ = unsafe { KillTimer(None, timer) };
                    timer = 0;
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP if CARD.with_borrow(|card| card.as_ref().is_some_and(|card| card.window.hwnd == msg.hwnd)) => {
                let (x, y) = ((msg.lParam.0 & 0xFFFF) as i16 as f32, ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as f32);
                with(|card| card.pointer(msg.message, (x, y)));
            }
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
        if timer == 0 && CARD.with_borrow(Option::is_some) {
            timer = unsafe { SetTimer(None, 0, TICK_MS, None) };
        }
    }
}

fn with<R>(act: impl FnOnce(&mut Card) -> R) -> Option<R> {
    CARD.with_borrow_mut(|card| card.as_mut().map(act))
}

fn open(file: PathBuf, beside: Beside) {
    close();
    let Some(card) = Card::new(file, beside) else { return };
    CARD.with_borrow_mut(|slot| *slot = Some(card));
    with(|card| {
        card.read_again();
        card.draw();
        card.window.show();
        crate::widget::own_window_changed(card.rect);
    });
}

fn close() {
    if let Some(card) = CARD.with_borrow_mut(Option::take) {
        let rect = card.rect;
        card.window.destroy();
        crate::widget::own_window_changed(rect);
    }
}

/// It kept up to date as time passes: whether it is still up.
fn tick() -> bool {
    let up = with(|card| card.tick()).unwrap_or(false);
    if !up {
        close();
    }
    up
}

/// The look the panel has now, and its language.
fn look_now() -> (Look, Lang) {
    let settings = crate::app().settings.lock().unwrap();
    let pref = serde_json::from_value(settings.view["theme"].clone()).unwrap_or_default();
    (Look::of(Skin::named(&settings.skin), super::theme::is_dark(pref, None)), crate::update::language_in(&settings.view))
}

/// Where a program's row stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    /// Its button says what a press does first.
    Idle,
    /// Asked to quit, at that moment: waited on.
    Asked(Instant),
    /// Not gone in time (or with no window to ask): ended by a press.
    End { windowless: bool },
    /// Windows would not let it be ended.
    Refused,
    /// File Explorer asked, its windows closed, and it holds the file still.
    StillOpen,
}

struct Row {
    holder: Holder,
    state: State,
    /// Since when it goes, where its program let go of the file.
    going: Option<Instant>,
}

impl Row {
    /// How much of its height it has, going.
    fn shown(&self, now: Instant) -> f32 {
        self.going.map_or(1.0, |since| 1.0 - super::morph::ease(now.duration_since(since).as_secs_f32() / GOING.as_secs_f32()))
    }

    fn gone(&self, now: Instant) -> bool {
        self.going.is_some_and(|since| now.duration_since(since) >= GOING)
    }
}

/// Where a press does something: a row's button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Spot(usize);

struct Card {
    gfx: Rc<super::gfx::Gfx>,
    window: super::window::Window,
    surface: Option<menu::Drawn>,
    words: super::gfx::Layer,
    drawn: u64,
    look: Look,
    theme: Theme,
    lang: Lang,
    scale: f32,
    room: f32,
    rect: RECT,
    work: RECT,
    toward: Toward,
    beside: Beside,
    file: PathBuf,
    rows: Vec<Row>,
    /// Whether what holds it was read yet.
    read_once: bool,
    over: Option<Spot>,
    pressed: Option<Spot>,
    shown: Instant,
    /// Its reading of who holds the file now (none: none going), the last asked, when it was last asked.
    reading: Option<u64>,
    readings: u64,
    read_at: Instant,
    /// The spots drawn last, (DIPs from the plate's corner).
    spots: Vec<(f32, f32, f32, f32, Spot)>,
    /// What it showed when last drawn (redrawn only as that changes).
    shows: u64,
    _showing: super::life::Showing,
}

impl Card {
    fn new(file: PathBuf, beside: Beside) -> Option<Card> {
        let around = match beside {
            Beside::Dialog(dialog) => {
                let mut rect = RECT::default();
                unsafe { GetWindowRect(HWND(dialog as *mut _), &mut rect) }.ok()?;
                rect
            }
            Beside::Rect(rect) => rect,
        };
        let contact = crate::mouse::monitor_at(POINT { x: (around.left + around.right) / 2, y: (around.top + around.bottom) / 2 })?;
        let gfx = super::gfx::for_area(contact.monitor).ok()?;
        let showing = super::life::Showing::of(&gfx);
        let window = super::window::Window::new().ok()?;
        let (look, lang) = look_now();
        let surface = match menu::Drawn::new(&gfx, window.hwnd, look) {
            Ok(surface) => surface,
            Err(error) => {
                window.destroy();
                super::gfx::failed("file in use", &gfx, Some(&error));
                return None;
            }
        };
        let room = surface.room(look);
        let theme = Theme::new(look.skin.unwrap_or(Skin::Fluent), look.dark);
        let mut card = Card {
            gfx,
            window,
            surface: Some(surface),
            words: super::gfx::Layer::default(),
            drawn: 0,
            look,
            theme,
            lang,
            scale: look.px(contact.scale),
            room,
            rect: RECT::default(),
            work: contact.work,
            toward: Toward::Left,
            beside,
            file,
            rows: Vec::new(),
            read_once: false,
            over: None,
            pressed: None,
            shown: Instant::now(),
            reading: None,
            readings: 0,
            read_at: Instant::now(),
            spots: Vec::new(),
            shows: 0,
            _showing: showing,
        };
        card.place(around);
        Some(card)
    }

    /// Its plate's height now (DIPs).
    fn tall(&self, now: Instant) -> f32 {
        let rows: f32 = self.rows.iter().map(|row| row.shown(now) * ROW).sum();
        let ok = if self.answered() { OK_LINE } else { 0.0 };
        PAD + TITLE + UNDER + 8.0 + rows + ok + PAD - if self.rows.is_empty() { 8.0 } else { 0.0 }
    }

    /// Whether the dialog it is beside may be answered now: none holds the file.
    fn answered(&self) -> bool {
        matches!(self.beside, Beside::Dialog(_)) && self.read_once && self.rows.iter().all(|row| row.going.is_some())
    }

    /// Placed beside `around` (screen px): on its right where there is room on its screen, else on its left, else under
    /// it; its top level with `around`'s.
    fn place(&mut self, around: RECT) {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (w, h) = (px(WIDTH + 2.0 * self.room), px(self.tall(Instant::now()) + 2.0 * self.room));
        let (work, room) = (self.work, px(self.room));
        let right = around.right + px(BESIDE) - room;
        let left = around.left - px(BESIDE) - w + room;
        let (x, y, toward) = if right + w - room <= work.right {
            (right, around.top - room, Toward::Left)
        } else if left + room >= work.left {
            (left, around.top - room, Toward::Right)
        } else {
            (around.left - room, around.bottom + px(BESIDE) - room, Toward::Up)
        };
        let x = x.clamp(work.left - room, (work.right - w + room).max(work.left - room));
        let y = y.clamp(work.top - room, (work.bottom - h + room).max(work.top - room));
        self.toward = toward;
        self.rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
    }

    /// Who holds its file looked at again, off this thread.
    fn read_again(&mut self) {
        if self.reading.is_some() {
            return;
        }
        self.readings += 1;
        let (reading, file, thread) = (self.readings, self.file.clone(), unsafe { windows::Win32::System::Threading::GetCurrentThreadId() });
        self.reading = Some(reading);
        self.read_at = Instant::now();
        let _ = std::thread::Builder::new().name("glance: file in use reading".into()).spawn(move || {
            let holders = crate::holders::holding(&[file.as_path()]);
            *READ_OUT.lock().unwrap() = Some((reading, holders));
            let _ = unsafe { PostThreadMessageW(thread, READ, WPARAM(0), LPARAM(0)) };
        });
    }

    /// Who holds it, as just read: rows for those come, rows going for those gone.
    fn read(&mut self, reading: u64, holders: Vec<Holder>) {
        if self.reading != Some(reading) {
            return;
        }
        self.reading = None;
        let now = Instant::now();
        self.read_once = true;
        for row in &mut self.rows {
            if row.going.is_none() && !holders.iter().any(|holder| holder.pid == row.holder.pid && holder.started == row.holder.started) {
                row.going = Some(now);
            }
        }
        for holder in holders {
            if !self.rows.iter().any(|row| row.going.is_none() && row.holder.pid == holder.pid && row.holder.started == holder.started) {
                self.rows.push(Row { holder, state: State::Idle, going: None });
            }
        }
    }

    /// It kept up to date: the dialog it is beside, a press elsewhere, the pointer, the programs waited on, the rows
    /// going. Whether it is still up.
    fn tick(&mut self) -> bool {
        let now = Instant::now();
        match self.beside {
            Beside::Dialog(dialog) => {
                let dialog = HWND(dialog as *mut _);
                if !unsafe { IsWindow(Some(dialog)) }.as_bool() || !unsafe { IsWindowVisible(dialog) }.as_bool() {
                    return false;
                }
                // (Moved, it follows.)
                let mut around = RECT::default();
                if unsafe { GetWindowRect(dialog, &mut around) }.is_ok() {
                    let before = self.rect;
                    self.place(around);
                    if self.rect != before {
                        self.window.place(self.rect);
                    }
                }
            }
            Beside::Rect(_) => {
                // A press elsewhere puts it away, while no program asked is waited on.
                let waiting = self.rows.iter().any(|row| matches!(row.state, State::Asked(_) | State::End { .. }));
                let at = crate::mouse::cursor_position();
                let inside = at.is_some_and(|at| at.x >= self.rect.left && at.x < self.rect.right && at.y >= self.rect.top && at.y < self.rect.bottom);
                if !waiting && !inside && crate::mouse::buttons_held() {
                    return false;
                }
            }
        }
        for row in &mut self.rows {
            if let State::Asked(since) = row.state {
                if now.duration_since(since) >= WAITED && row.going.is_none() {
                    row.state = if row.holder.kind == Kind::Explorer { State::StillOpen } else { State::End { windowless: false } };
                }
            }
        }
        self.rows.retain(|row| !row.gone(now));
        if now.duration_since(self.read_at) >= LOOKED_EVERY {
            self.read_again();
        }
        self.hover();
        self.draw();
        true
    }

    /// The spot under the pointer, lit.
    fn hover(&mut self) {
        let over = crate::mouse::cursor_position().and_then(|at| self.spot_at(((at.x - self.rect.left) as f32, (at.y - self.rect.top) as f32)));
        if over != self.over {
            self.over = over;
            self.window.point(if over.is_some() { IDC_HAND } else { IDC_ARROW });
        }
    }

    /// The spot at `(x, y)` (physical px from its window's corner).
    fn spot_at(&self, (x, y): (f32, f32)) -> Option<Spot> {
        let (x, y) = (x / self.scale - self.room, y / self.scale - self.room);
        self.spots.iter().find(|(sx, sy, w, h, _)| x >= *sx && x < sx + w && y >= *sy && y < sy + h).map(|spot| spot.4).filter(|spot| self.acts(*spot))
    }

    /// Whether a press on `spot` does something now.
    fn acts(&self, spot: Spot) -> bool {
        self.rows.get(spot.0).is_some_and(|row| row.going.is_none() && row.holder.kind.closed_by_press() && !matches!(row.state, State::Asked(_) | State::Refused))
    }

    fn pointer(&mut self, message: u32, at: (f32, f32)) {
        let spot = self.spot_at(at);
        match message {
            WM_LBUTTONDOWN => self.pressed = spot,
            WM_LBUTTONUP => {
                if let Some(spot) = spot.filter(|spot| self.pressed == Some(*spot)) {
                    self.press(spot);
                }
                self.pressed = None;
            }
            _ => {}
        }
        self.hover();
        self.draw();
    }

    /// A row's button pressed: its program asked to quit, or ended.
    fn press(&mut self, Spot(at): Spot) {
        let Some(row) = self.rows.get_mut(at) else { return };
        let now = Instant::now();
        row.state = match row.state {
            State::Idle | State::StillOpen => {
                if crate::holders::ask_to_quit(&row.holder) {
                    State::Asked(now)
                } else {
                    State::End { windowless: true }
                }
            }
            State::End { .. } => match crate::holders::end(&row.holder) {
                Ok(()) | Err(NotEnded::Gone) => {
                    row.going = Some(now);
                    row.state
                }
                Err(NotEnded::Refused) => State::Refused,
            },
            state => state,
        };
        self.read_again();
    }

    /// What it shows now, as one number: drawn again as that changes.
    fn shows_now(&self, now: Instant) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (self.over, self.read_once, self.rows.len()).hash(&mut hasher);
        for row in &self.rows {
            (row.holder.pid, format!("{:?}", row.state), row.going.is_some(), (row.shown(now) * 1000.0) as u32).hash(&mut hasher);
        }
        // (Coming in, and its programs' pictures read as it opens, drawn each tick.)
        let fresh = now.duration_since(self.shown);
        if fresh < Duration::from_millis(1500) {
            (fresh.as_millis() / 16).hash(&mut hasher);
        }
        // (A picture read later comes with the next reading.)
        self.readings.hash(&mut hasher);
        hasher.finish()
    }

    fn draw(&mut self) -> bool {
        let now = Instant::now();
        let shows = self.shows_now(now);
        if shows == self.shows && self.drawn > 0 {
            return true;
        }
        self.shows = shows;
        // (As tall as it is now: placed again, the dialog's or what it was opened from kept where it was.)
        let tall = self.tall(now);
        let height = ((tall + 2.0 * self.room) * self.scale).round() as i32;
        if self.rect.bottom - self.rect.top != height {
            self.rect.bottom = self.rect.top + height;
            if self.rect.bottom > self.work.bottom + (self.room * self.scale) as i32 {
                let up = self.rect.bottom - self.work.bottom - (self.room * self.scale) as i32;
                self.rect.top -= up;
                self.rect.bottom -= up;
            }
            self.window.place(self.rect);
        }
        let size = ((self.rect.right - self.rect.left).max(1) as u32, (self.rect.bottom - self.rect.top).max(1) as u32);
        let Some(mut surface) = self.surface.take() else { return false };
        let mut words = std::mem::take(&mut self.words);
        self.drawn += 1;
        let since = now.duration_since(self.shown);
        let along = match self.toward {
            Toward::Left | Toward::Right => PAD + TITLE / 2.0,
            Toward::Up | Toward::Down => WIDTH / 2.0,
        };
        let appear = Appear::at(Some(since), self.toward, (WIDTH, tall), along);
        let shown = Shown::of(self, now);
        let mut spots = Vec::new();
        let (theme, lang) = (&self.theme, self.lang);
        let drawn = surface.draw(&self.gfx.clone(), size, self.scale, self.look, self.room, (WIDTH, tall), menu::sheet_radius(self.look, true, tall), &mut words, self.drawn, appear, |frame, _| paint_on(frame, theme, &shown, &mut spots), |frame, _| paint_words(frame, theme, lang, &shown));
        (self.surface, self.words) = (Some(surface), words);
        self.spots = spots;
        if let Err(error) = &drawn {
            super::gfx::failed("file in use", &self.gfx, Some(error));
            return false;
        }
        true
    }
}

/// What a card shows, as it is drawn (see `paint_on`, `paint_words`).
struct Shown {
    lang: Lang,
    name: String,
    read: bool,
    answered: bool,
    over: Option<Spot>,
    pressed: Option<Spot>,
    rows: Vec<ShownRow>,
}

struct ShownRow {
    name: String,
    about: String,
    path: Option<String>,
    state: State,
    kind: Kind,
    /// How much of its height it has, and where it starts.
    shown: f32,
    top: f32,
}

impl Shown {
    fn of(card: &Card, now: Instant) -> Shown {
        let mut top = PAD + TITLE + UNDER + 8.0;
        let rows = card
            .rows
            .iter()
            .map(|row| {
                let shown = row.shown(now);
                let at = top;
                top += shown * ROW;
                let name = row.holder.path.as_deref().and_then(|path| Path::new(path).file_stem()).map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_else(|| row.holder.name.clone());
                let about = if row.holder.name.eq_ignore_ascii_case(&name) { row.holder.path.clone().unwrap_or_default() } else { row.holder.name.clone() };
                ShownRow { name, about, path: row.holder.path.clone(), state: row.state, kind: row.holder.kind, shown, top: at }
            })
            .collect();
        let name = card.file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| card.file.display().to_string());
        Shown { lang: card.lang, name, read: card.read_once, answered: card.answered(), over: card.over, pressed: card.pressed, rows }
    }

    fn holding(&self) -> usize {
        self.rows.iter().filter(|row| row.shown >= 1.0).count()
    }
}

/// What a row's button says (none: it has none), and whether it ends the program (drawn as a warning is).
fn button_said(row: &ShownRow, lang: Lang) -> Option<(&'static str, bool)> {
    match (row.kind, row.state) {
        (Kind::Service | Kind::Critical, _) | (_, State::Refused) => None,
        (_, State::Asked(_)) => Some((lang.pick("正在关闭", "Closing"), false)),
        (Kind::Explorer, _) => Some((lang.pick("关闭窗口", "Close windows"), false)),
        (_, State::End { .. }) => Some((lang.pick("结束进程", "End process"), true)),
        _ => Some((lang.pick("关闭程序", "Close program"), false)),
    }
}

/// The line under a row's name.
fn row_said(row: &ShownRow, lang: Lang) -> String {
    match (row.kind, row.state) {
        (Kind::Service, _) => lang.pick("系统服务", "Windows service").into(),
        (Kind::Critical, _) => lang.pick("系统进程", "System process").into(),
        (_, State::Asked(_)) => lang.pick("已请求退出", "Asked to quit").into(),
        (_, State::End { windowless: false }) => lang.pick("5 秒内未退出，结束会丢失未保存的内容", "Did not quit within 5 seconds. Ending it loses unsaved work.").into(),
        (_, State::End { windowless: true }) => lang.pick("没有可以关闭的窗口，结束会丢失未保存的内容", "It has no window to close. Ending it loses unsaved work.").into(),
        (_, State::Refused) => lang.pick("无法结束，它以管理员或其他用户身份运行", "Cannot be ended. It runs as administrator or as another user.").into(),
        (_, State::StillOpen) => lang.pick("文件资源管理器仍在使用此文件", "File Explorer still has the file open").into(),
        (_, State::Idle) => row.about.clone(),
    }
}

/// The line under the title.
fn under_said(shown: &Shown, lang: Lang) -> String {
    match (shown.read, shown.holding(), lang) {
        (false, _, Lang::Zh) => "正在查找".into(),
        (false, _, Lang::En) => "Looking".into(),
        (true, 0, Lang::Zh) => "没有程序在使用此文件".into(),
        (true, 0, Lang::En) => "No program has this file open".into(),
        (true, count, Lang::Zh) => format!("{count} 个程序正在使用此文件"),
        (true, 1, Lang::En) => "1 program has this file open".into(),
        (true, count, Lang::En) => format!("{count} programs have this file open"),
    }
}

fn button_font(theme: &Theme) -> Font {
    Font { size: theme.small.size, ..theme.small }
}

/// A row's button's place (DIPs from the plate's corner), as wide as what it says.
fn button_at(canvas: &dyn Canvas, theme: &Theme, said: &str, top: f32) -> (f32, f32, f32, f32) {
    let wide = canvas.measure(said, button_font(theme)) + 24.0;
    (WIDTH - PAD - wide, top + (ROW - BUTTON) / 2.0, wide, BUTTON)
}

/// What is under its words: the rules between rows, the buttons' grounds.
fn paint_on(frame: &super::gfx::Frame, theme: &Theme, shown: &Shown, spots: &mut Vec<(f32, f32, f32, f32, Spot)>) {
    let canvas: &dyn Canvas = frame;
    for (at, row) in shown.rows.iter().enumerate() {
        if row.shown <= 0.0 {
            continue;
        }
        let faded = row.shown;
        canvas.fill(theme.rule.alpha(faded), PAD, row.top, WIDTH - 2.0 * PAD, 1.0);
        let Some((said, ends)) = button_said(row, shown.lang) else { continue };
        let (x, y, w, h) = button_at(canvas, theme, said, row.top);
        if row.top + ROW * row.shown < y + h {
            continue;
        }
        let spot = Spot(at);
        let waiting = matches!(row.state, State::Asked(_));
        let lit = shown.over == Some(spot) && !waiting;
        let ground = if ends { theme.signal } else { theme.track };
        let ground = if shown.pressed == Some(spot) && lit { ground.alpha(0.7) } else if lit { ground.alpha(0.85) } else { ground };
        let ground = if waiting { ground.alpha(0.5) } else { ground };
        canvas.fill_rounded(ground, x, y, w, h, theme.control_radius.max(5.0));
        if lit && !ends {
            canvas.fill_rounded(theme.hover, x, y, w, h, theme.control_radius.max(5.0));
        }
        spots.push((x, y, w, h, spot));
    }
}

/// Its words: the file's name, how many hold it, each program's row, and, beside a dialog none holds it for now, that
/// it may be answered.
fn paint_words(frame: &super::gfx::Frame, theme: &Theme, lang: Lang, shown: &Shown) {
    let canvas: &dyn Canvas = frame;
    let inner = WIDTH - 2.0 * PAD;
    let title = Font { weight: 600.0, ..theme.body };
    canvas.text(&fitted_middle(canvas, &shown.name, title, inner), title, theme.text, PAD, canvas.line_in(title, PAD, TITLE), inner, Align::Start);
    canvas.text(&under_said(shown, lang), theme.small, theme.text2, PAD, canvas.line_in(theme.small, PAD + TITLE, UNDER), inner, Align::Start);
    for row in &shown.rows {
        if row.shown < 0.5 {
            continue;
        }
        let (top, middle) = (row.top, row.top + ROW / 2.0);
        if let Some(path) = row.path.as_deref() {
            super::view::paint_app(canvas, theme, &row.name, path, PAD, middle - PICTURE / 2.0, PICTURE, false);
        } else {
            canvas.fill_rounded(theme.track, PAD, middle - PICTURE / 2.0, PICTURE, PICTURE, 5.0);
        }
        let left = PAD + PICTURE + 10.0;
        let button = button_said(row, lang);
        let room = inner - PICTURE - 10.0 - button.map_or(0.0, |(said, _)| button_at(canvas, theme, said, top).2 + 10.0);
        canvas.text(&fitted(canvas, &row.name, theme.body, room), theme.body, theme.text, left, middle - 17.0, room, Align::Start);
        let about = row_said(row, lang);
        canvas.text(&fitted_middle(canvas, &about, theme.small, room), theme.small, if matches!(row.state, State::End { .. } | State::Refused) { theme.text2 } else { theme.text3 }, left, middle + 2.0, room, Align::Start);
        if let Some((said, ends)) = button {
            let (x, y, w, h) = button_at(canvas, theme, said, top);
            let ink = if ends { super::view::ink_on(theme.signal) } else { theme.text };
            let ink = if matches!(row.state, State::Asked(_)) { ink.alpha(0.6) } else { ink };
            let font = button_font(theme);
            let wide = canvas.measure(said, font);
            canvas.text(said, font, ink, x + (w - wide) / 2.0, canvas.line_in(font, y, h), wide + 1.0, Align::Start);
        }
    }
    if shown.answered {
        let y = PAD + TITLE + UNDER + 8.0 + shown.rows.iter().map(|row| row.shown * ROW).sum::<f32>() - 8.0;
        canvas.text(lang.pick("可以单击“重试”", "You can select Try Again now"), theme.small, theme.text2, PAD, canvas.line_in(theme.small, y, OK_LINE), inner, Align::Start);
    }
}

#[cfg(test)]
mod pictures {
    use super::*;

    fn row(name: &str, about: &str, state: State, kind: Kind, top: f32) -> ShownRow {
        ShownRow { name: name.into(), about: about.into(), path: None, state, kind, shown: 1.0, top }
    }

    /// The card in each skin, light and dark: two programs holding the file (one asked, one not yet), one that would
    /// not quit and may be ended, a service; and beside a dialog with none left (`cargo test --features studio --lib
    /// -- --ignored held_looks` writes `target/looks/held-<skin>-<light|dark>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn held_looks() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let _device = super::super::gfx::held().unwrap();
        let gfx = super::super::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let first = PAD + TITLE + UNDER + 8.0;
        let now = Instant::now();
        let holding = Shown {
            lang: Lang::Zh,
            name: "季度报告.xlsx".into(),
            read: true,
            answered: false,
            over: Some(Spot(1)),
            pressed: None,
            rows: vec![
                row("EXCEL", "Microsoft Excel", State::Asked(now), Kind::Program, first),
                row("OneDrive", "Microsoft OneDrive", State::Idle, Kind::Program, first + ROW),
                row("Premiere", "Adobe Premiere Pro", State::End { windowless: false }, Kind::Program, first + 2.0 * ROW),
                row("SearchIndexer", "Windows Search", State::Idle, Kind::Service, first + 3.0 * ROW),
            ],
        };
        let none = Shown { answered: true, rows: Vec::new(), over: None, ..Shown { lang: Lang::Zh, name: "季度报告.xlsx".into(), read: true, answered: false, over: None, pressed: None, rows: Vec::new() } };
        let tall = |shown: &Shown| PAD + TITLE + UNDER + 8.0 + shown.rows.len() as f32 * ROW + if shown.answered { OK_LINE } else { 0.0 } + PAD - if shown.rows.is_empty() { 8.0 } else { 0.0 };
        let (px, room) = (1.5f32, menu::SHADOW);
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [false, true] {
                let look = Look::of(skin, dark);
                let theme = Theme::new(skin, dark);
                let (w, h) = (2.0 * (WIDTH + 2.0 * room), tall(&holding) + 2.0 * room);
                let pixels = gfx
                    .draw_offscreen(((w * px) as u32, (h * px) as u32), px, |frame| {
                        frame.fill(if dark { super::super::canvas::Color::hex(0x1C2030, 1.0) } else { super::super::canvas::Color::hex(0xDDE3EC, 1.0) }, 0.0, 0.0, w, h);
                        for (at, shown) in [&holding, &none].into_iter().enumerate() {
                            let height = tall(shown);
                            frame.within(windows_numerics::Matrix3x2::translation(at as f32 * (WIDTH + 2.0 * room), 0.0), |frame| {
                                menu::plain(frame, look, room, (WIDTH, height), menu::sheet_radius(look, false, height), |frame| {
                                    paint_on(frame, &theme, shown, &mut Vec::new());
                                    paint_words(frame, &theme, shown.lang, shown);
                                });
                            });
                        }
                    })
                    .expect("drawn");
                let name = format!("held-{}-{}.png", match skin { Skin::Glass => "glass", Skin::Fluent => "fluent", Skin::Paper => "paper" }, if dark { "dark" } else { "light" });
                crate::studio::save_png(&out.join(name), (w * px) as u32, (h * px) as u32, &pixels).unwrap();
            }
        }
    }
}

/// File Explorer's "文件正在使用" dialog, watched for as Glance runs: shown, the file it names found (see
/// `find_named`), and its card shown beside it while anything holds that file.
mod watch {
    use std::path::{Path, PathBuf};

    use windows::core::Interface;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER};
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK, TreeScope_Descendants};
    use windows::Win32::UI::Shell::{IFolderView, IPersistFolder2, IShellBrowser, IShellWindows, SHGetNameFromIDList, ShellWindows, SIGDN_FILESYSPATH, SID_STopLevelBrowser};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindow, GetWindowTextW, GetWindowThreadProcessId, EVENT_OBJECT_SHOW, GW_OWNER, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS};

    /// The dialog's title, as Windows says it in the languages it is said in here: of a file, of a folder.
    const TITLES: [&str; 6] = ["文件正在使用", "文件夹正在使用", "File In Use", "Folder In Use", "檔案使用中", "資料夾使用中"];

    /// The hook, unhooked as it goes.
    pub struct Watching(HWINEVENTHOOK);

    impl Drop for Watching {
        fn drop(&mut self) {
            let _ = unsafe { UnhookWinEvent(self.0) };
        }
    }

    /// Watched from now, on this thread (its messages run: see `run`).
    pub fn start() -> Option<Watching> {
        let hook = unsafe { SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(shown), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
        (!hook.is_invalid()).then_some(Watching(hook))
    }

    fn text_of(hwnd: HWND, class: bool) -> String {
        let mut text = [0u16; 256];
        let length = unsafe { if class { GetClassNameW(hwnd, &mut text) } else { GetWindowTextW(hwnd, &mut text) } } as usize;
        String::from_utf16_lossy(&text[..length])
    }

    unsafe extern "system" fn shown(_: HWINEVENTHOOK, _: u32, hwnd: HWND, object: i32, child: i32, _: u32, _: u32) {
        if object != OBJID_WINDOW.0 || child != 0 || hwnd.is_invalid() || text_of(hwnd, true) != "#32770" || !TITLES.contains(&text_of(hwnd, false).as_str()) {
            return;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let explorer = crate::audio::image_of(pid).is_some_and(|image| image.to_ascii_lowercase().ends_with("\\explorer.exe"));
        if !explorer {
            return;
        }
        let (dialog, thread) = (hwnd.0 as isize, unsafe { windows::Win32::System::Threading::GetCurrentThreadId() });
        // (Read off this thread: the shell and the dialog asked through COM, which may wait on them.)
        let _ = std::thread::Builder::new().name("glance: file in use dialog".into()).spawn(move || {
            let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
            let dialog = HWND(dialog as *mut _);
            let names = names_in(dialog);
            let folders = folders_open(owner_folder_window(dialog));
            if let Some(file) = find_named(&names, &folders, crate::search::files_named) {
                *super::FOUND.lock().unwrap() = Some((dialog.0 as isize, file));
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(thread, super::DIALOG_FOUND, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0)) };
            }
        });
    }

    /// What the dialog says, each piece of its words (as UI Automation reads them: the file's name among them).
    fn names_in(dialog: HWND) -> Vec<String> {
        let Ok(automation) = (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }) else { return Vec::new() };
        let Ok(element) = (unsafe { automation.ElementFromHandle(dialog) }) else { return Vec::new() };
        let Ok(condition) = (unsafe { automation.CreateTrueCondition() }) else { return Vec::new() };
        let Ok(all) = (unsafe { element.FindAll(TreeScope_Descendants, &condition) }) else { return Vec::new() };
        let count = unsafe { all.Length() }.unwrap_or(0);
        (0..count).filter_map(|at| unsafe { all.GetElement(at) }.ok().and_then(|element| unsafe { element.CurrentName() }.ok())).map(|name| name.to_string().trim().to_string()).filter(|name| !name.is_empty()).collect()
    }

    /// The window of File Explorer the dialog came from: its owner, or its owner's.
    fn owner_folder_window(dialog: HWND) -> Option<HWND> {
        let mut at = dialog;
        for _ in 0..4 {
            at = unsafe { GetWindow(at, GW_OWNER) }.ok()?;
            if text_of(at, true) == "CabinetWClass" {
                return Some(at);
            }
        }
        None
    }

    /// The folders File Explorer shows now, that of window `first` first.
    fn folders_open(first: Option<HWND>) -> Vec<PathBuf> {
        let Ok(windows) = (unsafe { CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }) else { return Vec::new() };
        let count = unsafe { windows.Count() }.unwrap_or(0);
        let mut found: Vec<(bool, PathBuf)> = Vec::new();
        for at in 0..count {
            let Ok(item) = (unsafe { windows.Item(&windows::Win32::System::Variant::VARIANT::from(at)) }) else { continue };
            let Ok(provider) = item.cast::<windows::Win32::System::Com::IServiceProvider>() else { continue };
            let Ok(browser) = (unsafe { provider.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) }) else { continue };
            let hwnd = unsafe { browser.GetWindow() }.ok();
            let Ok(view) = (unsafe { browser.QueryActiveShellView() }) else { continue };
            let Ok(folder_view) = view.cast::<IFolderView>() else { continue };
            let Ok(folder) = (unsafe { folder_view.GetFolder::<IPersistFolder2>() }) else { continue };
            let Ok(list) = (unsafe { folder.GetCurFolder() }) else { continue };
            let named = unsafe { SHGetNameFromIDList(list, SIGDN_FILESYSPATH) };
            unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(list as *const _)) };
            if let Ok(named) = named {
                let path = unsafe { named.to_string() }.ok().map(PathBuf::from);
                unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(named.0 as *const _)) };
                if let Some(path) = path {
                    found.push((hwnd.is_some() && hwnd == first, path));
                }
            }
        }
        // (Its own folder first, the desktop's last.)
        found.sort_by_key(|(first, _)| !first);
        let mut folders: Vec<PathBuf> = found.into_iter().map(|(_, path)| path).collect();
        if let Some(desktop) = dirs_desktop() {
            folders.push(desktop);
        }
        folders
    }

    fn dirs_desktop() -> Option<PathBuf> {
        let path = unsafe { windows::Win32::UI::Shell::SHGetKnownFolderPath(&windows::Win32::UI::Shell::FOLDERID_Desktop, windows::Win32::UI::Shell::KNOWN_FOLDER_FLAG(0), None) }.ok()?;
        let found = unsafe { path.to_string() }.ok().map(PathBuf::from);
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _)) };
        found
    }

    /// The file a dialog saying `names` is of, among `folders` (a file named so in one, or so without its extension:
    /// Explorer hides those it knows), else on every drive (`named`, by its name): the first anything holds, else the
    /// first found.
    pub(super) fn find_named(names: &[String], folders: &[PathBuf], named: impl Fn(&str, &[&str]) -> Vec<PathBuf>) -> Option<PathBuf> {
        let looks_named = |name: &str| !name.is_empty() && name.len() < 260 && !name.contains(['\\', '/', ':', '\n', '"', '<', '>', '|', '?', '*']);
        let names: Vec<&str> = names.iter().map(String::as_str).filter(|name| looks_named(name)).collect();
        let mut found: Vec<PathBuf> = Vec::new();
        for folder in folders {
            let Ok(entries) = std::fs::read_dir(folder) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let (whole, stem) = (path.file_name().map(|name| name.to_string_lossy().into_owned()), path.file_stem().map(|stem| stem.to_string_lossy().into_owned()));
                let is_named = names.iter().any(|name| whole.as_deref().is_some_and(|whole| whole.eq_ignore_ascii_case(name)) || stem.as_deref().is_some_and(|stem| stem.eq_ignore_ascii_case(name)));
                if is_named && path.is_file() && !found.contains(&path) {
                    found.push(path);
                }
            }
        }
        if found.is_empty() {
            for name in names.iter().filter(|name| Path::new(name).extension().is_some()) {
                found.extend(named(name, &[]).into_iter().filter(|path| path.is_file()));
            }
        }
        found.iter().find(|file| !crate::holders::holding(&[file.as_path()]).is_empty()).or(found.first()).cloned()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A dialog's words matched to a file in a folder open, by its whole name or (extensions hidden) its name alone;
        /// none in the folders, on the drives by its name; words that are no file's name, none.
        #[test]
        fn the_dialog_s_file_is_found_by_its_name() {
            let folder = std::env::temp_dir().join(format!("glance-in-use-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join("季度报告.xlsx");
            std::fs::write(&file, b"").unwrap();
            let said = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
            let nowhere = |_: &str, _: &[&str]| Vec::new();
            assert_eq!(find_named(&said(&["文件正在使用", "季度报告.xlsx", "类型: Excel"]), &[folder.clone()], nowhere), Some(file.clone()));
            assert_eq!(find_named(&said(&["季度报告"]), &[folder.clone()], nowhere), Some(file.clone()));
            assert_eq!(find_named(&said(&["重试", "取消"]), &[folder.clone()], nowhere), None);
            let elsewhere = file.clone();
            assert_eq!(find_named(&said(&["季度报告.xlsx"]), &[], move |name: &str, _: &[&str]| if name == "季度报告.xlsx" { vec![elsewhere.clone()] } else { Vec::new() }), Some(file.clone()));
            let _ = std::fs::remove_dir_all(&folder);
        }
    }
}
