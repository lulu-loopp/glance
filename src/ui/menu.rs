//! A menu as Windows 11 draws its own (File Explorer's), or in the skin of
//! what it is opened on (see `Look`): a rounded sheet with a soft shadow, a
//! row for each choice with its icon, a light highlight under the pointer, a
//! tick for a choice that is on, thin rules between groups. Shown at the pointer, it is up until a choice is made or
//! it is left (a click elsewhere, Esc, Alt, another window to the front),
//! as a system menu is. A choice may open choices of its own beside it (a chevron after it), shown while it is lit; a
//! choice may say more under it, and may be shown dimmed, not to be chosen (what is under it saying why).

use std::borrow::Cow;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP};
use crate::station::found::initials;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, IsIconic, PostMessageW, SetForegroundWindow, MSG, SC_RESTORE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WHEEL_DELTA, WM_MOUSEWHEEL, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMER,
};

use super::canvas::{Align, Canvas, Color, Family, Fill, Font, Point};
use super::gfx::{self, Surface};
use super::icons::Icon;
use super::window::{Window, CAPTURE_LOST};

/// How a menu looks: in the skin of what it is opened on (`skin`: the panel's, a widget's, the page beside), or as
/// Windows' own (none: the tray's, the overlay's, which are Windows' things); light or `dark`. On glass, as frosted as
/// the glass it is opened on is drawn (`frost`, 0–1), so that it is a piece of that glass: as clear over a calm
/// desktop, as tinted, its colours as lifted. As large as what it is opened on is drawn (`zoom`: the panel or the
/// widget made larger or smaller on its screen, 1 as its screen's scale has it).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub skin: Option<super::theme::Skin>,
    pub dark: bool,
    pub frost: f32,
    pub zoom: f32,
}

impl Look {
    /// As Windows' own menus, light or dark as the apps are.
    pub fn system() -> Look {
        Look { skin: None, dark: crate::os::apps_dark(), frost: 1.0, zoom: 1.0 }
    }

    /// In `skin`, light or `dark`, as frosted as glass is at its most (glass with no picture of what is behind it is
    /// drawn so: see `skins::glass_tint`).
    pub fn of(skin: super::theme::Skin, dark: bool) -> Look {
        Look { skin: Some(skin), dark, frost: 1.0, zoom: 1.0 }
    }

    /// The same, opened on glass drawn `frost` frosted: `behind`, with a picture of what is behind it to frost (without
    /// one, glass is drawn as at its most frosted).
    pub fn frosted(self, frost: f32, behind: bool) -> Look {
        Look { frost: if behind { frost.clamp(0.0, 1.0) } else { 1.0 }, ..self }
    }

    /// The same, for a sheet laid over what it is opened from (a menu, the choices one of its own opens, the box a name
    /// is written in, the to-do's time picker): on glass as frosted as glass is at its most, whatever that glass is
    /// drawn as, since it lies over that glass's own words and lanes, not over the desktop that glass is frosted for.
    /// (Frosted as that glass was, a menu over a calm desktop was nearly clear, the lanes' words read through it.)
    pub fn over_what_opened_it(self) -> Look {
        Look { frost: 1.0, ..self }
    }

    /// The same, opened on what is drawn `zoom` times as large as its screen's scale has it.
    pub fn zoomed(self, zoom: f32) -> Look {
        Look { zoom, ..self }
    }

    /// Physical px to a DIP of it on a screen of `scale`: as many as on what it is opened on.
    pub fn px(self, scale: f32) -> f32 {
        scale * self.zoom
    }
}

/// What a menu's window shows: what is drawn, or (glass's, Windows 11's) that over a pane of the screen behind it,
/// frosted by the compositor as the screen changes (see `glass::Frosted`), as the panel's lanes are frosted over the
/// desktop. Whatever else is shown as a menu is (the picker of a to-do's time) is shown on one too.
pub enum Drawn {
    Plain(Surface),
    Frosted(super::glass::Frosted),
}

impl Drawn {
    /// What the window `hwnd` shows, a menu in `look`: glass's over the screen frosted as the glass it is opened on is,
    /// blurred and its colour lifted as its lanes are, Windows 11's as its acrylic is (each where the system frosts what
    /// is behind a window), the rest drawn alone.
    pub fn new(gfx: &Rc<gfx::Gfx>, hwnd: HWND, look: Look) -> windows::core::Result<Drawn> {
        if let Some((frosting, frost)) = frosting(look) {
            if let Ok(mut frosted) = super::glass::Frosted::new(gfx, hwnd, frosting) {
                frosted.set_frost(frost);
                return Ok(Drawn::Frosted(frosted));
            }
        }
        Surface::new(gfx, hwnd).map(Drawn::Plain)
    }

    /// Frosted as `look` is now: glass's as frosted as the glass it is opened on is drawn (see `frosting`).
    pub fn frost_as(&mut self, look: Look) {
        if let (Drawn::Frosted(frosted), Some((_, frost))) = (self, frosting(look)) {
            frosted.set_frost(frost);
        }
    }

    /// The room round a sheet on it for its shadows (DIPs): glass's as far as its lanes' reach.
    pub fn room(&self, look: Look) -> f32 {
        match (self, look.skin) {
            (Drawn::Frosted(_), Some(super::theme::Skin::Glass)) => super::theme::room(&super::theme::Theme::new(super::theme::Skin::Glass, look.dark).shadows).max(SHADOW),
            _ => SHADOW,
        }
    }

    /// Draws on it, `size` (physical px) at `px` to a DIP, a menu's sheet `width` × `height` in `look`, `radius` round
    /// (DIPs: see `sheet_radius`), `room` in from its corner: what is `on` it under what is written on it (a choice lit, rules), then its `words` (what is written,
    /// and drawn as words are), each from the sheet's corner and told whether it is frosted. Glass's is a piece of the
    /// glass it is opened on, drawn as its lanes are (their shadows, the light inside their edge and along it), its
    /// words kept in `layer` while `key` is what they show and ringed by the glass's faint halo, read over it as
    /// clearly as the lanes' are.
    #[allow(clippy::too_many_arguments)]
    /// Coming in (see `appear`), as far in as `appear` says: its sheet, its glass under it and what is on it together.
    pub fn draw(&mut self, gfx: &Rc<gfx::Gfx>, size: (u32, u32), px: f32, look: Look, room: f32, (width, height): (f32, f32), radius: f32, layer: &mut gfx::Layer, key: u64, appear: super::appear::Appear, on: impl FnOnce(&gfx::Frame, bool), words: impl FnOnce(&gfx::Frame, bool)) -> windows::core::Result<()> {
        use windows_numerics::Matrix3x2;
        match self {
            Drawn::Plain(surface) => surface.draw(gfx, size, px, |frame| {
                let _placed = frame.moved(Matrix3x2::translation(-room, -room) * appear.matrix() * Matrix3x2::translation(room, room));
                frame.faded(appear.opacity, || {
                    plain(frame, look, room, (width, height), radius, |frame| {
                        frame.faded(appear.content, || {
                            on(frame, false);
                            // (Kept by `key` as on a frosted sheet: drawn again as it was, its words are not asked
                            // again, and a sheet going shows what it showed.)
                            let laid = layer.draw(frame, key, windows_numerics::Matrix3x2::identity(), (0.0, 0.0, width, height), px, None, |frame| {
                                words(frame, false);
                                Ok(())
                            });
                            if let Err(error) = laid {
                                gfx::failed("menu", gfx, Some(&error));
                            }
                        })
                    })
                })
            }),
            Drawn::Frosted(frosted) => {
                let pane = super::glass::Pane::placed(appear.matrix() * Matrix3x2::translation(room, room), (0.0, 0.0, width, height), radius, px, appear.opacity);
                let halo = (look.skin == Some(super::theme::Skin::Glass)).then(|| super::theme::Theme::new(super::theme::Skin::Glass, look.dark).legibility);
                frosted.draw_pane(gfx, size, px, pane, |frame| frame.within(appear.matrix() * Matrix3x2::translation(room, room), |frame| frame.faded(appear.opacity, || {
                    if let Err(error) = rounded_sheet(frame, look, (0.0, 0.0, width, height), true, radius) {
                        gfx::failed("menu", gfx, Some(&error));
                    }
                    frame.faded(appear.content, || {
                        on(frame, true);
                        let laid = layer.draw(frame, key, windows_numerics::Matrix3x2::identity(), (0.0, 0.0, width, height), px, halo, |frame| {
                            words(frame, true);
                            Ok(())
                        });
                        if let Err(error) = laid {
                            gfx::failed("menu", gfx, Some(&error));
                        }
                    })
                })))
            }
        }
    }
}

/// A menu's sheet drawn alone (see `Drawn::draw`), `room` in from its window's corner, what is `on` it from its own.
pub(super) fn plain(frame: &gfx::Frame, look: Look, room: f32, (width, height): (f32, f32), radius: f32, on: impl FnOnce(&gfx::Frame)) {
    frame.within(windows_numerics::Matrix3x2::translation(room, room), |frame| {
        let _ = rounded_sheet(frame, look, (0.0, 0.0, width, height), false, radius);
        on(frame);
    });
}

/// How what is drawn in `look` over the screen is frosted, where the system frosts what is behind a window: glass's
/// blurred and its colour lifted as its lanes are, as frosted as the glass it is opened on is drawn; Windows 11's as
/// its acrylic is; the rest not (chart paper's sheets are whole).
pub fn frosting(look: Look) -> Option<((f32, f32), f32)> {
    use super::skins::{ACRYLIC_BLUR, ACRYLIC_SATURATION, FROST_BLUR, GLASS_SATURATION};
    match look.skin {
        Some(super::theme::Skin::Glass) => Some(((FROST_BLUR, GLASS_SATURATION), look.frost)),
        Some(super::theme::Skin::Fluent) => Some(((ACRYLIC_BLUR, ACRYLIC_SATURATION), 1.0)),
        _ => None,
    }
}

/// How round a sheet `height` tall in `look` is (DIPs), over the screen `frosted` or not.
pub fn sheet_radius(look: Look, frosted: bool, height: f32) -> f32 {
    Colours::new(look, frosted).radius.min(height / 2.0)
}

/// A sheet (`x`, `y`, `width`, `height`) in `look`, as a menu's is, from where the frame is placed: over the screen
/// `frosted` by the compositor (see `Drawn`), glass's a piece of the glass it is opened on (its shadows, its tint as
/// frosted as that glass is, the light inside its edge and along it), Windows 11's a little clear over its acrylic;
/// else whole over what it covers. What is drawn on it is to be drawn as the plate it gives says.
pub fn sheet(frame: &gfx::Frame, look: Look, (x, y, width, height): (f32, f32, f32, f32), frosted: bool) -> windows::core::Result<Plate> {
    rounded_sheet(frame, look, (x, y, width, height), frosted, sheet_radius(look, frosted, height))
}

/// The same, `radius` round (DIPs): a sheet that shows what the panel shows, as round as its pieces are.
pub fn rounded_sheet(frame: &gfx::Frame, look: Look, (x, y, width, height): (f32, f32, f32, f32), frosted: bool, radius: f32) -> windows::core::Result<Plate> {
    let colours = Colours::new(look, frosted);
    match (frosted, look.skin) {
        (true, Some(super::theme::Skin::Glass)) => {
            let theme = super::theme::Theme::new(super::theme::Skin::Glass, look.dark);
            let mut placed = windows_numerics::Matrix3x2::default();
            unsafe { frame.dc.GetTransform(&mut placed) };
            let drawn = super::skins::glass_sheet(frame, &theme, super::view::Rect { x, y, w: width, h: height }, radius, look.frost);
            unsafe { frame.dc.SetTransform(&placed) };
            drawn?;
        }
        _ => paint_plate(frame, &colours, (x, y, width, height), radius),
    }
    Ok(Plate { icon: colours.icon, highlight: colours.highlight, radius })
}

/// A sheet's plate in `colours`, `radius` round: its shadow, its ground, its edge, and (glass's) the light along its top,
/// as its lanes are lit.
fn paint_plate(frame: &dyn Canvas, colours: &Colours, (x, y, width, height): (f32, f32, f32, f32), radius: f32) {
    frame.shadow(colours.shadow, x, y, width, height, radius, SHADOW_BLUR, SHADOW_DROP);
    frame.fill_rounded(colours.sheet, x, y, width, height, radius);
    frame.stroke_rounded(Fill::Solid(colours.stroke), x, y, width, height, radius, 1.0);
    if let Some(rim) = colours.rim {
        frame.stroke_rounded(Fill::Down { top: y, from: rim, bottom: y + height, to: rim.alpha(0.3) }, x + 1.0, y + 1.0, width - 2.0, height - 2.0, radius - 1.0, 1.0);
    }
}

/// What stands before a choice: an icon, a colour, as a dot of it (a note's colours: an icon said nothing of which), or a
/// maker's mark in its own colours (whose account is added).
#[derive(Clone, Copy)]
pub enum Mark {
    Icon(Icon),
    Colour(Color),
    Brand(super::marks::Mark),
}

/// How large a colour's dot is across (DIPs): as a note's dot by its name, a little smaller than an icon.
const DOT: f32 = 12.0;

/// One choice: what it says (and, smaller, under it), what stands before it, whether it is on (ticked), whether a rule
/// sets it off from the choices before it, whether it is shown dimmed (not to be chosen), and the choices it opens
/// beside it (none: it is chosen itself).
#[derive(Clone)]
pub struct Item<'a> {
    pub label: Cow<'a, str>,
    pub detail: Option<Cow<'a, str>>,
    pub mark: Option<Mark>,
    pub checked: bool,
    pub rule_before: bool,
    pub dimmed: bool,
    pub more: Vec<Item<'a>>,
}

impl<'a> Item<'a> {
    /// A choice saying `label`, `mark` before it, ticked where `checked`, a rule before it where `rule_before`.
    pub fn new(label: impl Into<Cow<'a, str>>, mark: Option<Mark>, checked: bool, rule_before: bool) -> Item<'a> {
        Item { label: label.into(), detail: None, mark, checked, rule_before, dimmed: false, more: Vec::new() }
    }

    /// How tall its row is: taller where it says more under it.
    fn tall(&self) -> f32 {
        if self.detail.is_some() {
            ROW_TWO
        } else {
            ROW
        }
    }

    /// Whether it can be chosen, or lit: not dimmed.
    fn open(&self) -> bool {
        !self.dimmed
    }
}

/// Its measures (DIPs), as Windows 11's menus have them; a row saying more under its words, and the size of those.
const ROW: f32 = 32.0;
const ROW_TWO: f32 = 46.0;
const DETAIL: f32 = 12.0;
/// How far a menu of choices opened beside one comes over the menu it is opened from (DIPs).
const SUB_OVER: f32 = 2.0;
const RULE: f32 = 9.0;
const INSET: f32 = 4.0;
/// The most values a list to pick one from shows at once (see `Menu::open_picker`): an odd count, the one ticked in the
/// middle with as many on either side.
pub const LIST_ROWS: usize = 9;
/// How far in from its right edge a press takes its bar's thumb (DIPs).
const THUMB_REACH: f32 = 12.0;
const RADIUS: f32 = 8.0;
/// How far under (or over) its button a list to pick from opens (DIPs).
const PICKER_GAP: f32 = 4.0;
/// The bar that marks the value picked in a list to pick one from (see `Sheet::picks`): how wide and how tall (DIPs).
const PICKED: (f32, f32) = (3.0, 16.0);
const ICON: f32 = 16.0;
/// Where its words start: past the marks before them, or (no choice of it with one) as far in as its ticks are from its
/// other side. How wide it is at the least, with marks.
const TEXT_LEFT: f32 = 44.0;
const TEXT_LEFT_UNMARKED: f32 = 14.0;
/// On glass, the room at its left a tick takes before each choice's mark and words, where one of its choices is chosen
/// (see `Sheet::ticks_left`).
const TICK_ROOM: f32 = 22.0;
const MIN_WIDTH: f32 = 200.0;
/// A list to pick from's room after its widest words (see `Sheet::to_pick`).
const PICK_RIGHT: f32 = 24.0;
/// The shadow under the sheet: how blurred (the Gaussian's deviation) and how far down it falls.
const SHADOW_BLUR: f32 = 12.0;
const SHADOW_DROP: f32 = 6.0;
/// Room round the sheet for its shadow: as far as it reaches (twice its blur's deviation, past how far down it falls,
/// as `theme::room` has it), so that a window it is drawn in never cuts it off.
pub const SHADOW: f32 = 2.0 * SHADOW_BLUR + SHADOW_DROP;

/// Counts menus shown and gone: a capture of the desktop taken while one
/// was up may hold it (see `Panel::collect_behind`).
pub static SHOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The timer a menu's window is sent each frame of the screen while anything of it moves (see `motion::frames`): it
/// coming in, going, or a choice's highlight coming or going. Its owner hands it the frames of a menu up (see
/// `Menu::handle`), the window's own procedure those of one going (see `window`).
pub const FRAME: usize = 0x4D45;

thread_local! {
    /// Menus of this thread left, going back as they came (see `Menu::close`).
    static GOING: std::cell::RefCell<Vec<Menu>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The menus of this thread left and going back as they came, a frame on: each gone once it has gone back as far as it
/// came. When to be asked again, while any is going.
pub fn going_on() -> Option<std::time::Duration> {
    let going = GOING.with(|going| std::mem::take(&mut *going.borrow_mut()));
    let mut left = Vec::new();
    for mut menu in going {
        if menu.going.is_some_and(|(since, _)| since.elapsed() >= super::appear::takes_out()) {
            menu.gone();
        } else {
            menu.draw();
            left.push(menu);
        }
    }
    let any = !left.is_empty();
    GOING.with(|going| going.borrow_mut().extend(left));
    any.then(crate::ui::motion::until_refresh)
}

/// The window of the menu going last, while one is: what it was opened over keeps under it till it is gone (see
/// `panel`). (Raised over it again each frame, the panel came over it and went under it by turns: the list flickered as
/// it went, owner 2026-12-04.)
pub fn going_window() -> Option<HWND> {
    GOING.with(|going| going.borrow().last().map(|menu| menu.window.hwnd))
}
const FONT: Font = Font::new(Family::Segoe, 14.0, 400.0);

impl Look {
    /// What its choices are written in: Windows' own face (Windows 11's look, the system's), or the skin's (glass's
    /// Inter, chart paper's Archivo), its size.
    pub(super) fn font(self) -> Font {
        match self.skin {
            Some(skin @ (super::theme::Skin::Glass | super::theme::Skin::Paper)) => Font { size: FONT.size, weight: FONT.weight, ..super::theme::Theme::new(skin, self.dark).body },
            _ => FONT,
        }
    }

    /// What is said under a choice is written in: its face, smaller.
    fn detail_font(self) -> Font {
        Font { size: DETAIL, ..self.font() }
    }
}

/// What a menu made of a message for its window.
pub enum Handled {
    /// None of its own: for the window, as any other message.
    Not,
    /// Taken, the menu still up.
    Taken,
    /// Done with: the index of the choice made, if one was (none, left).
    Done(Option<usize>),
}

/// A menu up: shown at the pointer, or where it is asked, till a choice is made in it or it is left. Run by the loop
/// of the thread that showed it, as any other window of it is (its messages handed to `handle`, and `left` asked
/// after them): what else that thread shows goes on meanwhile. (Run by a loop of its own, it held back every other
/// window of the thread, the panel's live readings, the widgets' and the music full screen, till it was gone.)
pub struct Menu {
    gfx: Rc<gfx::Gfx>,
    window: Window,
    surface: Drawn,
    items: Vec<Item<'static>>,
    sheet: Sheet,
    look: Look,
    scale: f32,
    /// The room round its sheet for its shadows (DIPs).
    room: f32,
    /// Its window's size (physical px) and where it is.
    size: (i32, i32),
    rect: RECT,
    lit: Option<usize>,
    /// What was in front before it, given the front back as it goes.
    before: HWND,
    /// Opened with the panel up (see `over_the_panel`).
    with_the_panel: bool,
    /// Opened by the pointer resting on what it lists from (see `open_picker_looked`): not in front, without the
    /// keyboard, gone as the pointer leaves it, not as something else comes to the front.
    looked: bool,
    /// Coming in from its button, since when, from where and how far along its edge by that (see `appear`): opened by
    /// the pointer resting there, as the sound's page comes in. Done, none.
    coming: Option<(std::time::Instant, super::appear::Toward, f32)>,
    /// Where it came in from (as `coming` has it), kept once it is in: it goes back that way as it is left, as the
    /// sound's page does (see `going`). None: shown in place at once.
    came_from: Option<(super::appear::Toward, f32)>,
    /// Left, going back as it came, since when, and from how far in (see `going_on`).
    going: Option<(std::time::Instant, f32)>,
    /// How lit each choice is, its highlight coming as it is lit and going as it is left (see `motion::Lights`).
    lights: super::motion::Lights<usize>,
    /// Opened by the pointer resting on it (see `looked`): the button it opened from, on the screen, and since when the
    /// pointer is off both (see `pointer_left`).
    looked_from: Option<RECT>,
    away_since: Option<std::time::Instant>,
    /// The pointer's way from that button to its sheet (see `outputs::Way`).
    way: super::outputs::Way,
    /// Its choices as drawn on glass, ringed by the glass's halo as the lanes' words are (see `draw`).
    choices: gfx::Layer,
    /// The choices one of its own opens, up beside it (which, and that menu), and whether the keys go to them (moved
    /// into by the right arrow, or the pointer).
    sub: Option<(usize, Box<Menu>)>,
    in_sub: bool,
    /// How far down its bar's thumb it is held (DIPs), while it is.
    held: Option<f32>,
    /// Where the pointer was last told to be (in its window's px): Windows tells it again where it has not moved, as
    /// a window under it changes, which is no move of its (the keys' choice is kept).
    pointer: Option<(i32, i32)>,
    /// Shown till it goes (see `life`): counted before its surface is made, so that it is let go of after it.
    _showing: super::life::Showing,
}

impl Menu {
    /// The row of its own choices lit (under the pointer, or by the keys), where one is.
    pub fn lit(&self) -> Option<usize> {
        self.lit
    }

    /// Shows `items` at the pointer, light or `dark`.
    pub fn open(items: Vec<Item<'static>>, look: Look, with_the_panel: bool) -> Option<Menu> {
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor) }.ok()?;
        Menu::open_at(items, look, cursor, false, with_the_panel)
    }

    /// Shows `items` with a corner at `at` (physical px), its bottom there for `above` (as a menu from the taskbar
    /// opens), light or `dark`. None where it could not be shown, or was not let to the front.
    pub fn open_at(items: Vec<Item<'static>>, look: Look, at: POINT, above: bool, with_the_panel: bool) -> Option<Menu> {
        Menu::open_showing(items, look, at, above, with_the_panel, None)
    }

    /// A list of `items` to pick one value from, under the button at `button` (physical px) that says the one picked, as
    /// Windows 11's drop-down lists are: from its left edge, at least as wide as it, the one picked marked by the
    /// accent's bar (see `Sheet::picks`); over it where there is no room under it. No more than `most` shown at once
    /// (`LIST_ROWS` for a long one: the hour all-day to-dos are told at), the rest turned through, the one picked in
    /// the middle. (Ticked at the right of a menu as wide as its words, a list looked unlike the disk view's and
    /// Windows'. Shown all, as tall as its screen, a long one reached far past its button.)
    pub fn open_picker(items: Vec<Item<'static>>, look: Look, button: RECT, words_at: Option<i32>, with_the_panel: bool) -> Option<Menu> {
        Menu::picker(items, look, button, words_at, with_the_panel, false)
    }

    /// As `open_picker`, opened by the pointer resting on `button` (what only shows more opens so): not brought to the
    /// front, which Windows lets only what was pressed take, and so without the keyboard. Its choices are still made by
    /// a press; it goes as the pointer leaves it and its button (as its opener follows), not as something else comes to
    /// the front, and gives no front back.
    pub fn open_picker_looked(items: Vec<Item<'static>>, look: Look, button: RECT, with_the_panel: bool) -> Option<Menu> {
        Menu::picker(items, look, button, None, with_the_panel, true)
    }

    fn picker(items: Vec<Item<'static>>, look: Look, button: RECT, words_at: Option<i32>, with_the_panel: bool, looked: bool) -> Option<Menu> {
        let most = (items.len() > LIST_ROWS).then_some(LIST_ROWS);
        let window = if looked { Window::new() } else { Window::activating() };
        let mut menu = Menu::made(items, look, POINT { x: button.left, y: button.bottom }, window, with_the_panel, most, Some((button, words_at)), |sheet, (_, h), margin, scale, work| {
            let gap = (PICKER_GAP * scale).round() as i32;
            let (left, top) = sheet.placed(&button, words_at, margin, scale, gap);
            // (Under it, turned above it where it would leave its screen.)
            let top = if words_at.is_none() && top + h - 2 * margin > work.bottom { button.top - gap - h + margin } else { top };
            (left, top)
        })?;
        if looked {
            menu.looked = true;
            menu.looked_from = Some(button);
            menu.come_from_button(button);
            return Some(menu);
        }
        menu.come_from_button(button);
        Menu::brought_forward(menu)
    }

    /// As `open_at`, no more than `most` of its choices shown at once, where it is given.
    fn open_showing(items: Vec<Item<'static>>, look: Look, at: POINT, above: bool, with_the_panel: bool, most: Option<usize>) -> Option<Menu> {
        // At the pointer, turned back where it would leave its screen.
        let menu = Menu::made(items, look, at, Window::activating(), with_the_panel, most, None, |_, (w, h), margin, _, work| {
            let mut left = at.x - margin;
            if left + w - margin > work.right {
                left = at.x - w + margin;
            }
            let mut top = at.y - margin;
            if above || top + h - margin > work.bottom {
                top = at.y - h + margin;
            }
            (left, top)
        })?;
        // (From where it was asked for: down from it under it, up from it over it, from that point of its edge.)
        let mut menu = menu;
        let sheet = menu.sheet_on_screen();
        let toward = if sheet.top >= at.y { super::appear::Toward::Up } else { super::appear::Toward::Down };
        menu.come_from(toward, (at.x - sheet.left) as f32 / menu.scale);
        Menu::brought_forward(menu)
    }

    /// `menu`, made and shown, brought to the front (see `open_at`): none where it was not let there.
    fn brought_forward(mut menu: Menu) -> Option<Menu> {
        // In front, with the keyboard and the mouse, as a system menu is: its keys come to it, not to the program
        // behind; a click anywhere comes to it too; and it is left as anything else comes to the front.
        menu.before = unsafe { GetForegroundWindow() };
        // Not let to the front (Windows keeps it for the program in use): it could neither hear its keys nor know it
        // was left, so it goes.
        if !unsafe { SetForegroundWindow(menu.window.hwnd) }.as_bool() {
            crate::journal::note("menu: not let to the front; not shown");
            menu.close();
            return None;
        }
        menu.window.hold_mouse();
        Some(menu)
    }

    /// A menu of `items` in `look`, its window (`window`) made, drawn and put where `place` says from its size and the
    /// room round its sheet for its shadow (physical px), the scale it is drawn at and the work area of the screen
    /// `at` is on (its top left corner, kept on that screen), and shown, not yet in front. None where it could not be.
    #[allow(clippy::too_many_arguments)]
    fn made(items: Vec<Item<'static>>, look: Look, at: POINT, window: windows::core::Result<Window>, with_the_panel: bool, most: Option<usize>, picker: Option<(RECT, Option<i32>)>, place: impl FnOnce(&Sheet, (i32, i32), i32, f32, RECT) -> (i32, i32)) -> Option<Menu> {
        // (One left and going goes on going under it: gone at once, it left nothing up for the frames before this one
        // came in, and the menus blinked as one took another's place, choices up beside a menu as another row opened
        // others.)
        let contact = crate::mouse::monitor_at(at)?;
        // (On the device for its screen: see `gfx::on_screen`.)
        let gfx = gfx::for_area(contact.monitor).ok()?;
        let showing = super::life::Showing::of(&gfx);
        let window = window.ok()?;
        let look = look.over_what_opened_it();
        let surface = match Drawn::new(&gfx, window.hwnd, look) {
            Ok(surface) => surface,
            Err(error) => {
                window.destroy();
                gfx::failed("menu", &gfx, Some(&error));
                return None;
            }
        };
        let scale = look.px(contact.scale);
        let mut sheet = Sheet::new(&gfx, &items, look);
        // (A list to pick from, from its button: see `Sheet::to_pick`.)
        if let Some((button, words_at)) = picker {
            sheet.to_pick(&button, words_at, scale);
        }
        let room = surface.room(look);
        let work = contact.work;
        // (No taller than its screen's work area: more choices than fit are turned through, the one ticked in view.)
        sheet.shown = sheet.height.min(((work.bottom - work.top) as f32 / scale).floor());
        if let Some(most) = most {
            sheet.show_at_most(most);
        }
        if let Some(ticked) = items.iter().position(|item| item.checked) {
            sheet.scroll = sheet.turned_to_middle(ticked);
        }
        let (w, h) = (((sheet.width + 2.0 * room) * scale) as i32, ((sheet.shown + 2.0 * room) * scale) as i32);
        let margin = (room * scale) as i32;
        let (left, top) = place(&sheet, (w, h), margin, scale, work);
        let left = left.clamp(work.left - margin, (work.right - w + margin).max(work.left - margin));
        let top = top.clamp(work.top - margin, (work.bottom - h + margin).max(work.top - margin));
        let rect = RECT { left, top, right: left + w, bottom: top + h };
        let mut menu = Menu { gfx, window, surface, items, sheet, look, scale, room, size: (w, h), rect, lit: None, before: HWND::default(), with_the_panel, looked: false, coming: None, came_from: None, going: None, lights: super::motion::Lights::new(), looked_from: None, away_since: None, way: Default::default(), choices: gfx::Layer::default(), sub: None, in_sub: false, held: None, pointer: None, _showing: showing };
        if !menu.draw() {
            menu.window.destroy();
            return None;
        }
        menu.window.place(rect);
        menu.window.show();
        // What was said under the pointer is said no more (else it stays, under the panel, which the menu raises).
        super::tip::hide();
        // Up, and gone: a widget that took the desktop with it there takes it again.
        crate::widget::own_window_changed(rect);
        SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(menu)
    }

    /// Whether `hwnd` is its window (or that of the choices up beside it).
    pub fn owns(&self, hwnd: HWND) -> bool {
        self.window.hwnd == hwnd || self.sub.as_ref().is_some_and(|(_, sub)| sub.owns(hwnd))
    }

    /// The choices its choice `row` opens now `more` (as what they list changed while it is up): drawn so beside it at
    /// once, where they are up, the same one lit (as far as there is one).
    pub fn set_more(&mut self, row: usize, more: Vec<Item<'static>>) {
        self.items[row].more = more;
        if self.sub.as_ref().is_none_or(|(at, _)| *at != row) {
            return;
        }
        // (The same window drawn with them where it is: closed and opened again, they blinked out and came in anew as
        // they were read.)
        // (Up on its left, where its right would have left the screen: grown or shrunk from its right edge, over
        // nothing of the menu.)
        let more = self.items[row].more.clone();
        let left_of = self.sub.as_ref().is_some_and(|(_, sub)| sub.rect.left < self.rect.left);
        if let Some((_, sub)) = self.sub.as_mut() {
            if !sub.refill(more, left_of) {
                if let Some((_, sub)) = self.sub.take() {
                    sub.close();
                }
                self.in_sub = false;
            }
        }
    }

    /// Its choices now `items` (what they list changed while it is up): drawn so where it is (its top kept, and its
    /// left edge, or its right one for `from_right`, on its screen) at their size, the one lit and how far it was
    /// turned kept as far as they still are. Whether it could be.
    fn refill(&mut self, items: Vec<Item<'static>>, from_right: bool) -> bool {
        let margin = (self.room * self.scale) as i32;
        let Some(contact) = crate::mouse::monitor_at(POINT { x: self.rect.left + margin, y: self.rect.top + margin }) else { return false };
        let work = contact.work;
        let mut sheet = Sheet::new(&self.gfx, &items, self.look);
        sheet.shown = sheet.height.min(((work.bottom - work.top) as f32 / self.scale).floor());
        sheet.scroll = sheet.turned(self.sheet.scroll);
        let (w, h) = (((sheet.width + 2.0 * self.room) * self.scale) as i32, ((sheet.shown + 2.0 * self.room) * self.scale) as i32);
        let left = if from_right { self.rect.right - w } else { self.rect.left };
        let left = left.clamp(work.left - margin, (work.right - w + margin).max(work.left - margin));
        let top = self.rect.top.clamp(work.top - margin, (work.bottom - h + margin).max(work.top - margin));
        self.lit = self.lit.filter(|lit| *lit < items.len() && items[*lit].open());
        (self.items, self.sheet, self.size) = (items, sheet, (w, h));
        // (Its words drawn anew: what was drawn of the choices before, kept as long as it was turned no further, named
        // the old ones in the new ones' rows.)
        self.choices = gfx::Layer::default();
        let rect = RECT { left, top, right: left + w, bottom: top + h };
        let moved = rect != self.rect;
        self.rect = rect;
        if !self.draw() {
            return false;
        }
        if moved {
            self.window.place(rect);
            crate::widget::own_window_changed(rect);
        }
        true
    }

    /// What a choice made in the choices that the choice `row` opens is told as, the `at`th of them: after all the
    /// menu's own, the first choice `row` opens right after those of the choices before it that open some.
    pub fn sub_choice(items: &[Item], row: usize, at: usize) -> usize {
        items.len() + items[..row].iter().map(|item| item.more.len()).sum::<usize>() + at
    }

    /// Takes a message for its window, if it is one of its own. (The mouse is its window's while it is up, the
    /// choices beside it too: where the pointer is, is told it as its window has it.)
    pub fn handle(&mut self, msg: &MSG) -> Handled {
        let (x, y) = ((msg.lParam.0 & 0xFFFF) as i16 as i32, ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as i32);
        // Where the pointer is in the choices up beside it, where it is on their sheet.
        let in_sub = self.sub.as_ref().map(|(_, sub)| (x + self.rect.left - sub.rect.left, y + self.rect.top - sub.rect.top)).filter(|(sx, sy)| self.sub.as_ref().is_some_and(|(_, sub)| sub.inside(*sx, *sy)));
        // (The arrow at every move: Windows asks for no shape while the mouse is held, and another program's window
        // passed over leaves its own, a border's two arrows.)
        if msg.message == WM_MOUSEMOVE {
            self.window.point(windows::Win32::UI::WindowsAndMessaging::IDC_ARROW);
        }
        match msg.message {
            WM_TIMER if msg.wParam.0 == FRAME && msg.hwnd == self.window.hwnd => self.next_frame(),
            WM_TIMER if msg.wParam.0 == FRAME && self.sub.as_ref().is_some_and(|(_, sub)| sub.owns(msg.hwnd)) => self.sub_act(Menu::next_frame),
            // Its bar's thumb held: turned as it is dragged, wherever the pointer goes, let go as the button comes up.
            WM_LBUTTONDOWN if in_sub.is_none() && self.on_thumb(x, y).is_some() => {
                self.held = self.on_thumb(x, y);
                // (None lit as they pass under it: one no longer seen was the keys' to choose.)
                self.follow_sub(None);
                self.light(None)
            }
            WM_MOUSEMOVE if self.held.is_some() => {
                self.pointer = Some((x, y));
                let y = y as f32 / self.scale - self.room - self.held.unwrap_or_default();
                self.turn(self.sheet.turned_by_thumb(y))
            }
            WM_LBUTTONUP if self.held.take().is_some() => {
                let row = self.row_at(x, y);
                self.follow_sub(row);
                self.light(row)
            }
            WM_MOUSEMOVE if self.pointer == Some((x, y)) => Handled::Taken,
            WM_MOUSEMOVE => {
                self.pointer = Some((x, y));
                match in_sub {
                    Some((sx, sy)) => {
                        self.in_sub = true;
                        self.sub_light(|sub| sub.row_at(sx, sy))
                    }
                    None => {
                        let row = self.row_at(x, y);
                        // (Back on its own choices: the keys there, and nothing lit beside it.)
                        if row.is_some() {
                            if std::mem::take(&mut self.in_sub) {
                                self.sub_light(|_| None);
                            }
                            self.follow_sub(row);
                        }
                        if let Some((_, sub)) = self.sub.as_mut() {
                            if sub.lit.is_some() && row.is_none() {
                                return Handled::Taken;
                            }
                        }
                        self.light(row)
                    }
                }
            }
            // A press outside leaves it; inside, the choice is made as the button comes up.
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if !self.inside(x, y) && in_sub.is_none() => Handled::Done(None),
            WM_LBUTTONUP | WM_RBUTTONUP if in_sub.is_some() => {
                let (sx, sy) = in_sub.unwrap_or_default();
                let Some((row, sub)) = self.sub.as_ref() else { return Handled::Taken };
                match sub.row_at(sx, sy).filter(|at| sub.items[*at].open()) {
                    Some(at) => Handled::Done(Some(Menu::sub_choice(&self.items, *row, at))),
                    None => Handled::Taken,
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP if self.inside(x, y) => match self.row_at(x, y) {
                Some(row) if self.items[row].open() && self.items[row].more.is_empty() => Handled::Done(Some(row)),
                _ => Handled::Taken,
            },
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => Handled::Taken,
            WM_KEYDOWN => self.key(VIRTUAL_KEY(msg.wParam.0 as u16)),
            // The wheel turns through choices more than fit (told where the pointer is on the screen).
            WM_MOUSEWHEEL => {
                let by = (msg.wParam.0 >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32 * 3.0 * ROW;
                if self.sub.as_ref().is_some_and(|(_, sub)| sub.inside(x - sub.rect.left, y - sub.rect.top)) {
                    self.in_sub = true;
                    return self.sub_act(|sub| sub.wheel(by, x, y));
                }
                let was = self.sheet.scroll;
                let handled = self.wheel(by, x, y);
                // (The choices up beside it are those of the choice under the pointer now.)
                if self.sheet.scroll != was {
                    self.follow_sub(self.lit);
                }
                handled
            }
            // Alt, as with a system menu, or the mouse taken from it.
            WM_SYSKEYDOWN | CAPTURE_LOST => Handled::Done(None),
            _ => Handled::Not,
        }
    }

    /// A key down: the arrows go up and down among the choices that can be chosen (in those beside it, where the keys
    /// are there), the right arrow and Enter into the choices a choice opens, the left arrow and Esc out of them again
    /// (Esc leaves it, where they are not up); Enter makes the choice lit.
    fn key(&mut self, key: VIRTUAL_KEY) -> Handled {
        if self.in_sub {
            return match key {
                VK_ESCAPE | VK_LEFT => {
                    self.in_sub = false;
                    if let Some((_, sub)) = self.sub.as_mut() {
                        sub.light(None);
                    }
                    Handled::Taken
                }
                // (As in the menu itself.)
                VK_TAB => Handled::Done(None),
                VK_RETURN => match self.sub.as_ref().and_then(|(row, sub)| Some((*row, sub.lit?))) {
                    Some((row, at)) => Handled::Done(Some(Menu::sub_choice(&self.items, row, at))),
                    None => Handled::Taken,
                },
                _ => self.sub_act(|sub| match sub.led_to(key) {
                    Some(row) => sub.light_in_view(Some(row)),
                    None => Handled::Taken,
                }),
            };
        }
        match key {
            // (Tab leaves it, as it leaves a list opened from a box.)
            VK_ESCAPE | VK_TAB => Handled::Done(None),
            VK_RIGHT | VK_RETURN if self.lit.is_some_and(|row| !self.items[row].more.is_empty()) => {
                self.follow_sub(self.lit);
                if self.sub.is_none() {
                    return Handled::Taken;
                }
                self.in_sub = true;
                self.sub_act(|sub| sub.light_in_view(sub.step(None, false)))
            }
            VK_RETURN if self.lit.is_some() => Handled::Done(self.lit),
            _ => match self.led_to(key) {
                Some(row) => {
                    let handled = self.light_in_view(Some(row));
                    self.follow_sub(Some(row));
                    handled
                }
                None => Handled::Taken,
            },
        }
    }

    /// The choice `key` goes to from the one lit: the arrows to the next, Home and End to the first and the last, Page Up
    /// and Page Down as many on as show, a letter or a digit to the next it begins (a Chinese one by its reading, as
    /// what is searched for by letters is: see `found::initials`). None: a key that goes to none.
    fn led_to(&self, key: VIRTUAL_KEY) -> Option<usize> {
        let open = |row: &usize| self.items[*row].open();
        let count = self.items.len();
        match key {
            VK_UP | VK_DOWN => self.step(self.lit, key == VK_UP),
            VK_HOME => (0..count).find(open),
            VK_END => (0..count).rev().find(open),
            VK_PRIOR | VK_NEXT => {
                let page = ((self.sheet.shown / ROW) as usize).saturating_sub(1).max(1);
                let from = self.lit.or_else(|| self.step(None, false))?;
                // (The furthest within a page that may be chosen: where none is, as it was.)
                if key == VK_NEXT { (from..=(from + page).min(count - 1)).rev().find(open) } else { (from.saturating_sub(page)..=from).find(open) }
            }
            VIRTUAL_KEY(letter @ (0x30..=0x39 | 0x41..=0x5A)) => {
                let letter = initials(&char::from(letter as u8).to_string())[0];
                let from = self.lit.map_or(0, |lit| lit + 1);
                (0..count).map(|k| (from + k) % count).filter(open).find(|row| initials(&self.items[*row].label).first().is_some_and(|first| first & letter != 0))
            }
            _ => None,
        }
    }

    /// The choice after `from` (before it, `up`) that can be chosen, round from the other end (none lit: the one ticked,
    /// as a list opened from a box starts at what it holds, else the first, or the last); none where none can be.
    fn step(&self, from: Option<usize>, up: bool) -> Option<usize> {
        let n = self.items.len();
        if from.is_none() {
            if let Some(ticked) = self.items.iter().position(|item| item.checked && item.open()) {
                return Some(ticked);
            }
        }
        (1..=n)
            .map(|k| match (from, up) {
                (None, true) => n - k,
                (None, false) => k - 1,
                (Some(i), true) => (i + n * 2 - k) % n,
                (Some(i), false) => (i + k) % n,
            })
            .find(|row| self.items[*row].open())
    }

    /// The choices `row` opens up beside it (those up of another closed first), where it opens some; none where it
    /// opens none.
    fn follow_sub(&mut self, row: Option<usize>) {
        if self.sub.as_ref().map(|(at, _)| *at) == row.filter(|row| !self.items[*row].more.is_empty()) {
            return;
        }
        if let Some((_, sub)) = self.sub.take() {
            sub.close();
        }
        self.in_sub = false;
        let Some(row) = row.filter(|row| !self.items[*row].more.is_empty() && self.items[*row].open()) else { return };
        let Some(beside) = self.row_on_screen(row) else { return };
        let (inset, over) = ((INSET * self.scale).round() as i32, (SUB_OVER * self.scale).round() as i32);
        let sub = Menu::made(self.items[row].more.clone(), self.look, POINT { x: beside.right, y: beside.top }, Window::new(), self.with_the_panel, None, None, |_, (w, _), margin, _, work| {
            // Beside the menu's sheet, its first choice level with the one it is opened from: on its right, or its
            // left where the right would leave the screen.
            let right = beside.right - over - margin;
            let left = if right + w - margin > work.right { beside.left + over + margin - w } else { right };
            (left, beside.top - inset - margin)
        });
        if let Some(mut sub) = sub {
            // (From the choice it opens from: beside it, level with it.)
            let sheet = sub.sheet_on_screen();
            let toward = if sheet.left >= beside.left { super::appear::Toward::Left } else { super::appear::Toward::Right };
            sub.come_from(toward, ((beside.top + beside.bottom) / 2 - sheet.top) as f32 / sub.scale);
            self.sub = Some((row, Box::new(sub)));
        }
    }

    /// The choice that `which` says, in the choices up beside it, lit (the keys there).
    fn sub_light(&mut self, which: impl FnOnce(&Menu) -> Option<usize>) -> Handled {
        self.sub_act(|sub| {
            let row = which(sub);
            sub.light(row)
        })
    }

    /// `act` done with the choices up beside it: those closed where they could not be drawn as it leaves them.
    fn sub_act(&mut self, act: impl FnOnce(&mut Menu) -> Handled) -> Handled {
        let Some((_, sub)) = self.sub.as_mut() else { return Handled::Taken };
        if let Handled::Done(_) = act(sub) {
            if let Some((_, sub)) = self.sub.take() {
                sub.close();
            }
            self.in_sub = false;
        }
        Handled::Taken
    }

    /// Whether it was opened with the panel up: one that was not is left as the panel comes (by its shortcut, an
    /// edge), which would cover it and take what it was opened for.
    pub fn over_the_panel(&self) -> bool {
        self.with_the_panel
    }

    /// Coming in from what it opened from `toward` it, `along` its edge facing that (DIPs: see `appear::Appear::at`), and
    /// going back that way as it is left (see `close`).
    fn come_from(&mut self, toward: super::appear::Toward, along: f32) {
        self.coming = Some((std::time::Instant::now(), toward, along));
        self.came_from = Some((toward, along));
        self.draw();
    }

    /// Coming in from `button` (on the screen): down from it under it, up from it over it, from its middle.
    fn come_from_button(&mut self, button: RECT) {
        let sheet = self.sheet_on_screen();
        let toward = if sheet.top >= button.bottom { super::appear::Toward::Up } else { super::appear::Toward::Down };
        self.come_from(toward, ((button.left + button.right) / 2 - sheet.left) as f32 / self.scale);
    }

    /// A frame of the screen (see `FRAME`): drawn as far as what moves of it has come, its coming done once it is in.
    fn next_frame(&mut self) -> Handled {
        super::motion::frames::took(self.window.hwnd);
        if self.coming.is_some_and(|(came, _, _)| came.elapsed() >= super::appear::takes_in()) {
            self.coming = None;
        }
        if self.draw() { Handled::Taken } else { Handled::Done(None) }
    }

    /// Opened by the pointer resting on its button (see `open_picker_looked`): whether the pointer has left its sheet,
    /// its button and the way between (see `outputs::on_way`) for `outputs::LEAVE`, and it is to go (none: not opened so).
    /// Followed here, as the input loop goes round, not by what it opened from: a panel gone meanwhile left it up, and
    /// its window's room for its shadow held it where nothing of it shows.
    pub fn pointer_left(&mut self) -> Option<bool> {
        let button = self.looked_from?;
        let mut at = POINT::default();
        unsafe { GetCursorPos(&mut at) }.ok()?;
        let sheet = self.sheet_on_screen();
        if super::outputs::on_way(at, sheet, button, &mut self.way) {
            self.away_since = None;
            return Some(false);
        }
        let since = *self.away_since.get_or_insert_with(std::time::Instant::now);
        Some(since.elapsed() >= super::outputs::LEAVE)
    }

    /// Whether it was opened by the pointer resting on its button (see `open_picker_looked`).
    pub fn looked(&self) -> bool {
        self.looked
    }

    /// Opened by the pointer resting on its button, its button then pressed: brought to the front as one opened by a
    /// press is (see `brought_forward`), its keys and clicks its own and gone as something else comes to the front.
    /// Whether it was let there (not, it stays as it was).
    pub fn take_front(&mut self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE};
        if !self.looked {
            return true;
        }
        let hwnd = self.window.hwnd;
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_NOACTIVATE.0 as isize)) };
        let before = unsafe { GetForegroundWindow() };
        if !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
            unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style) };
            return false;
        }
        self.before = before;
        self.looked = false;
        self.looked_from = None;
        self.away_since = None;
        self.window.hold_mouse();
        true
    }

    /// Where its sheet is on the screen (its window less the room round it for its shadow, where nothing of it shows).
    pub fn sheet_on_screen(&self) -> RECT {
        // (Every pixel it is drawn on, part of one too: as `row_at` finds it, at any scale.)
        let px = |dips: f32, up: bool| if up { (dips * self.scale).ceil() as i32 } else { (dips * self.scale).floor() as i32 };
        RECT {
            left: self.rect.left + px(self.room, false),
            top: self.rect.top + px(self.room, false),
            right: self.rect.left + px(self.room + self.sheet.width, true),
            bottom: self.rect.top + px(self.room + self.sheet.shown, true),
        }
    }

    /// Its window.
    pub fn hwnd(&self) -> HWND {
        self.window.hwnd
    }

    /// The look it is drawn in (what is opened from it is drawn so too).
    pub fn look(&self) -> Look {
        self.look
    }

    /// Whether it has been left by something else coming to the front.
    pub fn left(&self) -> bool {
        !self.looked && (unsafe { GetForegroundWindow() }) != self.window.hwnd
    }

    /// Gone: the front given back where it was, unless something else has taken it. One that came in from its button
    /// goes back the same way first, as the sound's page does (see `going_on`).
    pub fn close(mut self) {
        if let Some((_, sub)) = self.sub.take() {
            sub.close();
        }
        let held = !self.looked && !self.left();
        super::window::let_go_of_capture(self.window.hwnd);
        let before = self.before;
        // (A game that went down, a fullscreen one stepping out as the menu came, is restored as a click on its
        // taskbar button would.)
        if held && !before.is_invalid() {
            unsafe {
                let _ = SetForegroundWindow(before);
                if IsIconic(before).as_bool() {
                    let _ = PostMessageW(Some(before), WM_SYSCOMMAND, WPARAM(SC_RESTORE as usize), LPARAM(0));
                }
            }
        }
        if self.came_from.is_some() {
            // (From as far in as it had come, taking nothing meanwhile. Over the window the front was given back to,
            // which came to the top with it: the search's sheet, above all as the menu is, covered it as it went.)
            let had = self.coming.take().map_or(1.0, |(came, _, _)| super::appear::coming(0.0, came.elapsed()));
            self.going = Some((std::time::Instant::now(), had));
            self.window.set_click_through(true);
            self.window.stand_again();
            self.draw();
            GOING.with(|going| going.borrow_mut().push(self));
        } else {
            self.gone();
        }
    }

    /// Its window gone.
    fn gone(self) {
        let rect = self.rect;
        self.window.destroy();
        crate::widget::own_window_changed(rect);
        SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// The choice `row` lit (left, where it could not be drawn so). One dimmed is not lit.
    fn light(&mut self, row: Option<usize>) -> Handled {
        let row = row.filter(|row| self.items[*row].open());
        if row != self.lit {
            self.lit = row;
            if !self.draw() {
                return Handled::Done(None);
            }
        }
        Handled::Taken
    }

    /// The choice `row` lit, as `light`, turned as little as it takes to be shown whole.
    fn light_in_view(&mut self, row: Option<usize>) -> Handled {
        let turned = row.map_or(self.sheet.scroll, |row| self.sheet.turned_to_show(row));
        match self.turn(turned) {
            Handled::Taken => self.light(row),
            left => left,
        }
    }

    /// Turned to `scroll`, as far as it can be (left, where it could not be drawn so).
    fn turn(&mut self, scroll: f32) -> Handled {
        let turned = self.sheet.turned(scroll);
        if turned != self.sheet.scroll {
            self.sheet.scroll = turned;
            if !self.draw() {
                return Handled::Done(None);
            }
        }
        Handled::Taken
    }

    /// Turned by the wheel, `by` (DIPs) up, the choice then under the pointer (`x`, `y` on the screen) lit.
    fn wheel(&mut self, by: f32, x: i32, y: i32) -> Handled {
        let was = self.sheet.scroll;
        match self.turn(was - by) {
            Handled::Taken if self.sheet.scroll != was => self.light(self.row_at(x - self.rect.left, y - self.rect.top)),
            handled => handled,
        }
    }

    fn draw(&mut self) -> bool {
        let now = std::time::Instant::now();
        let lighting = self.lights.light(now, self.lit.as_ref(), None);
        // (Its frames while anything of it moves, none once it is still.)
        if lighting || self.coming.is_some() || self.going.is_some() {
            super::motion::frames::every(self.window.hwnd, FRAME);
        } else {
            super::motion::frames::none(self.window.hwnd, FRAME);
        }
        let lights = &self.lights;
        let (sheet, items, look, lit) = (&self.sheet, &self.items, self.look, self.lit);
        let lit = |row: usize| lights.lit(&row, lit == Some(row));
        let size = (self.size.0 as u32, self.size.1 as u32);
        // (Its choices' words are as they were whichever is lit.)
        let appear = self.appear();
        let drawn = self.surface.draw(&self.gfx, size, self.scale, look, self.room, (sheet.width, sheet.shown), sheet_radius(look, true, sheet.shown), &mut self.choices, sheet.scroll.to_bits() as u64, appear, |frame, frosted| sheet.paint_rows(frame, items, look, &lit, frosted), |frame, frosted| sheet.paint_choices(frame, items, look, frosted));
        if let Err(error) = &drawn {
            gfx::failed("menu", &self.gfx, Some(error));
        }
        drawn.is_ok()
    }

    /// How far in its sheet is now: coming from what it opened from, going back to it, or in place.
    fn appear(&self) -> super::appear::Appear {
        let sheet = &self.sheet;
        match (self.going, self.came_from, self.coming) {
            (Some((going, had)), Some((toward, along)), _) => super::appear::Appear::shown(super::appear::going(had, going.elapsed()), toward, (sheet.width, sheet.shown), along),
            (_, _, Some((came, toward, along))) => super::appear::Appear::at(Some(came.elapsed()), toward, (sheet.width, sheet.shown), along),
            _ => super::appear::Appear::IN,
        }
    }

    /// Which choice a point in the window (physical px) is on, where its sheet is drawn now (see `appear`).
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = self.appear().back((x as f32 / self.scale - self.room, y as f32 / self.scale - self.room));
        if x < 0.0 || x > self.sheet.width || y < 0.0 || y > self.sheet.shown {
            return None;
        }
        let y = y + self.sheet.scroll;
        self.sheet.tops.iter().zip(&self.items).position(|(top, item)| y >= *top && y < top + item.tall())
    }

    /// How far down its bar's thumb (`x`, `y`) in its window is, where it is on it (DIPs).
    fn on_thumb(&self, x: i32, y: i32) -> Option<f32> {
        let (x, y) = self.appear().back((x as f32 / self.scale - self.room, y as f32 / self.scale - self.room));
        let (top, tall) = self.sheet.thumb()?;
        (x >= self.sheet.width - THUMB_REACH && x <= self.sheet.width && y >= top && y < top + tall).then_some(y - top)
    }

    /// Where the choice `row` is on the screen (physical px).
    pub fn row_on_screen(&self, row: usize) -> Option<RECT> {
        let top = *self.sheet.tops.get(row)? - self.sheet.scroll;
        let tall = self.items.get(row)?.tall();
        let px = |dips: f32| (dips * self.scale).round() as i32;
        Some(RECT { left: self.rect.left + px(self.room), top: self.rect.top + px(self.room + top), right: self.rect.left + px(self.room + self.sheet.width), bottom: self.rect.top + px(self.room + top + tall) })
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        let (x, y) = (x as f32 / self.scale - self.room, y as f32 / self.scale - self.room);
        x >= 0.0 && x <= self.sheet.width && y >= 0.0 && y <= self.sheet.shown
    }
}

/// A menu's sheet laid out for its items: its size (DIPs) and where each row starts; how much of it is shown (as tall
/// as its screen lets it be) and how far it is turned (DIPs from its top: its choices more than fit).
pub struct Sheet {
    pub width: f32,
    pub height: f32,
    text_left: f32,
    tops: Vec<f32>,
    /// Where each row ends.
    bottoms: Vec<f32>,
    pub shown: f32,
    scroll: f32,
    /// A list to pick one value from under the button that says it (see `Menu::open_picker`): the one picked marked by
    /// the accent's bar before it, as Windows 11's drop-down lists mark it, not ticked as a menu's choice that is on.
    picks: bool,
    /// What is chosen ticked at its left, before each choice's mark and words, as Apple's menus tick it: on glass (its
    /// look is Apple's), where one of its choices is chosen. Else a menu of actions alone keeps no room for it.
    ticks_left: bool,
    /// How wide its widest words are (a choice's, or what is said under one).
    widest: f32,
    /// Which of its rows are chosen.
    picked: Vec<bool>,
}

impl Sheet {
    pub fn new(gfx: &gfx::Gfx, items: &[Item], look: Look) -> Self {
        // As wide as its longest choice (or what is said under one).
        let detail = look.detail_font();
        let widest = items.iter().map(|item| gfx.measure(&item.label, look.font()).max(item.detail.as_deref().map_or(0.0, |words| gfx.measure(words, detail)))).fold(0.0, f32::max);
        let ticks_left = look.skin == Some(super::theme::Skin::Glass) && items.iter().any(|item| item.checked);
        let text_left = if items.iter().any(|item| item.mark.is_some()) { TEXT_LEFT } else { TEXT_LEFT_UNMARKED } + if ticks_left { TICK_ROOM } else { 0.0 };
        let width = (text_left + widest + 48.0).max(MIN_WIDTH - TEXT_LEFT + text_left);
        let tops: Vec<f32> = items
            .iter()
            .scan(INSET, |y, item| {
                *y += if item.rule_before { RULE } else { 0.0 };
                let top = *y;
                *y += item.tall();
                Some(top)
            })
            .collect();
        let bottoms: Vec<f32> = tops.iter().zip(items).map(|(top, item)| top + item.tall()).collect();
        let height = bottoms.last().copied().unwrap_or(INSET) + INSET;
        let picked = items.iter().map(|item| item.checked).collect();
        Sheet { width, height, text_left, tops, bottoms, shown: height, scroll: 0.0, picks: false, ticks_left, widest, picked }
    }

    /// No more than `most` of its rows shown at once (as many as there are, where there are no more), the next row's
    /// top just within its edge: there is more to turn to.
    fn show_at_most(&mut self, most: usize) {
        if let Some(top) = self.tops.get(most) {
            self.shown = self.shown.min(top + INSET);
        }
    }

    /// Made a list to pick one value from, opened from `button` (physical px), its words `words_at` from its left where
    /// it says its value (see `placed`).
    /// As wide as its words want (not a menu's least), and opened over the button, covering it whole, as Windows' do:
    /// the one picked lit where the button is (its highlight `INSET` in from the list's edges), its words at least that
    /// further in than the button's.
    fn to_pick(&mut self, button: &RECT, words_at: Option<i32>, scale: f32) {
        self.picks = true;
        let (before, after) = match words_at {
            Some(words_at) => {
                self.text_left = self.text_left.max(words_at as f32 / scale + INSET);
                // (It starts as far left of the button as its words are further in than the button's.)
                (self.text_left - words_at as f32 / scale, INSET)
            }
            None => (0.0, 0.0),
        };
        self.width = (self.text_left + self.widest + PICK_RIGHT).max(before + (button.right - button.left) as f32 / scale + after);
    }

    /// Where its window's corner goes (physical px, `margin` the room round its sheet), a list to pick from opened from
    /// `button`: over a button saying its value, its words `words_at` from the button's left, as Windows' drop-down
    /// lists open (and Apple's): its words where the button's are, the one picked (as it is turned) where the button
    /// is, from where its screen moves it. Else, and where none is picked, under it, `gap` below it, from its left.
    fn placed(&self, button: &RECT, words_at: Option<i32>, margin: i32, scale: f32, gap: i32) -> (i32, i32) {
        let px = |dips: f32| (dips * scale).round() as i32;
        let Some(words_at) = words_at else { return (button.left - margin, button.bottom + gap - margin) };
        let left = button.left + words_at - margin - px(self.text_left);
        let picked = (0..self.tops.len()).find(|&row| self.picked.get(row).copied().unwrap_or(false));
        let top = match picked {
            Some(row) => (button.top + button.bottom) / 2 - margin - px((self.tops[row] + self.bottoms[row]) / 2.0 - self.scroll),
            None => button.bottom + gap - margin,
        };
        (left, top)
    }

    /// How wide each choice's words may be: in a menu short of the room for a tick or an arrow at its right, in a list
    /// to pick from (none there) up to half its room after its widest words.
    fn words_room(&self) -> f32 {
        self.width - self.text_left - if self.picks { PICK_RIGHT / 2.0 } else { 36.0 }
    }

    /// Where each choice's mark stands (its middle): past the room for a tick at its left, where it keeps one.
    fn mark_x(&self) -> f32 {
        INSET + 16.0 + if self.ticks_left { TICK_ROOM } else { 0.0 }
    }

    /// Where each row starts on what is shown of it, as it is turned.
    fn shown_tops(&self) -> impl Iterator<Item = f32> + '_ {
        self.tops.iter().map(|top| top - self.scroll)
    }

    /// `scroll` kept within how far it can be turned.
    fn turned(&self, scroll: f32) -> f32 {
        scroll.clamp(0.0, (self.height - self.shown).max(0.0))
    }

    /// Its bar's thumb, where it has more choices than it shows: how far down it, how tall.
    fn thumb(&self) -> Option<(f32, f32)> {
        let track = self.shown - 2.0 * INSET;
        let tall = (track * self.shown / self.height).max(24.0);
        (self.shown < self.height).then(|| (INSET + (track - tall) * self.scroll / (self.height - self.shown), tall))
    }

    /// How far it is turned for its bar's thumb to be `top` down it.
    fn turned_by_thumb(&self, top: f32) -> f32 {
        let Some((_, tall)) = self.thumb() else { return self.scroll };
        let room = self.shown - 2.0 * INSET - tall;
        self.turned(if room > 0.0 { (top - INSET) / room * (self.height - self.shown) } else { 0.0 })
    }

    /// How far it is turned for the choice `row` to be in its middle (as near as it can be).
    fn turned_to_middle(&self, row: usize) -> f32 {
        self.turned((self.tops[row] + self.bottoms[row]) / 2.0 - self.shown / 2.0)
    }

    /// How far it is turned for the choice `row` to be shown whole, turned as little as that takes.
    fn turned_to_show(&self, row: usize) -> f32 {
        let (top, bottom) = (self.tops[row] - INSET, self.bottoms[row] + INSET);
        let scroll = if top < self.scroll { top } else if bottom > self.scroll + self.shown { bottom - self.shown } else { self.scroll };
        self.turned(scroll)
    }

    /// Draws it, its corner at the frame's origin (its shadow beyond),
    /// as `look` has it, the choice `lit` highlighted; over the screen behind
    /// it, `frosted` (see `Drawn`). (The studio's, and the tests': a menu's window draws it through `Drawn::draw`.)
    #[cfg(feature = "studio")]
    pub fn paint(&self, frame: &gfx::Frame, items: &[Item], look: Look, lit: Option<usize>, frosted: bool) {
        self.paint_sheet(frame, items, look, lit, frosted);
        self.paint_choices(frame, items, look, frosted);
    }

    /// Its sheet: the plate, the rules between groups and the choice `lit`'s highlight.
    #[cfg(feature = "studio")]
    fn paint_sheet(&self, frame: &gfx::Frame, items: &[Item], look: Look, lit: Option<usize>, frosted: bool) {
        let (width, height) = (self.width, self.shown);
        let colours = Colours::new(look, frosted);
        paint_plate(frame, &colours, (0.0, 0.0, width, height), colours.radius);
        self.paint_rows(frame, items, look, &|row| if lit == Some(row) { 1.0 } else { 0.0 }, frosted);
    }

    /// On its sheet: the rules between groups and the choice `lit`'s highlight; where it is turned (more choices than
    /// fit), how far, by a thumb along its right edge.
    fn paint_rows(&self, frame: &gfx::Frame, items: &[Item], look: Look, lit: &dyn Fn(usize) -> f32, frosted: bool) {
        let width = self.width;
        let colours = Colours::new(look, frosted);
        let highlight_radius = colours.radius - INSET;
        let plates = self.plates(look);
        if let Some((at, thumb)) = self.thumb() {
            frame.fill_rounded(colours.icon.alpha(0.45), width - 7.0, at, 3.0, thumb, 1.5);
        }
        frame.clip(0.0, 0.0, width, self.shown);
        for (i, (item, top)) in items.iter().zip(self.shown_tops()).enumerate() {
            if item.rule_before {
                frame.fill(colours.rule, 0.0, top - RULE / 2.0 - 0.5, width, 1.0);
            }
            match &plates {
                // (The value picked on its skin's plate, lit as the pointer is over it.)
                Some(theme) if item.checked => super::view::chosen_plate(frame, theme, (INSET, top, width - 2.0 * INSET, item.tall()), highlight_radius, lit(i)),
                _ if lit(i) > 0.0 => frame.fill_rounded(colours.highlight.alpha(lit(i)), INSET, top, width - 2.0 * INSET, item.tall(), highlight_radius),
                _ => {}
            }
        }
        frame.unclip();
    }

    /// The skin whose plate marks what is chosen in `look`, in a list to pick one from and in a menu alike: chart
    /// paper's, as it marks what is chosen on its lanes (see `view::chosen_plate`). Glass ticks it at its left, as
    /// Apple's menus do (see `ticks_left`). Windows 11's and the system's mark it as Windows does, by the accent's bar
    /// in a list and a tick at its right in a menu.
    fn plates(&self, look: Look) -> Option<super::theme::Theme> {
        look.skin.filter(|skin| *skin == super::theme::Skin::Paper).map(|skin| super::theme::Theme::new(skin, look.dark))
    }

    /// What is on its sheet: each choice's mark, words and tick.
    fn paint_choices(&self, frame: &gfx::Frame, items: &[Item], look: Look, frosted: bool) {
        let width = self.width;
        let colours = Colours::new(look, frosted);
        frame.clip(0.0, 0.0, width, self.shown);
        for (item, top) in items.iter().zip(self.shown_tops()) {
            let middle = top + item.tall() / 2.0;
            // (Dimmed: shown, not to be chosen.)
            let seen = |color: Color| if item.dimmed { color.alpha(0.45) } else { color };
            match item.mark {
                Some(Mark::Icon(icon)) => frame.icon(icon, Point { x: self.mark_x(), y: middle }, ICON, seen(colours.icon)),
                Some(Mark::Colour(colour)) => frame.fill_circle(seen(colour), Point { x: self.mark_x(), y: middle }, DOT / 2.0),
                Some(Mark::Brand(brand)) => frame.mark(brand, Point { x: self.mark_x(), y: middle }, ICON, colours.text, if item.dimmed { 0.45 } else { 1.0 }),
                None => {}
            }
            // (Its words above the middle where more is said under them.)
            let words = if item.detail.is_some() { middle - 8.0 } else { middle };
            let (ink_top, ink_bottom) = frame.ink(&item.label, look.font());
            frame.text(&item.label, look.font(), seen(colours.text), self.text_left, words - (ink_top + ink_bottom) / 2.0, self.words_room(), Align::Start);
            if let Some(detail) = item.detail.as_deref() {
                let font = look.detail_font();
                let (ink_top, ink_bottom) = frame.ink(detail, font);
                frame.text(detail, font, seen(colours.icon), self.text_left, middle + 9.0 - (ink_top + ink_bottom) / 2.0, self.words_room(), Align::Start);
            }
            // (On chart paper on its plate: see `paint_rows`.)
            if item.checked && self.ticks_left {
                frame.icon(Icon::Check, Point { x: INSET + 4.0 + TICK_ROOM / 2.0, y: middle }, ICON, seen(colours.text));
            } else if item.checked && self.plates(look).is_none() {
                if self.picks {
                    frame.fill_rounded(seen(super::theme::accent(look.dark)), INSET, middle - PICKED.1 / 2.0, PICKED.0, PICKED.1, PICKED.0 / 2.0);
                } else {
                    frame.icon(Icon::Check, Point { x: width - INSET - 18.0, y: middle }, ICON, seen(colours.text));
                }
            }
            if !item.more.is_empty() {
                frame.icon(Icon::ChevronRight, Point { x: width - INSET - 18.0, y: middle }, ICON, seen(colours.icon));
            }
        }
        frame.unclip();
    }
}

/// What a menu is drawn in: Windows 11's (light or dark), or its skin's, as the panel's lanes are (glass's a near opaque
/// pane of its glass, lit along its top, round as its lanes; chart paper's its paper ruled in ink, square-ish); its
/// corners' radius (its rows' highlight concentric within them).
/// What a plate drawn as a menu's sheet is (see `plate`): the ink of what is on it, of a choice lit on it, and how round
/// its corners are.
pub struct Plate {
    pub icon: Color,
    pub highlight: Color,
    pub radius: f32,
}

/// A plate `width` × `height` from (`x`, `y`) drawn as a menu's sheet in `look` (its shadow, its edge), for a few choices
/// shown as one (a note's format bar): what is drawn on it is to be drawn so.
pub fn plate(frame: &dyn super::canvas::Canvas, look: Look, rect: (f32, f32, f32, f32)) -> Plate {
    plate_seen(frame, look, rect, 1.0)
}

/// The same over what it covers (its sheet whole: nothing under it shows through), `seen` of it shown (0 none, 1 all)
/// as it comes and goes; what is drawn on it to be shown as much.
pub fn plate_seen(frame: &dyn super::canvas::Canvas, look: Look, (x, y, width, height): (f32, f32, f32, f32), seen: f32) -> Plate {
    let colours = Colours::new(look, false);
    let radius = colours.radius.min(height / 2.0);
    let shown = |color: Color| color.alpha(seen);
    let faded = Colours { sheet: Color { a: seen, ..colours.sheet }, stroke: shown(colours.stroke), rim: colours.rim.map(shown), shadow: shown(colours.shadow), ..colours };
    paint_plate(frame, &faded, (x, y, width, height), radius);
    Plate { icon: colours.icon, highlight: colours.highlight, radius }
}

pub(super) struct Colours {
    pub(super) sheet: Color,
    pub(super) stroke: Color,
    pub(super) rim: Option<Color>,
    pub(super) shadow: Color,
    pub(super) text: Color,
    pub(super) icon: Color,
    pub(super) highlight: Color,
    pub(super) rule: Color,
    pub(super) radius: f32,
}

impl Colours {
    pub(super) fn new(look: Look, frosted: bool) -> Self {
        use super::theme::Skin;
        let dark = look.dark;
        let theme = look.skin.map(|skin| super::theme::Theme::new(skin, dark));
        match (look.skin, theme) {
            (Some(Skin::Glass), Some(theme)) => Colours {
                // (Over the screen frosted, tinted as the lanes of the glass it is opened on are, as frosted as they
                // are; else whole, as every sheet not frosted is: what is behind it would show through it sharp.)
                sheet: match (dark, frosted) {
                    (_, true) => super::skins::glass_tint(&theme, look.frost, true),
                    (true, false) => Color::hex(0x2A2D35, 1.0),
                    (false, false) => Color::hex(0xF7F8FA, 1.0),
                },
                stroke: if dark { Color::hex(0x000000, 0.35) } else { Color::hex(0x000000, 0.08) },
                rim: Some(Color::hex(0xFFFFFF, if dark { 0.16 } else { 0.9 })),
                shadow: Color::hex(0x000000, if dark { 0.4 } else { 0.16 }),
                text: theme.text,
                icon: theme.text2,
                highlight: if dark { Color::hex(0xFFFFFF, 0.08) } else { Color::hex(0x000000, 0.05) },
                rule: theme.rule,
                radius: 14.0,
            },
            (Some(Skin::Paper), Some(theme)) => Colours {
                sheet: Color { a: 1.0, ..theme.paper },
                stroke: theme.stroke,
                rim: None,
                shadow: Color::hex(0x000000, if dark { 0.3 } else { 0.1 }),
                text: theme.text,
                icon: theme.text2,
                highlight: theme.hover,
                rule: theme.rule,
                radius: 8.0,
            },
            _ if dark => Colours {
                sheet: Color::hex(0x2C2C2C, if frosted { 0.78 } else { 1.0 }),
                stroke: Color::hex(0x000000, 0.2),
                rim: None,
                shadow: Color::hex(0x000000, 0.35),
                text: Color::hex(0xFFFFFF, 1.0),
                icon: Color::hex(0xFFFFFF, 0.86),
                highlight: Color::hex(0xFFFFFF, 0.06),
                rule: Color::hex(0xFFFFFF, 0.08),
                radius: RADIUS,
            },
            _ => Colours {
                sheet: Color::hex(0xF9F9F9, if frosted { 0.78 } else { 1.0 }),
                stroke: Color::hex(0x000000, 0.08),
                rim: None,
                shadow: Color::hex(0x000000, 0.16),
                text: Color::hex(0x000000, 0.9),
                icon: Color::hex(0x000000, 0.72),
                highlight: Color::hex(0x000000, 0.04),
                rule: Color::hex(0x000000, 0.08),
                radius: RADIUS,
            },
        }
    }
}

#[cfg(test)]
mod sized {
    use super::*;

    /// A list to pick from opened from a button that says its value opens over it, as Windows' drop-down lists (and
    /// Apple's) open: its words where the button's are, the one picked where the button is. It covers the button whole,
    /// as Windows' do, the one picked lit where the button is (its highlight, `INSET` in from the list's edges, as wide
    /// as the button at the least): its left edge showed beside the list, the owner, 11-30, comparing it with Windows'.
    /// No wider than that or than its words want (it was at least 200 DIPs from the button's left, past the button and
    /// its card). One opened from what is not such a button opens under it, from its left. In every look.
    #[test]
    fn a_list_to_pick_from_opens_over_its_button() {
        use super::super::theme::Skin;
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        let (scale, margin) = (1.5_f32, 30);
        let button = RECT { left: 1000, top: 500, right: 1000 + (70.0 * scale) as i32, bottom: 548 };
        let words_at = (16.0 * scale) as i32;
        for skin in [Some(Skin::Glass), Some(Skin::Fluent), Some(Skin::Paper), None] {
            let look = Look { skin, dark: false, frost: 1.0, zoom: 1.0 };
            let items = [Item::new("自动", None, false, false), Item::new("网易云音乐", None, true, false), Item::new("Microsoft Edge", None, false, false)];
            let mut sheet = Sheet::new(&gfx, &items, look);
            sheet.to_pick(&button, Some(words_at), scale);
            let (left, top) = sheet.placed(&button, Some(words_at), margin, scale, 4);
            let words = left + margin + (sheet.text_left * scale).round() as i32;
            assert!((words - (button.left + words_at)).abs() <= 1, "{skin:?}: its words at {words}, the button's at {}", button.left + words_at);
            let picked = top as f32 + margin as f32 + ((sheet.tops[1] + sheet.bottoms[1]) / 2.0 - sheet.scroll) * scale;
            assert!((picked - (button.top + button.bottom) as f32 / 2.0).abs() <= 1.0, "{skin:?}: the one picked at {picked}");
            let right = left + margin + (sheet.width * scale).round() as i32;
            let inset = (INSET * scale).round() as i32;
            assert!(left + margin <= button.left - inset + 1, "{skin:?}: its left edge {}, the button's {}", left + margin, button.left);
            assert!(right >= button.right + inset - 1, "{skin:?}: its right edge {right}, the button's {}", button.right);
            let wants = sheet.text_left + gfx.measure("Microsoft Edge", look.font()) + PICK_RIGHT;
            assert!(sheet.width <= wants.max((button.right + inset - left - margin) as f32 / scale) + 0.5, "{skin:?}: {} wide", sheet.width);
            // (Its words whole: a list to pick from keeps no room for a tick or an arrow at its right. "提前 30 分钟" was
            // cut short.)
            assert!(sheet.words_room() >= sheet.widest, "{skin:?}: {} for words {} wide", sheet.words_room(), sheet.widest);
            // (From what is not such a button: under it, from its left.)
            let mut sheet = Sheet::new(&gfx, &items, look);
            sheet.to_pick(&button, None, scale);
            assert_eq!(sheet.placed(&button, None, margin, scale, 4), (button.left - margin, button.bottom + 4 - margin), "{skin:?}");
            assert!(sheet.width * scale >= (button.right - button.left) as f32 - 0.5, "{skin:?}");
        }
    }

    /// What is on a sheet drawn alone (chart paper's) is placed from the sheet's corner, not from its window's: an AI
    /// card's words came out as far up and left of their sheet as the room round it for its shadow is wide.
    #[test]
    fn what_is_on_a_sheet_drawn_alone_is_placed_from_its_corner() {
        use super::super::canvas::{Canvas, Color};
        use super::super::theme::Skin;
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        let look = Look::of(Skin::Paper, false);
        let pixels = gfx
            .draw_offscreen((160, 120), 1.0, |frame| {
                plain(frame, look, SHADOW, (90.0, 50.0), 8.0, |frame| {
                    frame.within(windows_numerics::Matrix3x2::translation(4.0, 6.0), |frame| frame.fill(Color::hex(0xFF0000, 1.0), 0.0, 0.0, 20.0, 10.0));
                })
            })
            .unwrap();
        let red: Vec<(usize, usize)> = (0..160 * 120).filter(|at| pixels[at * 4 + 2] > 240 && pixels[at * 4 + 1] < 20 && pixels[at * 4 + 3] > 240).map(|at| (at % 160, at / 160)).collect();
        assert_eq!((red.len(), red.first().copied()), (200, Some((SHADOW as usize + 4, SHADOW as usize + 6))));
    }

    /// Nothing behind a sheet not frosted shows through it, in any skin or Windows' own: a menu of the settings, at
    /// their edge, showed the desktop past it as a strip down its side a little darker, and the rows under it faintly.
    #[test]
    fn nothing_shows_through_a_sheet_not_frosted() {
        use super::super::canvas::{Canvas, Color};
        use super::super::theme::Skin;
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        for skin in [None, Some(Skin::Glass), Some(Skin::Paper), Some(Skin::Fluent)] {
            for dark in [false, true] {
                let look = Look { skin, dark, frost: 1.0, zoom: 1.0 };
                let over = |ground: u32| {
                    gfx.draw_offscreen((200, 160), 1.0, |frame| {
                        frame.fill(Color::hex(ground, 1.0), 0.0, 0.0, 200.0, 160.0);
                        plain(frame, look, SHADOW, (120.0, 80.0), 8.0, |_| {});
                    })
                    .unwrap()
                };
                let (black, white) = (over(0x000000), over(0xFFFFFF));
                // (Inside its edge: the edge is a little clear over the sheet alone.)
                let (left, top) = (SHADOW as usize + 12, SHADOW as usize + 12);
                for (x, y) in [(left, top), (left + 48, top + 28), (left + 95, top + 55)] {
                    let at = (y * 200 + x) * 4;
                    assert_eq!(black[at..at + 4], white[at..at + 4], "{skin:?}, dark {dark}, at {x}, {y}");
                }
            }
        }
    }

    /// What is chosen is marked as its look marks what is chosen, in a list to pick one value from (see
    /// `Menu::open_picker`) and in a menu alike. On glass as Apple's menus mark it, by a tick at its left before its
    /// mark and words, on no plate (the owner, 11-30, showing an iPhone's menu: glass is Apple's look). On chart
    /// paper by the plate it puts under what is chosen (see `view::chosen_plate`). In Windows 11's look (and the
    /// system's), as Windows marks them: the value picked in a list by the accent's bar at its left, as the disk view's
    /// lists and Windows' drop-down lists mark it, a menu's choice that is on by a tick at its right. (The settings'
    /// lists were ticked: unlike the disk view's. The panel's list of PCs on glass was marked by Windows' bar, as
    /// nothing else on glass is, and the station's menu on glass ticked how it is shown where that list put a plate.)
    #[test]
    fn a_list_marks_the_value_picked_as_its_look_marks_what_is_chosen() {
        use super::super::theme::Skin;
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        for skin in [None, Some(Skin::Fluent), Some(Skin::Glass), Some(Skin::Paper)] {
            for dark in [false, true] {
                let look = Look { skin, dark, frost: 1.0, zoom: 1.0 };
                let accent = super::super::theme::accent(dark);
                let items = [Item::new("09:00", None, true, false), Item::new("10:00", None, false, false)];
                for picks in [true, false] {
                    let mut sheet = Sheet::new(&gfx, &items, look);
                    sheet.picks = picks;
                    let (w, h) = (sheet.width.ceil() as usize, sheet.height.ceil() as usize);
                    let pixels = gfx.draw_offscreen((w as u32, h as u32), 1.0, |frame| sheet.paint_choices(frame, &items, look, false)).unwrap();
                    let rows = gfx.draw_offscreen((w as u32, h as u32), 1.0, |frame| sheet.paint_rows(frame, &items, look, &|_| 0.0, false)).unwrap();
                    let middle = |row: usize| ((sheet.tops[row] + sheet.bottoms[row]) / 2.0) as usize;
                    let near_accent = |x: usize, y: usize| {
                        let at = (y * w + x) * 4;
                        let (b, g, r, a) = (pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]);
                        a > 200 && [(r, accent.r), (g, accent.g), (b, accent.b)].iter().all(|(seen, wanted)| (f32::from(*seen) / 255.0 - wanted).abs() < 0.08)
                    };
                    let bar = |row: usize| near_accent(INSET as usize + 1, middle(row));
                    // Inked anywhere in the room a tick takes at its right.
                    let ticked = |row: usize| (w - INSET as usize - 26..w - INSET as usize - 10).any(|x| (middle(row) - 6..middle(row) + 6).any(|y| pixels[(y * w + x) * 4 + 3] > 100));
                    // Inked before its words, past where a bar is.
                    let ticked_left = |row: usize| (INSET as usize + 3..sheet.text_left as usize - 4).any(|x| (middle(row) - 6..middle(row) + 6).any(|y| pixels[(y * w + x) * 4 + 3] > 100));
                    // A plate under the row, past its words and where no tick is.
                    let plated = |row: usize| rows[(middle(row) * w + w - INSET as usize - 6) * 4 + 3] > 0;
                    let (glass, plates) = (skin == Some(Skin::Glass), skin == Some(Skin::Paper));
                    let windows = !glass && !plates;
                    assert_eq!((bar(0), bar(1), ticked(0), ticked(1)), (picks && windows, false, !picks && windows, false), "{skin:?}, dark {dark}, picks {picks}");
                    assert_eq!((ticked_left(0), ticked_left(1)), (glass, false), "{skin:?}, dark {dark}, picks {picks}");
                    assert_eq!((plated(0), plated(1)), (plates, false), "{skin:?}, dark {dark}, picks {picks}");
                }
            }
        }
    }

    /// A menu none of whose choices has a mark keeps no room for one: its words start as far in as its ticks end from its
    /// other side (where a choice on is ticked: on glass and chart paper it lies on a plate), and it is as much narrower. (The hours of the to-dos' list, and the orders of the search, were
    /// written 44 in, nothing before them.) One choice with a mark, and all are written past it, one under another.
    #[test]
    fn a_menu_with_no_marks_keeps_no_room_for_them() {
        use super::super::theme::Skin;
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        for skin in [None, Some(Skin::Glass), Some(Skin::Paper), Some(Skin::Fluent)] {
            let look = Look { skin, dark: true, frost: 1.0, zoom: 1.0 };
            // How far in from either side what is drawn on it is: its words, and its tick.
            let ink = |marks: [Option<Mark>; 2]| {
                let items = [Item::new("H", marks[0], true, false), Item::new("H", marks[1], false, false)];
                let sheet = Sheet::new(&gfx, &items, look);
                let (w, h) = (sheet.width.ceil() as usize, sheet.height.ceil() as usize);
                let pixels = gfx.draw_offscreen((w as u32, h as u32), 1.0, |frame| sheet.paint_choices(frame, &items, look, false)).unwrap();
                let inked = |row: usize| {
                    let (top, tall) = (sheet.tops[row] as usize, ROW as usize);
                    let columns: Vec<usize> = (0..w).filter(|x| (top..top + tall).any(|y| pixels[(y * w + x) * 4 + 3] > 60)).collect();
                    (columns[0], w - 1 - columns[columns.len() - 1])
                };
                (inked(0), inked(1).0, sheet.width)
            };
            let ((left, right), other, width) = ink([None, None]);
            // (On glass what is chosen is ticked at its left, its words past the room for that tick, one under
            // another.)
            let room = if skin == Some(Skin::Glass) { TICK_ROOM } else { 0.0 };
            let ticked = !matches!(skin, Some(Skin::Glass | Skin::Paper));
            if skin == Some(Skin::Glass) {
                let words = (TEXT_LEFT_UNMARKED + room) as usize;
                assert!(left < words - 8 && (words..=words + 3).contains(&other), "{skin:?}: its tick {left} in, its words {other}");
            } else {
                assert!((13..=17).contains(&left) && (!ticked || (13..=17).contains(&right)) && left == other, "{skin:?}: {left} in, its tick {right}");
            }
            assert_eq!(width, MIN_WIDTH - TEXT_LEFT + TEXT_LEFT_UNMARKED + room, "{skin:?}");
            let (_, other, width) = ink([Some(Mark::Icon(Icon::File)), None]);
            assert!(((44.0 + room) as usize..=(47.0 + room) as usize).contains(&other), "{skin:?}: {other} in beside a choice with a mark");
            assert_eq!(width, MIN_WIDTH + room, "{skin:?}");
        }
    }

    /// A menu on glass ticks what is chosen at its left, before each choice's mark, and keeps that room only where
    /// one of its choices is chosen: a menu of actions alone (none chosen) starts its marks and words where it did.
    #[test]
    fn a_menu_on_glass_ticks_what_is_chosen_at_its_left() {
        use super::super::theme::Skin;
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        let look = Look::of(Skin::Glass, true);
        let chosen = [Item::new("列表", Some(Mark::Icon(Icon::File)), true, false), Item::new("图标", Some(Mark::Icon(Icon::File)), false, false)];
        let actions = [Item::new("选择", Some(Mark::Icon(Icon::File)), false, false), Item::new("扫描", Some(Mark::Icon(Icon::File)), false, false)];
        assert_eq!(Sheet::new(&gfx, &chosen, look).text_left, TEXT_LEFT + TICK_ROOM);
        assert_eq!(Sheet::new(&gfx, &actions, look).text_left, TEXT_LEFT);
        assert_eq!(Sheet::new(&gfx, &chosen, Look::of(Skin::Paper, true)).text_left, TEXT_LEFT);
        // (Its marks past the tick's room too: each choice's mark one under another.)
        let sheet = Sheet::new(&gfx, &chosen, look);
        assert_eq!(sheet.mark_x(), INSET + 16.0 + TICK_ROOM);
        assert_eq!(Sheet::new(&gfx, &actions, look).mark_x(), INSET + 16.0);
    }

    /// A menu opened on a panel or a widget made smaller on its screen is as small as it: its words as large as theirs.
    #[test]
    fn a_menu_is_as_large_as_what_it_is_opened_on() {
        use super::super::theme::Skin;
        let look = Look::of(Skin::Glass, true).frosted(0.4, true).zoomed(0.8);
        assert_eq!(look.px(1.5), 1.5 * 0.8);
        assert_eq!(Look::of(Skin::Glass, true).px(1.5), 1.5);
        assert_eq!(Look::system().px(1.25), 1.25);
    }
}

#[cfg(all(test, feature = "studio"))]
mod tests {
    use super::*;

    /// A menu of more choices than its screen is tall for is no taller than its screen, turned through: opened with the
    /// one ticked in its middle, turned as little as it takes for a choice moved to by the keys to be shown whole, never
    /// past its ends; a choice is found where it is drawn, as it is turned. (The hour all-day to-dos are told at, from
    /// 06:00 to 22:00: seventeen choices, taller than a 1080p screen at 200 %.)
    #[test]
    fn a_menu_taller_than_its_screen_is_turned_through() {
        let _device = super::super::gfx::held().unwrap();
        let gfx = gfx::Gfx::new().unwrap();
        let items: Vec<Item> = (6..=22).map(|hour| Item::new(format!("{hour:02}:00"), None, hour == 17, false)).collect();
        let mut sheet = Sheet::new(&gfx, &items, Look::system());
        assert_eq!(sheet.height, 17.0 * ROW + 2.0 * INSET);
        sheet.shown = 200.0;
        let ticked = 11;
        sheet.scroll = sheet.turned_to_middle(ticked);
        let middle = sheet.shown_tops().nth(ticked).unwrap() + ROW / 2.0;
        assert!((middle - sheet.shown / 2.0).abs() < 0.5, "{middle}");
        // (Moved to by the keys: shown whole, turned as little as that takes; one shown already, not turned.)
        sheet.scroll = sheet.turned_to_show(16);
        assert_eq!(sheet.scroll, sheet.height - sheet.shown);
        let shown = sheet.scroll;
        assert_eq!(sheet.turned_to_show(15), shown);
        sheet.scroll = sheet.turned_to_show(0);
        assert_eq!(sheet.scroll, 0.0);
        assert_eq!(sheet.turned(-50.0), 0.0);
        assert_eq!(sheet.turned(1e4), sheet.height - sheet.shown);
        // (One that fits is never turned.)
        let mut short = Sheet::new(&gfx, &items[..3], Look::system());
        short.scroll = short.turned_to_middle(2);
        assert_eq!(short.scroll, 0.0);
    }

    /// A list to pick a value from (the hour all-day to-dos are told at: twenty-four) shows nine rows at once, however
    /// tall its screen, the one ticked in their middle; one of fewer, all of them. (It showed all twenty-four, as tall as
    /// the screen, far past its button.)
    #[test]
    fn a_list_to_pick_from_shows_nine_rows() {
        let _device = super::super::gfx::held().unwrap();
        let gfx = gfx::Gfx::new().unwrap();
        let items: Vec<Item> = (0..=23).map(|hour| Item::new(format!("{hour:02}:00"), None, hour == 9, false)).collect();
        let mut sheet = Sheet::new(&gfx, &items, Look::system());
        sheet.shown = 1400.0_f32.min(sheet.height);
        sheet.show_at_most(LIST_ROWS);
        assert_eq!(sheet.shown, 9.0 * ROW + 2.0 * INSET);
        // (Its thumb dragged: the list's ends at the bar's, and where it is put, there.)
        let (first, tall) = (sheet.thumb().unwrap().0, sheet.thumb().unwrap().1);
        assert_eq!((first, sheet.turned_by_thumb(-40.0)), (INSET, 0.0));
        assert_eq!(sheet.turned_by_thumb(1e4), sheet.height - sheet.shown);
        sheet.scroll = sheet.turned_by_thumb(80.0);
        assert!((sheet.thumb().unwrap().0 - 80.0).abs() < 0.01 && sheet.thumb().unwrap().1 == tall);
        sheet.scroll = sheet.turned_to_middle(9);
        let middle = sheet.shown_tops().nth(9).unwrap() + ROW / 2.0;
        assert!((middle - sheet.shown / 2.0).abs() < ROW / 2.0, "{middle} of {}", sheet.shown);
        let mut short = Sheet::new(&gfx, &items[..5], Look::system());
        let all = short.shown;
        short.show_at_most(LIST_ROWS);
        assert_eq!(short.shown, all);
    }

    /// The keys that go to a choice: Home and End, a page, a letter to the next it begins, a Chinese one by its reading,
    /// round from the first again. None on one that cannot be chosen.
    #[test]
    fn the_keys_go_to_a_choice() {
        let mut menu = unshown(12, 5.0 * ROW, 0);
        for (row, label) in [(0, "打开"), (1, "复制"), (2, "复制路径"), (3, "Rename"), (11, "删除")] {
            menu.items[row].label = label.into();
        }
        menu.items[0].dimmed = true;
        assert_eq!((menu.led_to(VK_HOME), menu.led_to(VK_END)), (Some(1), Some(11)));
        assert_eq!(menu.led_to(VIRTUAL_KEY(u16::from(b'F'))), Some(1));
        menu.lit = Some(1);
        assert_eq!(menu.led_to(VIRTUAL_KEY(u16::from(b'F'))), Some(2));
        assert_eq!(menu.led_to(VIRTUAL_KEY(u16::from(b'R'))), Some(3));
        assert_eq!(menu.led_to(VIRTUAL_KEY(u16::from(b'D'))), None, "dimmed");
        assert_eq!((menu.led_to(VK_NEXT), menu.led_to(VK_PRIOR)), (Some(5), Some(1)));
        menu.lit = Some(2);
        assert_eq!(menu.led_to(VIRTUAL_KEY(u16::from(b'F'))), Some(1), "round again");
        menu.lit = Some(10);
        assert_eq!(menu.led_to(VK_NEXT), Some(11));
        menu.window.destroy();
    }

    /// Its bar's thumb dragged, no choice is left lit that it no longer shows: none while it is held, then the one under
    /// the pointer. (The one lit before was chosen by Enter, out of sight.)
    #[test]
    fn a_choice_scrolled_away_by_the_thumb_is_not_left_lit() {
        let mut menu = unshown(24, 9.0 * ROW, 0);
        menu.lit = Some(1);
        let (top, _) = menu.sheet.thumb().unwrap();
        let (x, y) = ((menu.room + menu.sheet.width - 5.0) as i32, (menu.room + top) as i32 + 4);
        let message = |message: u32, y: i32| MSG { message, lParam: windows::Win32::Foundation::LPARAM(((y as isize) << 16) | (x as isize & 0xFFFF)), ..Default::default() };
        let _ = menu.handle(&message(WM_LBUTTONDOWN, y));
        assert!(menu.held.is_some());
        assert_eq!(menu.lit, None);
        let _ = menu.handle(&message(WM_MOUSEMOVE, y + 1000));
        assert_eq!(menu.sheet.scroll, menu.sheet.height - menu.sheet.shown);
        assert_eq!(menu.lit, None);
        let foot = (menu.room + menu.sheet.shown) as i32 - 10;
        let _ = menu.handle(&message(WM_LBUTTONUP, foot));
        assert_eq!(menu.lit, Some(23));
        menu.window.destroy();
    }

    /// A menu of `rows` choices, `tall` DIPs of it shown, at `left` on the screen, its window not shown.
    fn unshown(rows: usize, tall: f32, left: i32) -> Menu {
        let gfx = gfx::for_area(crate::mouse::monitor_at(POINT::default()).unwrap().monitor).unwrap();
        let look = Look::system();
        let items: Vec<Item<'static>> = (0..rows).map(|row| Item::new(format!("{row}"), None, false, false)).collect();
        let window = Window::new().unwrap();
        let surface = Drawn::new(&gfx, window.hwnd, look).unwrap();
        let mut sheet = Sheet::new(&gfx, &items, look);
        sheet.shown = sheet.height.min(tall);
        let room = surface.room(look);
        let size = ((sheet.width + 2.0 * room) as i32, (sheet.shown + 2.0 * room) as i32);
        let rect = RECT { left, top: 0, right: left + size.0, bottom: size.1 };
        let showing = super::super::life::Showing::of(&gfx);
        Menu { gfx, window, surface, items, sheet, look, scale: 1.0, room, size, rect, lit: None, before: HWND::default(), with_the_panel: false, looked: false, coming: None, came_from: None, going: None, looked_from: None, away_since: None, way: Default::default(), choices: gfx::Layer::default(), sub: None, in_sub: false, held: None, pointer: None, lights: Default::default(), _showing: showing }
    }

    /// The choices one opens, more than fit, are turned through as a menu's own are: by the wheel over them (the menu's
    /// own left as they are, and the other way round), and by the keys there, the choice lit shown whole.
    #[test]
    fn choices_beside_one_are_turned_through() {
        let _device = super::super::gfx::held().unwrap();
        let mut menu = unshown(20, 200.0, 0);
        menu.items[0].more = vec![Item::new("a", None, false, false)];
        let left = menu.rect.right;
        menu.sub = Some((0, Box::new(unshown(20, 200.0, left))));
        let wheel = |menu: &mut Menu, x: i32| {
            let notch = (-(WHEEL_DELTA as i32) as u16 as usize) << 16;
            menu.handle(&MSG { message: WM_MOUSEWHEEL, wParam: WPARAM(notch), lParam: LPARAM(((100 << 16) | x) as isize), ..Default::default() });
        };
        let turned = |menu: &Menu| (menu.sheet.scroll, menu.sub.as_ref().map(|(_, sub)| sub.sheet.scroll));
        wheel(&mut menu, left + 60);
        assert_eq!(turned(&menu), (0.0, Some(3.0 * ROW)));
        assert!(menu.sub.as_ref().unwrap().1.lit.is_some());
        // (By the keys: round from the first to the last, and on from it.)
        menu.sub_light(|_| Some(0));
        menu.key(VK_UP);
        let (_, sub) = menu.sub.as_ref().unwrap();
        assert_eq!((sub.lit, sub.sheet.scroll), (Some(19), sub.sheet.height - sub.sheet.shown));
        menu.key(VK_DOWN);
        assert_eq!(turned(&menu), (0.0, Some(0.0)));
        // The menu's own turned: the choices beside it are those of the choice under the pointer now (none here).
        wheel(&mut menu, 60);
        assert_eq!(turned(&menu), (3.0 * ROW, None));
    }

    /// A choice made among those one opens is told after all the menu's own, after those of the choices before it that
    /// open some; a row saying more under its words is taller.
    #[test]
    fn choices_beside_one_are_told_after_the_menu_s_own() {
        let mut first = Item::new("甲", None, false, false);
        first.more = vec![Item::new("一", None, false, false), Item::new("二", None, false, false)];
        let mut third = Item::new("丙", None, false, false);
        third.more = vec![Item::new("三", None, false, false)];
        let items = vec![first, Item::new("乙", None, false, false), third];
        assert_eq!(Menu::sub_choice(&items, 0, 1), 4);
        assert_eq!(Menu::sub_choice(&items, 2, 0), 5);
        let mut said = Item::new("丁", None, false, false);
        assert_eq!(said.tall(), ROW);
        said.detail = Some("已配对的手机".into());
        assert_eq!(said.tall(), ROW_TWO);
    }

    /// A choice marked by a colour (a note's) shows a dot of that colour where an icon stands, round, in every look.
    #[test]
    fn a_colour_s_choice_shows_a_dot_of_it() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::super::theme::Skin;
        let gfx = gfx::Gfx::new().expect("graphics");
        let pink = Color::hex(0xEE556D, 1.0);
        let items = vec![Item::new("粉色", Some(Mark::Colour(pink)), false, false)];
        for look in [Look { skin: None, dark: false, frost: 1.0, zoom: 1.0 }, Look::of(Skin::Glass, true), Look::of(Skin::Paper, false)] {
            let sheet = Sheet::new(&gfx, &items, look);
            let (w, h) = (sheet.width.ceil() as u32, sheet.height.ceil() as u32);
            let pixels = gfx.draw_offscreen((w, h), 1.0, |frame| sheet.paint(frame, &items, look, None, false)).expect("drawn");
            let at = |x: f32, y: f32| {
                let i = ((y as u32 * w + x as u32) * 4) as usize;
                (pixels[i + 2], pixels[i + 1], pixels[i])
            };
            let middle = sheet.tops[0] + ROW / 2.0;
            // Its middle the colour; a corner of the icon's square (outside the round dot) not.
            assert_eq!(at(INSET + 16.0, middle), (0xEE, 0x55, 0x6D), "{look:?}");
            assert_ne!(at(INSET + 16.0 - DOT / 2.0 + 0.5, middle - DOT / 2.0 + 0.5), (0xEE, 0x55, 0x6D), "{look:?}: not round");
        }
    }

    /// A menu opened on glass is tinted as that glass's lanes are, as frosted as they are drawn; on glass with nothing
    /// behind it to frost (drawn as at its most frosted), as at its most frosted.
    #[test]
    fn a_menu_on_glass_is_tinted_as_the_glass_it_is_opened_on() {
        use super::super::theme::{Skin, Theme};
        for dark in [false, true] {
            let theme = Theme::new(Skin::Glass, dark);
            for frost in [0.0, 0.35, 1.0] {
                let look = Look::of(Skin::Glass, dark).frosted(frost, true);
                assert_eq!(Colours::new(look, true).sheet, super::super::skins::glass_tint(&theme, frost, true), "dark {dark}, frost {frost}");
            }
            assert_eq!(Look::of(Skin::Glass, dark).frosted(0.2, false).frost, 1.0);
        }
    }

    /// A menu, and what else lies over what it is opened from, is on glass as frosted as glass is at its most and
    /// tinted so, however clear the glass it is opened on is drawn over a calm desktop: it lies over that glass's
    /// words. (It was as clear as that glass, the lanes' words read through it.)
    #[test]
    fn a_menu_on_glass_is_as_frosted_as_glass_is_at_its_most() {
        use super::super::theme::{Skin, Theme};
        for dark in [false, true] {
            for frost in [0.0, 0.35, 1.0] {
                let look = Look::of(Skin::Glass, dark).frosted(frost, true).zoomed(1.25).over_what_opened_it();
                assert_eq!((look.frost, look.zoom), (1.0, 1.25), "dark {dark}, frost {frost}");
                assert_eq!(Colours::new(look, true).sheet, super::super::skins::glass_tint(&Theme::new(Skin::Glass, dark), 1.0, true));
            }
        }
    }

    /// A menu in each look, light and dark, a row lit, and under them glass's as it is opened on glass (a piece of it,
    /// over what the compositor frosts behind it, drawn here over a plain ground) (`cargo test --features studio --lib
    /// -- --ignored menu_looks` writes `target/looks/menus.png`).
    #[test]
    #[ignore = "writes a picture to look at"]
    fn menu_looks() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::super::theme::Skin;
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let gfx = gfx::Gfx::new().expect("graphics");
        let mut send = Item::new("发送到", Some(Mark::Icon(Icon::Send)), false, false);
        send.more = vec![Item::new("Galaxy Z Fold6", Some(Mark::Icon(Icon::Smartphone)), false, false)];
        let mut away = Item::new("书房电脑", Some(Mark::Icon(Icon::Monitor)), false, false);
        (away.detail, away.dimmed) = (Some("未连接".into()), true);
        let mut paired = Item::new("Galaxy Z Fold6", Some(Mark::Icon(Icon::Smartphone)), false, false);
        paired.detail = Some("已配对的手机".into());
        let items = vec![
            Item::new("小卡片", Some(Mark::Icon(Icon::LayoutGrid)), false, false),
            Item::new("大卡片", Some(Mark::Icon(Icon::Image)), false, false),
            Item::new("列表", Some(Mark::Icon(Icon::List)), true, false),
            send,
            paired,
            away,
            Item::new("清空中转站", None, false, true),
        ];
        let looks = [Look { skin: None, dark: false, frost: 1.0, zoom: 1.0 }, Look::of(Skin::Glass, false), Look::of(Skin::Paper, false), Look { skin: None, dark: true, frost: 1.0, zoom: 1.0 }, Look::of(Skin::Glass, true), Look::of(Skin::Paper, true)];
        let sheets: Vec<Sheet> = looks.iter().map(|look| Sheet::new(&gfx, &items, *look)).collect();
        let widest = sheets.iter().map(|sheet| sheet.width).fold(0.0, f32::max);
        let room = super::super::theme::room(&super::super::theme::Theme::new(Skin::Glass, false).shadows).max(SHADOW);
        let (cell_w, cell_h, px) = (widest + 2.0 * room, sheets[0].height + 2.0 * room, 2.0f32);
        let (w, h) = ((3.0 * cell_w * px) as u32, (3.0 * cell_h * px) as u32);
        let pixels = gfx.draw_offscreen((w, h), px, |frame| {
            frame.fill(Color::hex(0x8899AA, 1.0), 0.0, 0.0, 3.0 * cell_w, cell_h);
            frame.fill(Color::hex(0x223344, 1.0), 0.0, cell_h, 3.0 * cell_w, cell_h);
            frame.fill(Color::hex(0x8899AA, 1.0), 0.0, 2.0 * cell_h, 1.5 * cell_w, cell_h);
            frame.fill(Color::hex(0x223344, 1.0), 1.5 * cell_w, 2.0 * cell_h, 1.5 * cell_w, cell_h);
            for (at, (look, sheet)) in looks.iter().zip(&sheets).enumerate() {
                frame.origin((at % 3) as f32 * cell_w + room, (at / 3) as f32 * cell_h + room);
                sheet.paint(frame, &items, *look, Some(1), false);
            }
            for (at, dark) in [false, true].into_iter().enumerate() {
                let look = Look::of(Skin::Glass, dark);
                let sheet = Sheet::new(&gfx, &items, look);
                let (x, y) = (at as f32 * 1.5 * cell_w + room, 2.0 * cell_h + room);
                frame.origin(x, y);
                let piece = super::super::view::Rect { x: 0.0, y: 0.0, w: sheet.width, h: sheet.height };
                super::super::skins::glass_sheet(frame, &super::super::theme::Theme::new(Skin::Glass, dark), piece, Colours::new(look, true).radius, look.frost).unwrap();
                frame.origin(x, y);
                sheet.paint_rows(frame, &items, look, &|row| if row == 1 { 1.0 } else { 0.0 }, true);
            }
        }).expect("drawn");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        crate::studio::save_png(&out.join("menus.png"), w, h, &pixels).unwrap();
    }
    /// A list to pick one value from in each look, light and dark, as the panel's list of PCs is: the one picked marked
    /// as the look marks what is chosen, the row under the pointer lit, the row picked lit in the second of each
    /// (`cargo test --features studio --lib -- --ignored picker_looks` writes `target/looks/pickers.png`).
    #[test]
    #[ignore = "writes a picture to look at"]
    fn picker_looks() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::super::theme::Skin;
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let gfx = gfx::Gfx::new().expect("graphics");
        let pc = |name: &'static str, detail: &'static str, picked: bool| {
            let mut item = Item::new(name, Some(Mark::Icon(Icon::Monitor)), picked, false);
            item.detail = Some(detail.into());
            item
        };
        let mut manage = Item::new("管理设备", Some(Mark::Icon(Icon::Settings)), false, false);
        manage.rule_before = true;
        let items = vec![pc("DESKTOP-7K2QM", "CPU 20% · GPU 86%", true), pc("WORKSTATION", "CPU 8% · GPU 85%", false), manage];
        let looks = [Look { skin: None, dark: false, frost: 1.0, zoom: 1.0 }, Look::of(Skin::Fluent, false), Look::of(Skin::Glass, false), Look::of(Skin::Paper, false), Look { skin: None, dark: true, frost: 1.0, zoom: 1.0 }, Look::of(Skin::Fluent, true), Look::of(Skin::Glass, true), Look::of(Skin::Paper, true)];
        let sheets: Vec<Sheet> = looks.iter().map(|look| {
            let mut sheet = Sheet::new(&gfx, &items, *look);
            sheet.picks = true;
            sheet
        }).collect();
        let widest = sheets.iter().map(|sheet| sheet.width).fold(0.0, f32::max);
        let room = super::super::theme::room(&super::super::theme::Theme::new(Skin::Glass, false).shadows).max(SHADOW);
        let (cell_w, cell_h, px) = (widest + 2.0 * room, sheets[0].height + 2.0 * room, 2.0f32);
        let (w, h) = ((4.0 * cell_w * px) as u32, (4.0 * cell_h * px) as u32);
        let pixels = gfx.draw_offscreen((w, h), px, |frame| {
            for (row, ground) in [0x8899AA, 0x8899AA, 0x223344, 0x223344].into_iter().enumerate() {
                frame.fill(Color::hex(ground, 1.0), 0.0, row as f32 * cell_h, 4.0 * cell_w, cell_h);
            }
            for (at, (look, sheet)) in looks.iter().zip(&sheets).enumerate() {
                for (second, lit) in [Some(1), Some(0)].into_iter().enumerate() {
                    let (x, y) = ((at % 4) as f32 * cell_w + room, ((at / 4) * 2 + second) as f32 * cell_h + room);
                    frame.origin(x, y);
                    if look.skin == Some(Skin::Glass) {
                        let piece = super::super::view::Rect { x: 0.0, y: 0.0, w: sheet.width, h: sheet.height };
                        super::super::skins::glass_sheet(frame, &super::super::theme::Theme::new(Skin::Glass, look.dark), piece, Colours::new(*look, true).radius, look.frost).unwrap();
                        frame.origin(x, y);
                        sheet.paint_rows(frame, &items, *look, &|row| if lit == Some(row) { 1.0 } else { 0.0 }, true);
                        sheet.paint_choices(frame, &items, *look, true);
                    } else {
                        sheet.paint(frame, &items, *look, lit, false);
                    }
                }
            }
        }).expect("drawn");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        crate::studio::save_png(&out.join("pickers.png"), w, h, &pixels).unwrap();
    }
}

