//! The box a name is written in where it does not show: a thing drawn by its picture alone (what is kept at hand on a
//! rail of pictures, the station's things or quick launch's in a workbench grid with no names under them nor at its
//! foot), renamed from its menu (its name written where it shows elsewhere: see `naming`). A plate in the look of what
//! it is on, beside its picture, holding the field the name is written in, written as one where it shows is (see
//! `naming`: its own keys, Enter, Esc, a file's name tried and why it was refused said under it). Enter, a press away
//! from it or another window in front keeps what is written, Esc leaves it as it was. Run by the loop of the thread
//! that opened it, as a menu is (see `menu::Menu`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow, MSG, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP};

use crate::ui::appear::{self, Appear, Toward};
use crate::ui::canvas::Font;
use crate::ui::gfx;
use crate::ui::menu::{self, Look};
use crate::ui::naming::{self, Naming};
use crate::ui::theme::{Skin, Theme};
use crate::ui::typing::{Hand, Held};
use crate::ui::motion;
use crate::ui::window::{Window, CAPTURE_LOST};

/// Its measures (DIPs): its field, as far in from the plate's edge all round as it is round, and the gap between it and
/// the picture it is beside.
const PAD: f32 = 6.0;
const FIELD_W: f32 = 150.0;
const FIELD_H: f32 = 28.0;
const BESIDE: f32 = 6.0;
/// The words' inset in the field.
const INSET: f32 = 8.0;
/// The line under the field why what was written was refused is said on.
const SAID_H: f32 = 18.0;

/// What a message to it came to.
pub enum Handled {
    /// None of its own.
    Not,
    /// Taken, it still up.
    Taken,
    /// Its keys left as a press away from it leaves them (what is written kept), the mouse taken from it.
    Left,
}

/// The box up.
struct Renaming {
    gfx: Rc<gfx::Gfx>,
    window: Window,
    /// What its window shows, as a menu's, taken out while it is drawn on.
    surface: Option<menu::Drawn>,
    room: f32,
    words: gfx::Layer,
    drawn: u64,
    theme: Theme,
    look: Look,
    scale: f32,
    /// Where it is (physical px), and what it is placed by: the picture it is beside, the room on its screen.
    rect: RECT,
    picture: RECT,
    work: RECT,
    /// The window its menu was opened from (the panel's, a widget's).
    owner: isize,
    /// Whether it says why what was written was refused (a line taller).
    says: bool,
    /// When its caret blinks next.
    due: Option<Instant>,
    /// The presses in its field, to tell a double one, and whether one is held.
    clicks: crate::ui::keys::Clicks,
    held: bool,
    before: HWND,
    /// Which way its picture is, since when it comes in from it, and once put away, since when it goes back and from as
    /// far in as it had come (see `appear`).
    toward: Toward,
    came: Instant,
    going: Option<(Instant, f32)>,
    _showing: crate::ui::life::Showing,
}

thread_local! {
    static RENAME: RefCell<Option<Renaming>> = const { RefCell::new(None) };
    /// Those put away, going back as they came.
    static GOING: RefCell<Vec<Renaming>> = const { RefCell::new(Vec::new()) };
}

/// The window of the box going last, while one is: what it was opened over keeps under it (see `menu::going_window`).
pub fn going_window() -> Option<HWND> {
    GOING.with_borrow(|going| going.last().map(|renaming| renaming.window.hwnd))
}

/// The box opened from the window `owner` (its menu) for `naming`, beside `picture` (on the screen: what it names,
/// drawn there by its picture alone), in `look`: any up before put away first (what was written in it kept). Whether
/// it is up.
pub fn open(owner: HWND, naming: Naming, picture: RECT, look: Look) -> bool {
    close(false);
    let Some(renaming) = Renaming::new(owner, picture, look) else { return false };
    let before = unsafe { GetForegroundWindow() };
    // (Written in it from now: its keys its own, as one written where it shows.)
    naming::begin(&renaming.window, naming);
    let hwnd = renaming.window.hwnd;
    RENAME.with_borrow_mut(|rename| *rename = Some(renaming));
    if !draw() {
        close(true);
        return false;
    }
    RENAME.with_borrow(|rename| {
        if let Some(renaming) = rename.as_ref() {
            renaming.window.show();
            crate::widget::own_window_changed(renaming.rect);
        }
    });
    // In front, with the keyboard and the mouse, as a menu is.
    if !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
        crate::journal::note("rename: not let to the front; not shown");
        close(true);
        return false;
    }
    RENAME.with_borrow_mut(|rename| {
        if let Some(renaming) = rename.as_mut() {
            renaming.window.hold_mouse();
            renaming.before = before;
        }
    });
    true
}

/// Whether it is up.
pub fn is_up() -> bool {
    RENAME.with_borrow(Option::is_some)
}

/// Whether it is up, opened from the menu of the window `owner`.
pub fn up_for(owner: HWND) -> bool {
    RENAME.with_borrow(|rename| rename.as_ref().is_some_and(|renaming| renaming.owner == owner.0 as isize))
}

/// Whether `hwnd` is its window.
pub fn owns(hwnd: HWND) -> bool {
    RENAME.with_borrow(|rename| rename.as_ref().is_some_and(|renaming| renaming.window.hwnd == hwnd))
}

/// Whether `keys::LEFT`, posted to its window with `wparam`, was Esc (what is written left as it was), else Enter or
/// another window in front (kept).
pub fn escaped(wparam: WPARAM) -> bool {
    wparam.0 == 1
}

/// A message for its window but its keys' (the pointer's).
pub fn handle(msg: &MSG) -> Handled {
    let Some((hwnd, scale, room, says)) = RENAME.with_borrow(|rename| rename.as_ref().filter(|renaming| renaming.window.hwnd == msg.hwnd).map(|renaming| (renaming.window.hwnd, renaming.scale, renaming.room, renaming.says))) else { return Handled::Not };
    let (x, y) = ((msg.lParam.0 & 0xFFFF) as i16 as i32, ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32);
    let at = POINT { x, y };
    let (x, y) = (x as f32 / scale - room, y as f32 / scale - room);
    let in_field = (PAD..=PAD + FIELD_W).contains(&x) && (PAD..=PAD + FIELD_H).contains(&y);
    let on_plate = (0.0..=WIDTH).contains(&x) && (0.0..=height(says)).contains(&y);
    if msg.message == WM_MOUSEMOVE {
        use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_IBEAM};
        RENAME.with_borrow(|rename| rename.as_ref().inspect(|renaming| renaming.window.point(if in_field || renaming.held { IDC_IBEAM } else { IDC_ARROW })).is_some());
    }
    match msg.message {
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if !on_plate => Handled::Left,
        // Its field pressed as it takes the keys, and the pointer moved held down: as in every box.
        WM_LBUTTONDOWN if in_field && naming::writing(hwnd) => {
            RENAME.with_borrow_mut(|rename| {
                if let Some(renaming) = rename.as_mut() {
                    let twice = renaming.clicks.press(at) == WM_LBUTTONDBLCLK;
                    renaming.held = true;
                    naming::by_hand(hwnd, &renaming.gfx, x - PAD, Hand::Pressed { extend: Held::now().shift, twice });
                }
            });
            draw();
            Handled::Taken
        }
        WM_MOUSEMOVE if RENAME.with_borrow(|rename| rename.as_ref().is_some_and(|renaming| renaming.held)) => {
            RENAME.with_borrow(|rename| rename.as_ref().map(|renaming| naming::by_hand(hwnd, &renaming.gfx, x - PAD, Hand::Moved)));
            draw();
            Handled::Taken
        }
        WM_LBUTTONUP => {
            RENAME.with_borrow_mut(|rename| rename.as_mut().map(|renaming| renaming.held = false));
            Handled::Taken
        }
        // A press in it else: the caret there (with Shift, the selection to there), its keys taken again where they
        // were left (what was written refused as it was tried so).
        WM_LBUTTONDOWN if in_field => {
            let pressed = RENAME.with_borrow(|rename| rename.as_ref().map(|renaming| naming::press(&renaming.window, &renaming.gfx, x - PAD)));
            if pressed.is_some() && naming::holds(hwnd) {
                draw();
            }
            Handled::Taken
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN => Handled::Taken,
        CAPTURE_LOST => Handled::Left,
        _ => Handled::Not,
    }
}

/// Its keys left (see `naming::end`): Esc where `escaped` (what is written left as it was), else what is written kept
/// (a file's name tried, it up till that is answered). Whether it is put away.
pub fn left(escaped: bool) -> bool {
    let Some(hwnd) = RENAME.with_borrow(|rename| rename.as_ref().map(|renaming| renaming.window.hwnd)) else { return false };
    RENAME.with_borrow(|rename| {
        if let Some(renaming) = rename.as_ref() {
            naming::end(&renaming.window, escaped);
        }
    });
    if naming::holds(hwnd) {
        draw();
        return false;
    }
    close(false);
    true
}

/// What was written in it, tried, answered (see `naming::ANSWERED`): done, it put away; refused, why said under it.
/// Whether it is put away.
pub fn answered() -> bool {
    let Some(hwnd) = RENAME.with_borrow(|rename| rename.as_ref().map(|renaming| renaming.window.hwnd)) else { return false };
    RENAME.with_borrow(|rename| {
        if let Some(renaming) = rename.as_ref() {
            naming::answered(&renaming.window);
        }
    });
    if naming::holds(hwnd) {
        draw();
        return false;
    }
    close(false);
    true
}

/// What its keys wrote in it (see `ui::keys::took`), drawn, where `hwnd` is its window.
pub fn written(hwnd: HWND) {
    if owns(hwnd) {
        draw();
    }
}

/// It a frame on: coming in, its caret blinked as it is due by `now`, those put away going back. When it is to be asked
/// next (none where none is up nor going, or it is in place and its caret does not blink).
pub fn tick(now: Instant) -> Option<Duration> {
    let going = GOING.with_borrow_mut(std::mem::take);
    let (gone, mut left): (Vec<Renaming>, Vec<Renaming>) = going.into_iter().partition(|renaming| renaming.going.is_some_and(|(since, _)| now.saturating_duration_since(since) >= appear::takes_out()));
    gone.into_iter().for_each(Renaming::gone);
    left.iter_mut().for_each(|renaming| {
        renaming.paint(None);
    });
    let mut moving = !left.is_empty();
    GOING.with_borrow_mut(|going| going.extend(left));
    let coming = RENAME.with_borrow(|rename| rename.as_ref().is_some_and(|renaming| !renaming.appearing(now).done()));
    let due = || RENAME.with_borrow(|rename| rename.as_ref().and_then(|renaming| renaming.due));
    if coming || due().is_some_and(|due| due <= now) {
        draw();
    }
    moving |= coming;
    let blinks = due().map(|due| due.saturating_duration_since(now));
    if moving { Some(blinks.map_or(motion::until_refresh(), |blinks| blinks.min(motion::until_refresh()))) } else { blinks }
}

/// Put away, if it is up, what is written in it kept where `keep` (else left as it was): the front given back to what
/// had it, where it still has it.
pub fn close(keep: bool) {
    let Some(renaming) = RENAME.with_borrow_mut(Option::take) else { return };
    let hwnd = renaming.window.hwnd;
    let held = unsafe { GetForegroundWindow() } == hwnd;
    if naming::holds(hwnd) {
        naming::end(&renaming.window, !keep);
    }
    // (Its window gone, what is written in it is seen to as one written where it shows is: see `naming::went`.)
    crate::ui::window::let_go_of_capture(hwnd);
    let before = renaming.before;
    // (Going back into its picture, taking nothing.)
    renaming.go();
    if held && !before.is_invalid() {
        let _ = unsafe { SetForegroundWindow(before) };
    }
}

/// It drawn as what is written in it is now (placed again where it says why that was refused, or no longer does).
/// Whether it was.
fn draw() -> bool {
    RENAME.with_borrow_mut(|rename| rename.as_mut().is_some_and(Renaming::draw))
}

/// Its plate's height (DIPs): a line taller where it `says` why what was written was refused.
fn height(says: bool) -> f32 {
    2.0 * PAD + FIELD_H + if says { SAID_H } else { 0.0 }
}

impl Renaming {
    /// How far in it is at `now`.
    fn appearing(&self, now: Instant) -> Appear {
        let shown = match self.going {
            Some((since, had)) => appear::going(had, now.saturating_duration_since(since)),
            None => appear::coming(0.0, now.saturating_duration_since(self.came)),
        };
        // (Its field's middle level with its picture's.)
        Appear::shown(shown, self.toward, (WIDTH, height(self.says)), PAD + FIELD_H / 2.0)
    }

    /// Put away: going back as it came, from as far in as it is.
    fn go(mut self) {
        let now = Instant::now();
        self.going = Some((now, self.appearing(now).opacity));
        self.window.set_click_through(true);
        GOING.with_borrow_mut(|going| going.push(self));
    }

    fn gone(self) {
        let rect = self.rect;
        self.window.destroy();
        crate::widget::own_window_changed(rect);
    }

    fn new(owner: HWND, picture: RECT, look: Look) -> Option<Renaming> {
        let middle = POINT { x: (picture.left + picture.right) / 2, y: (picture.top + picture.bottom) / 2 };
        let contact = crate::mouse::monitor_at(middle)?;
        // (On the device for its screen: see `gfx::on_screen`.)
        let gfx = gfx::for_area(contact.monitor).ok()?;
        let showing = crate::ui::life::Showing::of(&gfx);
        let window = Window::activating().ok()?;
        let look = look.over_what_opened_it();
        let surface = match menu::Drawn::new(&gfx, window.hwnd, look) {
            Ok(surface) => surface,
            Err(error) => {
                window.destroy();
                gfx::failed("rename", &gfx, Some(&error));
                return None;
            }
        };
        let theme = Theme::new(look.skin.unwrap_or(Skin::Fluent), look.dark);
        let room = surface.room(look);
        let scale = look.px(contact.scale);
        let mut renaming = Renaming {
            gfx,
            window,
            room,
            surface: Some(surface),
            words: gfx::Layer::default(),
            drawn: 0,
            theme,
            look,
            scale,
            rect: RECT::default(),
            picture,
            work: contact.work,
            owner: owner.0 as isize,
            says: false,
            due: None,
            clicks: Default::default(),
            held: false,
            before: HWND::default(),
            toward: Toward::Left,
            came: Instant::now(),
            going: None,
            _showing: showing,
        };
        renaming.place();
        Some(renaming)
    }

    /// Placed beside its picture, its middle level with the picture's: on the side of it with room for it on its
    /// screen, else on the other (a rail at the screen's right edge); as tall as it is now.
    fn place(&mut self) {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (picture, work, room) = (self.picture, self.work, self.room);
        let (w, h) = (px(WIDTH + 2.0 * room), px(height(self.says) + 2.0 * room));
        let middle = (picture.top + picture.bottom) / 2;
        let right = picture.right + px(BESIDE) - px(room);
        let on_right = right + w - px(room) <= work.right;
        self.toward = if on_right { Toward::Left } else { Toward::Right };
        let left = if on_right { right } else { picture.left - px(BESIDE) - w + px(room) };
        let left = left.clamp(work.left - px(room), (work.right - w + px(room)).max(work.left - px(room)));
        // (Its field level with the picture's middle, a line said under it growing it downwards.)
        let top = middle - px(room + PAD + FIELD_H / 2.0);
        let top = top.clamp(work.top - px(room), (work.bottom - h + px(room)).max(work.top - px(room)));
        self.rect = RECT { left, top, right: left + w, bottom: top + h };
    }

    fn font(&self) -> Font {
        Font { size: 13.0, weight: 400.0, ..self.theme.body }
    }

    fn draw(&mut self) -> bool {
        let (written, due) = naming::shown(self.window.hwnd, Instant::now());
        let Some(written) = written else { return false };
        self.due = due;
        let says = written.said.is_some();
        if says != self.says || self.drawn == 0 {
            self.says = says;
            self.place();
            self.window.place(self.rect);
        }
        if !self.paint(Some(&written)) {
            return false;
        }
        // (Its field on the screen: the input method's words put at its caret.)
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (left, top) = (self.rect.left + px(self.room + PAD), self.rect.top + px(self.room + PAD));
        naming::placed(self.window.hwnd, RECT { left, top, right: left + px(FIELD_W), bottom: top + px(FIELD_H) }, self.scale);
        true
    }

    /// Its plate painted as far in as it is, `written` in it (none: what was, going). Whether it was.
    fn paint(&mut self, written: Option<&crate::ui::view::naming::NameWritten>) -> bool {
        let appear = self.appearing(Instant::now());
        let size = ((self.rect.right - self.rect.left).max(1) as u32, (self.rect.bottom - self.rect.top).max(1) as u32);
        let Some(mut surface) = self.surface.take() else { return false };
        let mut words = std::mem::take(&mut self.words);
        self.drawn += u64::from(written.is_some());
        let (theme, font) = (&self.theme, self.font());
        let tall = height(self.says);
        let drawn = surface.draw(&self.gfx.clone(), size, self.scale, self.look, self.room, (WIDTH, tall), menu::sheet_radius(self.look, true, tall), &mut words, self.drawn, appear, |_, _| {}, |frame, _| {
            let Some(written) = written else { return };
            let field = (PAD, PAD, FIELD_W, FIELD_H);
            crate::ui::view::naming::paint_written(frame, theme, written, font, field, INSET, false, false, (0.0, 0.0, WIDTH, tall), &mut Vec::new());
            if let Some(said) = written.said.as_deref() {
                crate::ui::view::naming::paint_said(frame, theme, said, PAD + INSET, PAD + FIELD_H + 3.0, FIELD_W - INSET);
            }
        });
        (self.surface, self.words) = (Some(surface), words);
        if let Err(error) = &drawn {
            gfx::failed("rename", &self.gfx, Some(error));
            return false;
        }
        true
    }
}

/// Its plate's width (DIPs).
const WIDTH: f32 = 2.0 * PAD + FIELD_W;
