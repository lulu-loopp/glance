//! The settings window: the choices on the left, and on the right the panel
//! as it will look, over the desktop the window was opened on, running live.
//!
//! The window lives on the panel's thread and draws with its device. Its rows
//! are laid out and drawn from the settings on every frame; what moves (a
//! choice's thumb, a switch's knob, rows making way for a dragged one) is
//! kept from frame to frame as transitions.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::f32::consts::E;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_GRADIENT_STOP;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::Input::Ime::{ImmAssociateContextEx, ImmGetVirtualKey, HIMC, IACE_DEFAULT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_PROCESSKEY, VK_LEFT, VK_MENU,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetSystemMetrics, LoadCursorW, LoadImageW,
    EVENT_SYSTEM_FOREGROUND, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, IsWindowVisible, MessageBoxW, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow, MB_ICONINFORMATION, MB_OK, WM_CLOSE,
    WM_KEYDOWN, WM_SYSKEYDOWN, WM_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_ACTIVATE, WA_INACTIVE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, WM_APP, WM_DISPLAYCHANGE, WM_QUIT, MSG, PM_REMOVE, QS_ALLINPUT,
    DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage,
    SetWindowPos, SetWindowTextW, ShowWindow, HICON, IDC_ARROW, IDC_HAND, IMAGE_ICON, LR_SHARED, MINMAXINFO,
    SM_CXICON, SM_CXSMICON, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, WM_CAPTURECHANGED, WM_DESTROY,
    WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_MOUSEWHEEL,
    WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_SETCURSOR, WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS};
use windows_numerics::{Matrix3x2, Vector2};

use super::backdrop::Capture;
use super::canvas::{Align, Canvas, Color, Family, Font, Point};
use super::gfx::{self, rect, Frame, Gfx, Surface};
use super::icons::Icon;
use super::motion::{Easing, Transition};
use super::overlay::{Layout, ROWS};
use super::prefs::{self, DevicesForm, LanguagePref, MusicGround, Prefs, ThemePref};
use super::arrange::{self, GAP};
use super::life::Lives;
use super::render::{self, PanelLayers};
use super::skins;
use super::text::Lang;
use super::theme::{self, Shadow, Skin, Theme};
use super::view::{self, Rect, Scene};
use controls::{Keyed, Weight};
use super::wallpaper;
use crate::elevation;
use crate::metrics;
use crate::settings::{Anchor, Edge, OverFullscreen, OverlayShown, Part, Sensitivity, Settings, Shortcut, WebSearch, EDGES};

pub(crate) mod controls;
pub(crate) mod guide;
mod layout_page;
mod reads;
mod send;
pub(crate) use send::dragged_in;
use layout_page::{Carry, Zone};
use crate::panel::SIZES;
use crate::update;

/// The window's size, and the least it can be resized to (DIPs).
const SIZE: (f32, f32) = (1300.0, 760.0);
const MIN_SIZE: (f32, f32) = (1080.0, 560.0);
/// The first Windows 11 build that lets a window ask for Mica.
pub(crate) const FIRST_MICA_BUILD: u32 = 22621;

/// The list of choices: how wide its cards are (the least, in the narrowest window, and the most), how much wider
/// they grow for each DIP the window is wider than its narrowest, and the room past them to the preview (its scroll
/// bar in it). See `Ui::cards`.
const CARDS: (f32, f32) = (400.0, 520.0);
const CARDS_GROW: f32 = 40.0 / 220.0;
const LIST_GAP: f32 = 48.0;
/// The pages' list, left of the page.
const NAV: f32 = 200.0;
const NAV_ITEM: f32 = 40.0;
/// The least a page's row in the list is, where the window is too short for them at `NAV_ITEM`.
const NAV_ITEM_LEAST: f32 = 32.0;
/// The room the components' heading takes in the pages' list, and the gap that sets it (and the rule after its
/// pages) apart.
const NAV_HEADING: f32 = 28.0;
const NAV_GAP: f32 = 12.0;
const PAD_TOP: f32 = 28.0;
const PAD_SIDE: f32 = 36.0;
const PAD_BOTTOM: f32 = 48.0;
/// Rows: their least height, sides, the space between rows of a group, and
/// before a group's heading.
const ROW: f32 = 60.0;
const ROW_SIDE: f32 = 20.0;
/// How round a card's corners are.
const CARD_RADIUS: f32 = 8.0;
/// The size of what is said under a row's name (and of notes).
const HINT: f32 = 13.0;
const ROW_GAP: f32 = 8.0;
/// The line of its own a row of choices with a word on it takes below.
const CHOICE_LINE: f32 = 40.0;
/// A slider's track, the room for its value, and its thumb's radius.
const SLIDER_WIDTH: f32 = 160.0;
const SLIDER_VALUE: f32 = 44.0;
const SLIDER_THUMB: f32 = crate::ui::thumb::FACE;
/// The narrowest a row's word may be beside its choices.
const MIN_WORDS: f32 = 140.0;
/// The page's name, at the top of the page.
const TITLE: f32 = 52.0;
/// What the overlay's groups' rows are told from the panel's modules by:
/// the start of their ids.
const OVERLAY: &str = "overlay:";
/// What the workbench's modules' rows are told from the readings' by: the start of their ids.
const WORKBENCH: &str = "workbench:";
/// The AI component's modules' ids begin so (they are kept so in its list: see `prefs::AI`).
const AI: &str = "ai:";

/// A row inside a module's open card (its name alone: as tall as Windows' own settings make such a row), and how far
/// in from the card's edge its label starts: under the module's name, past the grip.
const ITEM_ROW: f32 = 52.0;
/// The line saying whose the weather's places found are.
const WEATHER_CREDIT: f32 = 30.0;
const ITEM_INSET: f32 = 12.0 + 20.0 + 12.0;
/// Room at the right of a module's row for its chevron, after its switch.
const CHEVRON_ROOM: f32 = 28.0;
/// How large a chevron is drawn.
const CHEVRON: f32 = 14.0;
/// The screens in the layout's editor: a screen's picture's corners; and the dashes of an edge the pointer passes on
/// from (the least they are long, and apart).
const MAP_RADIUS: f32 = 3.0;
const MAP_DASH: f32 = 4.0;
const MAP_GAP: f32 = 3.0;
const SKINS_ROW: f32 = 16.0 + 72.0 + 10.0 + 18.0 + 16.0;
/// Desktop shown beside the panel in the preview (DIPs of screen).
const PREVIEW_MARGIN: f32 = 160.0;
/// How often the music page's preview is drawn while something plays (as a chart's speed: a quarter pixel each
/// thirtieth of a second, see `draw`).
const MUSIC_PREVIEW_PACE: f32 = 7.5;
/// How far a wheel notch scrolls the choices, and how quickly they follow.
const WHEEL: f32 = 100.0;
const SCROLL_EASE: f32 = 0.06;
/// How a page comes in as it is turned to, as Windows' Settings bring theirs (see `Turn`): from a little below, fading
/// in (a page of the pages' list), from the right (a page opened from a row of another, as the calendar's from the
/// workbench's), or from the left (back to the page it was opened from), the page left going first, as content chosen
/// in place of other content of its kind (see `motion::Swap`).
/// The mark on the page shown in the pages' list: how tall it is, and the motions of its ends, going to the page turned
/// to (see `Ui::paint_nav`).
const NAV_MARK: f32 = 16.0;
const NAV_MARK_TOP: &str = "nav:mark:top";
const NAV_MARK_BOTTOM: &str = "nav:mark:bottom";
/// How the controls move (see `motion`): a thumb sliding to the chosen option, a switch's knob, rows making way for a
/// dragged one, and the dragged row settling, as a mark chosen or a list reordered; a glow coming and going, as a
/// colour changes.
const SLIDE: (Duration, Easing) = (super::motion::STANDARD, super::motion::MOVE);
const FLIP: (Duration, Easing) = SLIDE;
const GLIDE: (Duration, Easing) = SLIDE;
const SETTLE: (Duration, Easing) = SLIDE;
const GLOW_FADE: (Duration, Easing) = (super::motion::QUICK, super::motion::MOVE);

/// How a card (or a box in one) opens, as a layout changes, coming in as what opens; and closes, in two thirds of the
/// time, going as what folds away. Its chevron turns alike.
fn folding(open: bool) -> (Duration, Easing) {
    if open {
        (super::motion::LARGE, super::motion::ENTER)
    } else {
        (super::motion::leaving(super::motion::LARGE), super::motion::LEAVE)
    }
}
/// How the site's notice, opened at from its notification, is marked: tinted in the accent, the tint held a moment and
/// let go.
const FLASH: (Duration, Easing) = (super::motion::LIT_FOR, super::motion::LEAVE);
/// How soon to try again when drawing failed for want of a device.
/// A frame that takes longer than this shows as a stutter: noted.
const SLOW_FRAME: Duration = Duration::from_millis(33);
const DEVICE_RETRY: Duration = Duration::from_millis(250);
/// How often the window, hidden (made for the guide, till it shows it), looks again at what it shows.
const HIDDEN_LOOKED_AT: Duration = Duration::from_millis(250);
/// The pen of the preview's charts runs this far behind the newest sample
/// beyond one interval, as the panel's does.
const PEN_LAG_MS: f64 = 100.0;

/// How long a button that copies says it copied (the diagnostics', an address's).
const COPIED_FOR: Duration = super::motion::COPIED_FOR;

/// The window, while it is open.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The window the settings pour into their place on while they do (see `pour_away`): in front in their stead, the panel
/// and the widgets giving way to it.
static POURING: AtomicIsize = AtomicIsize::new(0);
/// The place the window was asked from (see `show`), while it is open, pouring back into it included.
static ASKED_FROM: std::sync::Mutex<Option<RECT>> = std::sync::Mutex::new(None);

/// The place the settings, open, were asked from (physical px: the button they pour back into as they close), if they
/// were from one. Known before the window is, so what it was asked from shows it was from the window's first frame on.
pub fn asked_from() -> Option<RECT> {
    *ASKED_FROM.lock().unwrap()
}

/// The place the settings were asked from, `from`, has moved `to` (a widget moved with its button, or none, its button
/// gone): they pour back into it there. Another place asked from since is kept.
pub fn asked_from_moved(from: RECT, to: Option<RECT>) {
    let mut asked = ASKED_FROM.lock().unwrap();
    if *asked == Some(from) {
        *asked = to;
    }
}

/// The place the settings last poured into as they closed, and when they were in (see `bounce`).
static LANDED: std::sync::Mutex<Option<(RECT, Instant)>> = std::sync::Mutex::new(None);
/// How the button the settings poured into answers as they land in it: pressed by them (grown by `LANDED_GROWS`) as a
/// hover comes on, and let go as a button is (`POP`), past its size by a fiftieth of that at most.
const PRESSED: Duration = crate::ui::motion::QUICK;
const LET_GO: Duration = crate::ui::motion::STANDARD;
const BOUNCE: Duration = Duration::from_nanos((PRESSED.as_nanos() + LET_GO.as_nanos()) as u64);
const LANDED_GROWS: f32 = 0.15;

/// How long till charts creeping at `speed` (physical pixels a second) have crept a quarter of a pixel, when what they
/// are on is drawn again at rest: with no chart, a quarter of a second.
pub fn creeping(speed: Option<f32>) -> Duration {
    speed.map_or(Duration::from_millis(250), |speed| Duration::from_secs_f32(0.25 / speed))
}

/// The button at `button` (physical px) as the settings pour into it: how large it is drawn now (1: as it is), while it
/// answers (see `PRESSED`), they having landed in it. Not with Windows' animation effects off: a button growing is a
/// move.
pub fn bounce(button: Option<RECT>) -> Option<f32> {
    let (place, at) = (*LANDED.lock().unwrap())?;
    let since = at.elapsed();
    (Some(place) == button && since < BOUNCE && !crate::ui::motion::reduced()).then(|| grown(since))
}

/// How large a button the settings landed in is drawn `since` they did: up to `LANDED_GROWS` larger as it is pressed,
/// and back as it is let go.
fn grown(since: Duration) -> f32 {
    use crate::ui::motion::{ENTER, POP};
    if since < PRESSED {
        1.0 + LANDED_GROWS * ENTER.at(since.as_secs_f32() / PRESSED.as_secs_f32())
    } else {
        1.0 + LANDED_GROWS * (1.0 - POP.at((since - PRESSED).as_secs_f32() / LET_GO.as_secs_f32()))
    }
}

#[cfg(test)]
mod placed_tests {
    use super::placed_clear_of;
    use windows::Win32::Foundation::RECT;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    /// The settings open in the middle of the screen, unless they would cover the button they were asked from: moved
    /// clear of it the least way that fits (as on the owner's wide screen, a widget's gear under the middle: moved
    /// left of it), in the middle still where no way fits.
    #[test]
    fn the_settings_open_clear_of_their_button() {
        // A 3440 × 1440 screen at 150%, the window 1932 × 1131 (as measured).
        let work = rect(-745, -1440, 2695, -48);
        let size = (1932, 1131);
        let middle = (-745 + (3440 - 1932) / 2, -1440 + (1392 - 1131) / 2);
        assert_eq!(placed_clear_of(work, size, None, 18), middle);
        assert_eq!(placed_clear_of(work, size, Some(rect(2600, -100, 2627, -73)), 18), middle);
        let gear = rect(1431, -963, 1458, -936);
        let (x, y) = placed_clear_of(work, size, Some(gear), 18);
        assert_eq!((x + 1932, y), (1431 - 18, middle.1));
        assert!(x >= work.left);
        // Right of it where that is the shorter way.
        let (x, _) = placed_clear_of(work, size, Some(rect(100, -963, 127, -936)), 18);
        assert_eq!(x, 127 + 18);
        // A screen it covers whichever way: in the middle.
        let small = rect(0, 0, 2000, 1200);
        assert_eq!(placed_clear_of(small, size, Some(rect(990, 590, 1010, 610)), 18), ((2000 - 1932) / 2, (1200 - 1131) / 2));
    }

    /// On the owner's tall screen at 200%, 1080 DIPs across (no wider than the window can be), the settings asked from
    /// the gear at the foot of the panel's rail open as wide as the screen, as the system holds them, over the gear:
    /// clear of it above, on the screen whole (they were placed nine tenths as wide, right of the gear, then widened
    /// past the screen's side).
    #[test]
    fn the_settings_open_as_large_as_they_are_on_a_narrow_screen() {
        let work = rect(-2905, -1459, -745, 2381);
        let size = super::opening_size(work, 2.0);
        assert_eq!(size, (2160, 1520));
        assert!(size.0 >= super::least_size(work, 2.0).0 && size.1 >= super::least_size(work, 2.0).1);
        let gear = rect(-2863, 1188, -2803, 1248);
        let (x, y) = placed_clear_of(work, size, Some(gear), 24);
        assert_eq!((x, y + size.1), (-2905, 1188 - 24));
        // Where the screen is wider than the least: as large as it opens anywhere.
        assert_eq!(super::opening_size(rect(-745, -1440, 2695, -48), 1.5), (1950, 1140));
    }
}

#[cfg(test)]
mod bounce_tests {
    use std::time::Duration;

    /// A button the settings land in grows as it is pressed (by `LANDED_GROWS` as the press ends), is let go, dips
    /// under its size by no more than a fiftieth of what it grew, and is at its size by the end.
    #[test]
    fn a_button_landed_in_is_pressed_and_let_go() {
        let at = |ms: u64| super::grown(Duration::from_millis(ms));
        assert!((at(0) - 1.0).abs() < 1e-6);
        assert!((at(super::PRESSED.as_millis() as u64) - 1.0 - super::LANDED_GROWS).abs() < 1e-3);
        let least = (0..=super::BOUNCE.as_millis() as u64).map(at).fold(2.0f32, f32::min);
        assert!(least < 1.0 && least >= 1.0 - super::LANDED_GROWS * 0.02 - 1e-4, "{least}");
        assert!((at(super::BOUNCE.as_millis() as u64) - 1.0).abs() < 1e-3);
    }
}

/// For tests: as if the settings were open, asked from `place` (none: closed).
#[cfg(test)]
pub fn pretend_asked_from(place: Option<RECT>) {
    *ASKED_FROM.lock().unwrap() = place;
}
/// Its thread is making it: asked again meanwhile, no second one is made.
static OPENING: AtomicBool = AtomicBool::new(false);
/// Its thread, kept a while before it is opened and after it is closed (see `run`).
static THREAD: std::sync::Mutex<Kept> = std::sync::Mutex::new(Kept::None);
/// Told to its thread, kept while the window is not up: the window made, at the page `WPARAM` names (see `To::told`),
/// poured out of the place `LPARAM` tells (see `genie::told`).
const AGAIN: u32 = WM_APP + 43;
/// How long its thread is kept, its graphics device made, with no window up: the gear pointed at and not pressed,
/// the window closed and not opened again.
const KEPT_FOR: Duration = Duration::from_secs(10);

/// The window's thread: none, being started (and asked for the window meanwhile: see `open_at`), or going, by its id.
enum Kept {
    None,
    Starting(Option<Asked>),
    Running(u32),
}

/// The window as it is asked for: at a page (none: the one last shown), poured out of the place it was asked from
/// (see `genie`: none, shown at once).
#[derive(Clone, Copy)]
struct Asked {
    to: Option<To>,
    place: Option<RECT>,
}
/// What other threads tell the window: settings changed elsewhere, to be taken up (see `follow_settings`); the
/// overlay's page asked for (see `open_at_overlay`).
const FOLLOW: u32 = WM_APP + 40;
const TO_OVERLAY: u32 = WM_APP + 41;
/// (Measuring only: see `procedure`.)
const PERF_TURN: u32 = WM_APP + 90;
/// (Measuring: the live backdrop's switch pressed, as a press on it presses it; see `perf`.)
const PERF_LIVE: u32 = WM_APP + 91;
/// Asked to turn to the workbench's page.
const TO_WORKBENCH: u32 = WM_APP + 42;
/// Asked to turn to the page of the reports sent.
const TO_REPORTS: u32 = WM_APP + 44;
/// Asked to begin the guide; told that what a step of it asks was done elsewhere (see `guide::saw`).
const TO_GUIDE: u32 = WM_APP + 46;
/// Asked to turn to the updates (the general page's): from a notification of a release found or of a notice.
const TO_UPDATES: u32 = WM_APP + 48;
/// Asked to turn to the disk organizer's page (what it is to show kept by it: see `disk::take_asked`).
const TO_DISK: u32 = WM_APP + 54;
/// Asked to turn to the devices' page: from the panel's list of the PCs paired.
const TO_DEVICES: u32 = WM_APP + 55;
/// Asked to turn to an AI provider's key (which, kept in `AI_KEY_ASKED`): from its lane's line saying it is not set.
const TO_AI_KEY: u32 = WM_APP + 56;
/// Asked to turn to the calendar's page: from the red dot of a calendar not read.
const TO_CALENDAR: u32 = WM_APP + 57;
/// Asked to turn to the history's page, at the stop marked on the panel's charts (see `open_at_history`).
const TO_HISTORY: u32 = WM_APP + 58;
const GUIDE_TOLD: u32 = WM_APP + 47;
/// What the window of a report's thread tells it (see `ask::thread::open`): the user sent what they wrote there,
/// closed the report or opened it again, or closed the window. Kept as told (`THREAD_SEND`, `THREAD_TURN`,
/// `THREAD_CLOSE`), and seen to as the window is next looked at (see `tick`), outside whatever holds its state then.
const THREAD_TOLD: u32 = WM_APP + 45;
static THREAD_OWED: AtomicUsize = AtomicUsize::new(0);
const THREAD_SEND: usize = 1;
const THREAD_CLOSE: usize = 2;
const THREAD_TURN: usize = 4;

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Whether it is open and not minimized: what it shows can be seen.
/// Whether the page shown shows the AI component (its own, or the layout's, where its tile pictures it).
static AI_PAGE: AtomicBool = AtomicBool::new(true);

/// Whether the settings window is seen with what AI tools spent on its page.
pub fn shows_ai() -> bool {
    is_seen() && AI_PAGE.load(Ordering::Relaxed)
}

pub fn is_seen() -> bool {
    let hwnd = WINDOW.load(Ordering::Relaxed);
    // (Hidden while made for the guide, till it shows it: see `guide`.)
    hwnd != 0 && unsafe { IsWindowVisible(HWND(hwnd as *mut _)) }.as_bool() && !unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(HWND(hwnd as *mut _)) }.as_bool()
}

/// Brings the settings window up, from any thread: raised if it is open, else made, by the panel's thread, poured
/// out of `place` (the button it is asked from, physical px: see `genie`), or, with none, shown at once.
pub fn show(place: Option<RECT>) {
    let hwnd = WINDOW.load(Ordering::Acquire);
    crate::perf::mark(|| format!("settings shown, {}", if hwnd == 0 { "asked of the panel" } else { "raised" }));
    if hwnd == 0 {
        crate::app().controller.open_settings(place);
        return;
    }
    let hwnd = HWND(hwnd as *mut _);
    unsafe {
        // (Asked of its own thread, not waited for: called from the tray's and the panel's.)
        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
    crate::playing::look_now();
}

/// Makes the window, centred on the monitor the pointer is on, on the
/// The settings window, while it is open.
pub fn hwnd() -> Option<HWND> {
    let hwnd = WINDOW.load(Ordering::Acquire);
    (hwnd != 0).then_some(HWND(hwnd as *mut _))
}

/// thread of its own, which carries it till it is closed (see `run`): moved or sized by hand, the system holds that
/// thread in a loop of its own till it is let go, and the panel, the widgets and the lyrics go on meanwhile. Open,
/// it is raised. Poured out of `place` (see `show`).
pub fn open(place: Option<RECT>) {
    open_at(Asked { to: None, place });
}

/// Opens the window (as `open`) at the overlay's page: from the overlay's menu.
pub fn open_at_overlay(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Overlay), place });
}

/// Opens the window (as `open`) at the workbench's page: from the station's menu.
pub fn open_at_workbench(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Workbench), place });
}

/// Opens the window (as `open`) at the calendar's page: from the red dot of a calendar not read.
pub fn open_at_calendar(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Calendar), place });
}

/// Opens the window (as `open`) at the page of the reports this PC sent: from a notification of news of one.
pub fn open_at_reports(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Reports), place });
}

/// Opens the window (as `open`) at the updates, on the general page: from a notification of a release found or of a
/// notice of Glance's site (which is marked as it is shown).
pub fn open_at_updates(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Updates), place });
}

/// Opens the window (as `open`) at the disk organizer's page, to show what it was asked to (see `disk::open`): from a
/// drive in the panel or a widget, from search.
pub fn open_at_disk(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Disk), place });
}

/// Opens the window (as `open`) at the devices' page: from the panel's list of the PCs paired (管理设备).
pub fn open_at_devices(place: Option<RECT>) {
    open_at(Asked { to: Some(To::Devices), place });
}

/// Opens the window (as `open`) at the history's page, the ten minutes before the stop the panel's charts mark shown:
/// from that mark, pressed.
pub fn open_at_history(place: Option<RECT>) {
    open_at(Asked { to: Some(To::History), place });
}

/// The AI provider whose key was asked for (by its lane's id), till the window takes it (see `To::AiKey`).
static AI_KEY_ASKED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Opens the window (as `open`) at the key of the AI provider whose lane is module `id`, its card opened and its first
/// key not set being written: from the line of its lane in the panel saying it is not set.
pub fn open_at_ai_key(id: &str, place: Option<RECT>) {
    *AI_KEY_ASKED.lock().unwrap() = Some(id.to_string());
    open_at(Asked { to: Some(To::AiKey), place });
}

/// What was given to send to devices nearby (from Explorer's Send to), till the window takes it (see `To::Send`).
static TO_SEND: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Opens the window (as `open`) at nearby transfer's page, `paths` chosen there to send: from Explorer's Send to.
pub fn open_to_send(paths: Vec<std::path::PathBuf>) {
    TO_SEND.lock().unwrap().extend(paths);
    open_at(Asked { to: Some(To::Send), place: None });
}

/// Begins the guide to Glance (see `guide`), from any thread: as Glance first starts with it, the window made for it
/// and shown by the guide as it comes up.
pub fn open_guide() {
    open_at(Asked { to: Some(To::Guide), place: None });
}

/// A page the window is opened at, other than the one last shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum To {
    Overlay,
    Workbench,
    Reports,
    /// The guide begun (see `guide`).
    Guide,
    Updates,
    /// Nearby transfer's page, what was given to send chosen there (see `open_to_send`).
    Send,
    /// The disk organizer's page, showing what it was asked to (see `open_at_disk`).
    Disk,
    /// The devices' page (see `open_at_devices`).
    Devices,
    /// An AI provider's key (see `open_at_ai_key`).
    AiKey,
    /// The calendar's page (see `open_at_calendar`).
    Calendar,
    /// The history's page, at the stop the panel's charts mark (see `open_at_history`).
    History,
}

impl Asked {
    /// As `AGAIN` tells it.
    fn of_told(msg: &MSG) -> Asked {
        Asked { to: To::of_told(msg.wParam.0), place: super::genie::of_told(msg.lParam.0) }
    }
}

impl To {
    /// As it is told to the window's thread (see `AGAIN`).
    fn told(to: Option<To>) -> usize {
        match to {
            None => 0,
            Some(To::Overlay) => 1,
            Some(To::Workbench) => 2,
            Some(To::Reports) => 3,
            Some(To::Guide) => 4,
            Some(To::Updates) => 5,
            Some(To::Send) => 6,
            Some(To::Disk) => 7,
            Some(To::Devices) => 8,
            Some(To::AiKey) => 9,
            Some(To::Calendar) => 10,
            Some(To::History) => 11,
        }
    }

    fn of_told(told: usize) -> Option<To> {
        match told {
            1 => Some(To::Overlay),
            2 => Some(To::Workbench),
            3 => Some(To::Reports),
            4 => Some(To::Guide),
            5 => Some(To::Updates),
            6 => Some(To::Send),
            7 => Some(To::Disk),
            8 => Some(To::Devices),
            9 => Some(To::AiKey),
            10 => Some(To::Calendar),
            11 => Some(To::History),
            _ => None,
        }
    }
}

fn open_at(asked: Asked) {
    crate::perf::mark(|| "settings asked".into());
    let to = asked.to;
    if let Some(hwnd) = hwnd() {
        let message = match to {
            Some(To::Overlay) => Some(TO_OVERLAY),
            Some(To::Workbench) => Some(TO_WORKBENCH),
            Some(To::Reports) => Some(TO_REPORTS),
            Some(To::Guide) => Some(TO_GUIDE),
            Some(To::Updates) => Some(TO_UPDATES),
            Some(To::Send) => Some(send::TO_SEND_PAGE),
            Some(To::Disk) => Some(TO_DISK),
            Some(To::Devices) => Some(TO_DEVICES),
            Some(To::AiKey) => Some(TO_AI_KEY),
            Some(To::Calendar) => Some(TO_CALENDAR),
            Some(To::History) => Some(TO_HISTORY),
            None => None,
        };
        if let Some(message) = message {
            let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) };
        }
        // (The guide brings the window up itself as it comes up, under its dialog.)
        if to == Some(To::Guide) {
            return;
        }
        return show(None);
    }
    if OPENING.swap(true, Ordering::AcqRel) {
        crate::perf::mark(|| "settings asked while being made: left".into());
        return;
    }
    // (Where it was asked from told at once, not as its thread comes up: what it was asked from, looking meanwhile,
    // would find it asked from nowhere and forget it.)
    *ASKED_FROM.lock().unwrap() = asked.place;
    let mut kept = THREAD.lock().unwrap();
    crate::perf::mark(|| format!("settings asked of its thread, {}", match &*kept { Kept::None => "none", Kept::Starting(_) => "starting", Kept::Running(_) => "running" }));
    match &mut *kept {
        // (Its thread going: told. Starting: told as it starts. None: one started, asked.)
        Kept::Running(thread) if unsafe { windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(*thread, AGAIN, WPARAM(To::told(to)), LPARAM(super::genie::told(asked.place))) }.is_ok() => {}
        Kept::Starting(meanwhile) => *meanwhile = Some(asked),
        _ => {
            *kept = Kept::None;
            if !start(&mut kept, Some(asked)) {
                OPENING.store(false, Ordering::Release);
                *ASKED_FROM.lock().unwrap() = None;
            }
        }
    }
}

/// The window's thread started, where none is (or is starting), its graphics device made, for the window to come up
/// at once as it is opened (what takes longest as it is made, a good part of a tenth of a second): the gear under
/// the pointer. Kept a while (see `KEPT_FOR`).
pub fn prepare() {
    let mut kept = THREAD.lock().unwrap();
    if matches!(*kept, Kept::None) && hwnd().is_none() {
        start(&mut kept, None);
    }
}

/// The window's thread started, asked for the window (`asked`, or with none only made ready): whether it was.
fn start(kept: &mut Kept, asked: Option<Asked>) -> bool {
    *kept = Kept::Starting(None);
    let started = std::thread::Builder::new().name("settings".into()).spawn(move || run(asked)).is_ok();
    if !started {
        *kept = Kept::None;
    }
    started
}

/// The window's thread: its graphics device made; the window made (`asked`, or as it is asked for: see `AGAIN`), and
/// drawn whenever it is due, between the messages that arrive, till it is gone; again as it is asked for, the thread
/// kept a while (`KEPT_FOR`) with no window up, then gone, its device with it.
fn run(mut asked: Option<Asked>) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let _ending = Ending;
    // (Its message queue made before it is named: told at once, it has one to be told in.)
    let mut msg = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, windows::Win32::UI::WindowsAndMessaging::PM_NOREMOVE);
    }
    {
        let mut kept = THREAD.lock().unwrap();
        if let Kept::Starting(meanwhile) = &mut *kept {
            asked = asked.or(meanwhile.take());
        }
        *kept = Kept::Running(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() });
    }
    crate::perf::mark(|| "settings thread".into());
    // (The device for the screen the window is to open on, at the pointer, made meanwhile.)
    let _ = crate::panel::work_area_at_cursor().map(|(work, _)| gfx::for_area(work));
    crate::perf::mark(|| "settings device".into());
    loop {
        let to = match asked.take() {
            Some(to) => to,
            None => match told(&mut msg) {
                Some(to) => to,
                None => return,
            },
        };
        let Some(again) = up(to) else { return };
        // Closed: what its device holds given back, and given back again once the card is done with what the window
        // let go of (see `Gfx::trim_when_idle`, on the timer its thread keeps while it is kept).
        // (Its devices kept only where a screen would be drawn on with one: see `gfx::let_go_of_strays`.)
        gfx::let_go_of_strays();
        for gfx in gfx::of_thread() {
            gfx.trim_now_and_again();
        }
        crate::perf::mark(|| "settings gone".into());
        asked = again;
    }
}

/// What the window's thread is told to do with no window up, its messages seen to (`msg` to take them in) till it is:
/// the window made, as it is asked for (see `AGAIN`). None, told of nothing for `KEPT_FOR` (the thread no longer kept:
/// asked for meanwhile, another is started), or told to end.
fn told(msg: &mut MSG) -> Option<Asked> {
    let until = Instant::now() + KEPT_FOR;
    loop {
        while unsafe { PeekMessageW(msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                return None;
            }
            if msg.message == AGAIN && msg.hwnd.is_invalid() {
                return Some(Asked::of_told(msg));
            }
            unsafe {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // (No longer told of: what was told before it is not, seen to now. Told to end meanwhile, which comes
            // whatever is looked for, it ends.)
            let mut kept = THREAD.lock().unwrap();
            if unsafe { PeekMessageW(msg, None, AGAIN, AGAIN, PM_REMOVE) }.as_bool() && msg.message == AGAIN {
                return Some(Asked::of_told(msg));
            }
            if matches!(*kept, Kept::Running(thread) if thread == unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }) {
                *kept = Kept::None;
            }
            return None;
        }
        let ms = left.as_micros().div_ceil(1000).min(u32::MAX as u128) as u32;
        unsafe { MsgWaitForMultipleObjects(None, false, ms, QS_ALLINPUT) };
    }
}

/// The window made, as it is `asked` for, and up till it is gone. Its thread to go on (not told to end, the window
/// made), with the window asked for again meanwhile, as it went (see `AGAIN`), if it was.
fn up(asked: Asked) -> Option<Option<Asked>> {
    crate::perf::mark(|| "settings to make".into());
    // (Before the window is: shown, it tells the widgets, and the one it was asked from shows so at once.)
    *ASKED_FROM.lock().unwrap() = asked.place;
    // (Drawn with the device for the screen it opens on, at the pointer: see `make`.)
    let made = crate::panel::work_area_at_cursor().and_then(|(work, _)| gfx::for_area(work).ok()).and_then(|gfx| make(gfx, Some(asked.place), asked.to));
    crate::perf::mark(|| "settings made".into());
    if made.is_none() {
        *ASKED_FROM.lock().unwrap() = None;
    }
    if let Some(hwnd) = made {
        WINDOW.store(hwnd.0 as isize, Ordering::Release);
        // (What plays, looked at only while something on the screen can show it: at once, for the previews; what AI
        // tools spent, too.)
        crate::playing::look_now();
        // (Each window made opens on the layout's page.)
        AI_PAGE.store(true, Ordering::Relaxed);
        crate::ai::look_now();
    }
    OPENING.store(false, Ordering::Release);
    // (Not made: the thread ends, and what it made of it with it.)
    made?;
    let _fronts = Fronts::heard();
    let mut msg = MSG::default();
    let mut again = None;
    // What the next frame is waited on with, to the moment it is due: a wait of whole milliseconds rounds to the
    // system's tick (15.6 ms), and a frame asked for every 15 ms came every 31.
    let frame_timer = unsafe {
        CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
            .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))
            .ok()
            .map(|timer| windows_core::Owned::new(timer))
    };
    loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                return None;
            }
            // (Asked for as it went, its window destroyed and its thread not done with it: made again after.)
            if msg.message == AGAIN && msg.hwnd.is_invalid() {
                again = Some(Asked::of_told(&msg));
                continue;
            }
            // A menu up takes its own messages (see `menu::Menu`).
            if with_ui(|ui| ui.menu_message(&msg)).unwrap_or(false) {
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            with_ui(Ui::menu_left);
        }
        // Seen by no one (see `unseen`): not drawn, till it is seen again or a message comes.
        if crate::unseen::unseen() {
            crate::unseen::wait_till_seen();
            continue;
        }
        // Gone (closed).
        let Some(due) = tick(Instant::now()) else { return Some(again) };
        if !due.is_zero() {
            let ms = due.as_micros().div_ceil(1000).min(u32::MAX as u128) as u32;
            match frame_timer.as_deref().copied().filter(|_| due < Duration::from_secs(1)) {
                Some(timer) => unsafe {
                    let _ = SetWaitableTimer(timer, &-((due.as_nanos() / 100) as i64).max(1), 0, None, None, false);
                    MsgWaitForMultipleObjects(Some(&[timer]), false, ms, QS_ALLINPUT);
                },
                None => unsafe {
                    MsgWaitForMultipleObjects(None, false, ms, QS_ALLINPUT);
                },
            }
        }
    }
}

/// The window's thread ending, however it ends: what it drew with let go of first, its window's, then its device (see
/// `gfx::let_go`), not left to the thread's own end; no longer kept.
struct Ending;

impl Drop for Ending {
    fn drop(&mut self) {
        // (Still kept, it was told to end, or the window not made: asked for meanwhile, it is not made now, and may be
        // asked for again.)
        let mut kept = THREAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(*kept, Kept::Running(thread) if thread == unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }) {
            *kept = Kept::None;
            OPENING.store(false, Ordering::Release);
        }
        drop(kept);
        drop(UI.with(|ui| ui.borrow_mut().take()));
        gfx::let_go();
        crate::perf::mark(|| "settings thread gone".into());
    }
}

/// The overlay's page, turned to.
fn to_overlay() {
    with_ui(|ui| ui.turn_as_asked(To::Overlay));
}

fn to_workbench() {
    with_ui(|ui| ui.turn_as_asked(To::Workbench));
}

/// The page of the reports sent, turned to, as they are now.
fn to_reports() {
    with_ui(|ui| ui.turn_as_asked(To::Reports));
}

/// Takes up settings changed elsewhere (the panel's bar, the overlay's menu, a drag), from any thread: an open window
/// shows them, and saves on top of them (told on its own thread).
pub fn follow_settings() {
    if let Some(hwnd) = hwnd() {
        let _ = unsafe { PostMessageW(Some(hwnd), FOLLOW, WPARAM(0), LPARAM(0)) };
    }
}

fn take_settings() {
    // (Owed outside the window's state: told while a dialog of it is up, which holds that state, it was dropped.)
    FOLLOW_OWED.store(true, Ordering::Release);
    with_ui(|ui| {
        ui.next_frame = Instant::now();
        ui.follow_when_free();
    });
}

/// `settings` as the window takes them, their preferences as it resolved them (`prefs`) and writes them back (see
/// `prefs::kept`): what it changes is then only what was changed in it. (Taken as they were, preferences never yet
/// written were none, and the first change of any put the window's in place of all of them, over one made
/// elsewhere.) With them, what earlier versions kept and the window does not write again (carried over into
/// `prefs`): as the window writes without it, it goes, and is not carried over again over what was changed since.
fn taken(settings: &Settings, prefs: &Prefs) -> Settings {
    fn over(held: &serde_json::Value, written: serde_json::Value) -> serde_json::Value {
        match (held, written) {
            (serde_json::Value::Object(held), serde_json::Value::Object(written)) => {
                let mut both = held.clone();
                for (key, value) in written {
                    let under = held.get(&key).cloned().unwrap_or(serde_json::Value::Null);
                    both.insert(key, over(&under, value));
                }
                serde_json::Value::Object(both)
            }
            (_, written) => written,
        }
    }
    let mut taken = settings.clone();
    taken.view = over(&settings.view, crate::ui::prefs::kept(prefs, &settings.view));
    taken
}

/// Whether Glance starts at sign-in, the phone remote is on and nearby transfer is, as the window last read them: shown
/// so as it opens, while they are read again (read before it showed, its opening waited on Task Scheduler).
static SWITCHES_READ: std::sync::Mutex<Option<(bool, bool, bool)>> = std::sync::Mutex::new(None);

/// Settings changed elsewhere, to be taken up by the window once nothing is in hand (see `follow_when_free`).
static FOLLOW_OWED: AtomicBool = AtomicBool::new(false);
/// The overlay's page asked for, to be turned to (see `open_at_overlay`); kept as `FOLLOW_OWED` is.
static OVERLAY_OWED: AtomicBool = AtomicBool::new(false);
static WORKBENCH_OWED: AtomicBool = AtomicBool::new(false);
/// The screens changed, to be read again by the window (see `tick`): told outside its state, which a dialog of it
/// may hold.
static SCREENS_OWED: AtomicBool = AtomicBool::new(false);
/// The wallpaper changed, to be read again by the window: told as `SCREENS_OWED` is.
static WALLPAPER_OWED: AtomicBool = AtomicBool::new(false);
/// Whether the window was minimized as it was last sized (see WM_SIZE).
static MINIMIZED: AtomicBool = AtomicBool::new(false);

/// Draws the window if a frame is due, and says when the next one is; `None`
/// while there is no window.
fn tick(now: Instant) -> Option<Duration> {
    // Pouring out of its place, or into it: the next frame of that, the window shown as it has poured out, or closed as
    // it has poured in (outside its state, which its closing takes).
    let poured = with_ui(|ui| {
        let genie = ui.genie.as_mut()?;
        if genie.draw(now) {
            return Some(None);
        }
        let opened = genie.opening();
        if opened {
            super::genie::reveal(ui.hwnd);
            let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
        }
        let place = genie.place();
        ui.genie = None;
        Some(Some((opened, ui.hwnd, place)))
    })
    .flatten();
    match poured {
        Some(None) => return Some(Duration::ZERO),
        Some(Some((false, hwnd, place))) => {
            // (Before the window goes, which tells what they poured into: it bounces as it is drawn again.)
            *LANDED.lock().unwrap() = Some((place, Instant::now()));
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            }
            return with_ui(|_| Duration::ZERO);
        }
        _ => {}
    }
    with_ui(|ui| {
        // The screens or the wallpaper changed (see WM_DISPLAYCHANGE and WM_SETTINGCHANGE): as they are now.
        let (screens, wallpaper) = (SCREENS_OWED.swap(false, Ordering::AcqRel), WALLPAPER_OWED.swap(false, Ordering::AcqRel));
        if screens || wallpaper {
            ui.desktops_changed(screens, wallpaper);
        }
        // What the window of a report's thread told.
        let told = THREAD_OWED.swap(0, Ordering::AcqRel);
        if told & THREAD_SEND != 0 {
            ui.send_in_thread();
        }
        if told & THREAD_TURN != 0 {
            ui.turn_in_thread();
        }
        if told & THREAD_CLOSE != 0 {
            ui.close_thread();
        }
        // The organizer's timers, minimized or not: what waits to go goes as its time is up, unseen.
        if let Some(disk) = ui.disk.as_mut() {
            disk.timers(now);
        }
        // Minimized, nothing is drawn (it is drawn whole as it is restored: see WM_SIZE), and nothing is looked at
        // again till a message comes (restored, it is told so), or what waits to go is due.
        if unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(ui.hwnd) }.as_bool() {
            return ui.disk.as_ref().and_then(|disk| disk.going_at()).map_or(Duration::MAX, |at| at.saturating_duration_since(now));
        }
        if ui.relabel_at.is_some_and(|at| now >= at) {
            ui.relabel();
        }
        ui.follow_when_free();
        // (The window left as it is under the guide's dialog, the guide alone drawn.)
        ui.take_in();
        if ui.send_tick(now) {
            ui.next_frame = now;
        }
        ui.open_page_menu();
        // The organizer's frames on its page.
        if let Some(disk) = ui.disk.as_mut() {
            if ui.page == Page::Disk {
                ui.next_frame = ui.next_frame.min(disk.next_frame());
            }
        }
        // (And the history's.)
        if let Some(history) = ui.history.as_ref().filter(|_| ui.page == Page::History) {
            ui.next_frame = ui.next_frame.min(history.next_frame());
        }
        let held = ui.guide_holds_window();
        if now >= ui.next_frame && !held {
            ui.draw(now);
        } else if now >= ui.guide_frame {
            // (As drawn for its window, as `draw` draws it: see `view::drawing_for`.)
            let _drawing = crate::ui::view::drawing_for(ui.hwnd.0 as isize);
            ui.draw_guide(now);
        }
        // (Drawn or not, the desktops wanted read: see `draw`.)
        ui.read_wanted();
        let next = if held { ui.guide_frame } else { ui.next_frame.min(ui.guide_frame) };
        let next = if ui.send_watching() { next.min(now + send::WATCH_EVERY) } else { next };
        // (A frame due at once, as things move: with the screen's next, not as soon as the last is drawn.)
        match next.saturating_duration_since(now) {
            due if due.is_zero() => crate::ui::motion::until_refresh(),
            due => due,
        }
    })
}

pub(crate) fn windows_build() -> u32 {
    metrics::reg_string(w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), w!("CurrentBuild")).parse().unwrap_or(0)
}

/// The switches turned on another thread (see `Ui::switching`).
#[derive(Clone, Copy)]
enum SwitchAsked {
    Startup,
    Remote,
    Nearby,
}

/// Reads the desktops of lot `lot` (see `reads::Reads::lot`) as `wallpaper::desktops` reads them, a live wallpaper
/// printed once for them all, the preview's kept (see `DESKTOPS`), and sends each as it is read, then that the lot has
/// all come. On a thread of the caller's (which joins the process's apartment for the decoders it uses).
fn read_lot(lot: u64, asks: Vec<reads::Ask>, send: std::sync::mpsc::Sender<Read>) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let areas: Vec<(RECT, u32, u32)> = asks.iter().map(reads::Ask::area).collect();
    for (ask, desktop) in asks.into_iter().zip(wallpaper::desktops(areas)) {
        if let reads::Ask::Stage { screen, work, size } = &ask {
            keep_desktop(screen, *work, *size, &desktop);
        }
        if send.send(Read::Came { lot, ask, desktop }).is_err() {
            return;
        }
    }
    let _ = send.send(Read::Done(lot));
}

/// Each screen's desktop as the preview last read it (its name, its work area, the size it was read at): kept for
/// as long as Glance runs, so that the settings open on the desktop as it was (read again as they open, and taken
/// if it has changed), not on an empty stage while it is read. Small: read at the preview's size, in DIPs.
static DESKTOPS: std::sync::Mutex<Vec<(String, RECT, (f32, f32), Capture)>> = std::sync::Mutex::new(Vec::new());

/// Keeps `desktop`, screen `screen`'s as read at `work` and `size` (see `DESKTOPS`).
fn keep_desktop(screen: &str, work: RECT, size: (f32, f32), desktop: &Capture) {
    if let Some(copy) = desktop.copied() {
        let mut kept = DESKTOPS.lock().unwrap();
        kept.retain(|(name, ..)| name != screen);
        kept.push((screen.to_string(), work, size, copy));
    }
}

/// Screen `screen`'s desktop as last read for the preview, if it was read at its work area `work` and `size`.
fn kept_desktop(screen: &str, work: RECT, size: (f32, f32)) -> Option<Capture> {
    DESKTOPS.lock().unwrap().iter().find(|(name, at, read, _)| name == screen && *at == work && *read == size).and_then(|(.., desktop)| desktop.copied())
}

/// Every screen as the preview shows it: its name, its work area (physical px), and that area's size (DIPs).
fn stages_wanted(screens: &[crate::screens::Screen]) -> Vec<(String, RECT, (f32, f32))> {
    screens
        .iter()
        .filter_map(|known| {
            let m = known.monitor;
            let contact = crate::mouse::monitor_at(POINT { x: (m.left + m.right) / 2, y: (m.top + m.bottom) / 2 })?;
            let work = contact.work;
            let size = (((work.right - work.left) as f32 / contact.scale).round(), ((work.bottom - work.top) as f32 / contact.scale).round());
            Some((known.id.clone(), work, size))
        })
        .collect()
}

/// Reads every screen's desktop for the preview and keeps it, before the settings are first opened: they open on
/// it. On a thread of the caller's.
pub fn read_desktops_ahead() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    // (A live wallpaper printed once for them all: see `wallpaper::desktops`.)
    let wanted = stages_wanted(&crate::screens::all());
    let asked: Vec<(RECT, u32, u32)> = wanted.iter().map(|(_, work, size)| (*work, size.0 as u32, size.1 as u32)).collect();
    for ((screen, work, size), desktop) in wanted.iter().zip(wallpaper::desktops(asked)) {
        keep_desktop(screen, *work, *size, &desktop);
    }
}

/// What a lot of desktops read on another thread for the settings brings (see `read_lot`): each desktop as it is read,
/// for the preview or for the map, then that the lot has all come.
enum Read {
    Came { lot: u64, ask: reads::Ask, desktop: Capture },
    Done(u64),
}

/// How the phone remote is, as its helper says (see `Ui::remote_asked`), and the phones paired as it then has them.
struct RemoteAnswer {
    lights: bool,
    raised: bool,
    screens: bool,
    phones: Vec<crate::phone::Phone>,
}

/// What the diagnostics are put together for.
#[derive(Clone, Copy)]
enum ReportFor {
    Copy,
    Send,
    /// To go with what the user adds to a report they sent (see `Ui::adding_asked`).
    Add,
}

/// The window's own colours: Windows 11's, whatever skin the panel wears.
#[derive(Clone)]
pub(crate) struct Palette {
    text: Color,
    text2: Color,
    text3: Color,
    rule: Color,
    hover: Color,
    control: Color,
    control_on: Color,
    /// The chosen option's ring, and its drop shadow (none in dark).
    control_ring: Color,
    control_drop: Option<Color>,
    switch_off: Color,
    switch_stroke: Color,
    switch_knob: Color,
    window: Color,
    card: Color,
    card_stroke: Color,
    /// A switch that does nothing for now: its outline or track, and its
    /// knob when on.
    disabled: Color,
    disabled_knob: Color,
    /// The accent in the shade for this theme, and the deeper one switches
    /// take in either (the pale dark-mode shade cannot carry a white knob).
    selection: Color,
    switch_on: Color,
    /// The ring of a slider's thumb.
    switch_knob_ring: Color,
    /// What says something went wrong (Windows' own critical colour for the theme).
    caution: Color,
}

impl Palette {
    /// What the one thing a page asks for is filled in.
    pub(crate) fn main(&self) -> Color {
        self.switch_on
    }

    pub(crate) fn new(dark: bool) -> Self {
        let (on, off) = (theme::accent(false), theme::accent(dark));
        let white = |a| Color::hex(0xFFFFFF, a);
        let black = |a| Color::hex(0x000000, a);
        if dark {
            Palette {
                text: white(1.0),
                text2: white(0.76),
                text3: white(0.5),
                rule: white(0.08),
                hover: white(0.06),
                control: white(0.06),
                control_on: white(0.16),
                control_ring: white(0.06),
                control_drop: None,
                switch_off: black(0.1),
                switch_stroke: white(0.6),
                switch_knob: white(0.8),
                window: Color::hex(0x202020, 1.0),
                card: white(0.05),
                card_stroke: black(0.2),
                disabled: white(0.16),
                disabled_knob: white(0.53),
                selection: off,
                switch_on: on,
                switch_knob_ring: Color::hex(0x454545, 1.0),
                caution: Color::hex(0xFF99A4, 1.0),
            }
        } else {
            Palette {
                text: black(0.9),
                text2: black(0.6),
                text3: black(0.44),
                rule: black(0.08),
                hover: black(0.04),
                control: black(0.05),
                control_on: white(0.95),
                control_ring: black(0.06),
                control_drop: Some(black(0.08)),
                switch_off: black(0.03),
                switch_stroke: black(0.6),
                switch_knob: black(0.6),
                window: Color::hex(0xF3F3F3, 1.0),
                card: white(0.7),
                card_stroke: black(0.06),
                disabled: black(0.22),
                disabled_knob: white(1.0),
                selection: on,
                switch_on: on,
                switch_knob_ring: white(1.0),
                caution: Color::hex(0xC42B1C, 1.0),
            }
        }
    }
}

/// The choices of module `id`'s own, shown in its card.
fn module_fields(id: &str) -> &'static [Field] {
    match id {
        "network" => &[Field::RateUnit, Field::PingTarget],
        "processes" => &[Field::ProcessCount],
        "devices" => &[Field::DevicesForm],
        "station" => &[Field::StationKeep, Field::StationCopy, Field::StationAfterDrag],
        "todo" => &[Field::TodoLead, Field::TodoDayAt],
        "search" => &[Field::WebSearch],
        _ => &[],
    }
}

/// The page module `id`'s row leads to, where its settings are too many for its card: the calendar's.
fn leads_to(id: &str) -> Option<Page> {
    (id == "workbench:calendar").then_some(Page::Calendar)
}

/// The page `page` is opened from (a row of it, or a link on it), where it is not one of the pages' list.
fn opened_from(page: Page) -> Option<Page> {
    match page {
        Page::Calendar => Some(Page::Workbench),
        Page::Reports => Some(Page::General),
        _ => None,
    }
}

/// How a page comes in (see `PageSwap`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Turn {
    Rise,
    FromRight,
    FromLeft,
}

impl Turn {
    /// How a page comes in turned to from `from`.
    fn to(page: Page, from: Page) -> Turn {
        if opened_from(page) == Some(from) {
            Turn::FromRight
        } else if opened_from(from) == Some(page) {
            Turn::FromLeft
        } else {
            Turn::Rise
        }
    }

    /// Where the page is drawn as it comes in, still `shift` of `motion::SWAP_SHIFT` from its place (see
    /// `motion::Swapping::In`).
    fn shown(self, shift: f32) -> (f32, f32) {
        let off = crate::ui::motion::SWAP_SHIFT * shift;
        match self {
            Turn::Rise => (0.0, off),
            Turn::FromRight => (off, 0.0),
            Turn::FromLeft => (-off, 0.0),
        }
    }
}

/// A page turned to in place of another, as content of its kind is (see `motion::Swap`): the page left going first,
/// as it was left (`left`: drawn once as it was, then kept as it was drawn, `kept`), then the page turned to coming in.
struct PageSwap {
    swap: crate::ui::motion::Swap<Page>,
    left: Left,
    kept: Option<gfx::Kept>,
    /// Whether only what is under the page's tabs is swapped (another of them shown), its title and the tabs staying.
    under: bool,
}

/// Which of a page's rows are drawn: all, its title and its tabs alone, or those under them (see `PageSwap`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Drawn {
    Whole,
    Head,
    Under,
}

impl Drawn {
    fn has(self, row: &Row) -> bool {
        match self {
            Drawn::Whole => true,
            part => (part == Drawn::Head) == matches!(row, Row::Title | Row::Tabs),
        }
    }
}

/// A page as it was left: which, which tab of it, how far it was scrolled, and which of `MORE` were listed with the
/// rest and whether their fold was open.
#[derive(Clone)]
struct Left {
    page: Page,
    tab: Tab,
    scroll: f32,
    raised: HashSet<String>,
    more_open: bool,
}

/// A row as it was last laid out whole (see `Ui::row_sizes`): the room above it and its own, and the card it was in.
struct RowSize {
    before: f32,
    height: f32,
    card: Option<String>,
}

/// What a button says (see `Ui::labels`): its words now, and the words they took the place of, giving way to them
/// (see `motion::Swap`), while they do.
struct Label {
    words: String,
    before: Option<(String, crate::ui::motion::Swap<u8>)>,
}

/// What `row` is known by as it comes and goes (see `Ui::listed`): what it is, and of what (a row going, what it was
/// known by).
fn row_key(row: &Row) -> String {
    match row {
        Row::Gone(key) => key.clone(),
        row => format!("{row:?}"),
    }
}

/// The calendar's module, as its page's switches name it.
const CALENDAR: &str = "workbench:calendar";

/// Whether module `id`'s setting `field` is in force with the module off: search's are, opened by its shortcut as it is.
fn holds_off(field: Field) -> bool {
    matches!(field, Field::WebSearch)
}

/// The drives Recent files' rows offer (see `Row::Drive`), by their letters: `drives`, those it reads now, and those
/// of `hidden` (left out) that are away, as they were last seen, to be listed again.
fn drives_offered(drives: &[crate::station::recent::Volume], hidden: &[crate::settings::HiddenDrive]) -> Vec<crate::station::recent::Volume> {
    let away = hidden.iter().filter(|hidden| !drives.iter().any(|drive| drive.volume == hidden.volume));
    let mut offered: Vec<crate::station::recent::Volume> = drives.iter().cloned().chain(away.map(|hidden| crate::station::recent::Volume { letter: hidden.letter, volume: hidden.volume.clone(), label: hidden.label.clone() })).collect();
    offered.sort_by_key(|drive| drive.letter);
    offered
}

/// The drive of `volume` listed by Recent files again, where it is among those left out (`hidden`), or else left
/// out, kept with its label and letter (as `drives`, those read now, have them) to name it while it is away.
fn turn_drive(hidden: &mut Vec<crate::settings::HiddenDrive>, drives: &[crate::station::recent::Volume], volume: &str) {
    if hidden.iter().any(|drive| drive.volume == volume) {
        hidden.retain(|drive| drive.volume != volume);
    } else if let Some(drive) = drives.iter().find(|drive| drive.volume == volume) {
        hidden.push(crate::settings::HiddenDrive { volume: drive.volume.clone(), label: drive.label.clone(), letter: drive.letter });
    }
}

/// When the overlay shows, as its choices offer it.
const OVERLAY_SHOWN: [OverlayShown; 3] = [OverlayShown::Off, OverlayShown::InGame, OverlayShown::Always];

/// The settings, a group to a page: what each screen edge opens and how; how every component looks; each component's
/// own (the monitor's on tabs of their own, the workbench's, what plays); the phone; and Glance's as a whole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Layout,
    Look,
    Monitor,
    Workbench,
    Music,
    /// The AI component: what AI tools spent and what is left of their limits.
    Ai,
    /// The devices this PC knows: the phones paired with it and the devices it takes files from without asking, and
    /// those found nearby; this PC's name to them.
    Devices,
    /// The phone remote: what phones paired may control of this PC.
    Phone,
    /// Nearby transfer (see `nearby`): files to and from devices on the local network with LocalSend.
    Nearby,
    /// The disk organizer (see `ui::disk`): what a drive holds, as a map, and what is to go from it.
    Disk,
    /// The readings kept of the last day, and the stops Windows logged (see `ui::history`).
    History,
    General,
    /// The reports this PC sent, as threads: a page of General's, opened from it (see `Row::MyReports`).
    Reports,
    /// The calendar's: its calendars, where new events go, what its months show and how its events are told of. A page
    /// of the workbench's, opened from the calendar's row there (see `leads_to`).
    Calendar,
}

/// The monitor's settings, a group to a tab: what it shows, how it reads and warns, and its overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Shown,
    Data,
    Overlay,
}

const TABS: [Tab; 3] = [Tab::Shown, Tab::Data, Tab::Overlay];

impl Tab {
    fn name(self, lang: Lang) -> &'static str {
        match self {
            Tab::Shown => pick(lang, "显示内容", "Content"),
            Tab::Data => pick(lang, "数据与提醒", "Data and alerts"),
            Tab::Overlay => pick(lang, "悬浮窗", "Overlay"),
        }
    }
}

/// The pages' list as it reads: each page, over the components' own pages their heading (a name, not a page), and
/// after them a rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NavItem {
    Page(Page),
    Components,
    Rule,
}

const NAV_ITEMS: [NavItem; 14] = [
    NavItem::Page(Page::Layout),
    NavItem::Page(Page::Look),
    NavItem::Components,
    NavItem::Page(Page::Monitor),
    NavItem::Page(Page::Workbench),
    NavItem::Page(Page::Music),
    NavItem::Page(Page::Ai),
    NavItem::Rule,
    NavItem::Page(Page::Disk),
    NavItem::Page(Page::History),
    NavItem::Page(Page::Devices),
    NavItem::Page(Page::Phone),
    NavItem::Page(Page::Nearby),
    NavItem::Page(Page::General),
];

impl NavItem {
    fn name(self, lang: Lang) -> &'static str {
        match self {
            NavItem::Page(Page::Layout) => pick(lang, "布局", "Layout"),
            NavItem::Page(Page::Look) => pick(lang, "外观", "Appearance"),
            NavItem::Components => pick(lang, "组件", "Components"),
            NavItem::Rule => "",
            NavItem::Page(Page::Monitor) => pick(lang, "监控", "Monitor"),
            NavItem::Page(Page::Workbench | Page::Calendar) => pick(lang, "工作台", "Workbench"),
            NavItem::Page(Page::Music) => pick(lang, "音乐", "Music"),
            NavItem::Page(Page::Ai) => pick(lang, "AI 用量", "AI usage"),
            NavItem::Page(Page::Devices) => pick(lang, "设备", "Devices"),
            NavItem::Page(Page::Phone) => pick(lang, "手机遥控", "Phone remote"),
            NavItem::Page(Page::Nearby) => pick(lang, "附近传输", "Nearby sharing"),
            NavItem::Page(Page::Disk) => pick(lang, "磁盘整理", "Disk Organizer"),
            NavItem::Page(Page::History) => pick(lang, "历史记录", "History"),
            NavItem::Page(Page::General | Page::Reports) => pick(lang, "通用", "General"),
        }
    }

}

impl Page {
    fn icon(self) -> Icon {
        match self {
            Page::Layout => Icon::LayoutGrid,
            Page::Look => Icon::Palette,
            Page::Monitor => Icon::Gauge,
            Page::Workbench | Page::Calendar => Icon::PencilRuler,
            Page::Music => Icon::Music,
            Page::Ai => Icon::Ai,
            Page::Devices => Icon::MonitorSmartphone,
            Page::Phone => Icon::Smartphone,
            Page::Nearby => Icon::Share,
            Page::Disk => Icon::Disk,
            Page::History => Icon::History,
            Page::General | Page::Reports => Icon::Settings,
        }
    }

    fn name(self, lang: Lang) -> &'static str {
        match self {
            Page::Reports => pick(lang, "我的反馈", "My reports"),
            Page::Calendar => pick(lang, "日历", "Calendar"),
            page => NavItem::Page(page).name(lang),
        }
    }
}

/// What a calendar may be added from, as its menu lists them (see `Row::Connect`): an account of Google's or of
/// Microsoft's signed in to, a CalDAV server's calendars, or an address subscribed to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AddFrom {
    Google,
    Outlook,
    CalDav,
    Address,
}

const ADD_FROM: [AddFrom; 4] = [AddFrom::Google, AddFrom::Outlook, AddFrom::CalDav, AddFrom::Address];

/// What the menu up is of: where what devices nearby send goes, the choices of a module's field, or what a calendar is
/// added from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuOf {
    KeptIn,
    Choice(Field),
    /// What a calendar is added from (see `ADD_FROM`).
    AddCalendar,
    /// What a page that draws itself asked for (see `controls::MenuAsked`).
    Drawn(Page),
}

/// A row of choices, one of which is picked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Field {
    Theme,
    Language,
    Anchor,
    Columns,
    OverFullscreen,
    /// What search looks for words on the web with (see `settings::WebSearch`).
    WebSearch,
    Push,
    CloseDelay,
    RateUnit,
    /// Where the network's latency is measured to (see `prefs::PingTarget`).
    PingTarget,
    /// What the music widgets are drawn on (see `prefs::MusicGround`).
    MusicGround,
    ProcessCount,
    /// How the wireless devices are shown (see `prefs::DevicesForm`).
    DevicesForm,
    Interval,
    Span,
    TempAlert,
    /// Set on a slider (see `slider`).
    OverlaySize,
    OverlayClear,
    OverlayLayout,
    OverlayRows,
    /// When the overlay shows: never, while a game plays, or always.
    OverlayShow,
    /// The player music is followed from (see `Ui::sources`).
    MusicSource,
    /// What an edge holding the AI component opens: its card, or its dock.
    AiForm,
    AiLeft,
    /// The station's (see `settings::StationSettings`): the folders the files come lately are not listed from (all
    /// listed again: under Recent files' group, see `Ui::recent_rows`), how long what is not pinned stays, files kept
    /// as a copy too, and what is dragged off it taken off. (What is copied kept, and the files come lately listed, are
    /// its items: see `Ui::items_here`.)
    StationHidden,
    StationKeep,
    StationCopy,
    StationAfterDrag,
    /// How long before a to-do's time it is told of, and when on its day one of the whole day (see `remind`).
    TodoLead,
    TodoDayAt,
    /// The calendar's (see its page): the calendar new events go to, the weekday its weeks start on, and how long before
    /// an event begins it is told of.
    CalendarHome,
    /// The countries whose holidays the calendar shows (see `ui::calendar::holidays`).
    Holidays,
    WeekStart,
    EventLead,
    /// What Recent files lists from: the drives, each on or off, or only the folders chosen, whatever drive they are
    /// on (see `Settings::recent_only`). Each kept as the other is chosen.
    RecentScope,
    /// Whether nearby transfer asks about what a device not trusted sends, or turns it away (the helper keeps it: see
    /// `phone::Nearby::others_refused`).
    NearbyOthers,
    /// What the devices' page's stage shows: the pairing code, or the code that leads to the phone app (see
    /// `Ui::stage_shows`).
    Adding,
    PairBy,
}

/// How a button looks: outlined; filled in the accent (the one thing to
/// press); waiting for keys; busy, greyed and not to be pressed; or outlined
/// with a chevron after its words, a menu of choices opening from it.
#[derive(Clone, Copy, PartialEq)]
enum Button {
    Plain,
    Accent,
    Taking,
    Quiet,
    Menu,
    /// A button that opens a menu, not to be pressed now: as quiet as `Quiet`, its chevron kept.
    QuietMenu,
}

impl Button {
    /// Whether it opens a menu (drawn with a chevron after its words).
    fn menu(self) -> bool {
        matches!(self, Button::Menu | Button::QuietMenu)
    }

    /// Whether it is not to be pressed now (its words in the quieter ink, nothing on hover).
    fn quiet(self) -> bool {
        matches!(self, Button::Quiet | Button::QuietMenu)
    }

    /// It as it is drawn not to be pressed now.
    fn quieted(self) -> Button {
        if self.menu() { Button::QuietMenu } else { Button::Quiet }
    }
}

/// How much wider a button that opens a menu is than its words make it: its chevron and the room before it (DIPs).
const MENU_CHEVRON: f32 = 22.0;
/// A button's room before and after its words (see `Ui::button`).
const BUTTON_PAD: f32 = 16.0;

/// Nearby transfer's helper asked on a thread of its own: what to tell it, in turn, and what it says to each.
type NearbyLink = (std::sync::mpsc::Sender<Vec<String>>, std::sync::mpsc::Receiver<Option<crate::phone::Nearby>>);

/// A row of buttons: its name, its word, and its buttons, right to left
/// (text, what each does, how it looks).
type ButtonRow = (String, String, Vec<(String, Target, Button)>);

/// How a report sent stands, in a few words.
fn status_words(lang: Lang, status: &crate::reports::Status) -> String {
    use crate::reports::Status;
    match (status, lang) {
        (Status::Open, _) => pick(lang, "待处理", "Open").into(),
        (Status::Answered, _) => pick(lang, "已回复", "Answered").into(),
        (Status::Fixed(version), Lang::Zh) => format!("已在 {version} 修复"),
        (Status::Fixed(version), Lang::En) => format!("Fixed in {version}"),
        (Status::Closed, _) => pick(lang, "已关闭", "Closed").into(),
    }
}

/// When `ts` (ms since 1970) was, as a thread says it: its day and time.
fn thread_time(lang: Lang, ts: u64) -> String {
    let at = crate::ui::text::Local::at(ts);
    format!("{} {}", at.date(lang), at.time(false, lang).0)
}

/// How a report stands, as its thread's window colours it.
fn tone_of(status: &crate::reports::Status) -> super::ask::thread::Tone {
    use super::ask::thread::Tone;
    use crate::reports::Status;
    match status {
        Status::Open => Tone::Open,
        Status::Answered => Tone::Answered,
        Status::Fixed(_) => Tone::Fixed,
        Status::Closed => Tone::Closed,
    }
}

/// A report's thread as its window shows it (see `ask::thread`): its title (the first line of what the user wrote),
/// which report it is and when it was sent, how it stands and what that means for this Glance. Then, in time order,
/// what the user sent with its pictures and the diagnostics, the developer's replies, the user's additions, and each
/// change of its status (but the one to answered that the site makes with a reply, which the reply itself tells).
fn thread_of(lang: Lang, report: &crate::reports::Report) -> super::ask::thread::Thread {
    use super::ask::thread::{Item, Thread};
    use crate::reports::{Kind, Status};
    let attached = pick(lang, "附诊断信息", "Diagnostics attached");
    let mut items = vec![Item::Mine { when: thread_time(lang, report.sent), words: report.words.clone(), pictures: crate::reports::pictures(&report.id, 0, report.pictures), attached: attached.into() }];
    let mut before: Option<&crate::reports::Message> = None;
    for message in &report.thread {
        let when = thread_time(lang, message.ts);
        let item = match message.kind {
            Kind::User => Some(Item::Mine {
                when,
                words: message.text.clone(),
                pictures: crate::reports::pictures(&report.id, message.n, message.pictures),
                attached: if message.diagnostics { attached.into() } else { String::new() },
            }),
            Kind::Reply => Some(Item::Theirs { who: pick(lang, "Glance 开发者", "Glance's developer").into(), when, words: message.text.clone() }),
            Kind::Answered if before.is_some_and(|before| before.kind == Kind::Reply && before.ts == message.ts) => None,
            kind => {
                let status = match kind {
                    Kind::Fixed => Status::Fixed(message.version.clone()),
                    Kind::Closed => Status::Closed,
                    Kind::Answered => Status::Answered,
                    _ => Status::Open,
                };
                let words = match (message.mine, &status, lang) {
                    (true, Status::Closed, Lang::Zh) => format!("你关闭了此反馈 · {when}"),
                    (true, Status::Closed, Lang::En) => format!("You closed this report · {when}"),
                    (true, _, Lang::Zh) => format!("你重新打开了此反馈 · {when}"),
                    (true, _, Lang::En) => format!("You reopened this report · {when}"),
                    (false, _, Lang::Zh) => format!("状态改为“{}” · {when}", status_words(lang, &status)),
                    (false, _, Lang::En) => format!("Status set to {} · {when}", status_words(lang, &status)),
                };
                Some(Item::Event { tone: tone_of(&status), words })
            }
        };
        items.extend(item);
        before = Some(message);
    }
    let status = report.status();
    let note = match &status {
        Status::Fixed(version) => match (update::newer(version, env!("CARGO_PKG_VERSION")), lang) {
            (true, Lang::Zh) => format!("当前版本为 {}，更新到 {version} 即可获得此修复。", env!("CARGO_PKG_VERSION")),
            (true, Lang::En) => format!("This is {}. Update to {version} to get the fix.", env!("CARGO_PKG_VERSION")),
            (false, Lang::Zh) => "当前版本已包含此修复。".to_string(),
            (false, Lang::En) => "This version includes the fix.".to_string(),
        },
        _ => String::new(),
    };
    let (id, sent) = (&report.id, thread_time(lang, report.sent));
    let title = match (report.first_line(), lang) {
        ("", Lang::Zh) => format!("反馈 {id}"),
        ("", Lang::En) => format!("Report {id}"),
        (first, _) => first.to_string(),
    };
    let about = match lang {
        Lang::Zh => format!("反馈 {id} · {sent} 发送"),
        Lang::En => format!("Report {id} · sent {sent}"),
    };
    Thread { title, about, status: status_words(lang, &status), tone: tone_of(&status), note, items, closable: report.closable() }
}

/// What a report's thread's window says besides the thread.
fn thread_talk(lang: Lang, dark: bool) -> super::ask::thread::Talk<'static> {
    super::ask::thread::Talk {
        hint: pick(lang, "输入补充说明，截图可拖入或粘贴（最多 3 张）", "Add details. Drop or paste screenshots here (up to 3)"),
        add: pick(lang, "添加截图", "Add screenshot"),
        paste: pick(lang, "粘贴截图", "Paste screenshot"),
        kinds: pick(lang, "图片", "Pictures"),
        option: pick(lang, "附上当前的诊断信息", "Attach diagnostics"),
        send: pick(lang, "发送", "Send"),
        close_report: pick(lang, "关闭反馈", "Close report"),
        reopen: pick(lang, "重新打开", "Reopen"),
        close: pick(lang, "关闭", "Close"),
        you: pick(lang, "你", "You"),
        dark,
    }
}

/// A row that is on or off.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Switch {
    Live,
    /// Whether pulling the panel off its edge tears it off as a widget.
    TearOff,
    Startup,
    /// Whether the tray's icon is hidden (see `Settings::tray_hidden`).
    TrayHidden,
    Updates,
    HeatAlert,
    /// The hardware sensors done without, the PC having stopped responding as they were read (see `guard`): there while
    /// any is, turned on to try them again.
    Hardware,
    /// The overlay's words outlined as its glass is made clear (see `OverlaySettings::outline`).
    OverlayOutline,
    /// The phone remote.
    Remote,
    /// Whether the remote sets the lights: the program that does, fetched or not.
    RemoteLights,
    /// Whether the remote's lights are set with an administrator's rights (what the memory's need).
    RemoteRaised,
    /// Whether the remote puts the screens out with their signal kept.
    RemoteScreens,
    /// Nearby transfer, and whether it shows at the screen's edge (see `Settings::nearby_notice`).
    Nearby,
    NearbyNotice,
    /// Whether AI tools on this PC may read what Glance knows (see `agent`).
    Agent,
    /// Whether the files of this PC's drives are indexed (see `Settings::file_index`).
    FileIndex,
    /// Whether events of whole days are told of (see `Settings::event_all_day`).
    EventAllDay,
    /// Whether an edge opens what plays only while music plays (see `Settings::music_when_playing`).
    MusicWhenPlaying,
}

/// The remote's switches, the lights' program fetched (`lights`) or not, on a laptop or not: the lights set, the
/// memory's with an administrator's rights while that program is there (on no laptop, where the sensors run no
/// OpenRGB with those rights, see `openrgb::runs_on`, and a laptop's memory has no lights), and the screens put out.
fn remote_switches(lights: bool, laptop: bool) -> Vec<Switch> {
    let mut switches = vec![Switch::RemoteLights];
    if lights && !laptop {
        switches.push(Switch::RemoteRaised);
    }
    switches.push(Switch::RemoteScreens);
    switches
}

/// What a QR code shown is for: what the devices' page's stage shows (see `Ui::paint_adding`).
#[derive(Clone, Copy, PartialEq)]
enum CodeFor {
    /// Where the phone app is to be had.
    App,
    /// A pairing, for the app or a phone's camera to scan (the camera opens the remote's page with it).
    Pairing,
}

/// A device this PC knows, as the devices' page lists it: a phone paired (by the remote's id for it), or a device
/// trusted that is no paired phone's (by its certificate's fingerprint).
#[derive(Clone, PartialEq, Debug)]
enum Known {
    Phone(String),
    Trusted(String),
    /// A device added by its address, by its fingerprint.
    Added(String),
    /// A Glance PC paired (see `pcs`), by its fingerprint.
    Pc(String),
}

/// What a paired PC's switch turns: whether it may view this PC, whether it may control what plays here and the volume
/// (while it may view it), and whether its files are taken without asking.
#[derive(Clone, Copy, PartialEq, Debug)]
enum PcMay {
    View,
    Control,
    Files,
}

/// The dialog a PC is paired in, over the devices' page while it shows (see `Ui::paint_pairing`): which pairing (see
/// `nearby::job`), with which PC (by its fingerprint, and as it calls itself), how it goes as the helper last told,
/// the digits once they came (kept while the other PC is waited for), and whether the user confirmed them.
struct PairDialog {
    job: u64,
    fingerprint: String,
    alias: String,
    state: crate::pcs::Pairing,
    code: Option<String>,
    confirmed: bool,
}

/// What a row that leads to the devices' page counts: the phones and PCs paired (each may control this PC as remote
/// control is allowed), or every device whose files are taken without asking.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Managed {
    Paired,
    Trusted,
}

/// How often the devices nearby are asked to say themselves while the devices' page shows.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(30);

/// Which shortcut: the panel's, search's, or the preview's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Keys {
    Panel,
    Search,
    Preview,
}

/// What is being named in its row: a board's sensor (the module's `id`, the item's `name`: see `sensor_of`), or this PC
/// as devices nearby see it.
#[derive(Clone, PartialEq, Debug)]
enum Named {
    Sensor(String, String),
    ThisPc,
    /// One of the keys of the AI provider whose lane is module `0` (its field `1`: see `ai::providers::Field`): written
    /// unseen (see `Renaming::masked`), never shown as it was given.
    Key(String, usize),
    /// Words to send to devices nearby (see `send`): on lines of their own, kept till added or left.
    Words,
    /// The address of a device to add (see `send::Adder`): on one line, kept till added or left.
    Address,
    /// The address of a calendar to subscribe to (see `Subscribing`): on one line, kept as it is left.
    Subscription,
    /// One of what a CalDAV server's calendars are read with (see `Dav`): on one line, kept as it is left, the password
    /// written unseen.
    Dav(DavField),
    /// The city the weather is shown for (see `WeatherSearch`): on one line, searched for as the keys pause, the places
    /// found listed under it to be chosen.
    WeatherPlace,
}

/// The calendar being subscribed to (see `Row::Subscribe`): whether its row is open, its address as last written, its
/// reading under way, and why the last was not added.
#[derive(Default)]
struct Subscribing {
    open: bool,
    written: String,
    job: Option<std::thread::JoinHandle<Result<crate::settings::CalendarSubscription, crate::calendar::subscribe::Why>>>,
    said: Option<crate::calendar::subscribe::Why>,
}

/// The CalDAV server whose calendars are being added (see `Row::Dav`): whether its rows are open, what is written in
/// each, the reading under way, and why the last found none to add.
#[derive(Default)]
struct Dav {
    open: bool,
    server: String,
    user: String,
    password: String,
    job: Option<std::thread::JoinHandle<Result<Vec<crate::settings::CalendarSubscription>, crate::calendar::subscribe::Why>>>,
    said: Option<crate::calendar::subscribe::Why>,
}

/// A reading of what was written, under way as the rows go (the settings window closed): what it reads let go of
/// once it is done, on a thread of its own, none of it added. (So in `Dav` too.)
impl Drop for Subscribing {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            let _ = std::thread::Builder::new().name("settings: calendar not added".into()).spawn(move || {
                if let Ok(Ok(read)) = job.join() {
                    crate::calendar::subscribe::let_go(&[read]);
                }
            });
        }
    }
}

impl Drop for Dav {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            let _ = std::thread::Builder::new().name("settings: calendars not added".into()).spawn(move || {
                if let Ok(Ok(read)) = job.join() {
                    crate::calendar::subscribe::let_go(&read);
                }
            });
        }
    }
}

impl Dav {
    fn written(&self, field: DavField) -> &str {
        match field {
            DavField::Server => &self.server,
            DavField::User => &self.user,
            DavField::Password => &self.password,
        }
    }

    fn write(&mut self, field: DavField, written: String) {
        match field {
            DavField::Server => self.server = written,
            DavField::User => self.user = written,
            DavField::Password => self.password = written,
        }
    }
}

/// What a CalDAV server's calendars are read with: its address, the user's name, and the password made for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DavField {
    Server,
    User,
    Password,
}

/// What is listed under the weather's city as it is written (see `Ui::weather_choices`): where Windows says
/// this PC is, or a place found (by its place among them).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Automatic,
    Found(usize),
}

/// The city the weather is shown for, being searched for (see `Row::WeatherPlace`): in the card of which time module
/// (the workbench's, the readings'), as last written; what is written as last seen, and when that is to be asked for
/// (the keys paused: see `advance`); the places found for what was asked (`asked`), and the one lit among them; the
/// search under way, and for what; and why the last found nothing.
#[derive(Default)]
struct WeatherSearch {
    card: String,
    written: String,
    typed: String,
    due: Option<Instant>,
    asked: String,
    found: Vec<crate::weather::Found>,
    lit: usize,
    /// The place found the pointer was last on (see `Row::WeatherFound`): lit as it came onto it, the arrows lighting
    /// others meanwhile.
    pointed: Option<usize>,
    job: Option<(String, std::thread::JoinHandle<Result<Vec<crate::weather::Found>, crate::weather::SearchWhy>>)>,
    said: Option<crate::weather::SearchWhy>,
}

/// How long the keys pause before what is written is searched for.
const WEATHER_ASK_AFTER: Duration = Duration::from_millis(350);

/// The most a city's name is written in (UTF-16 units).
const WEATHER_PLACE_MOST: usize = 120;

/// An account being connected for its calendars (see `Row::Connect`): of which provider, what cancels its sign-in, the
/// sign-in page's address (to be opened again), the sign-in under way, and why the last came to nothing. The sign-in
/// gives its tokens alone: the account is connected as it ends (see `advance`), among the accounts there are then.
#[derive(Default)]
struct Connecting {
    provider: Option<crate::calendar::oauth::Provider>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    address: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    job: Option<std::thread::JoinHandle<Result<crate::calendar::oauth::Tokens, crate::calendar::oauth::Why>>>,
    said: Option<crate::calendar::oauth::Why>,
}

/// A sign-in under way as the settings close (or another takes its place): cancelled, its page no longer waited for.
impl Drop for Connecting {
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The most a calendar's address is written in (UTF-16 units).
const SUBSCRIPTION_MOST: usize = 2048;

/// Something being named in its row (see `Named`): the words written, since when its caret blinks, whether the input
/// method is putting words together, and as they were last drawn (the window's DIPs), where the words are, how far
/// they are scrolled along, and where the caret is (its left, its top, how tall it is).
struct Renaming {
    of: Named,
    typing: super::typing::Typing,
    blink_from: Instant,
    composing: bool,
    field: Option<Rect>,
    along: f32,
    caret: Option<(f32, f32, f32)>,
}

/// How tall each line of the address card is (DIPs: an address and what copies it).
const ADDRESS_LINE: f32 = 56.0;

/// What the address card says under its name.
fn addresses_words(lang: Lang) -> &'static str {
    pick(lang, "其他设备在附近列表中找不到本机时，可输入以下地址添加。跨网段连接时，优先使用 IPv6 地址", "If other devices can't find this PC nearby, they can add it by one of these addresses. Across networks, use the IPv6 address first")
}

/// A key's characters written unseen: each a dot, so far apart (DIPs).
const KEY_DOT: f32 = 6.0;
const KEY_STEP: f32 = 9.0;
/// The most characters a key is written in.
const KEY_MOST: usize = 512;
/// A key's box, on its name's line, how far below the row's top it is, and how much taller its row is than its words
/// make it (the box's line taller than the name's alone, the words 6 DIPs under the box).
const KEY_FIELD: f32 = 170.0;
const KEY_TOP: f32 = 16.0;
const KEY_TALLER: f32 = 24.0;
/// How much lower a key's words are where the page its keys are made at is offered beside them (see
/// `offers_key_page`), its button clear of the key's box; and as much more room under them, the button clear of the
/// row's foot.
const KEY_PAGE_GAP: f32 = 8.0;

impl Renaming {
    /// Whether what is written is not shown: a key's.
    fn masked(&self) -> bool {
        matches!(self.of, Named::Key(..) | Named::Dav(DavField::Password))
    }

    /// How far across what is written its `at`th unit is, in `font`: its characters' width, or a key's dots'.
    fn width_to(&self, gfx: &Gfx, font: Font, at: usize) -> f32 {
        let at = at.min(self.typing.text.len());
        if self.masked() { at as f32 * KEY_STEP } else { gfx.measure(&String::from_utf16_lossy(&self.typing.text[..at]), font) }
    }
}

/// The room of the button beside a board's sensor that names it (DIPs, square).
const PEN: f32 = 24.0;

/// How wide the box this PC's name is written in is, in its row (DIPs), and the most its name may be (UTF-16 units).
const NAME_FIELD: f32 = 200.0;
const PC_NAME_MOST: usize = 40;

/// How long the caret of a sensor being named shows, and is gone, as it blinks.
const BLINK: Duration = Duration::from_millis(530);

/// Of a module's item `name`, the group ("temps" or "fans") and the sensor of the board it is, if it is one.
fn sensor_of(name: &str) -> Option<(&str, &str)> {
    name.split_once(':').filter(|(group, _)| matches!(*group, "temps" | "fans"))
}

/// What folders are being chosen for in Windows' chooser: those Recent files lists only, or those the storage component
/// tells the sizes of.
#[derive(Clone, Copy, PartialEq, Debug)]
enum ChoosingFor {
    Recent,
    Storage,
}

#[derive(Clone, PartialEq, Debug)]
enum Target {
    Skin(Skin),
    Choice(Field, usize),
    /// The button of a module's choice offered in a menu (see `Ui::in_menu`), which opens it.
    ChoiceMenu(Field),
    Switch(Switch),
    /// A module's switch, and the rest of its row, which opens and closes
    /// its card.
    Module(String),
    Expand(String),
    /// One of a module's items.
    Item(String, String),
    /// The button beside one of a module's items that is a sensor of the board (see `sensor_of`): pressed, the
    /// sensor's name is written in its place.
    Rename(String, String),
    Grip(String),
    /// A shortcut's keys: pressed, the next combination becomes them.
    Shortcut(Keys),
    /// Clears the shortcut.
    ClearShortcut(Keys),
    /// A slider's track.
    Slider(Field),
    /// A component in the layout's library, to be dragged onto an edge.
    Library(Part),
    /// A component on an edge of a screen (by its name) in the layout's editor: dragged along it, to another, or off;
    /// pressed, the panel that edge opens shows.
    Chip(String, Edge, Part),
    /// The button on it that takes it off the edge.
    Unplace(String, Edge),
    /// An edge of a screen shown large in the editor: pressed, the panel it opens shows.
    Zone(String, Edge),
    /// Every screen small in the editor (none), or the one by its name, large.
    View(Option<String>),
    /// Every screen alike, or each set apart.
    Same,
    /// A page, in the pages' list.
    Nav(Page),
    /// One of the monitor's tabs.
    Tab(Tab),
    /// One of what a component shows (see `Row::Element`).
    Element(&'static str, &'static str),
    /// A calendar's switch (see `Row::Calendar`), and the button taking one subscribed to away.
    Calendar(String),
    CalendarRemove(String),
    /// The box a calendar's address is written in, and the button that subscribes to it (see `Row::Subscribe`).
    SubscribeField,
    Subscribe,
    /// A box of the rows a CalDAV server is added in, and the button adding its calendars (see `Row::Dav`).
    DavField(DavField),
    DavAdd,
    /// The button opening the menu of what a calendar is added from (see `Row::Connect`), and the one closing the rows
    /// opened from it (a CalDAV server's, or the address subscribed to) with nothing added.
    AddCalendar,
    AddCancel,
    /// The box the weather's city is written in (in the card of that time module: see `Row::WeatherPlace`); one of the
    /// choices listed under it, by its place in the list (see `Row::WeatherFound`).
    WeatherField(String),
    WeatherFound(usize),
    /// Opens or closes the card of the account of that key (see `account_card`): its calendars in it.
    OpenAccount(String),
    /// An account's buttons (see `Row::Account`): signed in to again, disconnected.
    SignInAgain(String),
    Disconnect(String),
    /// The buttons that cancel the sign-in under way and open its page again (see `Row::Connect`).
    ConnectCancel,
    ConnectReopen,
    /// A drive Recent files reads, by its volume (see `Row::Drive`): listed, or left out.
    Drive(String),
    /// A folder taken off those Recent files lists only, and Windows' chooser opened, to add more.
    RecentFolder(std::path::PathBuf),
    AddRecentFolder,
    /// A folder whose size the storage component tells (by its path) moved up, or taken off; Windows' chooser opened, to
    /// add more.
    RaiseFolder(String),
    DropFolder(String),
    AddFolder,
    /// Opens or closes the fold of the modules few want.
    More,
    /// Asks for a newer release now.
    CheckNow,
    /// Opens the site's download page (see `update::download_page`).
    Download,
    /// The site's notice (see `notice`): read, and the page of the site it links to opened.
    NoticeRead,
    NoticeLink,
    Guide,
    Diagnostics,
    Update,
    Uninstall,
    Quit,
    /// Offers a pairing again, where the last could not be offered (see `Ui::keep_offer`).
    Pair,
    /// Unpairs the phone of that id, once the user agrees (not by its place among those shown: the list is read again
    /// every second, and a phone paired or removed meanwhile would move another into it).
    Unpair(String),
    /// Opens or closes the card of the phone of that id (as a module's: see `phone_card`): its switches and its
    /// unpairing in it.
    OpenPhone(String),
    /// Turns what the phone of that id may do.
    PhoneMay(String, crate::phone::May),
    /// Opens or closes the card of the paired PC of that fingerprint (see `pc_card`).
    OpenPc(String),
    /// Turns what the paired PC of that fingerprint may do.
    PcMay(String, PcMay),
    /// Removes the paired PC of that fingerprint (here and there), once the user agrees.
    RemovePc(String),
    /// Pairs with the Glance PC of that fingerprint (found nearby, trusted or added by its address): the dialog opens.
    PairWith(String),
    /// In the pairing dialog: the digits confirmed, and the dialog closed (the pairing given up where it goes on).
    PairConfirm,
    PairClose,
    /// Round the pairing dialog: what is under it, which a press there does nothing to.
    Shade,
    /// Trusts the device found nearby of that fingerprint (once it proves its certificate).
    TrustFound(String),
    /// Turns to the devices' page.
    Manage,
    /// The box this PC's name is written in: pressed, it is written there.
    PcName,
    /// Trusts the device of that certificate's fingerprint no longer (its files asked about again).
    Untrust(String),
    /// A device added by its address no longer kept (by its fingerprint).
    DropAdded(String),
    /// One of this PC's addresses copied (as it is given: see `nearby::Me::given`).
    CopyAddress(String),
    /// Opens where what comes from devices nearby goes: the folder chosen for it, else the station's.
    OpenStation,
    /// Opens the menu of where what comes from devices nearby goes: the station, or a folder chosen.
    KeptIn,
    /// The sending pane's (see `send`): what to choose by (0 files, 1 a folder, 2 words written, 3 the clipboard), what
    /// is chosen cleared or one of it taken away (by its number), a device sent to (by its fingerprint), a sending
    /// cancelled, the devices looked for again, the words written added or left.
    SendKind(u8),
    SendClear,
    SendRemove(u64),
    SendTo(String),
    SendCancel(u64),
    SendRefresh,
    SendWordsAdd,
    SendWordsCancel,
    /// The box a device's address is written in to add it, opened or closed; what adds the device, and what leaves it.
    SendAddress,
    SendAddressField,
    SendAddressAdd,
    SendAddressCancel,
    /// Sends the diagnostics to Glance's site, shown first in a window of
    /// their own to be read and agreed to.
    SendReport,
    /// Turns to the page of the reports sent.
    MyReports,
    /// Opens the thread of the report sent of that id.
    Thread(String),
    /// Installs NetEase Cloud Music's lyrics plugin (asked first), takes it back (asked first), or starts NetEase
    /// again to load it.
    NetEase(NetEaseWork),
    NetEaseRestart,
    /// Copies what an AI tool is sent to add Glance's MCP server itself (see `agent::mcp_prompt`).
    AgentConfig,
    /// Writes one of an AI provider's keys (see `Row::AiKey`), or takes the one given away.
    AiKey(String, usize),
    AiKeyRemove(String, usize),
    /// Opens the page of the provider's site (whose lane is module `id`) its keys are made at.
    AiKeyPage(String),
}

/// Where each AI provider's key is taken from, by its id (see `ai::keys::kept`).
fn ai_keys_kept() -> Vec<(&'static str, crate::ai::keys::Kept)> {
    crate::ai::providers::ALL.iter().flat_map(|provider| provider.fields).map(|field| (field.id, crate::ai::keys::kept(field.id, field.env))).collect()
}

/// How what was done to NetEase Cloud Music's lyrics plugin went: done, with whether the loader is Glance's now
/// and whether NetEase must start again to load the plugin.
type NetEaseDone = Result<(bool, bool), crate::netease::Failed>;

/// What is done to NetEase Cloud Music's lyrics plugin (see `netease`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NetEaseWork {
    Install,
    Remove,
    /// The icon row put in beside a lyrics plugin installed without it.
    IconRow,
}

/// Modules for developers: listed under "More" while off, out of the way.
const MORE: [&str; 3] = ["wsl", "docker", "ports"];

#[derive(Clone, Debug)]
enum Row {
    /// The page's name.
    Title,
    /// The monitor's tabs, under its page's name.
    Tabs,
    /// One of what a component shows, on or off, on a page of its own (an item of its module `0`: the lyrics', see
    /// `music::Shows`, and the calendar's).
    Element(&'static str, &'static str),
    /// A calendar, by its key: shown or not (see `calendar::store`), one subscribed to taken away.
    Calendar(String),
    /// The box a calendar's address is written in to subscribe to it, and its button.
    Subscribe,
    /// A box of what a CalDAV server's calendars are read with, under the accounts' (opened from the menu there).
    Dav(DavField),
    /// Under the rows opened from the menu of what a calendar is added from: the buttons adding what is written there
    /// and closing them.
    AddButtons,
    /// In a time module's card (by its id), where it shows the weather: where that is shown for (Windows' location, or a
    /// city), the box a city is written in, and the button setting it back to Windows' location; while a city is
    /// written there, each place found for it (by its place in the list), and whose those places are.
    WeatherPlace(String),
    WeatherFound(String, usize),
    WeatherCredit(String),
    /// An account connected for its calendars, by its key: whose, how it is, signed in to again, disconnected. It heads
    /// a card that opens (see `account_card`) on its calendars.
    Account(String),
    /// In an account's card (by the account's key): one of its calendars, by its key, shown or not.
    AccountCalendar(String, String),
    /// The row that connects a Google or Outlook account.
    Connect,
    /// A drive Recent files reads, by its volume, or one left out that is away (see `Ui::drives_offered`): its files
    /// listed or not.
    Drive(String),
    /// A folder Recent files lists only (while it does), and the row that adds more.
    RecentFolder(std::path::PathBuf),
    AddRecentFolder,
    /// Words of their own, under the rows they are about.
    Note(&'static str),
    /// The fold of the modules few want, and how many it holds.
    More(usize),
    Skins,
    /// The components, to be dragged onto the screens' edges in the preview's room (see `layout_page`).
    Library,
    Choice(Field),
    Switch(Switch),
    Module(String),
    /// In a module's open card: one of its items, or a choice of its own.
    Item(String, String),
    ModuleChoice(String, Field),
    /// A value set by sliding.
    Slider(Field),
    Shortcut(Keys),
    /// This Glance's version, how the last asking went, and asking now.
    Version,
    /// Shows the guide again (see `guide`).
    Guide,
    Diagnostics,
    /// The reports this PC sent, how many and with how much unread: opens their page.
    MyReports,
    /// A report sent, by its id, on their page.
    Report(String),
    Update,
    /// What Glance's site has to tell, till it is read (see `notice`).
    Notice,
    Uninstall,
    Quit,
    /// What this PC is called, to phones and devices nearby alike.
    PcName,
    /// Nearby transfer's: where other devices reach this PC, each network's address with what copies it.
    Addresses,
    /// A device this PC knows; in a phone's card opened (see `phone_card`), its switches, each by what it lets the
    /// phone do, and its unpairing.
    Device(Known),
    PhoneMay(String, crate::phone::May),
    Unpair(String),
    /// In a paired PC's card opened (see `pc_card`): its switches, and when it was paired, viewed this PC and was
    /// reached, with its removal.
    PcMay(String, PcMay),
    PcRemove(String),
    /// A device found nearby that this PC does not know yet (by its certificate's fingerprint).
    Found(String),
    /// How many of them there are, and the way to the devices' page (from the remote's and nearby transfer's).
    Manage(Managed),
    /// Nearby transfer's: where what devices send is kept.
    NearbyFolder,
    /// What the rows under it are, said small above them: a group of their own.
    Group(&'static str),
    /// NetEase Cloud Music's lyrics plugin (InfLink-rs): how it is, and installing or taking it back.
    NetEase,
    /// What an AI tool is sent to add Glance's MCP server itself, to be copied (while AI tools may read Glance).
    AgentConfig,
    /// In an AI provider's module's card (module `0`): one of the keys its account is read by (its field `1`), where it
    /// is taken from, and writing it.
    AiKey(String, usize),
    /// In the storage component's card: the button that adds folders it tells the sizes of (see `folders`), and a row
    /// for each, by its path.
    AddFolder,
    Folder(String),
    /// A row taken off its list, going (by what it was known by: see `Ui::row_key`): drawn as it was last drawn,
    /// fading, then giving its room back (see `motion::Roster`).
    Gone(String),
}

impl Row {
    /// The card that opens this row is of or heads, by what it is known by (see `Ui::opened`), and whether it heads
    /// it: a module's, and the rows in it; a phone paired's, and its switches and its unpairing.
    fn card(&self) -> Option<(String, bool)> {
        match self {
            Row::Module(id) => Some((id.clone(), true)),
            Row::Device(Known::Phone(id)) => Some((phone_card(id), true)),
            Row::Device(Known::Pc(fingerprint)) => Some((pc_card(fingerprint), true)),
            Row::Item(id, _) | Row::ModuleChoice(id, _) | Row::AiKey(id, _) => Some((id.clone(), false)),
            Row::WeatherPlace(id) | Row::WeatherFound(id, _) | Row::WeatherCredit(id) => Some((id.clone(), false)),
            Row::AddFolder | Row::Folder(_) => Some((STORAGE.into(), false)),
            Row::PhoneMay(id, _) | Row::Unpair(id) => Some((phone_card(id), false)),
            Row::PcMay(fingerprint, _) | Row::PcRemove(fingerprint) => Some((pc_card(fingerprint), false)),
            Row::Account(key) => Some((account_card(key), true)),
            Row::AccountCalendar(account, _) => Some((account_card(account), false)),
            _ => None,
        }
    }
}

/// The storage component, as a module.
const STORAGE: &str = "storage";
/// The buttons at the end of a folder's row in its card (see `Row::Folder`): how large each is, and the room before the
/// folder's name.
const FOLDER_BUTTON: f32 = 30.0;
const FOLDER_PICTURE: f32 = 28.0;

/// How tall a group's name is, above its rows.
const GROUP: f32 = 28.0;
/// The pairing dialog: how wide it is, and the room round what is in it, how much larger it is as it comes from where
/// it is and goes (as the guide's dialog), and its motion.
const PAIR_DIALOG: f32 = 440.0;
const PAIR_PAD: f32 = 24.0;
const PAIR_LARGER: f32 = 0.05;
const PAIR_SHOWN: &str = "pairing:shown";
/// The room the site's notice's icon takes left of its words: the icon, and as far again as a row's controls are
/// apart.
const NOTICE_ICON_ROOM: f32 = 28.0;
/// How tall the monitor's tabs are, and how far below their names their marker is.
const TABS_ROW: f32 = 48.0;
/// How wide the bar under the tab shown is (as Windows' own), and how its ends move to another chosen: the end toward
/// it, then the other.
pub(crate) const TAB_MARK: f32 = 16.0;
pub(crate) const TAB_MARK_LEADS: (Duration, Easing) = (super::motion::STANDARD, super::motion::MOVE);
pub(crate) const TAB_MARK_TRAILS: (Duration, Easing) = (super::motion::LARGE, super::motion::MOVE);
/// How large a QR code's white square is on the devices' page's stage (see `Ui::paint_adding`) where it has room,
/// and how wide the steps under it are at most.
const CODE: f32 = 248.0;
const STEPS: f32 = 420.0;
/// The smallest a QR code's square is drawn there, where the stage is short.
const CODE_LEAST: f32 = 150.0;
/// How tall the iPhone's step's name is with the choice of where the pairing code opens the page beside it.
const PAIR_BY_TALL: f32 = 36.0;

/// A row of the list being drawn, recorded (see `Ui::row_pictures`): kept with where it was drawn, into `into`, as its
/// drawing ends (whichever way it does).
struct KeptRow<'f, 'a, 'k> {
    recording: Option<gfx::Recording<'f, 'a>>,
    key: String,
    at: f32,
    into: &'k RefCell<Vec<(String, gfx::Kept, f32)>>,
}

impl Drop for KeptRow<'_, '_, '_> {
    fn drop(&mut self) {
        if let Some(kept) = self.recording.take().and_then(gfx::Recording::end) {
            self.into.borrow_mut().push((std::mem::take(&mut self.key), kept, self.at));
        }
    }
}

/// A module row being dragged: by how far below the row's top it was
/// taken, and where the pointer is (document DIPs).
struct Drag {
    id: String,
    grab: f32,
    pointer: f32,
}

/// A screen's desktop, small, for the map: the screen by its name, the
/// picture's size (physical px), and the picture as a bitmap once drawn.
struct MapArt {
    id: String,
    /// Where the screen was as the picture was taken (physical px).
    monitor: RECT,
    /// The size it was last asked for at (physical px): what it holds, or will once it is read.
    asked: (u32, u32),
    /// The picture held: none till the first is read (on another thread: see `Ui::read_wanted`), the one before while
    /// another is read. And the size it was read at, while it is the wallpaper's as it is now (none once that changed).
    desktop: Option<Capture>,
    read_at: Option<(u32, u32)>,
    bitmap: Option<ID2D1Bitmap1>,
}

/// The map's picture of the screen named `id` at `monitor` (see `MapArt`), wanted `size` physical pixels large: made,
/// where the map has none of it yet, and its desktop wanted of `reads` where it does not hold it as it is asked. The
/// picture held is drawn smaller or larger to the size wanted, and asked again only where it is smaller than that, or
/// more than twice as large, and not while the window is sized by hand (each size of it would read the desktop again):
/// once it is let go. Another screen's picture is left as it is (those of screens no longer there go as the screens
/// change: see `Ui::desktops_changed`).
fn map_art_of<'a>(arts: &'a mut Vec<MapArt>, reads: &mut reads::Reads, id: &str, monitor: RECT, size: (u32, u32), by_hand: bool) -> &'a mut MapArt {
    let holds = |asked: (u32, u32)| asked.0 >= size.0 && asked.1 >= size.1 && asked.0 <= size.0 * 2 && asked.1 <= size.1 * 2;
    let at = match arts.iter().position(|art| art.id == id && art.monitor == monitor) {
        Some(at) => at,
        None => {
            arts.push(MapArt { id: id.to_string(), monitor, asked: size, desktop: None, read_at: None, bitmap: None });
            arts.len() - 1
        }
    };
    let art = &mut arts[at];
    if !holds(art.asked) && !by_hand {
        art.asked = size;
    }
    if art.read_at != Some(art.asked) {
        reads.want(reads::Ask::Map { id: id.to_string(), monitor, size: art.asked });
    }
    art
}

/// Screen `id`'s desktop at `monitor`, read `size` large, taken by the map's picture of it where that is still asked at
/// that size (see `map_art_of`).
fn map_art_came(arts: &mut [MapArt], id: &str, monitor: RECT, size: (u32, u32), desktop: Capture) {
    if let Some(art) = arts.iter_mut().find(|art| art.id == id && art.monitor == monitor && art.asked == size) {
        art.desktop = Some(desktop);
        art.read_at = Some(size);
        art.bitmap = None;
    }
}

/// The desktop the preview shows, at the size of the work area (DIPs).
/// How `Ui::stage_panel` draws a panel on the stage.
#[derive(Clone, Copy)]
pub(super) struct Staging {
    /// The whole screen, else the whole height of it with the whole panel and a strip of desktop beside it.
    pub whole: bool,
    /// How far it is slid out from its edge: 1 all the way, 0 just past the edge.
    pub out: f32,
    /// As large as this, not as the settings have it on that screen.
    pub size: Option<f32>,
    /// Put down at this point of the screen (stage DIPs), its corner there, or its lane `lane`'s: away from its edge.
    pub at: Option<(f32, f32)>,
    /// Only this lane of it drawn.
    pub lane: Option<usize>,
    pub opacity: f32,
    /// The desktop drawn under it, else it over what is drawn already.
    pub desktop: bool,
    /// Drawn, else only measured.
    pub draw: bool,
    /// Which of the stage's panels it is.
    pub shown: Shown,
}

impl Default for Staging {
    fn default() -> Self {
        Staging { whole: false, out: 1.0, size: None, at: None, lane: None, opacity: 1.0, desktop: true, draw: true, shown: Shown::Preview }
    }
}

/// Which of the stage's panels one staged is: the preview's, the guide's plays', or a widget the guide's play tears
/// off it (the lane's, the whole panel's). Each is drawn in layers of its own and turns between its layouts on its own
/// (see `StageLayers`), however the others are drawn between its frames.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Shown {
    Preview,
    Guide,
    Torn(usize),
}

/// A staged panel's layers (see `render::PanelLayers`), and its turn from one layout into the next as the panel's
/// own turns (see `render::Turn`).
#[derive(Default)]
struct StageLayers {
    layers: PanelLayers,
    turn: render::Turn,
}

impl StageLayers {
    fn release(&mut self) {
        self.layers.release();
        self.turn.release();
    }
}

/// What `Ui::stage_panel` drew, and where (the window's DIPs).
pub(super) struct Staged {
    /// How fast the panel's charts move (physical pixels a second), where it has any.
    pub plot: Option<f32>,
    pub screen: Rect,
    /// The panel, its lanes and the bar at its foot, where there was one to draw.
    pub panel: Option<Rect>,
    pub lanes: Vec<Rect>,
    pub bar: Option<Rect>,
    /// How deep a lane's head is, by which a readings lane is torn off alone.
    pub head: f32,
}

struct Stage {
    size: (f32, f32),
    /// The screen it is, by its name, and its work area as the desktop
    /// was taken (physical px).
    screen: Option<String>,
    work: RECT,
    /// None till it has been read (on another thread: see `Ui::read_wanted`). And whether it was read from the wallpaper
    /// as it is now, since the window opened: one kept from before (see `DESKTOPS`), or read before the wallpaper
    /// changed, is shown till it is read again (see `wanted`).
    desktop: Option<Capture>,
    current: bool,
    /// The desktop as a bitmap, for the zoom it was made at.
    bitmap: Option<(u32, ID2D1Bitmap1)>,
    /// What was last measured of the desktop (see `tone` and `glass`): the same for as long as it is shown as it
    /// is, and measured pixel by pixel, which took longer than drawing the rest of the preview.
    measured: Measured,
}

/// How many areas' tones a stage keeps (see `Measured`).
const TONES_KEPT: usize = 6;

#[derive(Default)]
struct Measured {
    /// How light it is behind the areas last asked of (see `Capture::luminance`), the latest first: the preview's
    /// panel or what plays, and the layout's editor's pictures, each frame.
    tones: Vec<(RECT, (f32, f32))>,
    /// The glass of an overlay over it (its ring around, the hole the overlay is, and the tone the theme holds it to:
    /// see `overlay::glass`).
    glass: Option<(GlassAt, super::overlay::Glass)>,
}

/// Where an overlay's glass was measured on a stage: the ring around it, the hole it is, and the tone the theme holds
/// it to.
type GlassAt = (RECT, RECT, Option<super::overlay::Tone>);

impl Stage {
    fn new(size: (f32, f32), screen: Option<String>, work: RECT, desktop: Option<Capture>) -> Self {
        Stage { size, screen, work, desktop, current: false, bitmap: None, measured: Measured::default() }
    }

    /// Its desktop, as it is to be read (see `reads::Ask`): while it holds none read from the wallpaper as it is now,
    /// and is a screen's.
    fn wanted(&self) -> Option<reads::Ask> {
        let screen = self.screen.clone().filter(|_| !self.current)?;
        Some(reads::Ask::Stage { screen, work: self.work, size: self.size })
    }

    /// How light the desktop is behind `area` (mean and spread, one value a pixel); grey till it has been read.
    fn tone(&mut self, area: RECT) -> (f32, f32) {
        let tones = &mut self.measured.tones;
        let tone = match tones.iter().position(|(at, _)| *at == area) {
            Some(at) => tones.remove(at).1,
            None => match self.desktop.as_ref().and_then(|desktop| desktop.luminance(area, 1.0)) {
                Some(tone) => tone,
                None => return (0.5, 0.0),
            },
        };
        tones.insert(0, (area, tone));
        tones.truncate(TONES_KEPT);
        tone
    }

    /// Its middle, where the layout's editor's pictures of the components are taken to be over it.
    fn middle(&self) -> RECT {
        let (w, h) = self.size;
        RECT { left: (w * 0.3) as i32, top: (h * 0.3) as i32, right: (w * 0.7) as i32, bottom: (h * 0.7) as i32 }
    }

    /// The theme `skin` is drawn in over `behind` on it (light or dark as the desktop is there, where the skin follows
    /// it; else as `pref` says), and how frosted glass is there.
    fn look(&mut self, skin: Skin, pref: ThemePref, behind: RECT) -> (Theme, f32) {
        let tone = self.tone(behind);
        let dark = theme::is_dark(pref, Some(tone.0).filter(|_| skin.sees_backdrop()));
        let frost = if skin == Skin::Glass { skins::frost(tone.0, tone.1, dark) } else { 0.0 };
        (Theme::new(skin, dark), frost)
    }

    /// The skin's ground under what plays drawn on it (see `prefs::MusicGround`), `size` large, in `layers`, placed by
    /// `local` at `scale` physical pixels a DIP of it; this desktop behind it from `at` on it (its DIPs as its bitmap
    /// was made, `covers` of them a DIP of what plays), where given.
    #[allow(clippy::too_many_arguments)]
    fn music_ground(&self, frame: &Frame, layers: &mut render::GroundLayers, theme: &Theme, frost: f32, size: (f32, f32), at: Option<((f32, f32), f32)>, local: Matrix3x2, scale: f32) {
        let digest = self.desktop.as_ref().map_or(0, |desktop| desktop.digest);
        let backdrop = at.zip(self.bitmap.as_ref()).map(|(((x, y), covers), (_, bitmap))| (bitmap, Vector2 { X: x / covers, Y: y / covers }, digest, covers));
        if let Err(error) = layers.draw_whole(frame, theme, size, backdrop, frost, false, local, scale) {
            frame.fail(error);
        }
    }

    /// The glass of an overlay at `hole`, tinted for the desktop in `ring` around it (as the overlay measures it,
    /// see `Overlay::look`), in the tone `chosen`, if any.
    fn glass(&mut self, ring: RECT, hole: RECT, chosen: Option<super::overlay::Tone>) -> super::overlay::Glass {
        match self.measured.glass {
            Some((at, glass)) if at == (ring, hole, chosen) => glass,
            _ => {
                let glass = super::overlay::glass(&mut self.desktop.as_ref().and_then(|desktop| desktop.luminances(ring, hole, 1)).unwrap_or_default(), None, chosen).0;
                self.measured.glass = Some(((ring, hole, chosen), glass));
                glass
            }
        }
    }
}

/// The phone's page as it is used from here: how the remote last said the
/// PC is, what of the page can be pressed and where, how far the page is
/// moved up, what is in hand, and the thread the remote is asked on (what
/// to ask goes to it; how the PC then is comes back).
struct PhonePage {
    state: Option<serde_json::Value>,
    parts: Vec<(Rect, super::phone_art::Part)>,
    /// The phone's screen in the window, and how many of the window's DIPs one of its own is.
    at: Option<(Rect, f32)>,
    scroll: f32,
    /// How far the page can be moved up at most.
    most: f32,
    /// A slider in hand: its track in the window and how far along it is; or what else was pressed.
    slid: Option<(super::phone_art::Part, Rect, f32)>,
    pressed: Option<super::phone_art::Part>,
    /// A colour being made for the lights, while the ring it is made on is open.
    making: Option<super::phone_art::Making>,
    /// Since when what is pressed has been held (a colour held a while: the colours kept are taken away); and
    /// whether they are being.
    held_since: Instant,
    removing: bool,
    /// The PC paired the page shows, by its fingerprint (none: this PC).
    pc: Option<String>,
    /// How far the row of PCs atop is moved along, and how far it can be at most (see `phone_art::Row`).
    row_shift: f32,
    row_most: f32,
    /// Where that row is in the window, each chip's place in it (by its place in the row), and where its PCs paired
    /// start in the window with the row not moved along: as last drawn.
    row: Rect,
    chips: Vec<Rect>,
    row_start: f32,
    /// A press held on the page, and when it was last drawn (the row moves along by itself under a chip lifted to
    /// either end, by the time between).
    grip: Option<Grip>,
    painted: Instant,
    /// Why another PC shown did not answer how it is, as it was last asked.
    why: Option<crate::pcs::page::Why>,
    /// Where each PC paired's chip is in the window from the row's start, the row not moved along (by its fingerprint:
    /// a chip whose place changed glides there, see `phone_pc_glide`), and the PC let go of that settles into its
    /// place, raised over the others till it has.
    slots: HashMap<String, f32>,
    raised: Option<String>,
    /// Where the remote's answers come back: of which showing of a PC (see `shown`), of which PC (none: this one),
    /// whether it was asked how that PC is, and what it answered. Each PC is asked on a thread of its own, in the
    /// order it is asked (two changes one after the other done in that order), the others not waiting on it.
    link: Option<(std::sync::mpsc::Sender<Answered>, std::sync::mpsc::Receiver<Answered>)>,
    askers: HashMap<Option<String>, std::sync::mpsc::Sender<Asking>>,
    /// How many times a PC was shown: what was asked of one shown before is not answered to it (shown again since).
    shown: u64,
    /// When the remote was last asked how the PC shown is (none: not yet since it is shown), and how many askings
    /// are unanswered.
    asked: Option<Instant>,
    waiting: usize,
}

/// A press held on the phone's page.
struct Grip {
    /// Where it began in the window, and how far the page and the row of PCs atop were moved along then.
    from: (f32, f32),
    scroll: f32,
    shift: f32,
    /// Whether it began on that row, and the PC paired whose chip it began on there (none: on none, or this PC's).
    on_row: bool,
    chip_pc: Option<String>,
    how: Gripped,
}

/// What a press held on the phone's page became.
enum Gripped {
    /// Not yet moved, nor held long on a PC's chip.
    Pressed,
    /// Moved: the page, or the row of PCs where it began there, follows the pointer (as a phone's is swiped).
    Moving,
    /// Held long on the chip of a PC paired: that PC (by its fingerprint) lifted, put elsewhere in the row as it is
    /// moved along it (held where it was pressed, `grab` from its left edge).
    Lifted { pc: String, grab: f32 },
}

/// How long a PC's chip takes to be raised as it is lifted (as the app's grows), and the motion it is raised by.
const PHONE_LIFT: Duration = crate::ui::motion::QUICK;
const PHONE_RAISED: &str = "phone-raised";

/// The motion a PC's chip in the phone's row glides to its place by (see `PhonePage::slots`).
fn phone_pc_glide(pc: &str) -> String {
    format!("phone-pc:{}", pc.to_ascii_uppercase())
}

/// What the remote answered the phone's page (see `PhonePage::link`).
type Answered = (u64, Option<String>, bool, Result<serde_json::Value, Option<crate::pcs::page::Why>>);
/// What a PC's remote is asked: for which showing of it (see `PhonePage::shown`), the method, path and body.
type Asking = (u64, String, String, String);

/// How often the remote is asked how the PC is, while its page shows.
const PHONE_ASKED_EVERY: Duration = Duration::from_millis(1500);

struct Ui {
    hwnd: HWND,
    /// Pouring out of its place, or into it, while it does (see `genie`): into it, it is hidden, and closed once it is
    /// done.
    genie: Option<super::genie::Genie>,
    gfx: Rc<Gfx>,
    /// Counted as shown on its device while it is (see `life`).
    showing: Option<crate::ui::life::Showing>,
    /// Out of the struct while a frame is drawn on it.
    surface: Option<Surface>,
    mica: bool,
    /// Physical pixels per DIP.
    scale: f32,
    settings: Settings,
    /// The settings as this window last took them: what it changed since
    /// is where `settings` differs.
    base: Settings,
    prefs: Prefs,
    /// The page shown, and the monitor's tab (shown on its page).
    page: Page,
    tab: Tab,
    /// The disk organizer, made as its page is first shown, kept while the window is; whether a press on it is held.
    disk: Option<crate::ui::disk::Organizer>,
    disk_pressed: bool,
    /// The history page (see `ui::history`), made as it is first shown; whether a press on it is held.
    history: Option<crate::ui::history::Viewer>,
    history_pressed: bool,
    /// The players music can be followed from, as the music page offers them (as Windows identifies each, and its
    /// name): those playing music now, and the one chosen, playing or not; taken anew each frame.
    sources: Vec<(String, String)>,
    /// What plays, as the music page's preview draws it; since when the example has played (see
    /// `music::paint_example`).
    music: super::music::Music,
    /// The skin's ground under it, drawn on the skin (in the preview, and in the layout's editor).
    music_ground: render::GroundLayers,
    example_from: Instant,
    lang: Lang,
    dark: bool,
    palette: Palette,
    autostart: bool,
    /// The phone remote: whether this Glance came with it, whether it is
    /// on, the code shown (and what for), and the phones paired, as last
    /// read (and when).
    remote_there: bool,
    remote: bool,
    /// Nearby transfer: whether it is on, and as the helper keeps it (as last said: none yet); the helper asked, in
    /// turn, on a thread of its own (what to tell it, and what it says then), how many of those are not yet answered,
    /// and when its configuration was last written, as last looked (and when that was).
    nearby_on: bool,
    nearby: Option<crate::phone::Nearby>,
    /// This PC's address copied last, and when (said copied a while).
    address_copied: Option<(String, Instant)>,
    nearby_link: Option<NearbyLink>,
    nearby_waiting: usize,
    nearby_written: Option<std::time::SystemTime>,
    nearby_at: Option<Instant>,
    /// The devices' page's: the devices found nearby that this PC does not know (as found while the page shows), those
    /// being trusted (see `nearby::Shown::trusting`), and when the devices nearby were last asked to say themselves.
    found: Vec<crate::nearby::Device>,
    trusting: HashMap<String, Option<String>>,
    announced_at: Option<Instant>,
    /// The devices nearby that can be paired (Glance PCs: see `pcs`), by their fingerprints, as last found; and the
    /// pairing dialog, while one is open.
    pairable: Vec<String>,
    pairing: Option<PairDialog>,
    /// Whether the remote has the program it sets lights by; that being
    /// fetched or taken away just now (on another thread: it takes a
    /// while), and whether the last fetching failed.
    remote_lights: bool,
    /// Whether the remote puts the screens out with their signal kept.
    remote_screens: bool,
    fetching: Option<std::thread::JoinHandle<bool>>,
    fetch_failed: bool,
    /// Whether the lights are set with an administrator's rights, that being changed (on a thread: it may have to
    /// fetch) with the state wanted, and the state the last change wanted if it failed.
    remote_raised: bool,
    raising: Option<(bool, std::thread::JoinHandle<bool>)>,
    raise_failed: Option<bool>,
    /// A switch that needs the sensors' rights, being turned (on another thread: their process is asked, and
    /// answers when the system has done it); what it is then.
    switching: Option<(SwitchAsked, bool, std::thread::JoinHandle<bool>)>,
    /// Whether Glance starts at sign-in and the phone remote is on, being read as the window opens (on another
    /// thread: Task Scheduler is asked); shown meanwhile as last read (see `SWITCHES_READ`).
    reading_switches: Option<std::thread::JoinHandle<(bool, bool, bool)>>,
    /// The diagnostics being put together (on another thread: the sensors' part is asked of their process), and
    /// what for.
    reporting: Option<(ReportFor, std::thread::JoinHandle<String>)>,
    /// NetEase Cloud Music as found (None: not installed), how much of its lyrics plugin is on it, and whether it must be
    /// started again to load the plugin just installed; the plugin being installed or taken back (on another thread:
    /// it is downloaded, and NetEase is closed), and how that last went.
    netease: Option<crate::netease::NetEase>,
    netease_has: crate::netease::Installed,
    netease_restart: bool,
    netease_work: Option<(NetEaseWork, std::thread::JoinHandle<NetEaseDone>)>,
    netease_failed: Option<(NetEaseWork, crate::netease::Failed)>,
    /// How Glance stands in Claude Code's status line (looked at as the window is made, as the AI component's page is
    /// turned to, and as the Claude source is switched), and whether that last failed: putting it in (`true`) or
    /// taking it out.
    claude_limits: crate::ai::statusline::Standing,
    claude_failed: Option<bool>,
    /// Where each AI provider's key is taken from (see `ai::keys::kept`), by its id: looked at as the window is made,
    /// as the AI component's page is turned to, and as one is given or taken away.
    ai_keys: Vec<(&'static str, crate::ai::keys::Kept)>,
    /// The key last given (or taken away: false) that could not be, till one is: its provider's lane, and its field.
    ai_key_failed: Option<(String, usize, bool)>,
    /// What the devices' page's stage shows (see `paint_adding`); the pairing offered there and when it was asked
    /// for (it lasts `phone::OFFER_LASTS` from then), one being asked for (on another thread: see `keep_offer`), and
    /// whether the last could not be; the code that leads to the phone app, once asked for (none: it could not be
    /// made), and it being asked for.
    stage_shows: CodeFor,
    offer: Option<(crate::phone::Offer, Instant)>,
    offering: Option<(Instant, std::thread::JoinHandle<Option<crate::phone::Offer>>)>,
    offer_failed: bool,
    /// The pairing code opens the page at this PC's IPv6 address (for a phone on another network), not its IPv4 one.
    pair_v6: bool,
    /// This PC has both addresses, as the last pairing offered said (see `Offer::either`): kept while the next is asked
    /// for, so the stage stays laid as it was and only its code changes.
    pair_either: bool,
    app_code: Option<Option<crate::phone::Code>>,
    app_asked: Option<std::thread::JoinHandle<Option<crate::phone::Code>>>,
    phones: Vec<crate::phone::Phone>,
    /// When the remote had last written the phones, as they were last read.
    phones_written: Option<std::time::SystemTime>,
    /// The phone remote's helper asked something (and how it is then) on another thread: each answer of its is a
    /// program started and waited for, not to be waited for by the thread that draws every window.
    remote_asked: Option<std::thread::JoinHandle<RemoteAnswer>>,
    phones_at: Instant,
    /// Whether this copy may start with Windows (see elevation.rs).
    may_autostart: bool,
    /// Whether this machine is a laptop (see `laptop`), where no OpenRGB is run with an administrator's rights.
    laptop: bool,
    /// The installer's uninstaller beside this executable, if it was
    /// installed somewhere ordinary programs cannot change.
    uninstaller: Option<std::path::PathBuf>,
    /// When the diagnostics were last copied.
    copied_at: Option<Instant>,
    /// When the MCP configuration was last copied.
    agent_copied_at: Option<Instant>,
    /// The diagnostics being sent (on a thread of its own), and how the
    /// last sending went: the name the site gave them, or none.
    sending: Option<std::thread::JoinHandle<Option<String>>>,
    sent: Option<Option<String>>,
    /// The reports sent, as last read (see `reports`), and when.
    followed: Vec<crate::reports::Report>,
    followed_at: Instant,
    /// What the user adds to a report (its id, and what they gave), waiting for the diagnostics to go with it, to be
    /// shown first.
    adding_asked: Option<(String, super::ask::Said)>,
    /// What the user adds to a report, being sent (on a thread of its own), and how the last went.
    adding: Option<(String, std::thread::JoinHandle<bool>)>,
    added: Option<(String, bool)>,
    /// A report being closed by the user, or opened again (on a thread of its own): its id, and whether it is closed.
    turning: Option<(String, bool, std::thread::JoinHandle<bool>)>,
    /// The report whose thread is open in its window (see `ask::thread`): its id, the window, and the report as the
    /// window was last given it.
    thread: Option<(String, HWND, crate::reports::Report)>,
    /// The drives Recent files reads, as last read, their reading (on a thread of its own: a drive asked of may take
    /// a while to wake), and when it was last asked for (again every two seconds while the workbench's page shows,
    /// for a drive plugged in or taken out).
    drives: Vec<crate::station::recent::Volume>,
    reading_drives: Option<std::thread::JoinHandle<Vec<crate::station::recent::Volume>>>,
    drives_at: Option<Instant>,
    /// Windows' chooser of folders up (on a thread of its own, a single-threaded apartment as the shell wants: this
    /// one is not), with what is chosen in it once it is closed.
    choosing_folders: Option<(ChoosingFor, std::thread::JoinHandle<Vec<std::path::PathBuf>>)>,
    /// The same, for the folder what devices nearby send goes to.
    choosing_kept: Option<std::thread::JoinHandle<Vec<std::path::PathBuf>>>,
    /// A menu up (where what devices nearby send goes, or a module's choices: see `in_menu`), run by this window's thread
    /// (see `menu_message`), and what it is of.
    menu: Option<super::menu::Menu>,
    menu_of: MenuOf,
    /// Nearby transfer's sending pane (see `send`).
    send: send::Pane,
    /// Since when the fans in the phone remote's picture have been turning.
    phone_from: Instant,
    phone: PhonePage,
    scroll: f32,
    scroll_target: f32,
    motion: HashMap<String, Transition>,
    /// Thumbs land where they belong without sliding (after relabelling).
    settle_thumbs: bool,
    /// Sized (or moved) by hand, in Windows' own loop: what is drawn is sized as it is (see `gfx::room`).
    by_hand: bool,
    /// Sized by hand in a frame since it was last drawn at rest (see `Gfx::settle`).
    was_sized: bool,
    /// Taking a new shortcut (which one): the next key combination pressed, and whether
    /// the last one lacked Ctrl, Alt or Win.
    recording: Option<Keys>,
    needs_modifier: bool,
    /// A board's sensor being named, in its row.
    renaming: Option<Renaming>,
    /// The words being written pressed and held (see `hand_on_words`).
    on_words: bool,
    subscribing: Subscribing,
    dav: Dav,
    weather_search: WeatherSearch,
    connecting: Connecting,
    pointer: Option<(f32, f32)>,
    pressed: Option<Target>,
    /// How lit what the pointer is over, or just left, is, and how large what it holds down is drawn (see
    /// `motion::Lights`), and whether any of them was on its way as they were last lit.
    lights: crate::ui::motion::Lights<Target>,
    lights_moving: bool,
    /// What the pointer is over as the frame being drawn is drawn: found among the last frame's targets before they
    /// are made anew (found among those being made, it was none, and nothing lit under the pointer).
    hovered_now: Option<Target>,
    /// When the pointer last came onto the AI page's row in the pages' list (Qiuqiu greets it, see `waving`).
    waved: Option<Instant>,
    /// How the page shown comes in (see `Turn`), and the page left giving way to it, while it does.
    turned: Turn,
    page_swap: Option<PageSwap>,
    /// Where the list's scroll thumb may be taken hold of, as last drawn, and how far it goes (none: it all shows), and
    /// how far down it was taken while it is held.
    list_thumb: Option<(Rect, f32)>,
    thumb_held: Option<f32>,
    /// Whether a row of the page was coming or going as it was last drawn.
    rows_moving: bool,
    /// The page's rows as they come and go (see `motion::Roster`), by what each is known by (see `row_key`): how much
    /// room each took and above it as last laid out, all of it (to lay one out that is going), and each as it was last
    /// drawn, where it was drawn (to show one going as it was).
    listed: crate::ui::motion::Roster<String>,
    row_sizes: HashMap<String, RowSize>,
    row_pictures: HashMap<String, (gfx::Kept, f32)>,
    /// What each button says, as it was last drawn, and the words it said before giving way to what it says now (see
    /// `motion::Swap`), while they do.
    labels: Vec<(Target, Label)>,
    /// The pairing dialog as it was last drawn, to be shown going once it is closed.
    pairing_picture: Option<gfx::Kept>,
    /// What the layout's editor slides out from an edge of the screen it shows large (which screen, which edge, what),
    /// sliding out or back in (see `layout_page::slid_out`).
    stage_slid: Option<(String, Edge, crate::settings::Part)>,
    /// The components on the edges of the layout's editor's screens, by edge (see `layout_page::pill_key`), each coming
    /// or going (see `layout_page::pills_of`), and the edges drawn in the frame before and in the frame being drawn
    /// (a component on an edge just come into view shows at once).
    pills: HashMap<String, Vec<(crate::settings::Part, Transition)>>,
    pills_seen: HashSet<String>,
    pills_drawn: HashSet<String>,
    /// Where what is drawn follows the pointer itself, not what it is over (what plays, in its preview), as the last
    /// frame was drawn: a move there, or out of there, is drawn.
    follows_pointer: Vec<Rect>,
    /// The screens, as the map shows them.
    screens: Vec<crate::screens::Screen>,
    /// The edge last pressed in the layout's editor: the panel it opens slides out from it there.
    shown_edge: Option<Edge>,
    /// The screen the layout's editor shows large, by its name (none: every screen, small).
    view: Option<String>,
    /// A component carried in the layout's editor, and its edges as last drawn (where they take it).
    carry: Option<Carry>,
    zones: Vec<Zone>,
    /// What plays, as the layout's library shows it; the readings and the workbench, as it shows them (each drawn
    /// in layers of its own: see `render::PanelLayers`).
    library_music: super::music::Music,
    library_music_ground: render::GroundLayers,
    library_layers: [PanelLayers; 3],
    /// The panel the guide's plays show on the stage, and the widgets its play tears off it, the lane's and the whole
    /// panel's (see `Shown`).
    guide_layers: StageLayers,
    torn_layers: [StageLayers; 2],
    map_art: Vec<MapArt>,
    /// The desktops of the other screens the preview has shown, kept: turning to a page that shows another screen
    /// (the overlay's) and back takes them as they are, not read from the wallpaper and scaled anew each time.
    kept_stages: Vec<Stage>,
    /// The desktops read on other threads (every screen's for the preview as the window opens, and any one wanted
    /// since: see `read_wanted`), each asked once, and what they bring as it comes: for the preview, or for the map.
    reads: reads::Reads,
    read: (std::sync::mpsc::Sender<Read>, std::sync::mpsc::Receiver<Read>),
    /// The control the keyboard acts on, and whether the keyboard has been
    /// used since the last click (the focus is shown only then).
    focus: Option<Target>,
    keyboard: bool,
    drag: Option<Drag>,
    /// A slider being slid, and where its track is.
    sliding: Option<(Field, Rect)>,
    /// The sliders' thumbs' dots, easing (see `thumb::Dots`), and whether one was on its way at the last frame.
    slider_dots: crate::ui::thumb::Dots<Field>,
    dots_moving: bool,
    /// The modules whose cards are open (all closed as the window opens).
    expanded: HashSet<String>,
    /// The modules of `MORE` listed with the rest (those on as the page was
    /// turned to: one switched on or off there stays where it is till then),
    /// and whether the fold of the others is open.
    raised: HashSet<String>,
    more_open: bool,
    targets: Vec<(Rect, Target)>,
    relabel_at: Option<Instant>,
    stage: Stage,
    layers: StageLayers,
    /// The time its scrolling is stepped by each frame (see `motion::Paced`).
    paced: crate::ui::motion::Paced,
    next_frame: Instant,
    /// When the guide is next drawn, apart from the window (see `guide`).
    guide_frame: Instant,
    /// The client size it was last drawn at (physical pixels), if it has been drawn.
    drawn_size: Option<(u32, u32)>,
    /// Something it shows taken in since it was last drawn (see `take_in`).
    taken_unseen: bool,
    /// The guide to Glance, while it is up (see `guide`).
    guide: Option<guide::Guide>,
    /// Where the layout's editor was last drawn (window DIPs), for the guide's step on it to point at.
    editor_at: Option<Rect>,
    /// Where the layout's components were last drawn (window DIPs), for the guide's tip to stay off them.
    library_at: Option<Rect>,
}

impl Lives for Ui {
    fn device(&self) -> &Rc<Gfx> {
        &self.gfx
    }

    fn showing(&mut self) -> &mut Option<crate::ui::life::Showing> {
        &mut self.showing
    }

    /// Its surface and its guide's, its preview's layers, and the desktops it shows made bitmaps.
    fn let_go_of_shown(&mut self) {
        self.surface = None;
        if let Some(guide) = &mut self.guide {
            guide.let_go_of_surfaces();
        }
        self.layers.release();
        self.guide_layers.release();
        // (What was kept as it was drawn was the device's: what goes is shown going no more, the page left drawn again.)
        self.row_pictures.clear();
        self.send.let_go_of_pictures();
        self.pairing_picture = None;
        if let Some(swap) = self.page_swap.as_mut() {
            swap.kept = None;
        }
        self.stage.bitmap = None;
        for stage in &mut self.kept_stages {
            stage.bitmap = None;
        }
        for art in &mut self.map_art {
            art.bitmap = None;
        }
        self.music.release();
        self.library_music.release();
        for layers in &mut self.library_layers {
            layers.release();
        }
        for layers in &mut self.torn_layers {
            layers.release();
        }
    }
}

/// The window made and drawn, and, `shown` (poured out of the place given, if one is: see `genie`), shown.
/// How far the window keeps from the button it was asked from where it is moved clear of it (DIPs).
const CLEAR_OF: f32 = 12.0;

/// Where a window `size` large (physical px) opens in `work`: in its middle; where that would cover the place it was
/// asked from (`from`: its button, lit while it is open, which it pours out of and back into), moved clear of it, `gap`
/// from it, on the side it is moved least to, within `work`; in the middle still where it fits on no side of it.
fn placed_clear_of(work: RECT, (width, height): (i32, i32), from: Option<RECT>, gap: i32) -> (i32, i32) {
    let middle = (work.left + (work.right - work.left - width) / 2, work.top + (work.bottom - work.top - height) / 2);
    let Some(from) = from else { return middle };
    let covers = |(x, y): (i32, i32)| x < from.right && from.left < x + width && y < from.bottom && from.top < y + height;
    if !covers(middle) {
        return middle;
    }
    let fits = |(x, y): (i32, i32)| x >= work.left && y >= work.top && x + width <= work.right && y + height <= work.bottom;
    [
        (from.left - gap - width, middle.1),
        (from.right + gap, middle.1),
        (middle.0, from.top - gap - height),
        (middle.0, from.bottom + gap),
    ]
    .into_iter()
    .filter(|at| fits(*at))
    .min_by_key(|(x, y)| (x - middle.0).abs() + (y - middle.1).abs())
    .unwrap_or(middle)
}

/// The least the window can be sized to in `work` at `scale` (physical px): `MIN_SIZE`, as far as `work` holds it. (A
/// screen narrower than that, as a tall one at 200%, was widened past by the system, the window placed for less: off
/// the screen's side, where no screen shows it.)
fn least_size(work: RECT, scale: f32) -> (i32, i32) {
    (((MIN_SIZE.0 * scale) as i32).min(work.right - work.left), ((MIN_SIZE.1 * scale) as i32).min(work.bottom - work.top))
}

/// The size the window opens at in `work` at `scale` (physical px): `SIZE`, within nine tenths of `work`, never less
/// than it can be (see `least_size`).
fn opening_size(work: RECT, scale: f32) -> (i32, i32) {
    let least = least_size(work, scale);
    let (work_w, work_h) = (work.right - work.left, work.bottom - work.top);
    (((SIZE.0 * scale) as i32).min(work_w * 9 / 10).max(least.0), ((SIZE.1 * scale) as i32).min(work_h * 9 / 10).max(least.1))
}

fn make(gfx: Rc<Gfx>, shown: Option<Option<RECT>>, to: Option<To>) -> Option<HWND> {
    let (work, scale) = crate::panel::work_area_at_cursor()?;
    let scale = scale as f32;
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let icon = |size| LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_SHARED).ok().map(|h| HICON(h.0));
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            // (Double-clicks told as such: the disk organizer's map shows what is double-clicked in Explorer.)
            style: windows::Win32::UI::WindowsAndMessaging::CS_DBLCLKS,
            lpszClassName: w!("GlanceSettings"),
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            hIcon: icon(GetSystemMetrics(SM_CXICON)).unwrap_or_default(),
            hIconSm: icon(GetSystemMetrics(SM_CXSMICON)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&class);
        // Sized and centred in physical pixels of the monitor it opens on.
        let (width, height) = opening_size(work, scale);
        let placed = placed_clear_of(work, (width, height), shown.flatten(), (CLEAR_OF * scale).round() as i32);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("GlanceSettings"),
            w!("Glance"),
            WS_OVERLAPPEDWINDOW,
            placed.0,
            placed.1,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        // Nothing in the window is typed: no input method, which would take
        // the keys of a shortcut being chosen for itself (they come as
        // VK_PROCESSKEY while it is on).
        let _ = ImmAssociateContextEx(hwnd, HIMC::default(), 0);
        // Mica, the Windows 11 window material, where the system has it: the
        // window's content leaves it showing through.
        let mica = windows_build() >= FIRST_MICA_BUILD;
        if mica {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_MAINWINDOW as *const _ as *const _, 4);
            let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
        }
        crate::perf::mark(|| "settings window".into());
        let surface = Some(Surface::new(&gfx, hwnd).ok()?);
        crate::perf::mark(|| "settings surface".into());
        let app = crate::app();
        let settings = app.settings.lock().unwrap().clone();
        let prefs = Prefs::resolve(&settings.view, &app.controller.known_modules());
        let size = (((work.right - work.left) as f32 / scale).round(), ((work.bottom - work.top) as f32 / scale).round());
        let centre = POINT { x: (work.left + work.right) / 2, y: (work.top + work.bottom) / 2 };
        let screen = crate::screens::all().into_iter().find(|screen| crate::mouse::monitor_at(centre).is_some_and(|contact| contact.monitor == screen.monitor)).map(|screen| screen.id);
        // On the desktop as it was last read, if it was (see `DESKTOPS`): light or dark as it is from the first frame
        // (read again on another thread, the window showing meanwhile).
        let desktop = screen.as_deref().and_then(|screen| kept_desktop(screen, work, size));
        let stage = Stage::new(size, screen, work, desktop);
        let window_scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        // (Taken out first: locked twice in the one statement below, it waited on itself.)
        let switches_read = SWITCHES_READ.lock().unwrap().unwrap_or((false, false, false));
        let netease = crate::netease::found(false);
        let place = shown.flatten();
        let pours = super::genie::wanted(place);
        let mut ui = Ui {
            hwnd,
            genie: None,
            gfx,
            surface,
            mica,
            scale: window_scale,
            lang: Lang::resolve(prefs.language),
            dark: false,
            palette: Palette::new(false),
            base: taken(&settings, &prefs),
            settings,
            prefs,
            page: Page::Layout,
            disk: None,
            disk_pressed: false,
            history: None,
            history_pressed: false,
            tab: Tab::Shown,
            sources: Vec::new(),
            music: super::music::Music::default(),
            music_ground: render::GroundLayers::default(),
            example_from: Instant::now(),
            autostart: switches_read.0,
            remote_there: crate::phone::helper().is_some(),
            remote: switches_read.1,
            nearby_on: switches_read.2,
            nearby: None,
            address_copied: None,
            nearby_link: None,
            nearby_waiting: 0,
            nearby_written: None,
            nearby_at: None,
            found: Vec::new(),
            trusting: HashMap::new(),
            announced_at: None,
            pairable: Vec::new(),
            pairing: None,
            reading_switches: Some(std::thread::spawn(|| (crate::source::autostart(), crate::phone::on(), crate::phone::nearby_on()))),
            // (As its helper says, asked as the window opens: see `remote_asked`.)
            remote_lights: false,
            remote_screens: false,
            fetching: None,
            fetch_failed: false,
            remote_raised: false,
            raising: None,
            raise_failed: None,
            switching: None,
            reporting: None,
            netease_has: netease.as_ref().map_or(crate::netease::Installed::No, crate::netease::installed),
            netease,
            netease_restart: false,
            netease_work: None,
            netease_failed: None,
            claude_limits: crate::ai::statusline::standing(),
            claude_failed: None,
            ai_keys: ai_keys_kept(),
            ai_key_failed: None,
            stage_shows: CodeFor::Pairing,
            offer: None,
            offering: None,
            offer_failed: false,
            pair_v6: false,
            pair_either: false,
            app_code: None,
            app_asked: None,
            phones_written: crate::phone::phones_written(),
            phones: crate::phone::phones(),
            remote_asked: None,
            phones_at: Instant::now(),
            drives: Vec::new(),
            reading_drives: None,
            drives_at: None,
            choosing_folders: None,
            choosing_kept: None,
            menu: None,
            menu_of: MenuOf::KeptIn,
            send: send::Pane::default(),
            laptop: crate::laptop::this_machine(),
            may_autostart: elevation::may_start_unasked(),
            // Run elevated, so only where no ordinary program can change it.
            copied_at: None,
            agent_copied_at: None,
            sending: None,
            sent: None,
            followed: crate::reports::list(),
            followed_at: Instant::now(),
            adding_asked: None,
            adding: None,
            turning: None,
            added: None,
            thread: None,
            phone_from: Instant::now(),
            phone: PhonePage { state: None, parts: Vec::new(), at: None, scroll: 0.0, most: 0.0, slid: None, pressed: None, making: None, held_since: Instant::now(), removing: false, pc: None, row_shift: 0.0, row_most: 0.0, row: Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }, chips: Vec::new(), row_start: 0.0, grip: None, painted: Instant::now(), why: None, slots: HashMap::new(), raised: None, link: None, askers: HashMap::new(), shown: 0, asked: None, waiting: 0 },
            uninstaller: std::env::current_exe().ok().and_then(|exe| elevation::trusted(&exe.with_file_name("uninstall.exe"))),
            scroll: 0.0,
            scroll_target: 0.0,
            motion: HashMap::new(),
            settle_thumbs: true,
            by_hand: false,
            was_sized: false,
            recording: None,
            needs_modifier: false,
            renaming: None,
            on_words: false,
            subscribing: Subscribing::default(),
            dav: Dav::default(),
            weather_search: WeatherSearch::default(),
            connecting: Connecting::default(),
            pointer: None,
            pressed: None,
            lights: crate::ui::motion::Lights::new(),
            lights_moving: false,
            hovered_now: None,
            waved: None,
            turned: Turn::Rise,
            page_swap: None,
            list_thumb: None,
            thumb_held: None,
            rows_moving: false,
            listed: crate::ui::motion::Roster::new(),
            row_sizes: HashMap::new(),
            row_pictures: HashMap::new(),
            labels: Vec::new(),
            pairing_picture: None,
            stage_slid: None,
            pills: HashMap::new(),
            pills_seen: HashSet::new(),
            pills_drawn: HashSet::new(),
            follows_pointer: Vec::new(),
            screens: crate::screens::all(),
            shown_edge: None,
            view: None,
            carry: None,
            zones: Vec::new(),
            library_music: super::music::Music::default(),
            library_music_ground: render::GroundLayers::default(),
            library_layers: [PanelLayers::default(), PanelLayers::default(), PanelLayers::default()],
            guide_layers: StageLayers::default(),
            torn_layers: [StageLayers::default(), StageLayers::default()],
            map_art: Vec::new(),
            kept_stages: Vec::new(),
            reads: reads::Reads::default(),
            read: std::sync::mpsc::channel(),
            focus: None,
            keyboard: false,
            drag: None,
            sliding: None,
            slider_dots: crate::ui::thumb::Dots::new(),
            dots_moving: false,
            expanded: HashSet::new(),
            raised: HashSet::new(),
            more_open: false,
            targets: Vec::new(),
            relabel_at: None,
            stage,
            layers: StageLayers::default(),
            showing: None,
            paced: Default::default(),
            next_frame: Instant::now(),
            guide_frame: Instant::now(),
            drawn_size: None,
            taken_unseen: false,
            guide: None,
            editor_at: None,
            library_at: None,
        };
        crate::perf::mark(|| "settings state".into());
        ui.raise_more();
        if ui.remote_there {
            ui.ask_remote(|| ());
        }
        ui.read_stages();
        ui.restyle();
        // (At the page asked for before it is first drawn: it pours out showing it, not the last shown.)
        if let Some(to) = to {
            ui.turn_as_asked(to);
        }
        crate::perf::mark(|| "settings dressed".into());
        ui.draw(Instant::now());
        UI.with(|cell| *cell.borrow_mut() = Some(ui));
        // (Made for the guide: shown by it as it comes up, see `guide`.)
        if shown.is_none() || to == Some(To::Guide) {
            return Some(hwnd);
        }
        // Poured out of its place: hidden as it is shown, then pictured (see `genie`).
        if pours.is_some() {
            super::genie::hide_to_open(hwnd);
        }
        // Glance started hidden (by the scheduler, an installer, a script)
        // has the system apply that to the first window of its own it
        // shows, in place of what is asked: shown again, it shows.
        let _ = ShowWindow(hwnd, SW_SHOW);
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        crate::perf::mark(|| "settings shown, cloaked".into());
        let _ = SetForegroundWindow(hwnd);
        crate::perf::mark(|| "settings in front".into());
        if let Some(place) = pours {
            match super::genie::opening(hwnd, place) {
                Some(genie) => {
                    with_ui(|ui| ui.genie = Some(genie));
                }
                None => super::genie::reveal(hwnd),
            }
        }
        Some(hwnd)
    }
}

/// Runs `act` on the window's state, unless it is already in use further up
/// this thread's stack (a message sent while handling another).
/// How many devices send files that are taken without asking: the phones and PCs paired whose files are, and the
/// devices trusted that are no paired phone's nor PC's.
/// How many phones and PCs are paired, said: those of each kind there are (none: that none is).
fn paired_said(phones: usize, pcs: usize, lang: Lang) -> String {
    let en = |count: usize, one: &str, many: &str| format!("{count} {}", if count == 1 { one } else { many });
    match (lang, phones, pcs) {
        (Lang::Zh, 0, 0) => "没有配对的设备".into(),
        (Lang::Zh, phones, 0) => format!("已配对 {phones} 部手机"),
        (Lang::Zh, 0, pcs) => format!("已配对 {pcs} 台电脑"),
        (Lang::Zh, phones, pcs) => format!("已配对 {phones} 部手机和 {pcs} 台电脑"),
        (Lang::En, 0, 0) => "No paired devices".into(),
        (Lang::En, phones, 0) => format!("{} paired", en(phones, "phone", "phones")),
        (Lang::En, 0, pcs) => format!("{} paired", en(pcs, "PC", "PCs")),
        (Lang::En, phones, pcs) => format!("{} and {} paired", en(phones, "phone", "phones"), en(pcs, "PC", "PCs")),
    }
}

fn trusted_count(phones: &[crate::phone::Phone], nearby: Option<&crate::phone::Nearby>) -> usize {
    let phones = phones.iter().filter(|phone| phone.files).count();
    let Some(nearby) = nearby else { return phones };
    let pcs = nearby.paired.iter().filter(|pc| pc.files).count();
    let paired = |fingerprint: &str| nearby.paired.iter().any(|pc| pc.fingerprint.eq_ignore_ascii_case(fingerprint));
    let others = nearby.trusted.iter().filter(|trusted| trusted.phone.is_none() && !paired(&trusted.fingerprint)).count();
    phones + pcs + others
}

fn with_ui<R>(act: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|cell| cell.try_borrow_mut().ok().and_then(|mut ui| ui.as_mut().map(act)))
}

fn point(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xFFFF) as u16 as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32)
}

/// Whether `window` is `owner`'s own: owned by it, or by one of its own.
fn owned_by(window: HWND, owner: HWND) -> bool {
    let mut at = window;
    while let Ok(up) = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindow(at, windows::Win32::UI::WindowsAndMessaging::GW_OWNER) } {
        if up == owner {
            return true;
        }
        at = up;
    }
    false
}

/// `window` come to the front: the settings, or one of their own (a question they ask, Windows' chooser, which has a
/// thread of its own), and they are in front, above all with it (else the widgets above all come over it); else another
/// program's or another of Glance's, and they are gone from it. Heard of as Windows tells of it: their own messages
/// tell of neither where one of their own on another thread comes to the front, or goes from it.
unsafe extern "system" fn fronted(_hook: HWINEVENTHOOK, _event: u32, window: HWND, object: i32, _child: i32, _thread: u32, _time: u32) {
    let Some(settings) = hwnd().filter(|_| object == OBJID_WINDOW.0) else { return };
    if window == settings || owned_by(window, settings) {
        come_to_the_front(settings);
    } else {
        leave_the_front(settings);
    }
}

/// What tells `fronted`, till it is dropped.
struct Fronts(HWINEVENTHOOK);

impl Fronts {
    fn heard() -> Fronts {
        Fronts(unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(fronted), 0, 0, WINEVENT_OUTOFCONTEXT) })
    }
}

impl Drop for Fronts {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

thread_local! {
    /// Whether the settings are in front (see `fronted`).
    static IN_FRONT: Cell<bool> = const { Cell::new(false) };
}

/// The settings `hwnd` above all, in front, the panel and the widgets giving way to them.
fn come_to_the_front(hwnd: HWND) {
    IN_FRONT.set(true);
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
    }
    crate::app().controller.settings_front(Some(hwnd));
}

/// The settings `hwnd` no longer above all, gone from the front (see `fronted`).
fn leave_the_front(hwnd: HWND) {
    if !IN_FRONT.replace(false) {
        return;
    }
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
    }
    crate::app().controller.settings_front(pouring());
}

/// The window the settings pour away on, while they do.
fn pouring() -> Option<HWND> {
    let pouring = POURING.load(Ordering::Acquire);
    (pouring != 0).then(|| HWND(pouring as *mut _))
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        FOLLOW => {
            take_settings();
            LRESULT(0)
        }
        TO_OVERLAY => {
            OVERLAY_OWED.store(true, Ordering::Release);
            to_overlay();
            LRESULT(0)
        }
        TO_WORKBENCH => {
            WORKBENCH_OWED.store(true, Ordering::Release);
            to_workbench();
            LRESULT(0)
        }
        TO_REPORTS => {
            to_reports();
            LRESULT(0)
        }
        TO_GUIDE => {
            with_ui(|ui| ui.turn_as_asked(To::Guide));
            LRESULT(0)
        }
        TO_UPDATES => {
            with_ui(|ui| ui.turn_as_asked(To::Updates));
            LRESULT(0)
        }
        send::TO_SEND_PAGE => {
            with_ui(|ui| ui.turn_as_asked(To::Send));
            LRESULT(0)
        }
        TO_DISK => {
            with_ui(|ui| ui.turn_as_asked(To::Disk));
            LRESULT(0)
        }
        TO_DEVICES => {
            with_ui(|ui| ui.turn_as_asked(To::Devices));
            LRESULT(0)
        }
        TO_CALENDAR => {
            with_ui(|ui| ui.turn_as_asked(To::Calendar));
            LRESULT(0)
        }
        TO_HISTORY => {
            with_ui(|ui| ui.turn_as_asked(To::History));
            LRESULT(0)
        }
        TO_AI_KEY => {
            with_ui(|ui| ui.turn_as_asked(To::AiKey));
            LRESULT(0)
        }
        // What the disk organizer's threads read and did.
        crate::ui::disk::SHOWN => {
            with_ui(|ui| ui.disk.as_mut().map(crate::ui::disk::Organizer::take_shown));
            LRESULT(0)
        }
        crate::ui::disk::ACTED => {
            with_ui(|ui| ui.disk.as_mut().map(crate::ui::disk::Organizer::took_acts));
            LRESULT(0)
        }
        GUIDE_TOLD => {
            with_ui(|ui| ui.next_frame = Instant::now());
            LRESULT(0)
        }
        THREAD_TOLD => {
            THREAD_OWED.fetch_or(
                match wparam.0 {
                    1 => THREAD_SEND,
                    2 => THREAD_TURN,
                    _ => THREAD_CLOSE,
                },
                Ordering::AcqRel,
            );
            LRESULT(0)
        }
        // (Measuring: a page, and a tab of the monitor's, turned to as a press on it turns to it; see `perf`.)
        PERF_TURN if crate::perf::on() => {
            const PAGES: [Page; 10] = [Page::Layout, Page::Look, Page::Monitor, Page::Workbench, Page::Music, Page::Ai, Page::Devices, Page::Phone, Page::Nearby, Page::General];
            const TABS: [Tab; 3] = [Tab::Shown, Tab::Data, Tab::Overlay];
            with_ui(|ui| {
                crate::perf::mark(|| format!("settings turn {} {}", wparam.0, lparam.0));
                ui.tab = TABS[lparam.0 as usize % TABS.len()];
                ui.turn_to(PAGES[wparam.0 % PAGES.len()]);
            });
            LRESULT(0)
        }
        PERF_LIVE if crate::perf::on() => {
            with_ui(|ui| {
                ui.flip(Switch::Live);
                crate::perf::mark(|| format!("settings live {}", ui.settings.live_backdrop));
            });
            LRESULT(0)
        }
        // The screens changed: this thread asks for them anew too (see `screens::changed`).
        WM_DISPLAYCHANGE => {
            crate::screens::changed();
            gfx::screens_changed();
            SCREENS_OWED.store(true, Ordering::Release);
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // The wallpaper changed (as Windows tells every window when a picture or colour is set for it).
        windows::Win32::UI::WindowsAndMessaging::WM_SETTINGCHANGE if wparam.0 as u32 == windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER.0 => {
            WALLPAPER_OWED.store(true, Ordering::Release);
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_GETMINMAXINFO => {
            use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
            let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
            let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor) }.as_bool() {
                let (x, y) = least_size(monitor.rcWork, scale);
                let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT { x, y };
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            with_ui(|ui| ui.scale = ((wparam.0 & 0xFFFF) as f32) / 96.0);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        // Sized or moved by hand from here till it is let go: drawn as it is sized (see `gfx::sizing`), and once
        // more at rest as it is let go.
        WM_ENTERSIZEMOVE => {
            with_ui(|ui| ui.by_hand = true);
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            with_ui(|ui| {
                ui.by_hand = false;
                ui.draw(Instant::now());
            });
            LRESULT(0)
        }
        // Drawn at once, so the content keeps up while the window is resized.
        WM_SIZE => {
            // Drawn at its new size; minimized, or told of the size it was last drawn at (as it is first shown,
            // drawn already), nothing new to draw. (Its surface keeps what was drawn.)
            let size = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            let minimized = wparam.0 == windows::Win32::UI::WindowsAndMessaging::SIZE_MINIMIZED as usize;
            // Restored: on the screen again, what plays is looked at at once for the previews (see `playing::watch`).
            if MINIMIZED.swap(minimized, Ordering::Relaxed) && !minimized {
                crate::playing::look_now();
            }
            if !minimized {
                with_ui(|ui| {
                    if ui.drawn_size != Some(size) {
                        ui.draw(Instant::now());
                    }
                });
            }
            LRESULT(0)
        }
        send::SEND_DRAGGED => {
            with_ui(|ui| ui.send_dragged(wparam.0));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            with_ui(|ui| {
                if ui.pointer.is_none() {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = unsafe { TrackMouseEvent(&mut track) };
                }
                ui.moved(x as f32 / ui.scale, y as f32 / ui.scale);
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_ui(|ui| {
                // (Over nothing lit, nor what follows it, nothing changes as it goes.)
                if ui.hovered().is_some() || ui.over_followed() {
                    ui.next_frame = Instant::now();
                }
                ui.pointer = None;
                if let Some(disk) = ui.disk.as_mut().filter(|_| ui.page == Page::Disk) {
                    disk.left();
                }
                if let Some(history) = ui.history.as_mut().filter(|_| ui.page == Page::History) {
                    history.left();
                }
            });
            LRESULT(0)
        }
        // (A press's second, quick enough, is a double-click: the organizer's own, a press like any other elsewhere.)
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(lparam);
            with_ui(|ui| {
                let (x, y) = (x as f32 / ui.scale, y as f32 / ui.scale);
                if !ui.press_disk(x, y, message == WM_LBUTTONDBLCLK) && !ui.press_history(x, y, message == WM_LBUTTONDBLCLK) {
                    ui.press(x, y, message == WM_LBUTTONDBLCLK);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lparam);
            with_ui(|ui| ui.release(x as f32 / ui.scale, y as f32 / ui.scale));
            LRESULT(0)
        }
        // (A right-click is the organizer's alone: a paired PC's file or folder.)
        WM_RBUTTONUP => {
            let (x, y) = point(lparam);
            with_ui(|ui| {
                let (x, y) = (x as f32 / ui.scale, y as f32 / ui.scale);
                if let Some(disk) = ui.disk.as_mut().filter(|_| ui.page == Page::Disk && x >= NAV && ui.pairing.is_none()) {
                    disk.right_clicked(x, y);
                }
            });
            LRESULT(0)
        }
        // The pointer taken away mid-drag (Alt+Tab, another program): let go
        // where it is. (Let go by the window itself, it is already.)
        WM_CAPTURECHANGED => {
            with_ui(|ui| {
                ui.let_go();
                if std::mem::take(&mut ui.disk_pressed) {
                    if let Some(disk) = ui.disk.as_mut() {
                        disk.pointer_lost();
                    }
                }
                if std::mem::take(&mut ui.history_pressed) {
                    if let Some(history) = ui.history.as_mut() {
                        history.pointer_lost();
                    }
                }
            });
            LRESULT(0)
        }
        // A key the input method takes while a sensor is being named is its own (it puts words together with it).
        WM_KEYDOWN if VIRTUAL_KEY(wparam.0 as u16) == VK_PROCESSKEY && with_ui(|ui| ui.renaming.is_some()).unwrap_or(false) => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
            // Bit 30: the key was already down (an auto-repeat).
            let repeat = lparam.0 & (1 << 30) != 0;
            // A key an input method has taken comes as VK_PROCESSKEY: the key
            // pressed is asked of it.
            let key = match VIRTUAL_KEY(wparam.0 as u16) {
                VK_PROCESSKEY => VIRTUAL_KEY(unsafe { ImmGetVirtualKey(hwnd) } as u16),
                key => key,
            };
            match with_ui(|ui| ui.key(key, shift, alt, repeat)) {
                Some(true) => LRESULT(0),
                _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }
        WM_MOUSEWHEEL => {
            let delta = (wparam.0 >> 16) as u16 as i16;
            // (Where the wheel turned, as it tells it on the screen: the pointer's move there may be told after it, and
            // what is under it is what the wheel moves.)
            let (x, y) = point(lparam);
            let mut at = POINT { x, y };
            let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut at) };
            with_ui(|ui| {
                let at = (at.x as f32 / ui.scale, at.y as f32 / ui.scale);
                if ui.pointer != Some(at) {
                    if ui.pointer.is_none() {
                        let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                        let _ = unsafe { TrackMouseEvent(&mut track) };
                    }
                    ui.moved(at.0, at.1);
                }
                ui.wheel(delta);
            });
            LRESULT(0)
        }
        // A character typed, or given by the input method, in the name of a sensor being named.
        WM_CHAR if with_ui(|ui| ui.rename_char(wparam.0 as u16)).unwrap_or(false) => LRESULT(0),
        WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION => {
            with_ui(|ui| ui.composing(message == WM_IME_STARTCOMPOSITION));
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == 1 => {
            // On the history's page: a two-way arrow at an end of the day's strip's box, a hand over the strip.
            if let Some(shape) = with_ui(|ui| ui.history.as_ref().filter(|_| ui.page == Page::History).and_then(|history| history.cursor())).flatten() {
                let shape = match shape {
                    crate::ui::history::Cursor::Hand => IDC_HAND,
                    crate::ui::history::Cursor::Resize => windows::Win32::UI::WindowsAndMessaging::IDC_SIZEWE,
                };
                unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
                return LRESULT(1);
            }
            // Over the client area: a hand on what can be dragged.
            let grip = with_ui(|ui| matches!(ui.hovered(), Some(Target::Grip(_) | Target::Library(_) | Target::Chip(..))) || ui.drag.is_some() || ui.carry.as_ref().is_some_and(|carry| carry.moved)).unwrap_or(false);
            if grip {
                unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
                return LRESULT(1);
            }
            // Over the name of a sensor being named, the text cursor.
            if with_ui(|ui| ui.over_rename()).unwrap_or(false) {
                unsafe { SetCursor(LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_IBEAM).ok()) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // Gone to another window: a new shortcut is no longer being taken (see `fronted` for what else that takes).
        WM_ACTIVATE if wparam.0 & 0xFFFF == WA_INACTIVE as usize => {
            with_ui(|ui| {
                ui.record(None);
                if !ui.naming_held() {
                    ui.end_rename(true);
                }
            });
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // In front: the panel, staying up, gives way to it.
        // (Above all while in front, the panel and the widgets below it: they never leave the windows above all to
        // give way to it, as one in front of a window held over a whole screen could not come back among them.)
        WM_ACTIVATE => {
            come_to_the_front(hwnd);
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // Closed: poured into the place it was asked from first, if it was, and closed once it has (see `tick`).
        WM_CLOSE if with_ui(|ui| ui.pour_away()).unwrap_or(false) => LRESULT(0),
        WM_DESTROY => {
            POURING.store(0, Ordering::Release);
            *ASKED_FROM.lock().unwrap() = None;
            IN_FRONT.set(false);
            crate::app().controller.settings_front(None);
            // The shortcut, if let go while a new one was taken, is taken up again.
            crate::tray::hold_hotkey(false);
            // Its surfaces and bitmaps go first; then the device gives back
            // what they held (unless desktop widgets still draw with it).
            // Closed mid-drag: what was dragged is kept.
            with_ui(|ui| {
                if let Some(menu) = ui.menu.take() {
                    menu.close();
                }
                ui.let_go();
                ui.withdraw_offer();
                ui.end_pairing();
            });
            // (All it drew with goes: see `life`.)
            if let Some(mut ui) = UI.with(|cell| cell.borrow_mut().take()) {
                ui.gone();
            }
            WINDOW.store(0, Ordering::Release);
            crate::playing::show_in_settings(false);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Sets `field`, a slider's (the overlay's), to `value` in `settings`.
fn put_slider(settings: &mut Settings, field: Field, value: f32) {
    match field {
        Field::OverlayClear => settings.overlay.clear = value,
        _ => settings.overlay.size = value,
    }
}

/// The text of the window in both languages.
/// What the update row says under its name as taking the update stands, and its buttons, right to left. Where it cannot
/// be taken here (its installer not downloaded, or not passing its check: signed otherwise than this Glance trusts, as
/// after a change of certificate), the site's download page is offered too, so that it is still had: first where
/// trying again will not help.
/// What the board module describes: the board, its sensors `read`, and otherwise why they are not (a switch that does
/// nothing would look broken). On a `laptop` that is no failure: its board's temperatures and fans are its maker's
/// embedded controller's, and most makers do not open them (some do: its fans read through its firmware are shown).
fn board_said(read: bool, board: &str, lang: Lang) -> Option<String> {
    match read {
        true => (!board.is_empty()).then(|| board.to_string()),
        false => Some(pick(lang, "未能读取主板传感器，原因见“通用”页中的诊断信息", "Couldn't read the motherboard sensors. See the diagnostics on the General page for why").to_string()),
    }
}

/// Whether module `id` is listed among those to show, of a machine that has shown `seen` (a `laptop` or not): not one
/// it cannot have. A battery only where one was seen, the board's sensors on a laptop only where any were read (its
/// maker's controller keeps them, as most do: nothing has failed). A desktop's board not read is listed, to say why.
fn offered(id: &str, seen: &super::seen::Seen, laptop: bool) -> bool {
    match id {
        "battery" => seen.battery,
        "board" => !laptop || seen.board.is_some(),
        _ => true,
    }
}

fn update_offer(state: update::State, lang: Lang) -> (String, Vec<(String, Target, Button)>) {
    let p = |zh, en| pick(lang, zh, en).to_string();
    let download = |kind| (p("前往下载", "Download"), Target::Download, kind);
    match state {
        update::State::Ready => (p("下载并运行安装程序", "Downloads and runs the installer"), vec![(p("更新", "Update"), Target::Update, Button::Accent)]),
        update::State::Downloading => (p("正在下载安装程序…", "Downloading the installer…"), vec![(p("更新", "Update"), Target::Update, Button::Quiet)]),
        update::State::Failed => (
            p("下载失败", "Download failed"),
            vec![(p("重试", "Retry"), Target::Update, Button::Accent), download(Button::Plain)],
        ),
        update::State::Rejected => (
            p("安装程序未通过验证", "The installer failed verification"),
            vec![download(Button::Accent), (p("重试", "Retry"), Target::Update, Button::Plain)],
        ),
    }
}

fn pick(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    lang.pick(zh, en)
}

impl Ui {
    /// Asked to close: poured into the place it was asked from where that is still seen, else into Glance's icon in the
    /// tray (see `genie::back_into`), hidden meanwhile, and closed once it has.
    /// Whether it is (pouring already, it goes on). No longer the settings window open: asked for meanwhile, another
    /// is made once it is gone. Pouring out of its place still, it pours back into it from as far out as it has come.
    fn pour_away(&mut self) -> bool {
        if self.genie.as_ref().is_some_and(|genie| !genie.opening()) {
            return true;
        }
        // Pouring out of its place still: poured back into it from as far out as it has come (shown whole first, it
        // showed whole for a frame and poured back from there).
        let hwnd = self.hwnd;
        if let Some(genie) = self.genie.as_mut() {
            genie.turn_back(Instant::now(), hwnd, |pouring| {
                POURING.store(pouring.0 as isize, Ordering::Release);
                crate::app().controller.settings_front(Some(pouring));
            });
            WINDOW.store(0, Ordering::Release);
            return true;
        }
        // (Where what it was asked from is now: see `asked_from_moved`.)
        let Some(place) = super::genie::wanted(asked_from()).and_then(|place| super::genie::back_into(self.hwnd, place)) else { return false };
        if unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(self.hwnd) }.as_bool() {
            return false;
        }
        // (Over the panel and the widgets as it pours, into a button on one of them: they give way to it as they gave
        // way to the window, till it is closed.)
        let told = |pouring: HWND| {
            POURING.store(pouring.0 as isize, Ordering::Release);
            crate::app().controller.settings_front(Some(pouring));
        };
        let Some(genie) = super::genie::closing(self.hwnd, place, told) else { return false };
        self.genie = Some(genie);
        WINDOW.store(0, Ordering::Release);
        true
    }

    /// Follows the theme and the language now chosen.
    fn restyle(&mut self) {
        self.hold_look();
        // Following the backdrop is the panel's; the window follows the system then.
        self.dark = match self.prefs.theme {
            ThemePref::Light => false,
            ThemePref::Dark => true,
            ThemePref::System | ThemePref::Backdrop => crate::os::apps_dark(),
        };
        self.palette = Palette::new(self.dark);
        if let Some(disk) = self.disk.as_mut() {
            disk.restyle(self.dark, self.lang);
        }
        if let Some(history) = self.history.as_mut() {
            history.restyle(self.dark, self.lang);
        }
        unsafe {
            let dark = BOOL::from(self.dark);
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(pick(self.lang, "Glance 设置", "Glance Settings")));
        }
        self.next_frame = Instant::now();
    }

    /// The window as it looks now held over it as it is drawn in another look from the next frame on (a theme, a skin,
    /// a language chosen), fading out as a colour changes (with Windows' animation effects off, over
    /// `motion::REDUCED`): the one giving way to the other, not changed in a frame.
    fn hold_look(&mut self) {
        let Some(surface) = self.surface.as_mut() else { return };
        let (lasts, easing) = if crate::ui::motion::reduced() { (crate::ui::motion::REDUCED, crate::ui::motion::LINEAR) } else { (crate::ui::motion::STANDARD, crate::ui::motion::MOVE) };
        if let Err(error) = surface.hold(&self.gfx, lasts, easing) {
            gfx::failed("settings", &self.gfx, Some(&error));
        }
        self.next_frame = Instant::now();
    }

    /// Takes the language now chosen, once its thumb has slid there.
    fn relabel(&mut self) {
        self.relabel_at = None;
        self.lang = Lang::resolve(self.prefs.language);
        // (Its rows' words in the other language: rows of their own, not taken as rows come and gone.)
        self.listed.forget();
        self.settle_thumbs = true;
        self.restyle();
    }

    /// Keeps what was changed here and hands it to the panel: only that,
    /// over the settings as they are now (changed elsewhere meanwhile,
    /// perhaps, before this window followed).
    fn save(&mut self) {
        self.settings.view = crate::ui::prefs::kept(&self.prefs, &self.settings.view);
        let app = crate::app();
        let mut now = None;
        app.change(|held| {
            *held = crate::settings::merged(held, &self.base, &self.settings);
            now = Some(held.clone());
        });
        self.take(now.unwrap());
        self.next_frame = Instant::now();
    }

    /// The calendar's page: its calendars, each shown or not, the calendar new events go to (where more than one may
    /// take them), what its months show, and how its events are told of.
    fn calendar_rows(&self, rows: &mut Vec<Row>) {
        let lang = self.lang;
        let snapshot = crate::calendar::store::snapshot();
        rows.push(Row::Group(pick(lang, "日历", "Calendars")));
        // Those subscribed to, then each account with its calendars under it. (This PC's own is not listed: it holds
        // what is added in Glance with no account, always shown, and where more than one calendar may take new events,
        // it is offered among them.)
        let accounts = &self.settings.calendar_accounts;
        let of_account = |key: &str| key.rsplit_once(':').is_some_and(|(account, _)| accounts.iter().any(|a| a.key == account));
        let listed = |calendar: &&crate::calendar::store::Calendar| calendar.kind != crate::calendar::store::Kind::Local && !of_account(&calendar.key);
        rows.extend(snapshot.calendars.iter().filter(listed).map(|calendar| Row::Calendar(calendar.key.clone())));
        // (In its card while it opens, is open or closes, as a module's items are.)
        for account in accounts {
            rows.push(Row::Account(account.key.clone()));
            if self.opened(&account_card(&account.key)) > 0.0 {
                rows.extend(crate::calendar::account::calendars_of(&account.key).into_iter().map(|calendar| Row::AccountCalendar(account.key.clone(), calendar)));
            }
        }
        rows.push(Row::Connect);
        if self.dav.open {
            rows.extend([Row::Dav(DavField::Server), Row::Dav(DavField::User), Row::Dav(DavField::Password), Row::AddButtons]);
        }
        if self.subscribing.open {
            rows.extend([Row::Subscribe, Row::AddButtons]);
        }
        if crate::calendar::store::writable(&snapshot).len() > 1 {
            rows.push(Row::Group(pick(lang, "新建日程", "New events")));
            rows.push(Row::Choice(Field::CalendarHome));
        }
        rows.push(Row::Group(pick(lang, "显示", "Display")));
        rows.push(Row::Element(CALENDAR, "lunar"));
        rows.push(Row::Choice(Field::Holidays));
        rows.push(Row::Element(CALENDAR, "todos"));
        rows.push(Row::Choice(Field::WeekStart));
        rows.push(Row::Group(pick(lang, "提醒", "Reminders")));
        rows.extend([Row::Choice(Field::EventLead), Row::Switch(Switch::EventAllDay)]);
        rows.push(Row::Note(pick(lang, "日程只保存在本机，不会发送到 Glance 的服务器。", "Events are kept on this PC only and are never sent to Glance's servers.")));
    }

    /// A calendar's row, by its key: its name, a word on what it is (and how it was last read, where that failed), its
    /// icon, and whether it is shown.
    fn calendar_row(&self, key: &str) -> Option<(String, String, Icon, bool)> {
        use crate::calendar::store::{Kind, State};
        let lang = self.lang;
        let snapshot = crate::calendar::store::snapshot();
        let calendar = snapshot.calendars.iter().find(|calendar| calendar.key == key)?;
        let (kind, icon) = match calendar.kind {
            Kind::Local => (Cow::Borrowed(pick(lang, "保存在本机，不需要账号", "Kept on this PC, no account needed")), Icon::Monitor),
            // (By the site it is read from.)
            Kind::Subscription => {
                let site = self.settings.calendar_subscriptions.iter().find(|subscription| subscription.key == key).map(|subscription| subscription.site.as_str());
                let said = if crate::calendar::subscribe::on_server(key) { "CalDAV" } else { pick(lang, "订阅", "Subscription") };
                (site.map_or(Cow::Borrowed(said), |site| Cow::Owned(format!("{said} · {site}"))), Icon::Globe)
            }
            // (In its account's card, which says whose it is: its own said, the others nothing.)
            Kind::Google | Kind::Outlook if calendar.primary => (Cow::Borrowed(pick(lang, "主日历", "Primary calendar")), Icon::Calendar),
            Kind::Google | Kind::Outlook => (Cow::Borrowed(""), Icon::Calendar),
        };
        let state = match &calendar.state {
            State::Stale(why) | State::Problem(why) => Some(why.clone()),
            State::Reading => Some(pick(lang, "正在读取", "Reading").to_string()),
            State::Ready => None,
        };
        let word = [Some(kind.to_string()), state].into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
        Some((calendar.name.clone(), word, icon, !self.settings.calendars_hidden.iter().any(|hidden| hidden == key)))
    }

    /// How wide a button saying `text` is (see `button`).
    fn button_width(&self, text: &str) -> f32 {
        self.gfx.measure(text, Font::new(Family::Segoe, 14.0, 400.0)) + 2.0 * BUTTON_PAD
    }

    /// What the row a calendar's address is written in says under its name: how the reading goes, why the last was not
    /// added, else what to write there.
    fn subscribe_said(&self) -> String {
        let lang = self.lang;
        match (&self.subscribing.job, self.subscribing.said) {
            (Some(_), _) => pick(lang, "正在读取", "Reading").to_string(),
            (None, Some(why)) => why.said(lang),
            (None, None) => pick(lang, "日历提供的 iCal 订阅地址，日程只读", "The calendar's iCal address. Read-only in Glance").to_string(),
        }
    }

    /// Whether what is written in the rows opened from the menu of what a calendar is added from is being read.
    fn adding(&self) -> bool {
        self.dav.job.is_some() || self.subscribing.job.is_some()
    }

    /// The button under those rows adding what is written there: a CalDAV server's calendars, or a calendar's address.
    fn add_target(&self) -> Target {
        if self.dav.open { Target::DavAdd } else { Target::Subscribe }
    }

    /// An account's row, by its key: the address it is known by, and what it says (whose it is, and how many calendars
    /// it has, or how it is where it is not read).
    fn account_row(&self, key: &str) -> Option<(String, String)> {
        use crate::calendar::oauth::Provider;
        let lang = self.lang;
        let account = self.settings.calendar_accounts.iter().find(|account| account.key == key)?;
        let provider = match account.provider {
            Provider::Google => "Google",
            Provider::Microsoft => "Outlook",
        };
        let word = match crate::calendar::account::standing(key) {
            None => format!("{provider} · {}", pick(lang, "正在读取", "Reading")),
            Some(Ok(())) => {
                let n = crate::calendar::account::calendars_of(key).len();
                match lang {
                    Lang::Zh => format!("{provider} · {n} 个日历"),
                    Lang::En if n == 1 => format!("{provider} · 1 calendar"),
                    Lang::En => format!("{provider} · {n} calendars"),
                }
            }
            Some(Err(why)) => format!("{provider} · {why}"),
        };
        Some((account.email.clone(), word))
    }

    /// Whether something of the account of `key` went wrong: it could not be read, or a calendar of it could not (its
    /// card's red dot, as it is closed).
    fn account_problem(&self, key: &str) -> bool {
        use crate::calendar::store::State;
        let snapshot = crate::calendar::store::snapshot();
        let calendars = crate::calendar::account::calendars_of(key);
        matches!(crate::calendar::account::standing(key), Some(Err(_)))
            || snapshot.calendars.iter().any(|calendar| calendars.contains(&calendar.key) && matches!(calendar.state, State::Stale(_) | State::Problem(_)))
    }

    /// The accounts' cards as they were last left: open or closed, else open where an account is the only one.
    fn open_accounts(&mut self) {
        let count = self.settings.calendar_accounts.len();
        let open: Vec<(String, bool)> = self.settings.calendar_accounts.iter().map(|account| (account_card(&account.key), account.open.unwrap_or(count == 1))).collect();
        for (card, open) in open {
            self.set_open(&card, open, true);
        }
    }

    /// What the row that connects an account says: how its sign-in goes, why the last came to nothing, else what it
    /// does.
    fn connect_said(&self) -> String {
        let lang = self.lang;
        match (&self.connecting.job, &self.connecting.said) {
            (Some(_), _) => pick(lang, "已在浏览器中打开登录页。登录并授权后，回到此处。", "The sign-in page is open in your browser. Sign in and allow access, then come back here.").to_string(),
            (None, Some(why)) => why.said(lang),
            (None, None) => pick(lang, "连接账号或订阅日历地址", "Connect an account or subscribe to a calendar's address").to_string(),
        }
    }

    /// The buttons of that row, from the right: the one opening the menu of what a calendar is added from, or while a
    /// sign-in waits, cancel and open again.
    fn connect_buttons(&self) -> Vec<(&'static str, Target)> {
        let lang = self.lang;
        match self.connecting.job {
            Some(_) => vec![(pick(lang, "取消", "Cancel"), Target::ConnectCancel), (pick(lang, "重新打开登录页", "Open again"), Target::ConnectReopen)],
            None => vec![(pick(lang, "添加", "Add"), Target::AddCalendar)],
        }
    }

    /// The menu of what a calendar is added from (see `ADD_FROM`) under its button, each with what it allows.
    fn open_add_menu(&mut self) {
        if self.menu.is_some() || self.choosing_kept.is_some() {
            return;
        }
        let Some(rect) = self.targets.iter().find(|(_, target)| *target == Target::AddCalendar).map(|(rect, _)| *rect) else { return };
        let lang = self.lang;
        let items = ADD_FROM
            .iter()
            .map(|from| {
                use super::menu::Mark;
                let (name, mark, detail) = match from {
                    AddFrom::Google => ("Google", Mark::Brand(super::marks::Mark::Google), pick(lang, "查看和修改日程", "See and change events")),
                    AddFrom::Outlook => ("Outlook", Mark::Brand(super::marks::Mark::Microsoft), pick(lang, "查看和修改日程", "See and change events")),
                    AddFrom::CalDav => ("CalDAV", Mark::Icon(Icon::Server), pick(lang, "飞书、钉钉、iCloud 等，只读", "iCloud, Feishu, DingTalk and others, read-only")),
                    AddFrom::Address => (pick(lang, "订阅地址", "Calendar address"), Mark::Icon(Icon::Link), pick(lang, "iCal 订阅链接，只读", "An iCal link, read-only")),
                };
                let mut item = super::menu::Item::new(name, Some(mark), false, false);
                item.detail = Some(detail.into());
                item
            })
            .collect();
        let look = super::menu::Look { skin: None, dark: self.dark, frost: 1.0, zoom: 1.0 };
        self.menu = super::menu::Menu::open_picker(items, look, self.on_screen(rect), None, false);
        self.menu_of = MenuOf::AddCalendar;
    }

    /// What was chosen in the menu of what a calendar is added from done: an account's sign-in begun, or the rows of a
    /// CalDAV server or of an address to subscribe to opened (the other's closed), their first box written in. (Neither
    /// while what is written in one is being read: those rows stay as they are till it is.)
    fn add_from(&mut self, from: AddFrom) {
        use crate::calendar::oauth::Provider;
        match from {
            AddFrom::Google => self.connect(Provider::Google),
            AddFrom::Outlook => self.connect(Provider::Microsoft),
            AddFrom::CalDav | AddFrom::Address if self.adding() => {}
            AddFrom::CalDav => {
                self.close_added(false, true);
                self.dav.open = true;
                self.dav_write(DavField::Server);
            }
            AddFrom::Address => {
                self.close_added(true, false);
                self.subscribing.open = true;
                self.subscription_write();
            }
        }
    }

    /// The box a calendar's address is written in written in, as it was left, the focus on it.
    fn subscription_write(&mut self) {
        let written = self.subscribing.written.clone();
        self.begin_naming(Named::Subscription, &written, SUBSCRIPTION_MOST);
        self.focus = Some(Target::SubscribeField);
        self.reveal_focus();
    }

    /// The focus, where it was on what the rows opened from the menu of what a calendar is added from hold and they
    /// are closed, put on that menu's button.
    fn refocus_added(&mut self) {
        let gone = match &self.focus {
            Some(Target::DavField(_) | Target::DavAdd) => !self.dav.open,
            Some(Target::SubscribeField | Target::Subscribe) => !self.subscribing.open,
            Some(Target::AddCancel) => !self.dav.open && !self.subscribing.open,
            _ => false,
        };
        if gone {
            self.focus = Some(Target::AddCalendar);
        }
    }

    /// The rows of a CalDAV server (`dav`) and of an address to subscribe to (`address`) closed with nothing added, what
    /// was being written in them let go. (Not while what was written is being read.)
    fn close_added(&mut self, dav: bool, address: bool) {
        let writing = |of: &Named| matches!(of, Named::Dav(_)) && dav || *of == Named::Subscription && address;
        if self.renaming.as_ref().is_some_and(|renaming| writing(&renaming.of)) {
            self.end_rename(true);
        }
        if dav && self.dav.job.is_none() {
            self.dav = Dav::default();
        }
        if address && self.subscribing.job.is_none() {
            self.subscribing = Subscribing::default();
        }
        self.refocus_added();
    }

    /// What a CalDAV server's row says under its name: how to fill it in, and in the password's, how the reading goes
    /// or why the last found none to add.
    fn dav_said(&self, field: DavField) -> String {
        let lang = self.lang;
        match field {
            DavField::Server => pick(lang, "日历服务提供的 CalDAV 地址，日程只读", "The calendar service's CalDAV address. Read-only in Glance").to_string(),
            DavField::User => pick(lang, "通常是账号的邮箱或手机号", "Usually the account's email address or phone number").to_string(),
            DavField::Password => match (&self.dav.job, self.dav.said) {
                (Some(_), _) => pick(lang, "正在读取", "Reading").to_string(),
                (None, Some(why)) => why.said(lang),
                (None, None) => pick(lang, "在日历服务的账号安全设置中生成", "Made in the calendar service's account security settings").to_string(),
            },
        }
    }

    /// The name of a CalDAV server's row, and what its box shows while nothing is written in it.
    fn dav_names(&self, field: DavField) -> (&'static str, &'static str) {
        let lang = self.lang;
        match field {
            DavField::Server => (pick(lang, "服务器地址", "Server address"), "https://"),
            DavField::User => (pick(lang, "用户名", "User name"), ""),
            DavField::Password => (pick(lang, "应用专用密码", "App password"), ""),
        }
    }

    /// The calendars of the CalDAV server written read on a thread of its own, to be added as they are (see `advance`),
    /// unless they are being read; the first box left empty written in instead.
    fn dav_add(&mut self) {
        if self.dav.job.is_some() {
            return;
        }
        if let Some(field) = [DavField::Server, DavField::User, DavField::Password].into_iter().find(|field| self.dav.written(*field).trim().is_empty()) {
            self.dav_write(field);
            return;
        }
        self.dav.said = None;
        let (server, user, password, kept) = (self.dav.server.clone(), self.dav.user.clone(), self.dav.password.clone(), self.settings.calendar_subscriptions.clone());
        match std::thread::Builder::new().name("settings: CalDAV read".into()).spawn(move || crate::calendar::subscribe::add_server(&server, &user, &password, &kept)) {
            Ok(job) => self.dav.job = Some(job),
            Err(_) => self.dav.said = Some(crate::calendar::subscribe::Why::Unreached),
        }
        self.next_frame = Instant::now();
    }

    /// A CalDAV server's box `field` written in, as it was left, the focus on it.
    fn dav_write(&mut self, field: DavField) {
        let written = self.dav.written(field).to_string();
        self.begin_naming(Named::Dav(field), &written, SUBSCRIPTION_MOST);
        self.focus = Some(Target::DavField(field));
        self.reveal_focus();
    }

    /// The buttons of an account's row, from the right: disconnect, and sign in again where it must be.
    fn account_buttons(&self, key: &str) -> Vec<(&'static str, Target)> {
        let lang = self.lang;
        let mut buttons = vec![(pick(lang, "断开连接", "Disconnect"), Target::Disconnect(key.to_string()))];
        if crate::calendar::account::signs_in_again(key) && self.connecting.job.is_none() {
            buttons.push((pick(lang, "重新登录", "Sign in again"), Target::SignInAgain(key.to_string())));
        }
        buttons
    }

    /// How wide `buttons` are together, set side by side.
    fn buttons_room(&self, buttons: &[(&str, Target)]) -> f32 {
        buttons.iter().map(|(text, _)| self.button_width(text) + 8.0).sum()
    }

    /// An account of `provider`'s signed in to in the default browser, on a thread of its own (see `advance`), unless
    /// one is being signed in to.
    fn connect(&mut self, provider: crate::calendar::oauth::Provider) {
        if self.connecting.job.is_some() {
            return;
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let address = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (cancelled, opened) = (cancel.clone(), address.clone());
        self.connecting = Connecting {
            provider: Some(provider),
            cancel,
            address,
            said: None,
            job: Some(std::thread::spawn(move || crate::calendar::oauth::sign_in(provider, &cancelled, |page| *opened.lock().unwrap() = Some(page)))),
        };
        self.next_frame = Instant::now();
    }

    /// The account `key` disconnected: its calendars no longer shown, its token and what was kept of it let go of
    /// (see `calendar::account`), and what was chosen of its calendars.
    fn disconnect(&mut self, key: &str) {
        let calendars = crate::calendar::account::calendars_of(key);
        self.settings.calendar_accounts.retain(|account| account.key != key);
        self.settings.calendars_hidden.retain(|hidden| !calendars.contains(hidden));
        if self.settings.calendar_home.as_ref().is_some_and(|home| calendars.contains(home)) {
            self.settings.calendar_home = None;
        }
        self.save();
    }

    /// Whether the calendar `key` is one subscribed to (to be taken away).
    fn subscribed(&self, key: &str) -> bool {
        self.settings.calendar_subscriptions.iter().any(|subscription| subscription.key == key)
    }

    /// What the weather's place row says under its name: how the search goes, why the last found nothing, else where the
    /// city chosen lies, or that the place is Windows' (none chosen), and what it found.
    fn weather_said(&self) -> String {
        let lang = self.lang;
        let search = &self.weather_search;
        let typing = self.weather_typed_in(&search.card);
        match (&search.job, search.said, &self.settings.weather_place) {
            (Some(_), _, _) if typing && search.found.is_empty() => pick(lang, "正在搜索", "Searching").to_string(),
            (_, Some(why), _) if typing => why.said(lang == Lang::Zh).to_string(),
            // (Its name in the box beside: where it lies.)
            (_, _, Some(place)) => place.within.split(" · ").next().unwrap_or_default().to_string(),
            // (Where Windows says this PC is, named, where it is.)
            (_, _, None) => match crate::weather::shown().forecast.filter(|forecast| forecast.automatic && !forecast.place.is_empty()) {
                Some(forecast) => format!("{} · {}", pick(lang, "自动定位", "Automatic"), forecast.place),
                None => pick(lang, "自动定位", "Automatic").to_string(),
            },
        }
    }

    /// Whether the weather's city is being written in the card of time module `id`.
    fn weather_typed_in(&self, id: &str) -> bool {
        self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::WeatherPlace) && self.weather_search.card == id
    }

    /// What is listed under the city's box as it is written in, in order: with nothing written there and a city chosen,
    /// where Windows says this PC is, to go back to; else the places found for what is written.
    fn weather_choices(&self) -> Vec<Choice> {
        let Some(renaming) = self.renaming.as_ref().filter(|renaming| renaming.of == Named::WeatherPlace) else { return Vec::new() };
        if renaming.typing.string().trim().is_empty() {
            return if self.settings.weather_place.is_some() { vec![Choice::Automatic] } else { Vec::new() };
        }
        (0..self.weather_search.found.len()).map(Choice::Found).collect()
    }

    /// How a choice under the city's box is known from one list to the next: the place it is, wherever it is listed.
    fn weather_choice_key(&self, choice: Choice) -> String {
        match choice {
            Choice::Automatic => "weather:list:".into(),
            Choice::Found(at) => self.weather_search.found.get(at).map_or("weather:list:".into(), |found| format!("weather:list:{},{}", found.latitude, found.longitude)),
        }
    }

    /// How far the choice at `at` of `choices`, under the city's box, has faded in (0 to 1), at `now`: from nothing as
    /// it comes to be listed, and as it is while it is (another letter written finds most of the same places).
    fn weather_choice_shown(&mut self, choices: &[Choice], at: usize, now: Instant) -> f32 {
        if at == 0 {
            // (Those listed no more let go of.)
            let listed: Vec<String> = choices.iter().map(|choice| self.weather_choice_key(*choice)).collect();
            self.motion.retain(|kept, _| !kept.starts_with("weather:list:") || listed.contains(kept));
        }
        let key = self.weather_choice_key(choices[at]);
        let fade = self.motion.entry(key).or_insert_with(|| {
            let mut fade = Transition::settled(0.0);
            fade.retarget(1.0, FLIP.0, FLIP.1, now);
            fade
        });
        fade.value(now)
    }

    /// The choice at `at` (see `weather_choices`) kept as where the weather is shown for (its city written no more):
    /// automatic, or a place found.
    fn choose_place(&mut self, at: usize) {
        let place = match self.weather_choices().get(at) {
            Some(Choice::Automatic) => None,
            Some(&Choice::Found(found)) => {
                let Some(found) = self.weather_search.found.get(found).cloned() else { return };
                Some(crate::settings::WeatherPlace { name: found.name, within: found.within, latitude: found.latitude, longitude: found.longitude })
            }
            None => return,
        };
        if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::WeatherPlace) {
            self.end_rename(false);
        }
        self.forget_search();
        self.settings.weather_place = place;
        self.save();
        // (The focus, on the place chosen, back on the box it was written in, which is there still.)
        if matches!(self.focus, Some(Target::WeatherFound(_))) {
            self.focus = Some(Target::WeatherField(self.weather_search.card.clone()));
        }
    }

    /// What was written for the city and found for it let go: in the card it was written in still, and a search under
    /// way kept as one (its answer, for what is no longer written, not taken: see `advance`), not to be overlapped.
    fn forget_search(&mut self) {
        let search = std::mem::take(&mut self.weather_search);
        self.weather_search = WeatherSearch { card: search.card, job: search.job, ..Default::default() };
    }

    /// Whether the places found are for what is written for the city now (not for what it was a moment ago).
    fn found_fresh(&self) -> bool {
        self.renaming.as_ref().filter(|renaming| renaming.of == Named::WeatherPlace).is_some_and(|renaming| renaming.typing.string().trim() == self.weather_search.asked)
    }

    /// The weather's rows in the card of time module `id` (the workbench's or the readings'), where it shows the
    /// weather: where it is shown for, and, while a city is written there, the places found for it and whose they are.
    fn weather_rows(&self, id: &str, rows: &mut Vec<Row>) {
        let (list, bare) = match id.strip_prefix(WORKBENCH) {
            Some(bare) => (&self.prefs.workbench, bare),
            None => (&self.prefs.modules, id),
        };
        if bare != "time" || !prefs::shows_in(list, "time", "weather") {
            return;
        }
        rows.push(Row::WeatherPlace(id.to_string()));
        if self.weather_typed_in(id) {
            let choices = self.weather_choices();
            rows.extend((0..choices.len()).map(|at| Row::WeatherFound(id.to_string(), at)));
            if choices.iter().any(|choice| matches!(choice, Choice::Found(_))) {
                rows.push(Row::WeatherCredit(id.to_string()));
            }
        }
    }

    /// The calendar whose address is written read on a thread of its own, to be subscribed to as it is (see
    /// `advance`), unless one is being read (nothing written: written in).
    fn subscribe(&mut self) {
        if self.subscribing.job.is_some() {
            return;
        }
        let written = self.subscribing.written.trim().to_string();
        if written.is_empty() {
            self.subscription_write();
            return;
        }
        self.subscribing.said = None;
        let kept = self.settings.calendar_subscriptions.clone();
        match std::thread::Builder::new().name("settings: calendar address read".into()).spawn(move || crate::calendar::subscribe::add(&written, &kept)) {
            Ok(job) => self.subscribing.job = Some(job),
            Err(_) => self.subscribing.said = Some(crate::calendar::subscribe::Why::Unreached),
        }
        self.next_frame = Instant::now();
    }

    /// The calendar subscribed to `key` taken away (its events no longer shown, nor told of), with what was chosen of it.
    fn unsubscribe(&mut self, key: &str) {
        self.settings.calendar_subscriptions.retain(|subscription| subscription.key != key);
        self.settings.calendars_hidden.retain(|hidden| hidden != key);
        self.save();
    }

    /// Takes `settings`, as they are now, as its own.
    fn take(&mut self, settings: Settings) {
        self.prefs = Prefs::resolve(&settings.view, &crate::app().controller.known_modules());
        self.base = taken(&settings, &self.prefs);
        self.settings = settings;
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Title];
        match (self.page, self.tab) {
            (Page::Layout, _) => rows.extend([
                Row::Library,
                Row::Group(pick(self.lang, "呼出方式", "How it opens")),
                Row::Choice(Field::Push),
                Row::Choice(Field::CloseDelay),
                Row::Choice(Field::Anchor),
                Row::Choice(Field::OverFullscreen),
                Row::Switch(Switch::TearOff),
                Row::Group(pick(self.lang, "快捷键", "Shortcuts")),
                Row::Shortcut(Keys::Panel),
                Row::Shortcut(Keys::Search),
                Row::Shortcut(Keys::Preview),
            ]),
            (Page::Look, _) => {
                rows.extend([Row::Skins, Row::Choice(Field::Theme)]);
                // (Only a skin that shows what is behind it has it to show live.)
                if Skin::named(&self.settings.skin).sees_backdrop() {
                    rows.push(Row::Switch(Switch::Live));
                }
            }
            (Page::Monitor, tab) => {
                rows.push(Row::Tabs);
                self.monitor_rows(&mut rows, tab);
            }
            (Page::Workbench, _) => {
                rows.push(Row::Choice(Field::Columns));
                for entry in &self.prefs.workbench {
                    let id = format!("{WORKBENCH}{}", entry.id);
                    rows.push(Row::Module(id.clone()));
                    if self.opened(&id) > 0.0 && leads_to(&id).is_none() {
                        rows.extend(self.items_here(&id).into_iter().map(|name| Row::Item(id.clone(), name)));
                        rows.extend(self.fields_here(&entry.id).map(|field| Row::ModuleChoice(id.clone(), field)));
                        self.weather_rows(&id, &mut rows);
                    }
                }
                if self.settings.station.recent {
                    self.recent_rows(&mut rows);
                }
            }
            (Page::Ai, _) => {
                // (No columns to choose: the component is one lane, see `view::AI_LANE`.)
                rows.push(Row::Choice(Field::AiForm));
                rows.push(Row::Choice(Field::AiLeft));
                for entry in &self.prefs.ai {
                    rows.push(Row::Module(entry.id.clone()));
                    if self.opened(&entry.id) > 0.0 {
                        rows.extend(self.items_here(&entry.id).into_iter().map(|name| Row::Item(entry.id.clone(), name)));
                        // A provider's keys.
                        let fields = super::view::ai::provider_of(&entry.id).map_or(0, |provider| provider.fields.len());
                        rows.extend((0..fields).map(|field| Row::AiKey(entry.id.clone(), field)));
                    }
                }
            }
            (Page::Music, _) => {
                rows.push(Row::Choice(Field::MusicSource));
                rows.push(Row::Switch(Switch::MusicWhenPlaying));
                // (Only where NetEase is installed.)
                if self.netease.is_some() {
                    rows.push(Row::NetEase);
                }
                rows.push(Row::Group(pick(self.lang, "显示内容", "What it shows")));
                rows.push(Row::Choice(Field::MusicGround));
                // (Its elements as they stand in the widget, top to bottom.)
                let mut elements: Vec<&'static str> = super::prefs::items("lyrics").iter().map(|item| item.name).collect();
                elements.sort_by_key(|name| ["cover", "title", "translation", "spectrum", "controls"].iter().position(|at| at == name));
                rows.extend(elements.into_iter().map(|name| Row::Element("lyrics", name)));
                rows.push(Row::Note(pick(
                    self.lang,
                    "在线查找歌词时，会将歌名发送至网易云音乐、QQ 音乐、酷狗或 LRCLIB。",
                    "To find lyrics online, the track title is sent to NetEase Cloud Music, QQ Music, Kugou or LRCLIB.",
                )));
            }
            (Page::Calendar, _) => self.calendar_rows(&mut rows),
            (Page::Devices, _) => self.device_rows(&mut rows),
            (Page::Phone, _) => self.remote_rows(&mut rows),
            (Page::Nearby, _) => self.nearby_rows(&mut rows),
            // (The organizer draws its page itself: see `paint`.)
            (Page::Disk | Page::History, _) => {}
            (Page::Reports, _) => {
                rows.extend(self.followed.iter().map(|report| Row::Report(report.id.clone())));
                rows.push(Row::Note(pick(
                    self.lang,
                    "近 90 天内从本机发送的诊断信息。Glance 检查更新时会一并获取开发者的回复，有新消息时会提示。",
                    "Diagnostics sent from this PC in the last 90 days. When Glance checks for updates, it also gets the developer's replies and lets you know of anything new.",
                )));
            }
            (Page::General, _) => {
                rows.push(Row::Choice(Field::Language));
                rows.push(Row::Group(pick(self.lang, "系统", "System")));
                rows.extend([Row::Switch(Switch::Startup), Row::Switch(Switch::TrayHidden), Row::Switch(Switch::FileIndex)]);
                rows.push(Row::Group(pick(self.lang, "AI 工具", "AI tools")));
                rows.push(Row::Switch(Switch::Agent));
                if self.settings.agent_interface {
                    rows.push(Row::AgentConfig);
                }
                rows.push(Row::Group(pick(self.lang, "更新", "Updates")));
                if crate::notice::unread().is_some() {
                    rows.push(Row::Notice);
                }
                rows.push(Row::Version);
                if update::available().is_some() {
                    rows.push(Row::Update);
                }
                rows.push(Row::Switch(Switch::Updates));
                rows.push(Row::Group(pick(self.lang, "帮助与反馈", "Help and feedback")));
                rows.push(Row::Guide);
                rows.push(Row::Diagnostics);
                if !self.followed.is_empty() {
                    rows.push(Row::MyReports);
                }
                if self.uninstaller.is_some() {
                    rows.push(Row::Group(pick(self.lang, "卸载与退出", "Uninstall and quit")));
                    rows.push(Row::Uninstall);
                } else {
                    rows.push(Row::Group(pick(self.lang, "退出", "Quit")));
                }
                rows.push(Row::Quit);
            }
        }
        rows
    }

    /// The rows of the monitor's tab `tab`, after the tabs.
    fn monitor_rows(&self, rows: &mut Vec<Row>, tab: Tab) {
        match tab {
            Tab::Shown => {
                rows.push(Row::Choice(Field::Columns));
                let module = |rows: &mut Vec<Row>, id: &str| {
                    rows.push(Row::Module(id.to_string()));
                    // A card's rows, while it is open or still closing.
                    if self.opened(id) > 0.0 {
                        rows.extend(self.items_here(id).into_iter().map(|name| Row::Item(id.to_string(), name)));
                        rows.extend(self.fields_here(id).map(|field| Row::ModuleChoice(id.to_string(), field)));
                        self.weather_rows(id, rows);
                        if id == STORAGE {
                            rows.push(Row::AddFolder);
                            rows.extend(self.settings.storage_folders.iter().cloned().map(Row::Folder));
                        }
                    }
                };
                // (Not a module this machine cannot have: see `offered`.)
                let laptop = crate::laptop::this_machine();
                let shown: Vec<&prefs::ModuleEntry> = {
                    let seen = crate::app().controller.seen.lock().unwrap();
                    self.prefs.modules.iter().filter(|entry| entry.id != "lyrics" && offered(&entry.id, &seen, laptop)).collect()
                };
                let (folded, listed): (Vec<&prefs::ModuleEntry>, Vec<&prefs::ModuleEntry>) = shown.into_iter().partition(|entry| self.folded(&entry.id));
                for entry in listed {
                    module(rows, &entry.id);
                }
                if !folded.is_empty() {
                    rows.push(Row::More(folded.len()));
                    if self.more_open {
                        for entry in folded {
                            module(rows, &entry.id);
                        }
                    }
                }
            }
            Tab::Overlay => {
                rows.extend([Row::Choice(Field::OverlayShow), Row::Choice(Field::OverlayLayout)]);
                // Rows only for a strip.
                if self.settings.overlay.layout == Layout::Strip {
                    rows.push(Row::Choice(Field::OverlayRows));
                }
                rows.extend([Row::Slider(Field::OverlaySize), Row::Slider(Field::OverlayClear), Row::Switch(Switch::OverlayOutline)]);
                // What it shows, group by group, as the panel's modules are.
                // (A battery's only on a machine that has shown one, the drives' only where one has told its
                // temperature.)
                let (battery, drives) = {
                    let seen = crate::app().controller.seen.lock().unwrap();
                    (seen.battery, !seen.drives.is_empty())
                };
                for entry in self.settings.overlay.groups.iter().filter(|entry| (battery || entry.id != "battery") && (drives || entry.id != "drives")) {
                    let id = format!("{OVERLAY}{}", entry.id);
                    rows.push(Row::Module(id.clone()));
                    if self.opened(&id) > 0.0 {
                        rows.extend(self.items_here(&id).into_iter().map(|name| Row::Item(id.clone(), name)));
                    }
                }
            }
            Tab::Data => {
                if !crate::source::stopped().is_empty() {
                    rows.push(Row::Switch(Switch::Hardware));
                }
                rows.extend([Row::Choice(Field::Interval), Row::Choice(Field::Span), Row::Choice(Field::TempAlert), Row::Switch(Switch::HeatAlert)]);
            }
        }
    }

    /// Recent files' rows, while it is on: what it lists from (see `Field::RecentScope`), and by drive, each drive it
    /// reads (listed or left out), else the folders chosen and the row that adds more; then the folders not listed,
    /// while there are any.
    fn recent_rows(&self, rows: &mut Vec<Row>) {
        rows.push(Row::Group(pick(self.lang, "最近文件", "Recent files")));
        rows.push(Row::Choice(Field::RecentScope));
        if self.settings.recent_only {
            rows.extend(self.settings.recent_folders.iter().cloned().map(Row::RecentFolder));
            rows.push(Row::AddRecentFolder);
        } else {
            rows.extend(drives_offered(&self.drives, &self.settings.recent_hidden_drives).into_iter().map(|drive| Row::Drive(drive.volume)));
        }
        if !self.settings.recent_hidden.is_empty() {
            rows.push(Row::Choice(Field::StationHidden));
        }
    }

    /// A drive's row (see `Row::Drive`): its name ("Data (D:)", Windows' name for a drive with no label), whether it is
    /// away, and whether its files are listed.
    fn drive_row(&self, volume: &str) -> (String, Option<&'static str>, bool) {
        let drive = drives_offered(&self.drives, &self.settings.recent_hidden_drives).into_iter().find(|drive| drive.volume == volume);
        let (letter, label) = drive.map_or((' ', String::new()), |drive| (drive.letter, drive.label));
        let label = if label.is_empty() { pick(self.lang, "本地磁盘", "Local Disk").to_string() } else { label };
        let away = !self.drives.iter().any(|drive| drive.volume == volume);
        let listed = !self.settings.recent_hidden_drives.iter().any(|hidden| hidden.volume == volume);
        (format!("{label} ({letter}:)"), away.then(|| pick(self.lang, "未连接", "Not connected")), listed)
    }

    /// Windows' chooser opened, for folders, what is chosen there taken as it closes (see `tick`).
    fn choose_folders(&mut self, of: ChoosingFor) {
        let (hwnd, lang) = (self.hwnd.0 as isize, self.lang);
        let choosing = std::thread::spawn(move || unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            super::beside::choose(HWND(hwnd as *mut _), super::beside::Kinds::Folders, lang)
        });
        self.choosing_folders = Some((of, choosing));
    }

    /// Whether a folder may be added to those the storage component tells the sizes of: it on, room left, none being
    /// chosen.
    fn may_add_folder(&self) -> bool {
        self.module_on(STORAGE) && self.choosing_folders.is_none() && self.settings.storage_folders.len() < crate::folders::MOST
    }

    /// `chosen` (in Windows' chooser) added to the folders the storage component tells the sizes of.
    fn add_folders(&mut self, chosen: Vec<std::path::PathBuf>) {
        if chosen.is_empty() {
            return;
        }
        // (Their sizes come from search's index: made now, where it is not yet.)
        crate::search::asked();
        crate::folders::put(&mut self.settings.storage_folders, chosen.into_iter().map(|path| path.display().to_string()).collect());
        self.save();
    }

    /// `chosen` (in Windows' chooser) added to the folders Recent files lists only, those not among them already.
    fn add_recent_folders(&mut self, chosen: Vec<std::path::PathBuf>) {
        let mut added = false;
        for folder in chosen {
            if !self.settings.recent_folders.contains(&folder) {
                self.settings.recent_folders.push(folder);
                added = true;
            }
        }
        if added {
            self.save();
        }
    }

    /// The phone remote's rows: remote control allowed or not, what it sets of this PC, and how many phones and PCs
    /// are paired, with the way to the devices' page (where they are added and unpaired).
    fn remote_rows(&self, rows: &mut Vec<Row>) {
        rows.push(Row::Switch(Switch::Remote));
        if self.remote {
            rows.extend(remote_switches(self.remote_lights, self.laptop).into_iter().map(Row::Switch));
            rows.push(Row::Manage(Managed::Paired));
        }
    }

    /// Nearby transfer's rows: on or off; where other devices reach this PC, what of devices not trusted, the edge's
    /// notice and where what comes is kept (dimmed while it is off); and how many devices are trusted, with the way to
    /// the devices' page.
    fn nearby_rows(&self, rows: &mut Vec<Row>) {
        rows.push(Row::Switch(Switch::Nearby));
        if !self.remote_there {
            return;
        }
        rows.extend([Row::Addresses, Row::Choice(Field::NearbyOthers), Row::Switch(Switch::NearbyNotice), Row::NearbyFolder, Row::Manage(Managed::Trusted)]);
    }

    /// The devices' page's rows: this PC's name; the devices paired, the phones then the PCs (one opened, its switches and
    /// its unpairing in its card); the devices trusted that are no paired phone's, and those added by their addresses,
    /// where there are any; the devices found nearby that this PC does not know. (A phone is added on the page's stage: see `paint_adding`.) With no helper beside this
    /// Glance, only why.
    fn device_rows(&self, rows: &mut Vec<Row>) {
        let lang = self.lang;
        if !self.remote_there {
            rows.push(Row::Note(pick(lang, "此版本的 Glance 未包含手机遥控与附近传输程序", "This version of Glance doesn't include Phone remote and Nearby sharing")));
            return;
        }
        rows.push(Row::PcName);
        rows.push(Row::Group(pick(lang, "已配对的设备", "Paired devices")));
        if self.phones.is_empty() && self.paired_pcs().is_empty() {
            rows.push(Row::Note(pick(lang, "没有配对的设备", "No paired devices")));
        }
        for phone in &self.phones {
            rows.push(Row::Device(Known::Phone(phone.id.clone())));
            // (In its card while it opens, is open or closes, as a module's items are.)
            if self.opened(&phone_card(&phone.id)) > 0.0 {
                rows.push(Row::PhoneMay(phone.id.clone(), crate::phone::May::Control));
                rows.push(Row::PhoneMay(phone.id.clone(), crate::phone::May::Files));
                rows.push(Row::Unpair(phone.id.clone()));
            }
        }
        for pc in self.paired_pcs() {
            rows.push(Row::Device(Known::Pc(pc.fingerprint.clone())));
            if self.opened(&pc_card(&pc.fingerprint)) > 0.0 {
                rows.push(Row::PcMay(pc.fingerprint.clone(), PcMay::View));
                rows.push(Row::PcMay(pc.fingerprint.clone(), PcMay::Control));
                rows.push(Row::PcMay(pc.fingerprint.clone(), PcMay::Files));
                rows.push(Row::PcRemove(pc.fingerprint.clone()));
            }
        }
        let trusted: Vec<Row> = self.known().into_iter().filter(|known| matches!(known, Known::Trusted(_))).map(Row::Device).collect();
        if !trusted.is_empty() {
            rows.push(Row::Group(pick(lang, "已信任的设备", "Trusted devices")));
            rows.extend(trusted);
        }
        let added: Vec<Row> = self.nearby.iter().flat_map(|nearby| nearby.added.iter()).filter(|added| self.paired_pc(&added.fingerprint).is_none()).map(|added| Row::Device(Known::Added(added.fingerprint.clone()))).collect();
        if !added.is_empty() {
            rows.push(Row::Group(pick(lang, "按地址添加的设备", "Devices added by address")));
            rows.extend(added);
        }
        rows.push(Row::Group(pick(lang, "附近发现的设备", "Nearby devices")));
        if self.found.is_empty() {
            rows.push(Row::Note(pick(lang, "附近没有发现其他设备", "No other devices found nearby")));
        }
        rows.extend(self.found.iter().map(|device| Row::Found(device.fingerprint.clone())));
    }

    /// The devices this PC knows, in the order they are listed: the phones paired, the PCs paired, then the devices
    /// trusted that are no paired phone's nor PC's.
    fn known(&self) -> Vec<Known> {
        let phones = self.phones.iter().map(|phone| Known::Phone(phone.id.clone()));
        let pcs = self.paired_pcs().iter().map(|pc| Known::Pc(pc.fingerprint.clone()));
        let trusted = self.nearby.iter().flat_map(|nearby| nearby.trusted.iter()).filter(|trusted| trusted.phone.is_none() && self.paired_pc(&trusted.fingerprint).is_none()).map(|trusted| Known::Trusted(trusted.fingerprint.clone()));
        phones.chain(pcs).chain(trusted).collect()
    }

    /// The PCs paired, as the helper last said them, in the order they were paired.
    fn paired_pcs(&self) -> &[crate::pcs::Paired] {
        self.nearby.as_ref().map_or(&[], |nearby| &nearby.paired)
    }

    /// The PC paired of that fingerprint.
    fn paired_pc(&self, fingerprint: &str) -> Option<&crate::pcs::Paired> {
        self.paired_pcs().iter().find(|pc| pc.fingerprint.eq_ignore_ascii_case(fingerprint))
    }

    /// Whether the device of that fingerprint, found nearby, can be paired (a Glance PC: see `pcs`).
    fn pairs(&self, fingerprint: &str) -> bool {
        self.pairable.iter().any(|pairable| pairable.eq_ignore_ascii_case(fingerprint))
    }

    /// What a paired PC's switch for `may` is called, and what it says.
    fn pc_may_words(&self, may: PcMay) -> (&'static str, &'static str) {
        let lang = self.lang;
        match may {
            PcMay::View => (
                pick(lang, "可以查看本机", "Can view this PC"),
                pick(lang, "它可以查看本机的监控读数和历史记录、搜索和取回文件、查看磁盘", "It can view this PC's readings and history, search and fetch its files and look at its drives"),
            ),
            PcMay::Control => (pick(lang, "控制本机", "Control this PC"), pick(lang, "关闭后，该设备仅能查看", "When off, this device can only view")),
            PcMay::Files => (pick(lang, "直接接收文件", "Accept files automatically"), pick(lang, "关闭后，这台电脑发来的文件每次询问", "When off, you are asked each time this PC sends files")),
        }
    }

    /// The phone paired of that id, as the phones were last read.
    fn phone_of(&self, id: &str) -> Option<&crate::phone::Phone> {
        self.phones.iter().find(|phone| phone.id == id)
    }

    /// What a paired phone's switch for `may` is called, and what it says.
    fn phone_may_words(&self, may: crate::phone::May) -> (&'static str, &'static str) {
        let lang = self.lang;
        match may {
            crate::phone::May::Control => (pick(lang, "控制本机", "Control this PC"), pick(lang, "关闭后，该设备仅能查看", "When off, this device can only view")),
            crate::phone::May::Files => (pick(lang, "直接接收文件", "Accept files automatically"), pick(lang, "关闭后，该手机发来的文件每次询问", "When off, you are asked each time this phone sends files")),
        }
    }

    /// The icon a device this PC knows is drawn by (where a module's grip is).
    fn device_icon(&self, known: &Known) -> Icon {
        match known {
            Known::Phone(_) => Icon::Smartphone,
            Known::Pc(_) => Icon::Monitor,
            Known::Trusted(fingerprint) => Icon::of_device(self.trusted(fingerprint).and_then(|trusted| trusted.kind.as_deref())),
            Known::Added(fingerprint) => Icon::of_device(self.added(fingerprint).and_then(|added| added.kind.as_deref())),
        }
    }

    /// The device found nearby of that fingerprint, as it was last found.
    fn found_device(&self, fingerprint: &str) -> Option<&crate::nearby::Device> {
        self.found.iter().find(|device| device.fingerprint == fingerprint)
    }

    /// Shows the monitor's tab `tab`, from its top.
    fn turn_tab(&mut self, tab: Tab) {
        if tab != self.tab {
            // (What the tab left shows goes, then this one's comes in, as a page does: under the tabs alone, which stay.)
            let now = Instant::now();
            let was = self.page_swap.take();
            let going_still = was.as_ref().is_some_and(|was| was.under && matches!(was.swap.at(now), Some(crate::ui::motion::Swapping::Out { .. })));
            let swap = crate::ui::motion::Swap::after(was.as_ref().map(|was| &was.swap), self.page, self.page, now);
            self.page_swap = Some(match was.filter(|_| going_still) {
                Some(was) => PageSwap { swap, ..was },
                None => PageSwap { swap, left: self.as_left(), kept: None, under: true },
            });
            self.turned = Turn::Rise;
            self.listed.forget();
            self.tab = tab;
            self.scroll = 0.0;
            self.scroll_target = 0.0;
            self.drag = None;
            self.raise_more();
        }
        self.next_frame = Instant::now();
    }

    /// The page shown as it is now, to be drawn going (see `PageSwap`).
    fn as_left(&self) -> Left {
        Left { page: self.page, tab: self.tab, scroll: self.scroll, raised: self.raised.clone(), more_open: self.more_open }
    }

    /// Shows page `page`, from its top.
    /// The page `to` turned to: the overlay's, the workbench's, or that of the reports sent (as they are now).
    fn turn_as_asked(&mut self, to: To) {
        match to {
            To::Overlay => {
                OVERLAY_OWED.store(false, Ordering::Release);
                self.tab = Tab::Overlay;
                self.turn_to(Page::Monitor);
            }
            To::Workbench => {
                WORKBENCH_OWED.store(false, Ordering::Release);
                self.turn_to(Page::Workbench);
            }
            To::Reports => {
                self.followed = crate::reports::list();
                self.turn_to(Page::Reports);
            }
            To::Guide => self.begin_guide(),
            // The notice there, if there is one, marked: what the notification was of.
            To::Updates => {
                self.turn_to(Page::General);
                let mut flash = Transition::settled(1.0);
                flash.retarget(0.0, FLASH.0, FLASH.1, Instant::now());
                self.motion.insert("flash:notice".into(), flash);
            }
            To::Send => {
                let paths = std::mem::take(&mut *TO_SEND.lock().unwrap());
                self.send.add_paths(paths);
                self.turn_to(Page::Nearby);
            }
            To::Disk => self.turn_to(Page::Disk),
            To::Devices => self.turn_to(Page::Devices),
            To::Calendar => self.turn_to(Page::Calendar),
            To::History => {
                self.turn_to(Page::History);
                if let (Some(history), Some(stopped)) = (self.history.as_mut(), crate::history::stopped()) {
                    history.look_before(stopped.last.at);
                }
            }
            // The provider's card opened, its first key not set (else its first) being written and marked a moment.
            To::AiKey => {
                let Some(id) = AI_KEY_ASKED.lock().unwrap().take() else { return };
                self.turn_to(Page::Ai);
                // (Where they are now: one may have been given since the page was turned to.)
                self.ai_keys = ai_keys_kept();
                self.set_open(&id, true, true);
                let fields = super::view::ai::provider_of(&id).map_or(0, |provider| provider.fields.len());
                let field = (0..fields).find(|field| self.ai_key(&id, *field).is_some_and(|(_, kept)| kept == crate::ai::keys::Kept::None)).unwrap_or(0);
                self.focus = Some(Target::AiKey(id.clone(), field));
                self.reveal_focus();
                let mut flash = Transition::settled(1.0);
                flash.retarget(0.0, FLASH.0, FLASH.1, Instant::now());
                self.motion.insert(format!("flash:key:{id}"), flash);
                self.begin_key(id, field);
            }
        }
    }

    fn turn_to(&mut self, page: Page) {
        if page != self.page {
            self.put_words_by();
            self.close_adder();
            // (The page left goes, then the page turned to comes in, as Windows' Settings bring a page: see `PageSwap`.
            // Turned again before the one left has gone, that one goes on going. Before the one turned to has come, it
            // goes from as clear as it came.)
            let now = Instant::now();
            let was = self.page_swap.take();
            let going_still = was.as_ref().is_some_and(|was| !was.under && matches!(was.swap.at(now), Some(crate::ui::motion::Swapping::Out { .. })));
            let swap = crate::ui::motion::Swap::after(was.as_ref().map(|was| &was.swap), self.page, page, now);
            self.page_swap = Some(match was.filter(|_| going_still) {
                Some(was) => PageSwap { swap, ..was },
                None => PageSwap { swap, left: self.as_left(), kept: None, under: false },
            });
            self.turned = Turn::to(page, self.page);
            self.listed.forget();
            self.send.listed.forget();
            self.labels.clear();
            self.page = page;
            if page == Page::Calendar {
                self.open_accounts();
            }
            AI_PAGE.store(matches!(page, Page::Ai | Page::Layout), Ordering::Relaxed);
            crate::ai::look_now();
            if page == Page::Ai {
                self.claude_limits = crate::ai::statusline::standing();
                self.ai_keys = ai_keys_kept();
            }
            self.scroll = 0.0;
            self.scroll_target = 0.0;
            self.drag = None;
            self.raise_more();
        }
        // The organizer made as its page is first shown (kept while the window is: what is gathered stays), and turned
        // to what it was asked to show, else as it was left.
        if page == Page::Disk {
            let asked = crate::ui::disk::take_asked().unwrap_or_default();
            let (hwnd, dark, lang) = (self.hwnd, self.dark, self.lang);
            self.disk.get_or_insert_with(|| crate::ui::disk::Organizer::new(hwnd, dark, lang)).turn(&asked);
        }
        // The history made as its page is first shown, and read afresh each time it is.
        if page == Page::History {
            let (hwnd, dark, lang) = (self.hwnd, self.dark, self.lang);
            match self.history.as_mut() {
                Some(history) => history.opened(),
                None => self.history = Some(crate::ui::history::Viewer::new(hwnd, dark, lang, &self.settings.history_lines)),
            }
        }
        self.next_frame = Instant::now();
    }

    /// The modules of `MORE` listed with the rest from here on: those on; the
    /// fold closed.
    fn raise_more(&mut self) {
        self.raised = self.prefs.modules.iter().filter(|entry| MORE.contains(&entry.id.as_str()) && entry.on).map(|entry| entry.id.clone()).collect();
        self.more_open = false;
    }

    /// Whether module `id` is listed in the fold rather than with the rest.
    fn folded(&self, id: &str) -> bool {
        MORE.contains(&id) && !self.raised.contains(id)
    }

    /// Each row with its top and height, from the top of the list (DIPs).
    fn layout(&self) -> Vec<(Row, f32, f32)> {
        self.laid_out().into_iter().map(|(row, top, height, _)| (row, top, height)).collect()
    }

    /// The page's rows as they are listed (see `rows`), with those going (see `listed`) after the row each came after.
    fn listed_rows(&self) -> Vec<Row> {
        let mut rows = self.rows();
        if !self.listed.going() {
            return rows;
        }
        let mut keys: Vec<String> = rows.iter().map(row_key).collect();
        let roster: Vec<(&String, bool)> = self.listed.rows().collect();
        for (n, (key, there)) in roster.iter().enumerate() {
            if *there {
                continue;
            }
            let at = roster[..n].iter().rev().find_map(|(before, _)| keys.iter().position(|listed| listed == *before)).map_or(0, |at| at + 1);
            keys.insert(at, (*key).clone());
            rows.insert(at, Row::Gone((*key).clone()));
        }
        rows
    }

    /// What `row` takes as it is listed: whether it comes and goes at once (see `motion::Roster`). Those of a list come
    /// and go as rows do (the folders, drives, devices, calendars and reports listed, the words said where a list is
    /// empty, the names of groups that come with their rows), and so do those in a card while it is open (a card taken
    /// away with them), and so do those a switch or a choice brings (the rest making room for them). One in a card
    /// opening or closing comes and goes with it, and what a page always has is as it is (another page's rows, another
    /// tab's, come with it: see `PageSwap`).
    fn row_quiet(&self, row: &Row) -> bool {
        if let Some((card, false)) = row.card() {
            return self.opened(&card) < 1.0;
        }
        matches!(row, Row::Title | Row::Tabs | Row::Skins | Row::Library)
    }

    /// Each row with its top and height, from the top of the list (DIPs), and the room it would take whole (above it,
    /// and its own): a row coming or going takes as much of it as it has made (see `listed`).
    fn laid_out(&self) -> Vec<(Row, f32, f32, (f32, f32))> {
        let mut y = PAD_TOP;
        let mut after_heading = false;
        let mut placed = Vec::new();
        // The card whose rows are being placed: its module, where its rows
        // start, and how open it is. Its rows keep their places inside it;
        // what follows it moves up by the part of them still hidden.
        let mut card: Option<(String, f32, f32)> = None;
        let moving = !self.listed.whole();
        for row in self.listed_rows() {
            let inside = row.card().filter(|(_, head)| !head).map(|(id, _)| id);
            if card.as_ref().is_some_and(|(id, ..)| Some(id) != inside.as_ref()) {
                let (_, start, open) = card.take().unwrap();
                y -= (1.0 - open) * (y - start);
            }
            if let Some(id) = inside.filter(|_| card.is_none()) {
                card = Some((id.clone(), y, self.opened(&id)));
            }
            // A heading's space above it takes in the title's below; the
            // first row of a group sits 8 under its heading, the rest 4 apart.
            let (before, height) = match &row {
                Row::Gone(key) => self.row_sizes.get(key).map_or((0.0, 0.0), |size| (size.before, size.height)),
                Row::Title => (0.0, TITLE),
                Row::Tabs => (0.0, TABS_ROW),
                Row::Note(words) => (12.0, self.gfx.wrapped_height(words, Font::new(Family::Segoe, HINT, 400.0), self.cards() - 8.0) + 8.0),
                Row::Slider(_) => (if after_heading { 8.0 } else { ROW_GAP }, ROW),
                Row::Skins => (if after_heading { 8.0 } else { ROW_GAP }, SKINS_ROW),
                Row::Library => (if after_heading { 8.0 } else { ROW_GAP }, self.library_height()),
                // A choice with a word on it: the word above, the choices on
                // a line of their own.
                // (In a list: its word beside its button.)
                Row::Choice(field) if Self::in_menu(*field) => (if after_heading { 8.0 } else { ROW_GAP }, self.words_height(&row).max(ROW)),
                Row::Choice(field) if self.choice_hint(*field).is_some() => {
                    let options = self.choices(*field).1;
                    let words = self.words_height(&row).max(ROW);
                    let lines = self.choice_lines(&options, self.choices_room()).len() as f32;
                    (if after_heading { 8.0 } else { ROW_GAP }, if self.stacked(&options) { words + CHOICE_LINE * lines } else { words })
                }
                // Inside its module's card, right under the row above.
                // (With a word under its name, as tall as a card's row with one: as much room above and below them.)
                Row::Item(..) => {
                    let words = self.words_height(&row);
                    (0.0, if words > 0.0 { words.max(ROW) } else { ITEM_ROW })
                }
                // (In its module's card, as its items are.)
                Row::WeatherPlace(_) => (0.0, ROW),
                Row::WeatherFound(..) => (0.0, ITEM_ROW),
                Row::WeatherCredit(_) => (0.0, WEATHER_CREDIT),
                // (In its module's card, as its items are.)
                // (Its box on its name's line, its words across the row under them: see `paint_list`.)
                Row::AiKey(id, field) => (0.0, self.words_height(&row) + KEY_TALLER + if self.offers_key_page(id, *field) { 2.0 * KEY_PAGE_GAP } else { 0.0 }),
                // Its choices under its name where they do not fit beside it, and under its word where it has one.
                Row::ModuleChoice(_, field) if Self::in_menu(*field) => (0.0, self.words_height(&row).max(ITEM_ROW)),
                Row::ModuleChoice(_, field) if self.choice_hint(*field).is_some() => {
                    let lines = self.choice_lines(&self.choices(*field).1, self.module_choices_room()).len() as f32;
                    (0.0, self.words_height(&row).max(ROW) + CHOICE_LINE * lines)
                }
                Row::ModuleChoice(_, field) => {
                    let (name, options, _) = self.choices(*field);
                    let room = self.module_choices_room();
                    let under = if self.beside_name(name, &options, room) { 0.0 } else { CHOICE_LINE * self.choice_lines(&options, room).len() as f32 };
                    (0.0, ITEM_ROW + under)
                }
                Row::Choice(field) if self.choice_hint(*field).is_none() && !self.beside_name(self.choices(*field).0, &self.choices(*field).1, self.choices_room()) => {
                    let lines = self.choice_lines(&self.choices(*field).1, self.choices_room()).len() as f32;
                    (if after_heading { 8.0 } else { ROW_GAP }, ROW + CHOICE_LINE * lines)
                }
                Row::Group(_) => (20.0, GROUP),
                // Its name and its words, then a line for each address (or for why there is none).
                Row::Addresses => {
                    let lines = self.my_addresses().map_or(1, |addresses| addresses.len().max(1));
                    (if after_heading { 8.0 } else { ROW_GAP }, self.words_height(&row).max(ROW) + lines as f32 * ADDRESS_LINE)
                }
                // (Inside its account's card, right under the row above, as a module's items are.)
                Row::AccountCalendar(..) => {
                    let words = self.words_height(&row);
                    (0.0, if words > 0.0 { words.max(ROW) } else { ITEM_ROW })
                }
                // (Inside the card of the phone above them, right under its row, as a module's items are.)
                Row::PhoneMay(..) | Row::Unpair(_) | Row::PcMay(..) | Row::PcRemove(_) | Row::AddFolder | Row::Folder(_) => (0.0, self.words_height(&row).max(ROW)),
                _ => (if after_heading { 8.0 } else { ROW_GAP }, self.words_height(&row).max(ROW)),
            };
            let room = if moving { self.listed.room(&row_key(&row)) } else { 1.0 };
            y += before * room;
            after_heading = matches!(row, Row::Title);
            placed.push((row, y, height * room, (before, height)));
            y += height * room;
        }
        if let Some((_, start, open)) = card {
            y -= (1.0 - open) * (y - start);
        }
        let _ = y;
        placed
    }

    /// The preview shows the screen named `screen`: its desktop, at its
    /// size.
    fn show_screen(&mut self, screen: &str) {
        let Some(m) = self.screens.iter().find(|known| known.id == screen).map(|known| known.monitor) else { return };
        let Some(contact) = crate::mouse::monitor_at(POINT { x: (m.left + m.right) / 2, y: (m.top + m.bottom) / 2 }) else { return };
        let work = contact.work;
        let size = (((work.right - work.left) as f32 / contact.scale).round(), ((work.bottom - work.top) as f32 / contact.scale).round());
        // Shown already, and as it is now (its size, scale and place the same).
        let is = |stage: &Stage| stage.screen.as_deref() == Some(screen) && stage.work == work && stage.size == size;
        if is(&self.stage) {
            return;
        }
        // Shown before, as it is now: taken as it was kept; else read from the wallpaper on another thread (shown
        // without it meanwhile: see `take_in`).
        let next = match self.kept_stages.iter().position(is) {
            Some(at) => self.kept_stages.swap_remove(at),
            None => Stage::new(size, Some(screen.to_string()), work, None),
        };
        let before = std::mem::replace(&mut self.stage, next);
        // One kept for each screen, as it last was.
        if let Some(of) = before.screen.clone() {
            self.kept_stages.retain(|kept| kept.screen.as_deref() != Some(of.as_str()));
            self.kept_stages.push(before);
        }
        let known: Vec<&str> = self.screens.iter().map(|known| known.id.as_str()).collect();
        self.kept_stages.retain(|kept| kept.screen.as_deref().is_some_and(|id| known.contains(&id)));
    }

    /// Tells the phone remote's helper `ask` (what to do), then asks how the remote is, on another thread (see
    /// `remote_asked`); one at a time, a press meanwhile not taken.
    fn ask_remote(&mut self, ask: impl FnOnce() + Send + 'static) {
        if self.remote_asked.as_ref().is_some_and(|asked| !asked.is_finished()) {
            return;
        }
        self.remote_asked = Some(std::thread::spawn(move || {
            ask();
            RemoteAnswer { lights: crate::phone::lights(), raised: crate::phone::lights_raised(), screens: crate::phone::screens_kept(), phones: crate::phone::phones() }
        }));
        self.next_frame = Instant::now();
    }

    /// Tells nearby transfer's helper `words` (see `phone::nearby`; none, it is only asked how it is), after all it was
    /// told before, on a thread of its own (each answer of its is a program started and waited for): what it says
    /// then is taken in `tick`. A new name of this PC's is said to the devices nearby once it is kept.
    fn ask_nearby(&mut self, words: Vec<String>) {
        if !self.remote_there {
            return;
        }
        let link = self.nearby_link.get_or_insert_with(|| {
            let (ask, asked) = std::sync::mpsc::channel::<Vec<String>>();
            let (answer, answered) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for words in asked {
                    let said = crate::phone::nearby(&words.iter().map(String::as_str).collect::<Vec<_>>());
                    if words.first().is_some_and(|word| word == "name" || word == "drop") {
                        crate::nearby::announce();
                    }
                    if answer.send(said).is_err() {
                        break;
                    }
                }
            });
            (ask, answered)
        });
        if link.0.send(words).is_ok() {
            self.nearby_waiting += 1;
        }
        self.next_frame = Instant::now();
    }

    /// The list of where what devices nearby send goes, under its button: the station, or a folder (chosen in Windows'
    /// chooser), the one it goes to now marked. (One at a time: up, or the chooser up, nothing more.)
    fn open_kept_menu(&mut self) {
        if self.menu.is_some() || self.choosing_kept.is_some() {
            return;
        }
        let Some(rect) = self.targets.iter().find(|(_, target)| *target == Target::KeptIn).map(|(rect, _)| *rect) else { return };
        let lang = self.lang;
        let folder = self.settings.nearby_folder.is_some();
        let items = vec![
            super::menu::Item::new(pick(lang, "中转站", "Station"), Some(super::menu::Mark::Icon(Icon::Inbox)), !folder, false),
            super::menu::Item::new(pick(lang, "选择文件夹…", "Choose a folder…"), Some(super::menu::Mark::Icon(Icon::Folder)), folder, false),
        ];
        let look = super::menu::Look { skin: None, dark: self.dark, frost: 1.0, zoom: 1.0 };
        self.menu = super::menu::Menu::open_picker(items, look, self.on_screen(rect), Some(self.button_words_at()), false);
        self.menu_of = MenuOf::KeptIn;
    }

    /// Whether `field` offers its choices in a menu under a button saying the one chosen, not side by side: too many or
    /// too long for a row (the hour all-day to-dos are told at, the music's sources, the web search's engines, the
    /// ping's targets, how long before a to-do with a time).
    fn in_menu(field: Field) -> bool {
        matches!(field, Field::TodoDayAt | Field::TodoLead | Field::EventLead | Field::CalendarHome | Field::MusicSource | Field::WebSearch | Field::PingTarget)
    }

    /// How wide `field`'s button is at the widest (saying the longest of `options`): the room its row keeps for it.
    fn menu_button_width(&self, options: &[String]) -> f32 {
        let font = Font::new(Family::Segoe, 14.0, 400.0);
        options.iter().map(|option| self.gfx.measure(option, font)).fold(0.0, f32::max) + 32.0 + MENU_CHEVRON
    }

    /// The list of `field`'s choices (see `in_menu`) under its button, the one chosen marked. (One at a time, as the
    /// other list.)
    fn open_choice_menu(&mut self, field: Field) {
        if self.menu.is_some() || self.choosing_kept.is_some() {
            return;
        }
        let Some(rect) = self.targets.iter().find(|(_, target)| *target == Target::ChoiceMenu(field)).map(|(rect, _)| *rect) else { return };
        let look = super::menu::Look { skin: None, dark: self.dark, frost: 1.0, zoom: 1.0 };
        self.menu = super::menu::Menu::open_picker(self.choice_menu(field), look, self.on_screen(rect), Some(self.button_words_at()), false);
        self.menu_of = MenuOf::Choice(field);
    }

    /// The menu a page that draws itself asks for, put up (see `controls::MenuAsked`). (One at a time, as the others.)
    fn open_page_menu(&mut self) {
        if self.menu.is_some() || self.choosing_kept.is_some() {
            return;
        }
        let asked = match self.page {
            Page::Disk => self.disk.as_mut().and_then(|disk| disk.take_menu()),
            Page::History => self.history.as_mut().and_then(|history| history.take_menu()),
            _ => None,
        };
        let Some(asked) = asked else { return };
        let look = super::menu::Look { skin: None, dark: self.dark, frost: 1.0, zoom: 1.0 };
        let from = self.on_screen(asked.from);
        self.menu = if asked.button {
            super::menu::Menu::open_picker(asked.items, look, from, None, false)
        } else {
            super::menu::Menu::open_at(asked.items, look, POINT { x: from.left, y: from.bottom }, false, false)
        };
        self.menu_of = MenuOf::Drawn(self.page);
        // (Not to be put up: nothing chosen.)
        if self.menu.is_none() {
            self.menu_chosen(self.menu_of, None);
        }
    }

    /// Where a button's words begin from its left (physical px): its list opens with its own there (see `button`).
    fn button_words_at(&self) -> i32 {
        (BUTTON_PAD * self.scale).round() as i32
    }

    /// Where `rect` (the window's DIPs) is on the screen (physical px).
    fn on_screen(&self, rect: Rect) -> RECT {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let mut corner = windows::Win32::Foundation::POINT::default();
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut corner);
        }
        RECT { left: corner.x + px(rect.x), top: corner.y + px(rect.y), right: corner.x + px(rect.x + rect.w), bottom: corner.y + px(rect.y + rect.h) }
    }

    /// The items of `field`'s menu: each of its choices, the one chosen ticked.
    fn choice_menu(&self, field: Field) -> Vec<super::menu::Item<'static>> {
        let (_, options, chosen) = self.choices(field);
        options.into_iter().enumerate().map(|(at, option)| super::menu::Item::new(option, None, chosen == Some(at), false)).collect()
    }

    /// What `field`'s button says: the choice made, or what is kept where it is none of them (a file written by hand).
    fn choice_shown(&self, field: Field) -> String {
        let (_, options, chosen) = self.choices(field);
        match (chosen, field) {
            (Some(at), _) => options[at].clone(),
            (None, Field::TodoDayAt) => self.settings.todo_day_at.clone(),
            (None, _) => String::new(),
        }
    }

    /// A message for the menu up, if it is its own: taken (a choice made in it, done).
    fn menu_message(&mut self, msg: &MSG) -> bool {
        let Some(menu) = &mut self.menu else { return false };
        if !menu.owns(msg.hwnd) {
            return false;
        }
        match menu.handle(msg) {
            super::menu::Handled::Not => false,
            super::menu::Handled::Taken => true,
            super::menu::Handled::Done(choice) => {
                self.end_menu(choice);
                true
            }
        }
    }

    /// The menu left by something else coming to the front: gone.
    fn menu_left(&mut self) {
        if self.menu.as_ref().is_some_and(|menu| menu.left()) {
            self.end_menu(None);
        }
    }

    /// The menu gone, and what was chosen in it done: the station, or Windows' chooser of a folder (on a thread of its
    /// own, a single-threaded apartment as the shell wants), what it chooses taken in `tick`.
    fn end_menu(&mut self, choice: Option<usize>) {
        let Some(menu) = self.menu.take() else { return };
        menu.close();
        self.menu_chosen(self.menu_of, choice);
        self.next_frame = Instant::now();
    }

    /// What was chosen (none: nothing) in the menu of `of` done: the station or a folder, or a module's choice.
    fn menu_chosen(&mut self, of: MenuOf, choice: Option<usize>) {
        if let MenuOf::Drawn(page) = of {
            match page {
                Page::Disk => self.disk.iter_mut().for_each(|disk| disk.menu_done(choice)),
                _ => self.history.iter_mut().for_each(|history| history.menu_done(choice)),
            }
            self.next_frame = Instant::now();
            return;
        }
        if of == MenuOf::AddCalendar {
            if let Some(&from) = choice.and_then(|at| ADD_FROM.get(at)) {
                self.add_from(from);
            }
            self.next_frame = Instant::now();
            return;
        }
        if let MenuOf::Choice(field) = of {
            if let Some(at) = choice {
                self.choose(field, at);
            }
            return;
        }
        match choice {
            Some(0) if self.settings.nearby_folder.is_some() => {
                self.settings.nearby_folder = None;
                self.save();
            }
            Some(1) => {
                let (hwnd, lang) = (self.hwnd.0 as isize, self.lang);
                self.choosing_kept = Some(std::thread::spawn(move || unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
                    super::beside::choose(HWND(hwnd as *mut _), super::beside::Kinds::Folders, lang)
                }));
            }
            _ => {}
        }
        self.next_frame = Instant::now();
    }

    /// Whether `row` is one of nearby transfer's that does nothing while it is off: shown dimmed, not to be pressed.
    /// What `switch` was turned to, while that is done on another thread (see `switching`): shown so at once, as the
    /// helper and the firewall take a while, and as the system then reports once it is done.
    fn turning_to(&self, switch: Switch) -> Option<bool> {
        let (what, on, _) = self.switching.as_ref()?;
        matches!((what, switch), (SwitchAsked::Startup, Switch::Startup) | (SwitchAsked::Remote, Switch::Remote) | (SwitchAsked::Nearby, Switch::Nearby)).then_some(*on)
    }

    fn dimmed(&self, row: &Row) -> bool {
        !self.nearby_on && matches!(row, Row::Addresses | Row::NearbyFolder | Row::Choice(Field::NearbyOthers) | Row::Switch(Switch::NearbyNotice))
    }

    /// The device added by its address of that fingerprint, as nearby transfer was last said.
    fn added(&self, fingerprint: &str) -> Option<&crate::phone::Added> {
        self.nearby.as_ref()?.added.iter().find(|added| added.fingerprint == fingerprint)
    }

    /// This PC's addresses as the address card lists them: each network's (its name and the address's kind), and the
    /// address as it is given; none yet where the helper has not told them.
    fn my_addresses(&self) -> Option<Vec<(String, String)>> {
        let me = crate::nearby::shown().me?;
        Some(
            me.addresses
                .iter()
                .map(|address| {
                    let kind = if address.address.is_ipv6() { "IPv6" } else { "IPv4" };
                    (format!("{} · {kind}", address.network), me.given(address.address))
                })
                .collect(),
        )
    }

    /// Whether where what comes is kept may be opened: a folder chosen, or the station, where the workbench is somewhere
    /// to be opened (see `Controller::opens_workbench`).
    fn opens_kept(&self) -> bool {
        self.settings.nearby_folder.is_some() || crate::app().controller.opens_workbench()
    }

    /// The device trusted of that fingerprint, as nearby transfer was last said.
    fn trusted(&self, fingerprint: &str) -> Option<&crate::phone::Trusted> {
        self.nearby.as_ref()?.trusted.iter().find(|trusted| trusted.fingerprint == fingerprint)
    }

    /// What phones and devices nearby see this PC called: as it is being written (its computer's name where that is
    /// nothing), else as it was last said.
    fn pc_called(&self) -> String {
        let kept = self.nearby.as_ref().map_or_else(computer_name, |nearby| nearby.name.clone());
        match &self.renaming {
            Some(renaming) if renaming.of == Named::ThisPc => {
                let written = renaming.typing.string();
                if written.trim().is_empty() { computer_name() } else { written.trim().to_string() }
            }
            _ => kept,
        }
    }

    /// Reads every screen's desktop as the preview shows it (its wallpaper, at its work area's size), on another
    /// thread (see `read_wanted`): each kept as it comes (see `take_in`).
    fn read_stages(&mut self) {
        let wanted = stages_wanted(&self.screens);
        // As they were last read, at once (read again below, and taken if changed).
        for (screen, work, size) in &wanted {
            if let Some(desktop) = kept_desktop(screen, *work, *size) {
                self.kept_stages.retain(|kept| kept.screen.as_deref() != Some(screen.as_str()));
                self.kept_stages.push(Stage::new(*size, Some(screen.clone()), *work, Some(desktop)));
            }
        }
        for (screen, work, size) in wanted {
            self.reads.want(reads::Ask::Stage { screen, work, size });
        }
    }

    /// The desktops wanted since the last lot went (see `reads::Reads`), read together on another thread, once the lot
    /// before has come or been given up (see `reads::GIVEN_UP_AFTER`: what it had yet to bring is then shown as a
    /// desktop not read is, till the screens or the wallpaper change).
    fn read_wanted(&mut self) {
        let now = Instant::now();
        if self.reads.give_up(now) {
            crate::journal::note(format!("settings: the desktops being read had not come after {} s, given up", reads::GIVEN_UP_AFTER.as_secs()));
        }
        let Some((lot, asks)) = self.reads.lot(now) else { return };
        let send = self.read.0.clone();
        std::thread::spawn(move || read_lot(lot, asks, send));
    }

    /// The screens or the wallpaper changed (see WM_DISPLAYCHANGE and WM_SETTINGCHANGE): the screens as they are now,
    /// the map's pictures and the desktops kept of those no longer where and as large as they were let go, and every
    /// desktop may be read again (one given up too). The wallpaper changed, each desktop shown or kept is read again,
    /// shown as it was till it comes (wanted by what holds it till then: see `take_in` and `map_art_of`, so the screens
    /// changing meanwhile does not lose it).
    fn desktops_changed(&mut self, screens: bool, wallpaper: bool) {
        if screens {
            self.screens = crate::screens::all();
            let present = &self.screens;
            self.map_art.retain(|art| present.iter().any(|screen| screen.id == art.id && screen.monitor == art.monitor));
            let wanted = stages_wanted(present);
            self.kept_stages.retain(|kept| wanted.iter().any(|(screen, work, size)| kept.screen.as_ref() == Some(screen) && kept.work == *work && kept.size == *size));
        }
        self.reads.forget();
        if wallpaper {
            for art in &mut self.map_art {
                art.read_at = None;
            }
            for stage in std::iter::once(&mut self.stage).chain(&mut self.kept_stages) {
                stage.current = false;
            }
        }
        self.next_frame = Instant::now();
    }

    /// The screen the preview shows, by its name: on the layout's page, the
    /// one its editor shows large; on the overlay's, the one
    /// the overlay was put on; and the one this window is on, for the
    /// other pages and until either was.
    fn stage_screen(&self) -> Option<String> {
        let at = |point: POINT| {
            let here = crate::mouse::monitor_at(point)?.monitor;
            self.screens.iter().find(|screen| screen.monitor == here).map(|screen| screen.id.clone())
        };
        let chosen = match self.page {
            Page::Layout => self.editor_screen(),
            Page::Monitor if self.tab == Tab::Overlay => self.settings.overlay.screen.and_then(|(x, y)| at(POINT { x, y })),
            _ => None,
        };
        chosen.or_else(|| {
            let mut window = RECT::default();
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut window) };
            at(POINT { x: (window.left + window.right) / 2, y: (window.top + window.bottom) / 2 })
        })
    }

    /// The component the preview shows: the workbench on its page, what plays on the music's, else the readings.
    fn previewed(&self) -> Part {
        match self.page {
            Page::Workbench | Page::Calendar => Part::Workbench,
            Page::Music => Part::Music,
            Page::Ai => Part::Ai,
            _ => Part::Monitor,
        }
    }

    /// The edge the preview's panel opens from, on the screen it shows: the first of that screen's that opens what it
    /// shows, else the first that opens anything; where none does, the one a panel opened by hand opens from.
    fn preview_edge(&self) -> Edge {
        let places = self.settings.places();
        let screen = self.stage.screen.as_deref().unwrap_or_default();
        let lit = places.lit(screen);
        let part = self.previewed();
        lit.each().find(|edge| places.part(screen, *edge) == Some(part)).or(lit.each().next()).unwrap_or(places.by_hand().0)
    }

    /// The desktop of the screen named `id` at `monitor`, `size` physical
    /// pixels large, for the layout's editor: taken once, and again when its
    /// size changes.
    fn map_picture(&mut self, frame: &Frame, id: &str, monitor: RECT, size: (u32, u32)) -> Option<ID2D1Bitmap1> {
        let art = map_art_of(&mut self.map_art, &mut self.reads, id, monitor, size, self.by_hand);
        if art.bitmap.is_none() {
            art.bitmap = art.desktop.as_ref().and_then(|desktop| desktop.bitmap(&frame.dc, 1.0).ok());
        }
        art.bitmap.clone()
    }

    /// How tall a row has to be for its name and its word, the word broken
    /// into lines in the room it has beside the row's controls; none taller
    /// than a row for a row without a word.
    fn words_height(&self, row: &Row) -> f32 {
        let width = self.cards();
        let font = Font::new(Family::Segoe, 14.0, 400.0);
        let (word, room): (Cow<'static, str>, f32) = match row {
            Row::Switch(switch) => match self.switch(*switch).1 {
                Some(word) => (word, width - 2.0 * ROW_SIDE - 40.0 - 16.0),
                None => return 0.0,
            },
            Row::Choice(field) => {
                let Some(word) = self.choice_hint(*field) else { return 0.0 };
                let options = self.choices(*field).1;
                let room = if Self::in_menu(*field) {
                    width - 2.0 * ROW_SIDE - self.menu_button_width(&options) - 16.0
                } else if self.stacked(&options) {
                    width - 2.0 * ROW_SIDE
                } else {
                    width - 2.0 * ROW_SIDE - self.segmented_width(&options) - 16.0
                };
                (Cow::Borrowed(word), room)
            }
            Row::ModuleChoice(_, field) => match self.choice_hint(*field) {
                Some(word) if Self::in_menu(*field) => (Cow::Borrowed(word), self.module_choices_room() - self.menu_button_width(&self.choices(*field).1) - 16.0),
                Some(word) => (Cow::Borrowed(word), self.module_choices_room()),
                None => return 0.0,
            },
            Row::Drive(volume) => match self.drive_row(volume).1 {
                Some(word) => (Cow::Borrowed(word), width - 2.0 * ROW_SIDE - 40.0 - 16.0),
                None => return 0.0,
            },
            Row::Element(id, name) => match self.item_label(id, name).1 {
                Some(word) => (word, width - 2.0 * ROW_SIDE - 40.0 - 16.0),
                None => return 0.0,
            },
            // (In its account's card, its words where a module's item's are, left of its switch.)
            Row::AccountCalendar(_, key) => match self.calendar_row(key) {
                Some((_, word, _, _)) if !word.is_empty() => (Cow::Owned(word), width - ITEM_INSET - ROW_SIDE - 40.0 - 16.0),
                _ => return 0.0,
            },
            Row::Calendar(key) => match self.calendar_row(key) {
                Some((_, word, _, _)) => {
                    let removed = if self.subscribed(key) { self.button_width(pick(self.lang, "移除", "Remove")) + 8.0 } else { 0.0 };
                    (Cow::Owned(word), width - ITEM_INSET - ROW_SIDE - 40.0 - 16.0 - removed)
                }
                None => return 0.0,
            },
            Row::Subscribe => (Cow::Owned(self.subscribe_said()), width - ITEM_INSET - ROW_SIDE - KEY_FIELD - 16.0),
            Row::Dav(field) => (Cow::Owned(self.dav_said(*field)), width - ITEM_INSET - ROW_SIDE - KEY_FIELD - 16.0),
            // (Its words beside its mark, left of its buttons and its chevron: see `paint_list`.)
            Row::Account(key) => match self.account_row(key) {
                Some((_, word)) => (Cow::Owned(word), width - ITEM_INSET - ROW_SIDE - CHEVRON_ROOM - 4.0 - self.buttons_room(&self.account_buttons(key)) - 8.0),
                None => return 0.0,
            },
            Row::Connect => {
                let chevron = if self.connecting.job.is_none() { MENU_CHEVRON } else { 0.0 };
                (Cow::Owned(self.connect_said()), width - ITEM_INSET - ROW_SIDE - self.buttons_room(&self.connect_buttons()) - chevron - 8.0)
            }
            Row::Item(id, name) => match self.item_label(id, name).1 {
                Some(word) => (word, width - ROW_SIDE - CHEVRON_ROOM - 40.0 - 12.0 - ITEM_INSET),
                None => return 0.0,
            },
            // (Its word beside the grip, left of its switch and chevron: see `module_row`.)
            Row::Module(id) => match self.module(id).1 {
                Some(word) => (Cow::Owned(word), width - ROW_SIDE - CHEVRON_ROOM - 40.0 - 12.0 - ITEM_INSET),
                None => return 0.0,
            },
            Row::PcName => (Cow::Borrowed(pick(self.lang, "在手机和附近设备上显示", "Shown on phones and nearby devices")), width - 2.0 * ROW_SIDE - NAME_FIELD - 16.0),
            Row::Addresses => (Cow::Borrowed(addresses_words(self.lang)), width - 2.0 * ROW_SIDE),
            // (Across the row under its name and its box: see `paint_list`.)
            Row::AiKey(id, field) => match self.ai_key_words(id, *field) {
                // (Short of the button that offers the page its keys are made at, where it is: see `paint_list`.)
                Some((_, words)) => (Cow::Owned(words), width - ROW_SIDE - CHEVRON_ROOM - ITEM_INSET - if self.offers_key_page(id, *field) { self.key_page_width() + 12.0 } else { 0.0 }),
                None => return 0.0,
            },
            // (Its words where a module's item's are, left of its switch: see `paint_list`.)
            Row::PhoneMay(_, may) => (Cow::Borrowed(self.phone_may_words(*may).1), width - ROW_SIDE - 40.0 - 16.0 - ITEM_INSET),
            Row::PcMay(_, may) => (Cow::Borrowed(self.pc_may_words(*may).1), width - ROW_SIDE - 40.0 - 16.0 - ITEM_INSET),
            // (Where it is, under its name, between its picture and its buttons: see `paint_list`.)
            Row::Folder(path) => (Cow::Owned(path.clone()), width - ITEM_INSET - FOLDER_PICTURE - 2.0 * FOLDER_BUTTON - 12.0 - ROW_SIDE - CHEVRON_ROOM),
            // (Its words beside its icon, left of its chevron, as a module's: see `paint_list`.)
            Row::Device(Known::Phone(_) | Known::Pc(_)) => match self.button_row(row, Instant::now()) {
                Some((_, word, _)) => (Cow::Owned(word), width - ROW_SIDE - CHEVRON_ROOM - 12.0 - ITEM_INSET),
                None => return 0.0,
            },
            _ => match self.button_row(row, Instant::now()) {
                Some((_, word, buttons)) => {
                    let taken: f32 = buttons.iter().map(|(text, _, kind)| self.gfx.measure(text, font) + 32.0 + if kind.menu() { MENU_CHEVRON } else { 0.0 } + 8.0).sum();
                    // (A device's words, and its unpairing's, where a module's are.)
                    let icon = match row {
                        Row::Notice => NOTICE_ICON_ROOM,
                        Row::Found(_) | Row::Device(_) | Row::Unpair(_) | Row::PcRemove(_) => ITEM_INSET - ROW_SIDE,
                        Row::AddFolder => ITEM_INSET - ROW_SIDE + CHEVRON_ROOM,
                        _ => 0.0,
                    };
                    (Cow::Owned(word), width - 2.0 * ROW_SIDE - taken - 8.0 - icon)
                }
                None => return 0.0,
            },
        };
        // (A row whose word is empty has none.)
        if word.is_empty() {
            return 0.0;
        }
        // A 20 DIP line for the name, 2 apart, the word's lines, and room
        // above and below.
        22.0 + self.gfx.wrapped_height(&word, Font::new(Family::Segoe, HINT, 400.0), room.max(40.0)) + 18.0
    }

    /// How wide each of a row's choices is.
    fn choice_widths(&self, options: &[String]) -> Vec<f32> {
        let font = Font::new(Family::Segoe, 13.0, 400.0);
        options.iter().map(|o| (self.gfx.measure(o, font) + 24.0).max(44.0)).collect()
    }

    /// How wide a row of choices is, on one line.
    fn segmented_width(&self, options: &[String]) -> f32 {
        self.choice_widths(options).iter().sum::<f32>() + 4.0
    }

    /// A row's choices, line by line: as many whole to a line as fit in `room` (on their own line in the card, all
    /// of its width: more than that, as the players music is followed from may be, ran past its left side).
    fn choice_lines(&self, options: &[String], room: f32) -> Vec<std::ops::Range<usize>> {
        lines_of(&self.choice_widths(options), room)
    }

    /// The room a row's choices have on a line of their own in their card.
    fn choices_room(&self) -> f32 {
        self.cards() - 2.0 * ROW_SIDE
    }

    /// How wide the list's cards are: wider as the window is (see `CARDS`).
    fn cards(&self) -> f32 {
        (CARDS.0 + (self.client().0 - MIN_SIZE.0) * CARDS_GROW).clamp(CARDS.0, CARDS.1)
    }

    /// The list's column: its side's padding, its cards, and the room past them to the preview.
    fn pane(&self) -> f32 {
        PAD_SIDE + self.cards() + LIST_GAP
    }

    /// Whether a row of choices with a word goes on a line of its own under
    /// its name: when beside it, it would leave the word too narrow a column
    /// to read (a few characters to a line).
    fn stacked(&self, options: &[String]) -> bool {
        self.choices_room() - self.segmented_width(options) - 16.0 < MIN_WORDS
    }

    /// Whether a row of choices named `name` (with no word under it) has them beside its name, `room` across from
    /// where the name begins to where they end: else they go on lines of their own under it (beside it, as in a
    /// longer language or at a larger size, they lay over it).
    fn beside_name(&self, name: &str, options: &[String], room: f32) -> bool {
        self.gfx.measure(name, Font::new(Family::Segoe, 14.0, 400.0)) + 16.0 + self.segmented_width(options) <= room
    }

    /// The room a row of choices has in a module's card, from where its name begins to where they end.
    fn module_choices_room(&self) -> f32 {
        self.choices_room() + 2.0 * ROW_SIDE - ITEM_INSET - ROW_SIDE - CHEVRON_ROOM
    }

    /// Whether the general page has what the user has not seen: a newer Glance, a notice of the site unread, news of a
    /// report sent (marked by a dot beside the page's name).
    fn general_has_news(&self) -> bool {
        update::available().is_some() || crate::notice::unread().is_some() || self.followed.iter().any(crate::reports::Report::unread)
    }

    /// What a row of buttons says, its word, and its buttons, right to left:
    /// each one's text, what it does, and how it looks. None for a row of
    /// another kind, or an update row with no update.
    fn button_row(&self, row: &Row, now: Instant) -> Option<ButtonRow> {
        let lang = self.lang;
        let p = |zh, en| pick(lang, zh, en).to_string();
        Some(match row {
            Row::Notice => {
                let notice = crate::notice::unread()?;
                let (title, text) = notice.words(lang);
                let mut buttons = vec![(p("知道了", "Got it"), Target::NoticeRead, Button::Accent)];
                if notice.link.is_some() {
                    buttons.push((p("了解详情", "Learn more"), Target::NoticeLink, Button::Plain));
                }
                (title.to_string(), text.to_string(), buttons)
            }
            Row::Update => {
                let (version, state) = update::available()?;
                let name = match lang {
                    Lang::Zh => format!("Glance {version} 可用"),
                    Lang::En => format!("Glance {version} is available"),
                };
                let (detail, buttons) = update_offer(state, lang);
                (name, detail, buttons)
            }
            Row::Version => {
                let version = env!("CARGO_PKG_VERSION");
                let name = match lang {
                    Lang::Zh => format!("当前版本 {version}"),
                    Lang::En => format!("Version {version}"),
                };
                let detail = match update::check() {
                    update::Check::Checking => p("正在检查…", "Checking…"),
                    update::Check::Answered if update::available().is_some() => p("发现新版本", "A newer version is available"),
                    update::Check::Answered => p("已是最新版本", "Up to date"),
                    update::Check::Unanswered => p("无法连接更新服务器", "Couldn't reach the update server"),
                    update::Check::Idle => p("尚未检查", "Not checked yet"),
                };
                let button = if update::check() == update::Check::Checking {
                    (p("检查更新", "Check for updates"), Target::CheckNow, Button::Quiet)
                } else {
                    (p("检查更新", "Check for updates"), Target::CheckNow, Button::Plain)
                };
                (name, detail, vec![button])
            }
            &Row::Shortcut(which) => {
                let (name, what, taken) = match which {
                    Keys::Panel => (p("面板", "Panel"), p("打开或收起面板", "Opens or closes the panel"), crate::tray::hotkey_taken()),
                    Keys::Search => (p("搜索", "Search"), p("在任意位置打开全局搜索", "Opens search from anywhere"), crate::tray::search_hotkey_taken()),
                    Keys::Preview => (p("预览", "Preview"), p("预览指针所指的项目或搜索中选中的结果", "Previews the item under the pointer or the selected search result"), crate::ui::look::key_taken()),
                };
                let recording = self.recording == Some(which);
                let shortcut = self.shortcut(which);
                let detail = match (recording, self.needs_modifier, shortcut) {
                    (true, true, _) if which == Keys::Preview => p("组合键须包含 Ctrl 或 Alt", "Must include Ctrl or Alt"),
                    (true, true, _) => p("组合键须包含 Ctrl、Alt 或 Win", "Must include Ctrl, Alt or Win"),
                    (true, false, _) => p("请按下组合键，按 Esc 取消", "Press a key combination. Esc to cancel"),
                    (false, _, Some(_)) if taken => p("该组合键已被其他程序占用，请重新设置", "These keys are used by another program. Choose others"),
                    (false, _, _) => what,
                };
                let keys = match (recording, shortcut) {
                    (true, _) => (p("请按键…", "Press keys…"), Target::Shortcut(which), Button::Taking),
                    (false, Some(shortcut)) => (crate::tray::shortcut_name(shortcut), Target::Shortcut(which), Button::Plain),
                    (false, None) => (p("未设置", "Not set"), Target::Shortcut(which), Button::Plain),
                };
                // With a shortcut set, a button to clear it, right of its keys.
                let mut buttons = Vec::new();
                if shortcut.is_some() {
                    buttons.push((p("清除", "Clear"), Target::ClearShortcut(which), Button::Plain));
                }
                buttons.push(keys);
                (name, detail, buttons)
            }
            Row::Diagnostics => {
                // "Copied" for a moment after the press.
                let copied = self.copied_at.is_some_and(|at| now.duration_since(at) < COPIED_FOR);
                let action = if copied { p("已复制", "Copied") } else { p("复制", "Copy") };
                // What became of the last sending, once there was one.
                let (detail, send) = match (&self.sending, &self.sent) {
                    (Some(_), _) => (p("正在发送…", "Sending…"), (p("发送", "Send"), Target::SendReport, Button::Quiet)),
                    (None, Some(Some(id))) => (
                        match lang {
                            Lang::Zh => format!("已发送，编号 {id}。反馈问题时请附上此编号"),
                            Lang::En => format!("Sent as {id}. Include it when reporting the problem"),
                        },
                        (p("再发一次", "Send again"), Target::SendReport, Button::Plain),
                    ),
                    (None, Some(None)) => (p("发送失败，可复制后附在反馈中", "Couldn't send. You can copy it into a report instead"), (p("重试", "Retry"), Target::SendReport, Button::Plain)),
                    (None, None) => (p("硬件识别有误，或无法控制灯光、显示器时使用", "Use when hardware is identified wrongly, or lights or monitors can't be controlled"), (p("发送", "Send"), Target::SendReport, Button::Plain)),
                };
                (p("诊断信息", "Diagnostics"), detail, vec![(action, Target::Diagnostics, Button::Plain), send])
            }
            Row::MyReports => {
                let unread = self.followed.iter().filter(|report| report.unread()).count();
                let detail = match (lang, unread) {
                    (Lang::Zh, 0) => format!("已发送 {} 份，可查看回复与处理状态", self.followed.len()),
                    (Lang::En, 0) => format!("{} sent. See the replies and status", self.followed.len()),
                    (Lang::Zh, unread) => format!("已发送 {} 份，其中 {unread} 份有新消息", self.followed.len()),
                    (Lang::En, unread) => format!("{} sent, {unread} with updates", self.followed.len()),
                };
                let kind = if unread > 0 { Button::Accent } else { Button::Plain };
                (p("我的反馈", "My reports"), detail, vec![(p("查看", "View"), Target::MyReports, kind)])
            }
            Row::Report(id) => {
                let report = self.followed.iter().find(|report| report.id == *id)?;
                let first = report.first_line();
                let name = if first.is_empty() { id.clone() } else { format!("{id} · {first}") };
                let sent = crate::ui::text::Local::at(report.sent).date(lang);
                let detail = match (&self.adding, &self.added) {
                    (Some((adding, _)), _) if adding == id => p("正在发送补充内容…", "Sending the details you added…"),
                    (None, Some((added, true))) if added == id => p("补充内容已发送", "Details sent"),
                    (None, Some((added, false))) if added == id => p("补充内容未能发送", "Couldn't send the details"),
                    _ => {
                        let status = status_words(lang, &report.status());
                        match (lang, report.unread()) {
                            (Lang::Zh, true) => format!("有新消息 · {status} · {sent}发送"),
                            (Lang::En, true) => format!("Updated · {status} · sent {sent}"),
                            (Lang::Zh, false) => format!("{status} · {sent}发送"),
                            (Lang::En, false) => format!("{status} · sent {sent}"),
                        }
                    }
                };
                let kind = if report.unread() { Button::Accent } else { Button::Plain };
                (name, detail, vec![(p("打开", "Open"), Target::Thread(id.clone()), kind)])
            }
            Row::NetEase => {
                let netease = self.netease.as_ref()?;
                let install = |text| (text, Target::NetEase(NetEaseWork::Install), Button::Accent);
                let remove = (p("移除", "Remove"), Target::NetEase(NetEaseWork::Remove), Button::Plain);
                let icon_row = |text| (text, Target::NetEase(NetEaseWork::IconRow), Button::Accent);
                let (detail, buttons) = match (self.netease_work.as_ref().map(|(work, _)| *work), self.netease_failed) {
                    (Some(NetEaseWork::Install), _) => (p("正在下载并安装…", "Downloading and installing…"), vec![(p("安装", "Install"), Target::NetEase(NetEaseWork::Install), Button::Quiet)]),
                    (Some(NetEaseWork::Remove), _) => (p("正在移除…", "Removing…"), vec![(p("移除", "Remove"), Target::NetEase(NetEaseWork::Remove), Button::Quiet)]),
                    (Some(NetEaseWork::IconRow), _) => (p("正在更新…", "Updating…"), vec![(p("更新", "Update"), Target::NetEase(NetEaseWork::IconRow), Button::Quiet)]),
                    (None, Some((NetEaseWork::Install, crate::netease::Failed::Taken))) => (p("下载失败或文件未通过校验", "Download failed or the file failed verification"), vec![install(p("重试", "Retry"))]),
                    (None, Some((NetEaseWork::Install, crate::netease::Failed::Put))) => (p("未能写入插件文件，安装未完成", "Couldn't write the plugin files. Not installed"), vec![install(p("重试", "Retry"))]),
                    (None, Some((NetEaseWork::Remove, _))) => (p("未能移除，请关闭网易云音乐后重试", "Couldn't remove it. Close NetEase Cloud Music and try again"), vec![remove]),
                    (None, Some((NetEaseWork::IconRow, _))) => (p("未能写入插件文件，更新未完成", "Couldn't write the plugin file. Not updated"), vec![icon_row(p("重试", "Retry"))]),
                    (None, None) if self.netease_has == crate::netease::Installed::Yes && self.netease_restart => (
                        p("已安装，重新启动网易云音乐后生效", "Installed. Takes effect after NetEase Cloud Music restarts"),
                        vec![(p("重启网易云音乐", "Restart NetEase Cloud Music"), Target::NetEaseRestart, Button::Accent), remove],
                    ),
                    (None, None) if self.netease_has == crate::netease::Installed::Yes => (p("已安装，网易云音乐可提供播放进度以显示同步歌词", "Installed. NetEase Cloud Music now reports its position for synced lyrics"), vec![remove]),
                    (None, None) if self.netease_has == crate::netease::Installed::NoIconRow => (
                        p(
                            "已安装。BetterNCM 按钮会使网易云音乐右上角的图标排成两行，更新后可排在同一行",
                            "Installed. The BetterNCM button moves NetEase Cloud Music's top-right icons onto a second row. Updating puts them back on one row",
                        ),
                        vec![icon_row(p("更新", "Update")), remove],
                    ),
                    (None, None) => {
                        let detail = match (lang, netease.tested()) {
                            (Lang::Zh, true) => "安装 InfLink-rs 插件后，网易云音乐可提供播放进度以显示同步歌词".to_string(),
                            (Lang::En, true) => "With the InfLink-rs plugin, NetEase Cloud Music reports its position for synced lyrics".to_string(),
                            (Lang::Zh, false) => format!("安装 InfLink-rs 插件后可显示同步歌词。当前版本 {} 未经该插件测试", netease.version()),
                            (Lang::En, false) => format!("With the InfLink-rs plugin, lyrics sync. Not tested on version {}", netease.version()),
                        };
                        (detail, vec![install(p("安装", "Install"))])
                    }
                };
                (p("网易云音乐歌词插件", "NetEase Cloud Music lyrics plugin"), detail, buttons)
            }
            Row::Uninstall => (
                p("卸载 Glance", "Uninstall Glance"),
                p("卸载程序并删除设置，执行前会再次确认", "Removes Glance and its settings. Asks first"),
                vec![(p("卸载", "Uninstall"), Target::Uninstall, Button::Plain)],
            ),
            Row::Manage(managed) => {
                let (name, detail) = match managed {
                    Managed::Paired => (paired_said(self.phones.len(), self.paired_pcs().len(), lang), String::new()),
                    Managed::Trusted => {
                        let count = trusted_count(&self.phones, self.nearby.as_ref());
                        let name = match lang {
                            Lang::Zh => format!("已信任 {count} 台设备"),
                            Lang::En => format!("{count} trusted {}", if count == 1 { "device" } else { "devices" }),
                        };
                        (name, p("已配对的手机和电脑自动信任", "Paired phones and PCs are trusted"))
                    }
                };
                (name, detail, vec![(p("管理设备", "Manage devices"), Target::Manage, Button::Plain)])
            }
            // A phone paired: what it is, and what it may do (it opens to that: its chevron drawn with it, see
            // `paint_list`).
            Row::Device(Known::Phone(id)) => {
                let phone = self.phone_of(id)?;
                let name = if phone.name.is_empty() { p("未命名的手机", "Unnamed phone") } else { phone.name.clone() };
                let mut said = vec![if phone.web { pick(lang, "网页", "Web page") } else { pick(lang, "Glance 手机", "Glance phone") }];
                // (What it may do now: with remote control not allowed, no device controls this PC.)
                said.push(if phone.control && self.remote { pick(lang, "可控制本机", "Can control this PC") } else { pick(lang, "仅查看状态", "View status only") });
                if phone.files {
                    said.push(pick(lang, "直接接收文件", "Accepts files automatically"));
                }
                (name, said.join(" · "), Vec::new())
            }
            // A PC paired: what it is, and what it may do (it opens to that, as a phone's row).
            Row::Device(Known::Pc(fingerprint)) => {
                let pc = self.paired_pc(fingerprint)?;
                let name = if pc.alias.is_empty() { p("未命名的电脑", "Unnamed PC") } else { pc.alias.clone() };
                let mut said = vec![pick(lang, "Glance 电脑", "Glance PC")];
                if pc.view_me {
                    said.push(pick(lang, "可查看本机", "Can view this PC"));
                }
                if pc.view_me && pc.control_me && self.remote {
                    said.push(pick(lang, "可控制本机", "Can control this PC"));
                }
                if pc.files {
                    said.push(pick(lang, "直接接收文件", "Accepts files automatically"));
                }
                (name, said.join(" · "), Vec::new())
            }
            Row::Device(Known::Trusted(fingerprint)) => {
                let trusted = self.trusted(fingerprint)?;
                let name = if trusted.alias.is_empty() { p("未命名的设备", "Unnamed device") } else { trusted.alias.clone() };
                let said = format!("{} · {}", maker(lang, trusted.glance, trusted.kind.as_deref()), pick(lang, "直接接收文件", "Accepts files automatically"));
                let detail = match (trusted.since, lang) {
                    (0, _) => said,
                    (since, Lang::Zh) => format!("{said} · {}起", day_said(lang, since)),
                    (since, Lang::En) => format!("{said} · since {}", day_said(lang, since)),
                };
                let mut buttons = vec![(p("移除", "Remove"), Target::Untrust(fingerprint.clone()), Button::Plain)];
                if self.pairs(fingerprint) {
                    buttons.push((p("配对", "Pair"), Target::PairWith(fingerprint.clone()), Button::Plain));
                }
                (name, detail, buttons)
            }
            // A device added by its address: whose it is and where it was last reached.
            Row::Device(Known::Added(fingerprint)) => {
                let added = self.added(fingerprint)?;
                let name = if added.alias.is_empty() { p("未命名的设备", "Unnamed device") } else { added.alias.clone() };
                let maker = maker(lang, added.glance, added.kind.as_deref());
                let detail = added.addresses.first().map_or_else(|| maker.to_string(), |at| format!("{maker} · {}", crate::nearby::said_at(*at)));
                let mut buttons = vec![(p("移除", "Remove"), Target::DropAdded(fingerprint.clone()), Button::Plain)];
                if self.pairs(fingerprint) {
                    buttons.push((p("配对", "Pair"), Target::PairWith(fingerprint.clone()), Button::Plain));
                }
                (name, detail, buttons)
            }
            Row::Unpair(id) => (
                p("解除配对", "Unpair"),
                String::new(),
                vec![(p("解除配对", "Unpair"), Target::Unpair(id.clone()), Button::Plain)],
            ),
            // A PC paired's card's last row: when it was paired, when it last viewed this PC and where it was last
            // reached, said small where a row's name is, and its removal.
            Row::PcRemove(fingerprint) => {
                let pc = self.paired_pc(fingerprint)?;
                (pc_said(lang, pc, crate::station::now_ms()), String::new(), vec![(p("移除", "Remove"), Target::RemovePc(fingerprint.clone()), Button::Plain)])
            }
            // A device found: whose it is (Glance's, or LocalSend's), what, and what trusting it does; being trusted,
            // checked first.
            Row::Found(fingerprint) => {
                let device = self.found_device(fingerprint)?;
                let name = if device.alias.is_empty() { p("未命名的设备", "Unnamed device") } else { device.alias.clone() };
                let what = device.model.clone().filter(|model| !model.trim().is_empty()).unwrap_or_else(|| kind_word(lang, device.kind.as_deref()).to_string());
                let detail = match lang {
                    Lang::Zh => format!("{} · {what}。信任后，它发来的文件直接接收", maker(lang, device.glance, device.kind.as_deref())),
                    Lang::En => format!("{} · {what}. Once trusted, its files are accepted automatically", maker(lang, device.glance, device.kind.as_deref())),
                };
                // (A Glance PC that can be paired is paired, not trusted.)
                if device.pairs {
                    let detail = match lang {
                        Lang::Zh => format!("Glance 电脑 · {what}。配对后，两台电脑可以互相查看读数和历史记录、搜索和取回文件、查看磁盘，它发来的文件直接接收"),
                        Lang::En => format!("Glance PC · {what}. Once paired, the two PCs can view each other's readings, history, files and drives, and its files are accepted automatically"),
                    };
                    return Some((name, detail, vec![(p("配对", "Pair"), Target::PairWith(fingerprint.clone()), Button::Plain)]));
                }
                let trust = |text: String, kind: Button| vec![(text, Target::TrustFound(fingerprint.clone()), kind)];
                match self.trusting.get(fingerprint) {
                    Some(None) => (name, detail, trust(p("正在验证", "Verifying"), Button::Quiet)),
                    Some(Some(_)) => (name, p("未能验证这台设备，请确认它仍在附近并已打开", "Couldn't verify this device. Make sure it is still nearby and turned on"), trust(p("重试", "Try again"), Button::Plain)),
                    None => (name, detail, trust(p("信任", "Trust"), Button::Plain)),
                }
            }
            // The station, or a folder chosen (by its name on the button, where it is said under).
            Row::NearbyFolder => {
                let quiet = |kind: Button| if self.dimmed(row) { kind.quieted() } else { kind };
                let (detail, chosen) = match &self.settings.nearby_folder {
                    None => (p("放入中转站，按其保留期限清理", "Added to Station and cleared by its retention period"), p("中转站", "Station")),
                    Some(folder) => {
                        let name = folder.file_name().map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned());
                        let said = match lang {
                            Lang::Zh => format!("以原名存入 {}。从中转站移除或到期后，文件仍保留", folder.display()),
                            Lang::En => format!("Saved under their own names in {}. The files stay when removed from Station or expired", folder.display()),
                        };
                        (said, name)
                    }
                };
                // (Open: the folder chosen, or the workbench, where the station is, where it is somewhere to open.)
                let open = self.opens_kept().then(|| (p("打开", "Open"), Target::OpenStation, quiet(Button::Plain)));
                (p("保存位置", "Save to"), detail, open.into_iter().chain([(chosen, Target::KeptIn, quiet(Button::Menu))]).collect())
            }
            // A folder by its name, where it is under it (a drive's top, by itself).
            Row::RecentFolder(folder) => (
                folder.file_name().map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned()),
                folder.display().to_string(),
                vec![(p("移除", "Remove"), Target::RecentFolder(folder.clone()), Button::Plain)],
            ),
            Row::AddRecentFolder => (
                p("添加文件夹", "Add a folder"),
                p("包括其子文件夹", "Including subfolders"),
                vec![(p("选择", "Choose"), Target::AddRecentFolder, if self.choosing_folders.is_some() { Button::Quiet } else { Button::Plain })],
            ),
            Row::AddFolder => (
                p("文件夹", "Folders"),
                match lang {
                    Lang::Zh => format!("在“存储”中显示文件夹的大小，最多 {} 个，也可将文件夹拖到“存储”上", crate::folders::MOST),
                    Lang::En => format!("Folder sizes shown under Storage, {} at most. You can also drag folders onto Storage", crate::folders::MOST),
                },
                vec![(p("添加文件夹", "Add folders"), Target::AddFolder, if self.may_add_folder() && self.choosing_folders.is_none() { Button::Plain } else { Button::Quiet })],
            ),
            Row::AgentConfig => {
                let copied = self.agent_copied_at.is_some_and(|at| now.duration_since(at) < COPIED_FOR);
                (
                    p("连接 AI 工具", "Connect an AI tool"),
                    p("复制后发送给 AI 工具，即可由其自行完成配置", "Send it to an AI tool, and it sets itself up").to_string(),
                    vec![(if copied { p("已复制", "Copied") } else { p("复制提示词", "Copy prompt") }, Target::AgentConfig, Button::Plain)],
                )
            }
            Row::Guide => (
                p("使用引导", "Guide"),
                p("再次查看如何呼出面板、调整布局与使用快捷键", "Shows again how to open panels, arrange them and use the shortcuts"),
                vec![(p("查看", "Show"), Target::Guide, Button::Plain)],
            ),
            Row::Quit => (
                p("退出 Glance", "Quit Glance"),
                p("面板与托盘图标将一并关闭", "Closes the panels and the tray icon"),
                vec![(p("退出", "Quit"), Target::Quit, Button::Plain)],
            ),
            _ => return None,
        })
    }

    /// How open module `id`'s card is: 0 closed, 1 open, between while it
    /// slides.
    fn opened(&self, id: &str) -> f32 {
        let open = if self.expanded.contains(id) { 1.0 } else { 0.0 };
        self.motion.get(&format!("open:{id}")).map_or(open, |t| t.value(Instant::now()).clamp(0.0, 1.0))
    }

    /// Opens or closes module `id`'s card, sliding unless `at_once`.
    fn set_open(&mut self, id: &str, open: bool, at_once: bool) {
        if open {
            self.expanded.insert(id.to_string());
        } else {
            self.expanded.remove(id);
        }
        self.animate(format!("open:{id}"), if open { 1.0 } else { 0.0 }, folding(open), Instant::now(), at_once);
        self.next_frame = Instant::now();
    }

    fn content_height(&self) -> f32 {
        self.layout().last().map_or(0.0, |(_, y, h)| y + h) + PAD_BOTTOM
    }

    /// The labels of a row of choices, and which is chosen.
    fn choices(&self, field: Field) -> (&'static str, Vec<String>, Option<usize>) {
        let lang = self.lang;
        let s = |zh: &'static str, en: &'static str| lang.pick(zh, en).to_string();
        let seconds = |n: &str| if lang == Lang::Zh { format!("{n} 秒") } else { format!("{n} s") };
        let minutes = |n: &str| if lang == Lang::Zh { format!("{n} 分") } else { format!("{n} min") };
        let (settings, prefs) = (&self.settings, &self.prefs);
        let at = |values: &[u64], value: u64| values.iter().position(|&v| v == value);
        match field {
            Field::Theme => (
                pick(lang, "明暗", "Theme"),
                vec![s("跟随系统", "System"), s("浅色", "Light"), s("深色", "Dark"), s("跟随背景", "Match background")],
                [ThemePref::System, ThemePref::Light, ThemePref::Dark, ThemePref::Backdrop].iter().position(|&t| t == prefs.theme),
            ),
            Field::Language => (
                pick(lang, "语言", "Language"),
                vec![s("跟随系统", "System"), "中文".into(), "English".into()],
                [LanguagePref::System, LanguagePref::Zh, LanguagePref::En].iter().position(|&l| l == prefs.language),
            ),
            Field::OverlayLayout => (
                pick(lang, "布局", "Layout"),
                vec![s("卡片", "Card"), s("横条", "Strip")],
                [Layout::Card, Layout::Strip].iter().position(|&l| l == settings.overlay.layout),
            ),
            Field::Adding => (pick(lang, "添加方式", "How to add"), vec![s("配对码", "Pairing code"), s("下载 APP", "Get the app")], Some(usize::from(self.stage_shows == CodeFor::App))),
            Field::PairBy => (pick(lang, "网页地址", "Page address"), vec![s("IPv4", "IPv4"), s("IPv6", "IPv6")], Some(usize::from(self.pair_v6))),
            Field::NearbyOthers => (
                pick(lang, "来自未信任设备的文件", "Files from untrusted devices"),
                vec![s("每次询问", "Ask each time"), s("一律拒绝", "Always decline")],
                self.nearby.as_ref().map(|nearby| usize::from(nearby.others_refused)),
            ),
            Field::AiForm => (pick(lang, "划出时显示", "Edge style"), vec![s("卡片", "Card"), s("边条", "Dock")], Some(usize::from(settings.ai_form == crate::settings::AiForm::Dock))),
            Field::AiLeft => (pick(lang, "额度显示", "Limits shown"), vec![s("已用", "Used"), s("剩余", "Left")], Some(usize::from(prefs.ai_left))),
            Field::MusicSource => {
                let mut options = vec![s("自动", "Automatic")];
                options.extend(self.sources.iter().map(|(_, name)| name.clone()));
                let chosen = match &settings.music_source {
                    Some(source) => self.sources.iter().position(|(id, _)| *id == source.id).map(|at| at + 1),
                    None => Some(0),
                };
                (pick(lang, "音乐来源", "Music source"), options, chosen)
            }
            Field::OverlayShow => (
                pick(lang, "显示悬浮窗", "Show the overlay"),
                vec![s("关闭", "Off"), s("游戏时", "While gaming"), s("始终", "Always")],
                OVERLAY_SHOWN.iter().position(|&when| when == settings.overlay.shown()),
            ),
            Field::OverlayRows => (
                pick(lang, "行数", "Rows"),
                ROWS.iter().map(|rows| rows.to_string()).collect(),
                ROWS.iter().position(|&rows| rows == settings.overlay.rows),
            ),
            Field::Anchor => (
                pick(lang, "面板位置", "Position"),
                vec![s("鼠标处", "At the pointer"), s("边缘居中", "Centered on edge")],
                [Anchor::Pointer, Anchor::Center].iter().position(|&a| a == settings.anchor),
            ),
            Field::OverFullscreen => (
                pick(lang, "全屏游戏中呼出", "In fullscreen games"),
                vec![s("不呼出", "Never"), s("仅快捷键", "Shortcut only"), s("快捷键与边缘", "Shortcut and edge")],
                [OverFullscreen::Never, OverFullscreen::Shortcut, OverFullscreen::Both].iter().position(|&o| o == settings.over_fullscreen),
            ),
            Field::WebSearch => (
                pick(lang, "网页搜索", "Web search"),
                WebSearch::ALL.iter().map(|engine| engine.name(lang).to_string()).collect(),
                WebSearch::ALL.iter().position(|&engine| engine == settings.web_search),
            ),
            Field::Columns => (
                pick(lang, "面板列数", "Columns"),
                vec![s("自动", "Auto"), "1".into(), "2".into(), "3".into(), "4".into()],
                [None, Some(1), Some(2), Some(3), Some(4)].iter().position(|&c| c == settings.columns_of(self.previewed())),
            ),
            Field::Push => (
                pick(lang, "推边缘呼出", "Push strength"),
                vec![s("轻", "Light"), s("中", "Medium"), s("重", "Firm")],
                [Sensitivity::Light, Sensitivity::Medium, Sensitivity::Firm].iter().position(|&p| p == settings.sensitivity),
            ),
            Field::CloseDelay => (
                pick(lang, "离开后收起", "Hide after leaving"),
                vec![s("立即", "At once"), seconds("0.5"), seconds("1")],
                at(&[200, 500, 1000], settings.close_delay_ms),
            ),
            Field::RateUnit => (pick(lang, "网速单位", "Speed unit"), vec!["MB/s".into(), "Mbps".into()], Some(prefs.network.bits as usize)),
            Field::PingTarget => (
                pick(lang, "延迟测试地址", "Ping target"),
                vec![s("网关", "Gateway"), s("阿里", "Alibaba"), s("腾讯", "Tencent"), "Cloudflare".into()],
                prefs::PingTarget::ALL.iter().position(|&to| to == prefs.network.ping_to(lang)),
            ),
            Field::MusicGround => (
                pick(lang, "背景", "Background"),
                vec![s("封面", "Cover"), s("跟随外观", "Match appearance"), s("无", "None")],
                MusicGround::ALL.iter().position(|&ground| ground == prefs.music.ground),
            ),
            Field::ProcessCount => (
                pick(lang, "显示进程数", "Processes shown"),
                vec!["5".into(), "8".into(), "12".into()],
                at(&[5, 8, 12], prefs.processes.count as u64),
            ),
            Field::DevicesForm => (
                pick(lang, "显示方式", "Display as"),
                vec![s("圆环", "Rings"), s("列表", "List")],
                DevicesForm::ALL.iter().position(|&form| form == prefs.devices.form),
            ),
            Field::Interval => (
                pick(lang, "刷新间隔", "Refresh interval"),
                vec![seconds("0.5"), seconds("1"), seconds("2")],
                at(&[500, 1000, 2000], settings.interval_ms),
            ),
            Field::Span => (
                pick(lang, "曲线时长", "Chart span"),
                vec![seconds("30"), minutes("1"), minutes("2"), minutes("5")],
                at(&[30, 60, 120, 300], prefs.chart_seconds as u64),
            ),
            Field::OverlaySize | Field::OverlayClear => (self.slider(field).0, Vec::new(), None),
            // (Shown only while there are any: see `rows`.)
            Field::StationHidden => {
                let n = settings.recent_hidden.len();
                (pick(lang, "不列出的文件夹", "Folders not listed"), vec![if lang == Lang::Zh { format!("{n} 个") } else { format!("{n}") }, s("全部恢复", "Restore all")], Some(1))
            }
            Field::StationKeep => (
                pick(lang, "未固定项目保留", "Keep unpinned items"),
                vec![s("1 天", "1 day"), s("7 天", "7 days"), s("30 天", "30 days")],
                at(&crate::settings::STATION_DAYS.map(u64::from), u64::from(settings.station.keep_days)),
            ),
            Field::StationCopy => (pick(lang, "拖入的文件", "Dropped files"), vec![s("仅记位置", "Link only"), s("保留副本", "Keep a copy")], Some(usize::from(settings.station.always_copy))),
            Field::StationAfterDrag => (pick(lang, "拖出以后", "After dragging out"), vec![s("保留", "Kept"), s("移除", "Removed")], Some(usize::from(settings.station.remove_after_drag))),
            Field::TodoLead => (
                pick(lang, "有时间的待办提醒", "Reminder for timed to-dos"),
                crate::settings::TODO_LEADS
                    .iter()
                    .map(|&lead| match lead {
                        0 => s("准时", "On time"),
                        lead if lang == Lang::Zh => format!("提前 {lead} 分钟"),
                        lead => format!("{lead} min before"),
                    })
                    .collect(),
                at(&crate::settings::TODO_LEADS.map(u64::from), u64::from(settings.todo_lead)),
            ),
            Field::TodoDayAt => {
                let times = crate::settings::todo_day_times();
                let chosen = times.iter().position(|time| *time == settings.todo_day_at);
                (pick(lang, "全天的待办", "All-day to-dos"), times, chosen)
            }
            Field::CalendarHome => {
                let snapshot = crate::calendar::store::snapshot();
                let writable = crate::calendar::store::writable(&snapshot);
                let home = crate::calendar::store::home_of(&snapshot, settings.calendar_home.as_deref()).map(|calendar| calendar.key.clone());
                let chosen = writable.iter().position(|calendar| Some(&calendar.key) == home.as_ref());
                (pick(lang, "默认存到", "Save new events to"), writable.iter().map(|calendar| calendar.name.clone()).collect(), chosen)
            }
            Field::Holidays => {
                let shown = crate::ui::calendar::holidays(prefs, lang);
                let options = vec![s("不显示", "None"), s("中国", "China"), s("美国", "US"), s("中国和美国", "Both")];
                (pick(lang, "节假日", "Holidays"), options, Some(usize::from(shown.china) + 2 * usize::from(shown.us)))
            }
            Field::WeekStart => (pick(lang, "每周的第一天", "First day of the week"), vec![s("周一", "Monday"), s("周日", "Sunday")], Some(usize::from(prefs.calendar.sunday_first))),
            Field::EventLead => {
                let mut options = vec![s("不提醒", "Off")];
                options.extend(crate::settings::EVENT_LEADS.iter().map(|&lead| match lead {
                    0 => s("准时", "On time"),
                    lead if lang == Lang::Zh => format!("提前 {lead} 分钟"),
                    lead => format!("{lead} min before"),
                }));
                let chosen = match settings.event_lead {
                    None => Some(0),
                    Some(lead) => crate::settings::EVENT_LEADS.iter().position(|&at| at == lead).map(|at| at + 1),
                };
                (pick(lang, "日程提醒", "Event reminders"), options, chosen)
            }
            Field::RecentScope => (pick(lang, "列出范围", "List from"), vec![s("按磁盘", "By drive"), s("指定文件夹", "Chosen folders")], Some(usize::from(settings.recent_only))),
            Field::TempAlert => (
                pick(lang, "温度警示", "Temperature alert"),
                vec!["75 °C".into(), "85 °C".into(), "95 °C".into()],
                at(&[75, 85, 95], prefs.hot_temp as u64),
            ),
        }
    }

    fn choose(&mut self, field: Field, index: usize) {
        let part = self.previewed();
        let (settings, prefs) = (&mut self.settings, &mut self.prefs);
        match field {
            Field::Theme => prefs.theme = [ThemePref::System, ThemePref::Light, ThemePref::Dark, ThemePref::Backdrop][index],
            Field::Language => prefs.language = [LanguagePref::System, LanguagePref::Zh, LanguagePref::En][index],
            Field::Anchor => settings.anchor = [Anchor::Pointer, Anchor::Center][index],
            Field::OverlayLayout => settings.overlay.layout = [Layout::Card, Layout::Strip][index],
            Field::OverlayRows => settings.overlay.rows = ROWS[index],
            Field::OverlayShow => settings.overlay.show(OVERLAY_SHOWN[index]),
            Field::AiForm => settings.ai_form = [crate::settings::AiForm::Card, crate::settings::AiForm::Dock][index],
            Field::AiLeft => prefs.ai_left = index == 1,
            Field::MusicSource => {
                settings.music_source = index.checked_sub(1).and_then(|at| self.sources.get(at)).map(|(id, name)| crate::settings::MusicSource { id: id.clone(), name: name.clone() });
            }
            Field::Columns => settings.set_columns(part, [None, Some(1), Some(2), Some(3), Some(4)][index]),
            Field::OverFullscreen => settings.over_fullscreen = [OverFullscreen::Never, OverFullscreen::Shortcut, OverFullscreen::Both][index],
            Field::WebSearch => settings.web_search = WebSearch::ALL[index],
            Field::Push => settings.sensitivity = [Sensitivity::Light, Sensitivity::Medium, Sensitivity::Firm][index],
            Field::CloseDelay => settings.close_delay_ms = [200, 500, 1000][index],
            Field::RateUnit => prefs.network.bits = index == 1,
            Field::PingTarget => prefs.network.ping = Some(prefs::PingTarget::ALL[index]),
            Field::MusicGround => prefs.music.ground = MusicGround::ALL[index],
            Field::ProcessCount => prefs.processes.count = [5, 8, 12][index],
            Field::DevicesForm => prefs.devices.form = DevicesForm::ALL[index],
            Field::Interval => settings.interval_ms = [500, 1000, 2000][index],
            Field::Span => prefs.chart_seconds = [30.0, 60.0, 120.0, 300.0][index],
            Field::OverlaySize | Field::OverlayClear => {}
            Field::TempAlert => prefs.hot_temp = [75.0, 85.0, 95.0][index],
            Field::StationHidden if index == 1 => settings.recent_hidden.clear(),
            Field::StationHidden => {}
            Field::StationKeep => settings.station.keep_days = crate::settings::STATION_DAYS[index],
            Field::StationCopy => settings.station.always_copy = index == 1,
            Field::StationAfterDrag => settings.station.remove_after_drag = index == 1,
            Field::RecentScope => settings.recent_only = index == 1,
            Field::TodoLead => settings.todo_lead = crate::settings::TODO_LEADS[index],
            Field::TodoDayAt => settings.todo_day_at = crate::settings::todo_day_times()[index].clone(),
            Field::CalendarHome => {
                let snapshot = crate::calendar::store::snapshot();
                settings.calendar_home = crate::calendar::store::writable(&snapshot).get(index).map(|calendar| calendar.key.clone());
            }
            Field::Holidays => prefs.calendar.holidays = Some(crate::ui::prefs::Holidays { china: index & 1 == 1, us: index & 2 == 2 }),
            Field::WeekStart => prefs.calendar.sunday_first = index == 1,
            Field::EventLead => settings.event_lead = index.checked_sub(1).map(|at| crate::settings::EVENT_LEADS[at]),
            // (Not kept: the stage shows the pairing code each time the page is opened.)
            Field::Adding => {
                self.stage_shows = [CodeFor::Pairing, CodeFor::App][index];
                self.next_frame = Instant::now();
                return;
            }
            // (Not kept either: the code is offered anew at the address chosen, see `keep_offer`.)
            Field::PairBy => {
                self.pair_v6 = index == 1;
                self.next_frame = Instant::now();
                return;
            }
            // (Kept by the helper: told so, as it then says; meanwhile as chosen.)
            Field::NearbyOthers => {
                let refused = index == 1;
                if let Some(nearby) = self.nearby.as_mut() {
                    nearby.others_refused = refused;
                }
                self.ask_nearby(vec!["others".into(), if refused { "refuse" } else { "ask" }.into()]);
                return;
            }
        }
        self.save();
        match field {
            Field::Theme => self.restyle(),
            // Everything is relabelled in the new language once the thumb
            // has slid; mid-way it would jump.
            Field::Language => self.relabel_at = Some(Instant::now() + SLIDE.0),
            _ => {}
        }
    }

    /// Starts or stops taking a new shortcut. Meanwhile the old one is let
    /// go, or its keys would never come here.
    /// The board's sensor of item `name` of module `id` named in its row: the name it goes by now written there, all of
    /// it chosen, and the input method let in for the words (the window takes none otherwise: see `create`). A key that
    /// began it (Space) types nothing there.
    fn begin_rename(&mut self, id: String, name: String) {
        self.end_rename(true);
        let Some((group, sensor)) = sensor_of(&name) else { return };
        let called = self.prefs.sensor_name(&crate::app().info().board, group, sensor, self.lang);
        self.begin_naming(Named::Sensor(id, name), &called, prefs::SENSOR_NAME_MOST);
    }

    /// This PC's name for devices nearby written in its row (see `begin_rename`).
    fn begin_name_pc(&mut self) {
        self.end_rename(true);
        let called = self.pc_called();
        self.begin_naming(Named::ThisPc, &called, PC_NAME_MOST);
    }

    /// `of`, called `called`, named in its row: all of that written there and chosen (no more than `most` long), and the
    /// input method let in for the words (the window takes none otherwise: see `create`). A key that began it (Space)
    /// types nothing there.
    fn begin_naming(&mut self, of: Named, called: &str, most: usize) {
        // (A key's and a password's are not to be read out of their box.)
        let secret = matches!(of, Named::Key(..) | Named::Dav(DavField::Password));
        let mut typing = if secret { super::typing::Typing::secret(most) } else { super::typing::Typing::most(most) };
        typing.put(&called.encode_utf16().collect::<Vec<u16>>());
        typing.go(0, false);
        typing.go(typing.text.len(), true);
        // (A key and an address are written as they are, no input method putting words together.)
        let words = !matches!(of, Named::Key(..) | Named::Address | Named::Subscription | Named::Dav(DavField::Server | DavField::Password));
        self.renaming = Some(Renaming { of, typing, blink_from: Instant::now(), composing: false, field: None, along: 0.0, caret: None });
        unsafe {
            let mut typed = MSG::default();
            let _ = PeekMessageW(&mut typed, Some(self.hwnd), WM_CHAR, WM_CHAR, PM_REMOVE);
            if words {
                let _ = ImmAssociateContextEx(self.hwnd, HIMC::default(), IACE_DEFAULT);
            }
        }
        self.next_frame = Instant::now();
    }

    /// The sensor being named, if one is, named as written (`keep`), else left as it was; the input method shut out
    /// again, what it was putting together let go. Named as it is called unnamed, or nothing (only spaces), it is
    /// unnamed: called again as the board's wiring has it.
    fn end_rename(&mut self, keep: bool) {
        let Some(renaming) = self.renaming.take() else { return };
        unsafe {
            if renaming.composing {
                let context = windows::Win32::UI::Input::Ime::ImmGetContext(self.hwnd);
                let _ = windows::Win32::UI::Input::Ime::ImmNotifyIME(context, windows::Win32::UI::Input::Ime::NI_COMPOSITIONSTR, windows::Win32::UI::Input::Ime::CPS_CANCEL, 0);
                let _ = windows::Win32::UI::Input::Ime::ImmReleaseContext(self.hwnd, context);
            }
            let _ = ImmAssociateContextEx(self.hwnd, HIMC::default(), 0);
        }
        self.next_frame = Instant::now();
        if !keep {
            return;
        }
        let written = renaming.typing.string();
        // This PC named as its computer is, or nothing: named nothing, called as its computer is again.
        let name = match renaming.of {
            Named::Key(id, field) => {
                self.keep_key(&id, field, Some(&written));
                return;
            }
            Named::ThisPc => {
                let Some(nearby) = self.nearby.as_mut() else { return };
                let name = Some(written.trim().to_string()).filter(|name| !name.is_empty()).unwrap_or_else(computer_name);
                if name == nearby.name {
                    return;
                }
                nearby.name = name.clone();
                self.ask_nearby(vec!["name".into(), name]);
                return;
            }
            Named::Words => {
                self.send.add_words(written);
                return;
            }
            Named::Address => {
                self.send_add(written);
                return;
            }
            Named::Subscription => {
                self.subscribing.written = written;
                return;
            }
            Named::Dav(field) => {
                self.dav.write(field, written);
                return;
            }
            Named::WeatherPlace => {
                self.weather_search.written = written;
                return;
            }
            Named::Sensor(_, name) => name,
        };
        let Some((group, sensor)) = sensor_of(&name) else { return };
        let board = crate::app().info().board.clone();
        let unnamed = super::view::board_sensor(sensor, group, self.lang);
        let name = if written.trim() == unnamed { "" } else { written.as_str() };
        let before = self.prefs.given_name(&board, group, sensor).map(str::to_string);
        self.prefs.name_sensor(&board, group, sensor, name);
        if self.prefs.given_name(&board, group, sensor).map(str::to_string) != before {
            self.save();
        }
    }

    /// A key down while a sensor is being named, and whether it was taken: Enter keeps the name, Escape leaves it as it
    /// was; Tab keeps it and goes on to the next stop (not taken); the arrows, Home and End move the caret (with Shift,
    /// the selection); Backspace and Delete erase; Ctrl+A chooses all, Ctrl+C and Ctrl+X copy and cut, Ctrl+V pastes
    /// (one line of it). Every other key is taken too (the characters come as `WM_CHAR`: see `rename_char`).
    fn rename_key(&mut self, key: VIRTUAL_KEY, shift: bool) -> bool {
        match key {
            VK_RETURN if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Subscription) => {
                self.end_rename(true);
                self.subscribe();
            }
            // (A CalDAV server's box: on to the next, the password's adding its calendars.)
            VK_RETURN if self.renaming.as_ref().is_some_and(|renaming| matches!(renaming.of, Named::Dav(_))) => {
                let Some(Named::Dav(field)) = self.renaming.as_ref().map(|renaming| renaming.of.clone()) else { return true };
                self.end_rename(true);
                match field {
                    DavField::Server => self.dav_write(DavField::User),
                    DavField::User => self.dav_write(DavField::Password),
                    DavField::Password => self.dav_add(),
                }
            }
            // (A city: the place lit among those found chosen, none taken while none is found; the arrows go from place to
            // place; Esc leaves it as it was, the places found let go.)
            VK_RETURN if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::WeatherPlace) => {
                if self.found_fresh() {
                    self.choose_place(self.weather_search.lit);
                }
            }
            VK_UP | VK_DOWN if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::WeatherPlace) && !self.weather_choices().is_empty() => {
                let count = self.weather_choices().len();
                let lit = self.weather_search.lit;
                self.weather_search.lit = if key == VK_DOWN { (lit + 1) % count } else { (lit + count - 1) % count };
                self.reveal(&Target::WeatherFound(self.weather_search.lit));
                self.next_frame = Instant::now();
            }
            VK_ESCAPE if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::WeatherPlace) => {
                self.end_rename(false);
                self.forget_search();
            }
            VK_RETURN => self.end_rename(true),
            VK_ESCAPE if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Address) => self.close_adder(),
            VK_ESCAPE => self.end_rename(false),
            // (An address is added only as asked: Tab leaves it written.)
            VK_TAB if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Address) => {}
            VK_TAB => {
                self.end_rename(true);
                return false;
            }
            _ => {
                let Some(renaming) = self.renaming.as_mut() else { return false };
                super::typing::key(self.hwnd, key, super::typing::Held { shift, ..super::typing::Held::now() }, &mut |change| change(&mut renaming.typing));
                renaming.blink_from = Instant::now();
            }
        }
        self.next_frame = Instant::now();
        true
    }

    /// A character typed (or given by the input method), and whether it was taken: in the name of a sensor being named,
    /// one that is no key (see `rename_key`).
    fn rename_char(&mut self, unit: u16) -> bool {
        let Some(renaming) = self.renaming.as_mut() else { return false };
        if unit >= 0x20 && unit != 0x7F {
            renaming.typing.put(&[unit]);
            renaming.blink_from = Instant::now();
            self.next_frame = Instant::now();
        }
        true
    }

    /// The input method putting words together (or done), for the name of a sensor being named: its words and choices
    /// put at the caret.
    fn composing(&mut self, composing: bool) {
        if let Some(renaming) = self.renaming.as_mut() {
            renaming.composing = composing;
            self.place_ime();
        }
    }

    /// The input method's words and choices put at the caret of the name being written, as it was last drawn.
    fn place_ime(&self) {
        let Some((x, top, tall)) = self.renaming.as_ref().and_then(|renaming| renaming.caret) else { return };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        super::typing::place_ime(self.hwnd, POINT { x: px(x), y: px(top) }, px(top + tall) - px(top), "Microsoft YaHei UI", px(14.0));
    }

    /// Whether the pointer is on the name of a sensor being named.
    fn over_rename(&self) -> bool {
        let field = self.renaming.as_ref().and_then(|renaming| renaming.field);
        matches!((field, self.pointer), (Some(field), Some((x, y))) if x >= field.x && x < field.x + field.w && y >= field.y && y < field.y + field.h)
    }

    /// Where in the name being written a point at `x` (the window's DIPs) is.
    fn rename_place(&self, x: f32) -> super::typing::Place {
        let Some(renaming) = self.renaming.as_ref() else { return Default::default() };
        let Some(field) = renaming.field else { return Default::default() };
        let font = Font::new(Family::Segoe, 14.0, 400.0);
        renaming.typing.place_across(x - field.x + renaming.along, |n| renaming.width_to(&self.gfx, font, n))
    }

    /// The pointer at `(x, y)` in what is being written, `how` it is there.
    fn hand_on_words(&mut self, x: f32, y: f32, how: super::typing::Hand) {
        let at = if self.writing_words() { self.words_place(x, y) } else { self.rename_place(x) };
        if let Some(renaming) = self.renaming.as_mut() {
            renaming.typing.by_hand(at, how);
            renaming.blink_from = Instant::now();
        }
        self.next_frame = Instant::now();
    }

    /// The name of the sensor being named, written in its row: from `x`, `room` across, centred on `cy`, in `font`; in a
    /// box ringed in the accent, its selection marked, its caret blinking, scrolled along as far as shows the caret.
    #[allow(clippy::too_many_arguments)]
    fn paint_rename(&mut self, frame: &Frame, palette: &Palette, font: Font, x: f32, cy: f32, room: f32, now: Instant) {
        let Some(renaming) = self.renaming.as_mut() else { return };
        // (The box 8 DIPs out from the words at either end, as tall as a button.)
        let (out, tall) = (8.0, 28.0);
        let words = (room - out).max(0.0);
        let boxed = Rect { x: x - out, y: cy - tall / 2.0, w: words + 2.0 * out, h: tall };
        fill(frame, palette.control, boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
        Canvas::stroke_rounded(frame, crate::ui::canvas::Fill::Solid(palette.selection), boxed.x, boxed.y, boxed.w, boxed.h, 6.0, 1.5);
        let typing = &renaming.typing;
        let before = |at: usize| renaming.width_to(frame.gfx, font, at);
        let caret_x = before(typing.caret);
        let along = (caret_x - words + 2.0).max(0.0);
        let (caret_top, caret_tall) = (cy - font.size * 0.65, font.size * 1.3);
        frame.clip(x, boxed.y, words, tall);
        if typing.caret != typing.anchor {
            let (from, to) = (before(typing.caret.min(typing.anchor)), before(typing.caret.max(typing.anchor)));
            frame.fill(palette.selection.alpha(0.3), x + from - along, caret_top, to - from, caret_tall);
        }
        if renaming.masked() {
            for at in 0..typing.text.len() {
                let dot_x = x - along + at as f32 * KEY_STEP + (KEY_STEP - KEY_DOT) / 2.0;
                fill(frame, palette.text, dot_x, cy - KEY_DOT / 2.0, KEY_DOT, KEY_DOT, KEY_DOT / 2.0);
            }
        } else {
            text_centred(frame, &typing.string(), font, palette.text, x - along, cy, 10_000.0, Align::Start);
        }
        let blinks = now.duration_since(renaming.blink_from).as_millis() / BLINK.as_millis();
        if blinks.is_multiple_of(2) && !renaming.composing {
            frame.fill(palette.text, x + caret_x - along, caret_top, 1.2, caret_tall);
        }
        frame.unclip();
        renaming.field = Some(Rect { x: boxed.x, y: boxed.y, w: boxed.w, h: boxed.h });
        renaming.along = along - out;
        renaming.caret = Some((x + caret_x - along, caret_top, caret_tall));
        if renaming.composing {
            self.place_ime();
        }
    }

    fn record(&mut self, which: Option<Keys>) {
        if which == self.recording {
            return;
        }
        self.recording = which;
        self.needs_modifier = false;
        crate::tray::hold_hotkey(which.is_some());
        self.next_frame = Instant::now();
    }

    /// The shortcut `which` as it is set.
    fn shortcut(&self, which: Keys) -> Option<Shortcut> {
        match which {
            Keys::Panel => self.settings.shortcut,
            Keys::Search => self.settings.search_shortcut,
            Keys::Preview => self.settings.preview_shortcut,
        }
    }

    /// The shortcut `which` set to `to` (none: nothing opens what it opened by keys).
    fn set_shortcut(&mut self, which: Keys, to: Option<Shortcut>) {
        match which {
            Keys::Panel => self.settings.shortcut = to,
            Keys::Search => self.settings.search_shortcut = to,
            Keys::Preview => self.settings.preview_shortcut = to,
        }
        self.save();
        self.record(None);
    }

    /// A key pressed while taking a new shortcut: Escape gives up, Backspace
    /// or Delete clears the shortcut, a modifier alone waits for the key it
    /// goes with, and a key with Ctrl, Alt or Win held becomes the shortcut.
    fn take_shortcut(&mut self, which: Keys, key: VIRTUAL_KEY) {
        self.next_frame = Instant::now();
        let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
        let modifiers = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN];
        if key == VK_ESCAPE {
            self.record(None);
            return;
        }
        if key == VK_BACK || key == VK_DELETE {
            self.set_shortcut(which, None);
            return;
        }
        if modifiers.contains(&key) {
            return;
        }
        let shortcut = Shortcut { ctrl: down(VK_CONTROL), alt: down(VK_MENU), shift: down(VK_SHIFT), win: down(VK_LWIN) || down(VK_RWIN), key: key.0 };
        // (The preview's is pressed as words are typed in search's field: Win alone would leave a key that types.)
        if if which == Keys::Preview { !shortcut.previews() } else { !shortcut.usable() } {
            // Noted, for a report of a shortcut that would not take.
            crate::journal::note(format!("shortcut: key 0x{:02X} without the modifiers it needs", key.0));
            self.needs_modifier = true;
            return;
        }
        self.set_shortcut(which, Some(shortcut));
    }

    /// How large the panel of what the preview shows is drawn on the screen the window shows (see
    /// `Settings::panel_size_on`).
    fn panel_size(&self) -> f32 {
        self.settings.panel_size_on(self.previewed(), self.stage.screen.as_deref())
    }

    /// A slider's name, its least and most values, its step, and its value.
    fn slider(&self, field: Field) -> (&'static str, f32, f32, f32, f32) {
        let lang = self.lang;
        let (sizes, overlay) = (SIZES, &self.settings.overlay);
        match field {
            Field::OverlayClear => (pick(lang, "玻璃透明度", "Glass transparency"), 0.0, 1.0, 0.05, overlay.clear.clamp(0.0, 1.0)),
            _ => (pick(lang, "大小", "Size"), sizes.0, sizes.1, 0.05, overlay.size.clamp(sizes.0, sizes.1)),
        }
    }

    /// Sets a slider's value, to its nearest step; the panel and the overlay
    /// show it at once, with the settings as they are held (it is kept by
    /// `keep_slider`).
    fn set_slider(&mut self, field: Field, value: f32) {
        let (_, min, max, step, now) = self.slider(field);
        let value = (min + ((value - min) / step).round() * step).clamp(min, max);
        // (Slid within a step, nothing changes: the panel and the overlay are not made to draw themselves anew
        // at every move of the pointer.)
        if value == now {
            return;
        }
        put_slider(&mut self.settings, field, value);
        crate::app().preview(|live| put_slider(live, field, value));
        self.next_frame = Instant::now();
    }

    /// Keeps a slider's value, and only it: the settings changed elsewhere
    /// while it slid (the overlay placed, a game's offer made) stand.
    fn keep_slider(&mut self, field: Field) {
        let value = self.slider(field).4;
        let mut now = None;
        crate::app().change(|held| {
            put_slider(held, field, value);
            now = Some(held.clone());
        });
        self.take(now.unwrap());
        self.next_frame = Instant::now();
    }

    /// A slider slid to `x` along its `track`.
    fn slide(&mut self, field: Field, track: Rect, x: f32) {
        let (_, min, max, ..) = self.slider(field);
        let share = ((x - track.x - SLIDER_THUMB) / (track.w - 2.0 * SLIDER_THUMB)).clamp(0.0, 1.0);
        self.set_slider(field, min + share * (max - min));
    }

    /// A word under a row of choices' name, for the few that need one.
    fn choice_hint(&self, field: Field) -> Option<&'static str> {
        match field {
            Field::NearbyOthers => Some(pick(self.lang, "已信任的设备直接接收", "Files from trusted devices are accepted automatically")),
            Field::DevicesForm => Some(pick(
                self.lang,
                "设备超过四个或类型重复时，以列表显示",
                "With more than four devices, or two of a kind, they are listed",
            )),
            Field::AiForm => Some(pick(
                self.lang,
                "鼠标停在某一来源上时显示其详情",
                "Hover over a source to see its details",
            )),
            Field::MusicSource => Some(pick(
                self.lang,
                "自动时仅跟随音乐播放器。在网页中听歌时，请选择所用的浏览器",
                "Automatic follows music players only. For music in a web page, choose the browser",
            )),
            Field::Holidays => Some(pick(
                self.lang,
                "中国标出法定节假日与调休上班日，美国标出联邦假日",
                "China marks public holidays and make-up workdays. The US marks federal holidays",
            )),
            Field::RecentScope => Some(pick(
                self.lang,
                "选择“指定文件夹”时，仅列出下列文件夹中的文件",
                "With Chosen folders, only files in the folders below are listed",
            )),
            Field::Push => Some(pick(self.lang, "力度越重，越不易误触", "Firmer means fewer accidental opens")),
            Field::WebSearch => Some(pick(
                self.lang,
                "选择网页搜索结果之前，不会发送任何内容",
                "Nothing is sent until you choose a web search result",
            )),
            Field::OverFullscreen => Some(pick(
                self.lang,
                "独占全屏的游戏会暂时切出，收起面板后恢复",
                "Exclusive fullscreen games step out until the panel closes",
            )),
            _ => None,
        }
    }

    /// A switch's label, its hint, and whether it is on.
    fn switch(&self, switch: Switch) -> (&'static str, Option<Cow<'static, str>>, bool) {
        let lang = self.lang;
        let p = |zh, en| pick(lang, zh, en);
        let (name, hint, on) = match switch {
            Switch::Live => (
                p("背景实时刷新", "Live background"),
                Some(p("桌面变化时会占用一定的处理器与显卡资源", "Uses some CPU and GPU time while the desktop changes")),
                self.settings.live_backdrop,
            ),
            Switch::TearOff => (
                p("拖出面板成为小组件", "Drag panels out as widgets"),
                Some(p("按住面板拖离屏幕边缘，即可将其放在桌面上", "Drag a panel away from the screen edge to keep it on the desktop")),
                self.settings.tear_off,
            ),
            // Only a copy no ordinary program can replace (one the installer
            // put in Program Files) may start elevated unasked.
            Switch::Startup => (
                p("开机时启动", "Start with Windows"),
                (!self.may_autostart).then(|| {
                    p("当前安装位置不受保护，无法启用。单击查看原因", "Unavailable in this location. Click for details")
                }),
                self.autostart,
            ),
            Switch::TrayHidden => (
                p("隐藏托盘图标", "Hide the tray icon"),
                Some(p("隐藏后，再次启动 Glance 即可打开设置，通知仍会显示", "When hidden, start Glance again to open Settings. Notifications still show")),
                self.settings.tray_hidden,
            ),
            Switch::FileIndex => (
                p("文件索引", "File index"),
                Some(p(
                    "为本机硬盘上的文件建立索引，用于搜索文件、磁盘整理和文件夹大小。首次建立需要几分钟，之后只读取有变化的部分。关闭后不再读取硬盘",
                    "Indexes the files on this PC's drives for file search, Disk Organizer and folder sizes. The first indexing takes a few minutes, then only changes are read. When off, drives aren't read",
                )),
                self.settings.file_index,
            ),
            // (When on its day: as the to-dos of whole days are told of, see `Field::TodoDayAt`.)
            Switch::EventAllDay => {
                let at = &self.settings.todo_day_at;
                let hint = match lang {
                    Lang::Zh => format!("在当天 {at} 提醒，与全天的待办相同"),
                    Lang::En => format!("On the day at {at}, as all-day to-dos are"),
                };
                return (p("提醒全天日程", "Remind me of all-day events"), Some(Cow::Owned(hint)), self.settings.event_all_day);
            }
            Switch::MusicWhenPlaying => (
                p("仅在播放时从边缘展开", "Open from the edge only while playing"),
                Some(p("未播放音乐时，指针移到边缘不会展开，快捷键仍可打开", "While no music plays, the edge stays closed. The shortcut still opens it")),
                self.settings.music_when_playing,
            ),
            Switch::OverlayOutline => (
                p("文字描边", "Text outline"),
                Some(p(
                    "玻璃较透明时，使文字与曲线在各类背景上保持清晰",
                    "Keeps text and charts readable on any background when the glass is clear",
                )),
                self.settings.overlay.outline,
            ),
            Switch::Hardware => {
                let named = crate::guard::named(&crate::source::stopped(), self.lang);
                let may = crate::source::may_try_again();
                let hint = match self.lang {
                    Lang::Zh if !may => format!("上次运行时电脑停止响应，已停用：{named}。传感器程序未运行，暂时无法重新开启"),
                    Lang::En if !may => format!("Your PC stopped responding last time, so these are off: {named}. They can't be turned on while the sensors program isn't running"),
                    Lang::Zh => format!("上次运行时电脑停止响应，已停用：{named}。开启后重新读取，如再次停止响应，将自动停用"),
                    Lang::En => format!("Your PC stopped responding last time, so these are off: {named}. Turn on to read them again. If it stops responding again, they turn off automatically"),
                };
                return (p("硬件传感器", "Hardware sensors"), Some(Cow::Owned(hint)), false);
            }
            Switch::HeatAlert => (
                p("过热提醒", "Heat alert"),
                Some(p("CPU 或 GPU 温度持续 30 秒达到警示值时，通过托盘通知", "Notifies you when the CPU or GPU stays at the alert temperature for 30 seconds")),
                self.settings.heat_alert,
            ),
            Switch::RemoteLights => {
                let hint = if self.fetching.is_some() {
                    p("正在下载，请稍候…", "Downloading…")
                } else if self.fetch_failed {
                    p("下载失败", "Download failed")
                } else {
                    p("主板、显卡等的 RGB 灯光通过开源软件 OpenRGB 控制。开启时从其官方地址下载（约 22 MB），关闭时删除", "Motherboard and graphics card RGB lights are controlled through OpenRGB, an open-source program. Turning this on downloads it from its project (about 22 MB). Turning it off removes it")
                };
                return (p("RGB 灯光控制", "RGB lighting"), Some(Cow::Borrowed(hint)), self.remote_lights);
            }
            Switch::RemoteRaised => {
                let hint = if let Some((wanted, _)) = self.raising {
                    if wanted { p("正在开启…", "Turning on…") } else { p("正在关闭…", "Turning off…") }
                } else if let Some(wanted) = self.raise_failed {
                    if wanted { p("未能开启内存灯光控制", "Couldn't turn on memory lighting") } else { p("未能关闭内存灯光控制", "Couldn't turn off memory lighting") }
                } else if crate::source::memory_bus_silent() {
                    // (Whatever OpenRGB is run with, it finds no module on a bus that answers nothing.)
                    p(
                        "主板的 SMBus 无响应，无法访问内存条，因此无法控制内存灯光",
                        "The motherboard's SMBus isn't responding, so the memory modules and their lights can't be reached",
                    )
                } else {
                    p(
                        "内存灯光须由具有管理员权限的 OpenRGB 控制。开启后，OpenRGB 将随 Glance 以管理员权限运行。其他厂商的灯光软件可能覆盖此处的设置",
                        "Memory lights can only be controlled by OpenRGB running as administrator. When on, OpenRGB runs as administrator alongside Glance. Other makers' lighting programs may override these settings",
                    )
                };
                return (p("内存灯光控制", "Memory lighting"), Some(Cow::Borrowed(hint)), self.remote_raised);
            }
            Switch::RemoteScreens => (
                p("关屏时保持显示器连接", "Keep monitors connected when off"),
                Some(p(
                    "避免关屏后显示器切换输入源或窗口移到其他屏幕。无法单独关闭的显示器改为黑屏，背光保持开启",
                    "Prevents monitors from switching inputs, and windows from moving to other screens. Monitors that can't be turned off alone go black, with the backlight on",
                )),
                self.remote_screens,
            ),
            // (Every device paired, phones and PCs alike: each one's own switch turns it to viewing alone.)
            Switch::Remote => {
                let hint = if self.remote_there {
                    p("已配对的手机和电脑可控制本机", "Paired phones and PCs can control this PC")
                } else {
                    p("此版本的 Glance 未包含手机遥控程序", "This version of Glance doesn't include Phone remote")
                };
                return (p("允许遥控本机", "Allow remote control"), Some(Cow::Borrowed(hint)), self.remote);
            }
            // (With what the devices nearby see this PC as: its name is changed on the devices' page.)
            Switch::Nearby => {
                let hint = match (self.remote_there, lang) {
                    (true, Lang::Zh) => Cow::Owned(format!("显示为 {}，兼容 LocalSend 的设备均可发送", self.pc_called())),
                    (true, Lang::En) => Cow::Owned(format!("Shown as {}. Any device with LocalSend can send", self.pc_called())),
                    (false, _) => Cow::Borrowed(p("此版本的 Glance 未包含附近传输程序", "This version of Glance doesn't include Nearby sharing")),
                };
                return (p("接收附近设备的文件", "Receive files from nearby devices"), Some(hint), self.nearby_on);
            }
            // (What they read named, and where it may go from them.)
            Switch::Agent => {
                let hint = if self.settings.agent_interface && crate::agent::state() == crate::agent::State::Failed {
                    p("未能开启。关闭后再次开启即可重试", "Couldn't turn on. Turn it off and on again to retry")
                } else {
                    p(
                        "本机的 AI 工具可通过 MCP 读取硬件读数、程序与设备名称、磁盘用量、文件名与路径、网络地址与 AI 用量，不能更改任何内容。AI 工具可能将读取的内容发送至其模型服务",
                        "AI tools on this PC can read, through MCP, hardware readings, program and device names, disk usage, file names and paths, network addresses and AI usage. They can't change anything. AI tools may send what they read to their model provider",
                    )
                };
                return (p("允许 AI 工具读取本机信息", "Let AI tools read this PC's information"), Some(Cow::Borrowed(hint)), self.settings.agent_interface);
            }
            Switch::NearbyNotice => (
                p("在屏幕边缘提示", "Show at the screen edge"),
                Some(p("有设备请求发送或收到文件时，在工作台所在的边缘提示", "When a device asks to send or files arrive, on the edge where Workbench is")),
                self.settings.nearby_notice,
            ),
            // The version this is, where the user looks for a newer one.
            Switch::Updates => {
                return (p("自动检查更新", "Check for updates"), Some(Cow::Borrowed(p("每天检查一次，并向 Glance 网站告知当前版本，用于统计使用情况。发送过诊断信息时，一并获取其回复。不包含可识别本机的信息", "Once a day. Glance's site is told this version, to count users, and asked for replies to diagnostics you sent. Nothing that identifies this PC"))), self.settings.check_updates);
            }
        };
        (name, hint.map(Cow::Borrowed), on)
    }

    /// Why Start with Windows cannot be turned on for this copy, and how it can.
    fn explain_no_autostart(&self) {
        let place = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.display().to_string())).unwrap_or_default();
        let (title, text) = match self.lang {
            Lang::Zh => (
                "无法启用开机时启动".to_string(),
                format!(
                    "Glance 当前位于：\n{place}\n\n这个位置不受保护：普通程序可以修改它或它的上级文件夹，因此可能把 Glance 替换掉。开机时启动会让 Glance 不经确认就以管理员身份运行，只有在受保护的位置才能安全地这样做。\n\n如需启用，请使用安装程序将 Glance 安装到 Program Files，或磁盘根目录下的新文件夹（例如 D:\\Glance）。安装到新位置后，原先安装的 Glance 将被移除，设置保持不变。"
                ),
            ),
            Lang::En => (
                "Start with Windows is unavailable".to_string(),
                format!(
                    "Glance is currently located in:\n{place}\n\nThis location is not protected: ordinary programs can change it or a folder above it, and could replace Glance. Start with Windows runs Glance with administrator rights without asking, which is only safe from a protected location.\n\nTo turn it on, use the installer to install Glance to Program Files or to a new folder at the root of a drive (for example D:\\Glance). After it is installed in the new location, the old copy is removed and settings are kept."
                ),
            ),
        };
        unsafe { MessageBoxW(Some(self.hwnd), &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONINFORMATION) };
    }

    fn flip(&mut self, switch: Switch) {
        let settings = &mut self.settings;
        match switch {
            Switch::Live => settings.live_backdrop ^= true,
            Switch::TearOff => settings.tear_off ^= true,
            Switch::Updates => settings.check_updates ^= true,
            Switch::HeatAlert => settings.heat_alert ^= true,
            Switch::OverlayOutline => settings.overlay.outline ^= true,
            Switch::TrayHidden => settings.tray_hidden ^= true,
            Switch::NearbyNotice => settings.nearby_notice ^= true,
            Switch::Agent => settings.agent_interface ^= true,
            Switch::FileIndex => settings.file_index ^= true,
            Switch::EventAllDay => settings.event_all_day ^= true,
            Switch::MusicWhenPlaying => settings.music_when_playing ^= true,
            Switch::Nearby => {
                // What the system then reports, not what was asked (see `tick`).
                if self.remote_there && self.switching.is_none() && self.reading_switches.is_none() {
                    let on = !self.nearby_on;
                    self.switching = Some((SwitchAsked::Nearby, on, std::thread::spawn(move || crate::source::switch(crate::link::Switch::Nearby, on))));
                }
                self.next_frame = Instant::now();
                return;
            }
            Switch::Startup if !self.may_autostart && !self.autostart => {
                self.explain_no_autostart();
                return;
            }
            Switch::RemoteLights => {
                // Fetched (or taken away) on a thread of its own: the window goes on meanwhile.
                if self.fetching.is_none() {
                    let wanted = !self.remote_lights;
                    self.fetch_failed = false;
                    let raised = self.remote_raised;
                    self.fetching = Some(std::thread::spawn(move || {
                        // (Its program taken away, none is left to run with an administrator's rights.)
                        if !wanted && raised {
                            crate::phone::raise_lights(false);
                        }
                        crate::phone::set_lights(wanted) == wanted
                    }));
                }
                self.next_frame = Instant::now();
                return;
            }
            Switch::Hardware => {
                // (Its row goes as the sensors say they are looked at again.)
                if crate::source::may_try_again() {
                    crate::source::try_again();
                }
                self.next_frame = Instant::now();
                return;
            }
            Switch::RemoteRaised => {
                if self.raising.is_none() {
                    let wanted = !self.remote_raised;
                    self.raise_failed = None;
                    self.raising = Some((wanted, std::thread::spawn(move || crate::phone::raise_lights(wanted) == wanted)));
                }
                self.next_frame = Instant::now();
                return;
            }
            Switch::RemoteScreens => {
                // What the remote then says, not what was asked (see `tick`).
                let kept = !self.remote_screens;
                self.ask_remote(move || {
                    crate::phone::keep_screens(kept);
                });
                self.next_frame = Instant::now();
                return;
            }
            Switch::Remote => {
                // What the system then reports, not what was asked (see `tick`).
                if self.remote_there && self.switching.is_none() && self.reading_switches.is_none() {
                    let on = !self.remote;
                    self.switching = Some((SwitchAsked::Remote, on, std::thread::spawn(move || crate::source::switch(crate::link::Switch::Remote, on))));
                }
                self.next_frame = Instant::now();
                return;
            }
            Switch::Startup => {
                // What the system then reports, not what was asked (see `tick`).
                if self.switching.is_none() && self.reading_switches.is_none() {
                    let on = !self.autostart;
                    self.switching = Some((SwitchAsked::Startup, on, std::thread::spawn(move || crate::source::switch(crate::link::Switch::Autostart, on))));
                }
                self.next_frame = Instant::now();
                return;
            }
        }
        self.save();
    }

    /// The diagnostics put together: shown whole, with room for the user's own words and pictures, and sent if
    /// they agree.
    fn send_report(&mut self, report: String) {
        let lang = self.lang;
        let asked = super::ask::Asked {
            title: pick(lang, "发送诊断信息", "Send diagnostics"),
            intro: pick(
                lang,
                "以下是将发送至 Glance（glancepc.com）的全部内容：问题描述、所添加的截图，以及底部的诊断信息（本机硬件、Glance 读取的数值及近期日志）。不包含任何文件、账号或网络地址。",
                "Everything below is sent to Glance (glancepc.com): your description, the screenshots you add, and the diagnostics at the bottom (this PC's hardware, the values Glance reads, and Glance's recent log). No files, accounts or network addresses.",
            ),
            own: Some(super::ask::Own {
                words: pick(lang, "问题描述", "Description"),
                needed: true,
                hint: pick(lang, "例如：主板温度未显示，或风扇转速与其他软件不一致", "For example: the motherboard temperature is missing, or a fan speed differs from another program"),
                pictures: pick(lang, "截图（选填，最多 3 张）", "Screenshots (optional, up to 3)"),
                add: pick(lang, "添加截图", "Add screenshot"),
                ways: pick(lang, "单击选择、拖入窗口，或按 Ctrl+V 粘贴", "Click to choose, drop here, or paste with Ctrl+V"),
                paste: pick(lang, "粘贴剪贴板中的截图", "Paste from clipboard"),
                waiting: pick(lang, "剪贴板中有截图，按 Ctrl+V 即可粘贴", "There is a screenshot on the clipboard. Press Ctrl+V to paste it"),
                kinds: pick(lang, "图片", "Pictures"),
            }),
            option: None,
            sent: Some((pick(lang, "诊断信息", "Diagnostics"), &report)),
            from_end: false,
            yes: pick(lang, "发送", "Send"),
            no: pick(lang, "取消", "Cancel"),
            dark: self.dark,
        };
        if let Some(said) = super::ask::show(self.hwnd, &asked) {
            // (Their words first, set off from what Glance says of the PC.)
            let report = if said.words.is_empty() { report } else { format!("The user says: {}

{report}", said.words) };
            self.sent = None;
            self.sending = Some(std::thread::spawn(move || crate::diagnostics::send(&report, &said.words, &said.pictures)));
        }
    }

    /// The thread of the report `id` sent from here, opened in its window (see `ask::thread`), over this one, as a
    /// conversation the user adds to: their words and pictures, and, if they choose, fresh diagnostics (shown first,
    /// see `add_with_diagnostics`). Read, as it is shown.
    fn open_thread(&mut self, id: &str) {
        if self.thread.is_some() {
            return;
        }
        let Some(report) = crate::reports::list().into_iter().find(|report| report.id == id) else { return };
        let Some(window) = super::ask::thread::open(self.hwnd, THREAD_TOLD, thread_of(self.lang, &report), &thread_talk(self.lang, self.dark)) else { return };
        // What is being added to it already (sent before it was last closed): shown as being sent.
        if self.adding.as_ref().is_some_and(|(adding, _)| adding == id) || self.adding_asked.as_ref().is_some_and(|(asked, _)| asked == id) {
            super::ask::thread::sending(window, pick(self.lang, "正在发送…", "Sending…"));
        }
        crate::reports::read(id);
        self.followed = crate::reports::list();
        self.thread = Some((id.to_string(), window, report));
        self.next_frame = Instant::now();
    }

    /// The window of the thread of the report `id`, if it is the one open.
    fn thread_window(&self, id: &str) -> Option<HWND> {
        self.thread.as_ref().filter(|(open, ..)| open == id).map(|(_, window, _)| *window)
    }

    /// The thread open, as the reports sent are now (`followed`): given again to its window if anything was said in
    /// it since, and read.
    fn follow_thread(&mut self) {
        let Some((id, window, shown)) = &self.thread else { return };
        let Some(report) = self.followed.iter().find(|report| report.id == *id) else { return };
        if report.thread == shown.thread {
            return;
        }
        let (id, window, report) = (id.clone(), *window, report.clone());
        super::ask::thread::update(window, thread_of(self.lang, &report));
        crate::reports::read(&id);
        self.followed = crate::reports::list();
        self.thread = Some((id, window, report));
    }

    /// What the user wrote in the thread open, sent, as its window told: with fresh diagnostics, those put together
    /// first and shown whole (see `tick`), and without them at once, on a thread of its own. One addition at a time.
    fn send_in_thread(&mut self) {
        let Some((id, window)) = self.thread.as_ref().map(|(id, window, _)| (id.clone(), *window)) else { return };
        if self.adding.is_some() || self.adding_asked.is_some() || self.reporting.is_some() {
            return;
        }
        let Some(said) = super::ask::thread::said(window) else { return };
        let lang = self.lang;
        self.added = None;
        if said.option {
            super::ask::thread::sending(window, pick(lang, "正在收集诊断信息…", "Collecting diagnostics…"));
            self.adding_asked = Some((id, said));
            self.reporting = Some((ReportFor::Add, std::thread::spawn(crate::diagnostics::report)));
        } else {
            super::ask::thread::sending(window, pick(lang, "正在发送…", "Sending…"));
            self.adding = Some((id.clone(), std::thread::spawn(move || crate::reports::add(&id, &said.words, None, &said.pictures))));
        }
        self.next_frame = Instant::now();
    }

    /// The report of the thread open closed by the user, or opened again, as its window told and as it stands: on a
    /// thread of its own, while nothing is being sent to it.
    fn turn_in_thread(&mut self) {
        let Some((id, window)) = self.thread.as_ref().map(|(id, window, _)| (id.clone(), *window)) else { return };
        if self.turning.is_some() || self.adding.as_ref().is_some_and(|(adding, _)| *adding == id) || self.adding_asked.as_ref().is_some_and(|(asked, _)| *asked == id) {
            return;
        }
        let Some(close) = self.followed.iter().find(|report| report.id == id).map(crate::reports::Report::closable) else { return };
        super::ask::thread::sending(window, if close { pick(self.lang, "正在关闭…", "Closing…") } else { pick(self.lang, "正在重新打开…", "Reopening…") });
        self.turning = Some((id.clone(), close, std::thread::spawn(move || crate::reports::turn(&id, close))));
        self.next_frame = Instant::now();
    }

    /// The thread open, closed by the user: its window taken down, it read, and the reports as they are now.
    fn close_thread(&mut self) {
        let Some((id, window, _)) = self.thread.take() else { return };
        super::ask::thread::close(window);
        crate::reports::read(&id);
        self.followed = crate::reports::list();
        self.next_frame = Instant::now();
    }

    /// The fresh diagnostics the user chose to add to a report, put together: shown whole (over its thread's window,
    /// if it is open), and sent with what they added if they agree. Nothing is sent if they do not.
    fn add_with_diagnostics(&mut self, report: String) {
        let Some((id, said)) = self.adding_asked.take() else { return };
        let lang = self.lang;
        let window = self.thread_window(&id);
        let intro = match lang {
            Lang::Zh => format!("以下诊断信息将连同补充说明与截图一并发送至反馈 {id}。不包含任何文件、账号或网络地址。"),
            Lang::En => format!("These diagnostics go to report {id}, with the details and screenshots you added. No files, accounts or network addresses."),
        };
        let asked = super::ask::Asked {
            title: pick(lang, "发送诊断信息", "Send diagnostics"),
            intro: &intro,
            own: None,
            option: None,
            sent: Some((pick(lang, "诊断信息", "Diagnostics"), &report)),
            from_end: false,
            yes: pick(lang, "发送", "Send"),
            no: pick(lang, "取消", "Cancel"),
            dark: self.dark,
        };
        if super::ask::show(window.unwrap_or(self.hwnd), &asked).is_some() {
            if let Some(window) = window {
                super::ask::thread::sending(window, pick(lang, "正在发送…", "Sending…"));
            }
            self.adding = Some((id.clone(), std::thread::spawn(move || crate::reports::add(&id, &said.words, Some(&report), &said.pictures))));
            self.next_frame = Instant::now();
        } else if let Some(window) = window {
            super::ask::thread::writing(window);
        }
    }

    /// Claude Code's status line brought to the Claude source's switch, `on` (see `statusline::follow`): what came of
    /// it said under the source (see `claude_said`).
    fn claude_follow(&mut self, on: bool) {
        let done = crate::ai::statusline::follow(on);
        if let Err(error) = &done {
            crate::journal::note(format!("Claude Code's status line: {} failed ({error})", if on { "putting Glance in" } else { "taking Glance out" }));
        }
        self.claude_failed = done.is_err().then_some(on);
        self.claude_limits = crate::ai::statusline::standing();
    }

    /// What the Claude source says under its name: where its tokens come from, and how its limits are read (through
    /// Claude Code's status line, while it is on: see `ai::statusline`), or what kept them from being.
    fn claude_said(&self) -> String {
        use crate::ai::statusline::Standing;
        let p = |zh, en| pick(self.lang, zh, en).to_string();
        match (self.claude_failed, self.claude_limits, self.module_on(crate::ai::statusline::SOURCE)) {
            (Some(true), _, _) => p("未能写入 Claude Code 的设置文件，额度未接入", "Couldn't write Claude Code's settings. Limits not connected"),
            (Some(false), _, _) => p("Claude Code 的状态栏仍在使用 Glance，原有的状态栏未恢复", "Claude Code's status line still uses Glance. The earlier one wasn't put back"),
            (None, Standing::NoClaude, _) => p("来自 Claude Code", "From Claude Code"),
            (None, Standing::In, _) => p("来自 Claude Code。额度通过其状态栏读取", "From Claude Code. Limits are read through its status line"),
            (None, Standing::Out, true) => p("来自 Claude Code。关闭后再次开启，即可通过其状态栏读取额度", "From Claude Code. Turn it off and on again to read limits through its status line"),
            (None, Standing::Out, false) => p("来自 Claude Code。开启后通过其状态栏读取额度，原有的状态栏照常显示", "From Claude Code. When on, limits are read through its status line, which shows as before"),
        }
    }

    /// Installs NetEase Cloud Music's lyrics plugin, or takes it back (`work`), once the user agrees to what it does,
    /// on another thread (see `paint_list`).
    fn netease_asked(&mut self, work: NetEaseWork) {
        let Some(netease) = self.netease.clone() else { return };
        let lang = self.lang;
        let folder = netease.folder.display().to_string();
        let plugins = crate::netease::plugin_folder().display().to_string();
        let ours = self.settings.netease_loader;
        let (title, intro, yes) = match (work, lang) {
            (NetEaseWork::Install, Lang::Zh) => {
                let mut intro = format!("将安装以下开源项目（GPL-3.0 许可），文件取自 Glance 网站的副本或该项目在 GitHub 发布的版本，安装前核对 SHA-256 校验值。\n\nInfLink-rs 3.4.0：使网易云音乐提供播放进度的插件，放入 {plugins}。");
                if !netease.has_loader() {
                    intro += &format!("\nBetterNCM 1.3.4：网易云音乐的插件加载器，以 msimg32.dll 为名放入网易云音乐的安装目录 {folder}。该目录需要管理员权限时，Windows 会请求确认。");
                }
                intro += "\n\n另将放入 Glance 自带的插件 Glance Icon Row（MIT 许可，无需下载），使 BetterNCM 按钮与网易云音乐右上角的其他图标排在同一行。";
                if !netease.tested() {
                    intro += &format!("\n\n当前网易云音乐版本 {} 未经 InfLink-rs 测试，插件可能无法正常工作。", netease.version());
                }
                intro += "\n\n安装后可随时在此处移除。";
                ("安装网易云音乐歌词插件？", intro, "安装")
            }
            (NetEaseWork::Install, Lang::En) => {
                let mut intro = format!("These open-source projects (GPL-3.0) will be installed. Each is downloaded from Glance's site or from the project's releases on GitHub, and verified with SHA-256 first.\n\nInfLink-rs 3.4.0, the plugin that lets NetEase Cloud Music report its playback position, goes in {plugins}.");
                if !netease.has_loader() {
                    intro += &format!("\nBetterNCM 1.3.4, NetEase Cloud Music's plugin loader, goes in its folder {folder} as msimg32.dll. If that folder requires administrator rights, Windows asks first.");
                }
                intro += "\n\nGlance's own plugin, Glance Icon Row (MIT, nothing downloaded), goes there too. It keeps the BetterNCM button on the same row as NetEase Cloud Music's other top-right icons.";
                if !netease.tested() {
                    intro += &format!("\n\nInfLink-rs hasn't been tested with this version of NetEase Cloud Music ({}). It may not work.", netease.version());
                }
                intro += "\n\nYou can remove it here at any time.";
                ("Install the NetEase Cloud Music lyrics plugin?", intro, "Install")
            }
            (NetEaseWork::Remove, Lang::Zh) => {
                let mut intro = format!("将删除 {plugins} 中的 InfLink-rs 插件和 Glance Icon Row 插件。");
                if ours {
                    intro += &format!("\nGlance 放入 {folder} 的 BetterNCM 加载器（msimg32.dll）也将删除。该目录需要管理员权限时，Windows 会请求确认。");
                }
                intro += "\n\n网易云音乐正在运行时，将先关闭，移除后重新打开。";
                ("移除网易云音乐歌词插件？", intro, "移除")
            }
            (NetEaseWork::Remove, Lang::En) => {
                let mut intro = format!("The InfLink-rs and Glance Icon Row plugins will be deleted from {plugins}.");
                if ours {
                    intro += &format!("\nThe BetterNCM loader (msimg32.dll) that Glance put in {folder} will be deleted too. If that folder requires administrator rights, Windows asks first.");
                }
                intro += "\n\nIf NetEase Cloud Music is running, it will be closed first and reopened afterward.";
                ("Remove the NetEase Cloud Music lyrics plugin?", intro, "Remove")
            }
            (NetEaseWork::IconRow, Lang::Zh) => (
                "更新网易云音乐歌词插件？",
                format!("将在 {plugins} 中放入 Glance 自带的插件 Glance Icon Row（MIT 许可，无需下载），使 BetterNCM 按钮与网易云音乐右上角的其他图标排在同一行。移除歌词插件时将一并删除。\n\n重新启动网易云音乐后生效。"),
                "更新",
            ),
            (NetEaseWork::IconRow, Lang::En) => (
                "Update the NetEase Cloud Music lyrics plugin?",
                format!("Glance's own plugin, Glance Icon Row (MIT, nothing downloaded), will be placed in {plugins}. It keeps the BetterNCM button on the same row as NetEase Cloud Music's other top-right icons, and is removed along with the lyrics plugin.\n\nTakes effect after NetEase Cloud Music restarts."),
                "Update",
            ),
        };
        let asked = super::ask::Asked { title, intro: &intro, own: None, option: None, sent: None, from_end: false, yes, no: pick(lang, "取消", "Cancel"), dark: self.dark };
        if super::ask::show(self.hwnd, &asked).is_none() {
            return;
        }
        self.netease_failed = None;
        self.netease_work = Some((
            work,
            std::thread::spawn(move || match work {
                NetEaseWork::Install => crate::netease::install(&netease).map(|ours| (ours, crate::netease::running(&netease))),
                NetEaseWork::Remove => crate::netease::remove(&netease, ours).map(|()| (false, false)),
                NetEaseWork::IconRow => crate::netease::put_icon_row().map(|()| (false, crate::netease::running(&netease))),
            }),
        ));
        self.next_frame = Instant::now();
    }

    /// A module's title and what it describes on this machine.
    fn module(&self, id: &str) -> (String, Option<String>) {
        if let Some(bare) = id.strip_prefix(WORKBENCH) {
            return self.module(bare);
        }
        let (lang, info) = (self.lang, &crate::app().info());
        let p = |zh, en| pick(lang, zh, en).to_string();
        match id {
            "ai:today" => return (p("今日用量", "Today"), Some(p("各来源今日的 Token 用量及其变化", "Today's tokens by source, and how they grew"))),
            "ai:claude" => return ("Claude".into(), Some(self.claude_said())),
            "ai:codex" => return ("ChatGPT".into(), Some(p("来自 Codex", "From Codex"))),
            "ai:qwen" => return ("Qwen".into(), Some(p("来自 Qwen Code", "From Qwen Code"))),
            "ai:workbuddy" => return ("WorkBuddy".into(), Some(p("来自 WorkBuddy 与 CodeBuddy", "From WorkBuddy and CodeBuddy"))),
            "ai:deepseek" => return ("DeepSeek".into(), Some(p("来自 DeepSeek 开放平台", "From the DeepSeek platform"))),
            "ai:kimi" => return ("Kimi".into(), Some(p("来自 Kimi Code", "From Kimi Code"))),
            "ai:moonshot" => return ("Moonshot".into(), Some(p("来自 Moonshot AI 开放平台", "From the Moonshot AI platform"))),
            "ai:glm" => return ("GLM".into(), Some(p("来自智谱 GLM Coding Plan 与 ZCode", "From Zhipu GLM Coding Plan and ZCode"))),
            "ai:minimax" => return ("MiniMax".into(), Some(p("来自 MiniMax Token Plan、开放平台与 MiniMax Code", "From MiniMax Token Plan, its platform and MiniMax Code"))),
            "ai:volcengine" => return (p("火山方舟", "Volcengine Ark"), Some(p("来自火山方舟 Coding Plan", "From Volcengine Ark Coding Plan"))),
            "ai:openrouter" => return ("OpenRouter".into(), None),
            "ai:google" => return ("Google".into(), Some(p("来自 Antigravity，运行时读取", "From Antigravity, read while it runs"))),
            "ai:grok" => return ("Grok".into(), Some(p("来自 Grok CLI 与 xAI API", "From Grok CLI and the xAI API"))),
            "ai:cursor" => return ("Cursor".into(), None),
            _ => {}
        }
        if let Some(group) = id.strip_prefix(OVERLAY) {
            return match group {
                "frames" => (p("帧率", "Frame rate"), Some(p("没有游戏运行时显示“—”", "“—” when no game is running"))),
                "cpu" => ("CPU".into(), None),
                "gpu" => ("GPU".into(), None),
                "memory" => (p("内存", "Memory"), None),
                "vram" => (p("显存", "Video memory"), None),
                "drives" => (p("硬盘温度", "Drive temperature"), Some(p("硬盘编号与“磁盘管理”中的一致", "Drives are numbered as in Disk Management"))),
                "network" => (p("网速", "Network"), None),
                "clock" => (p("时间", "Time"), None),
                "played" => (p("游玩时长", "Time played"), Some(p("本次游戏的时长，精确到秒。没有游戏运行时显示“—”", "This session's length, to the second. “—” when no game is running"))),
                "battery" => (p("电池", "Battery"), None),
                _ => (p("麦克风", "Microphone"), Some(p("默认麦克风是否静音", "Whether the default microphone is muted"))),
            };
        }
        match id {
            "cpu" => ("CPU".into(), Some(super::text::chip(&info.cpu_name))),
            _ if id.starts_with("gpu:") => ("GPU".into(), info.gpu_of(id).map(|i| super::text::chip(&info.gpus[i].name))),
            "memory" => (p("内存", "Memory"), info.memory_modules.clone()),
            "network" => (p("网络", "Network"), Some(info.network_adapter.clone().unwrap_or_else(|| p("所有物理网卡的上传与下载速度", "Upload and download across all physical adapters")))),
            "disk" => (p("磁盘", "Disk"), (!info.drives.is_empty()).then(|| info.drives.join(pick(lang, "、", ", ")))),
            "processes" => (p("进程", "Processes"), Some(p("在面板上单击表头可排序", "Click a column heading on the panel to sort"))),
            "storage" => (p("存储", "Storage"), Some(p("各分区的剩余空间与所选文件夹的大小", "Free space on each drive and the size of chosen folders"))),
            "board" => (p("主板", "Motherboard"), board_said(crate::app().controller.seen.lock().unwrap().board.is_some(), &info.board, lang)),
            "battery" => (p("电池", "Battery"), None),
            "devices" => (p("设备", "Devices"), Some(p("蓝牙、罗技、2.4G 接收器与 Xbox 设备的电量，有设备连接时显示", "Battery of Bluetooth, Logitech, 2.4 GHz receiver and Xbox devices, shown while one is connected"))),
            "game" => (p("游戏", "Game"), Some(p("全屏游戏的帧率与资源占用", "A fullscreen game's frame rate and resource use"))),
            "docker" => ("Docker".into(), Some(p("仅在 Docker 运行时显示", "Shown only while Docker runs"))),
            "ports" => (p("端口", "Ports"), Some(p("正在监听的端口及其程序", "Listening ports and the programs that own them"))),
            "wsl" => ("WSL".into(), Some(p("仅在 WSL 运行时显示，不会启动或唤醒发行版", "Shown only while WSL runs, without starting or waking a distribution"))),
            "time" => (p("时间与媒体", "Time and media"), None),
            "station" => (p("中转站", "Station"), Some(p("临时存放拖入的内容与最近复制的内容", "Holds what you drop in for a while, and what you copied lately"))),
            "lyrics" => (
                p("音乐", "Music"),
                Some(p(
                    "正在播放的歌曲与滚动歌词。在线查找歌词时会发送歌名",
                    "What is playing, with scrolling lyrics. The track title is sent to find lyrics online",
                )),
            ),
            "notes" => (p("便签", "Notes"), Some(p("每条保存为一个 Markdown 文件", "Each saved as a Markdown file"))),
            "todo" => (
                p("待办", "To-do"),
                Some(p(
                    "保存在便签文件夹的“待办.md”中",
                    "Saved in “To-do.md” in the notes folder",
                )),
            ),
            "apps" => (p("快捷启动", "Quick launch"), None),
            "calendar" => (p("日历", "Calendar"), None),
            "search" => (p("搜索", "Search"), None),
            _ => (p("系统", "System"), None),
        }
    }

    /// Whether module `id` is on.
    fn module_on(&self, id: &str) -> bool {
        if let Some(bare) = id.strip_prefix(WORKBENCH) {
            return self.prefs.workbench.iter().any(|entry| entry.id == bare && entry.on);
        }
        if id.starts_with(AI) {
            return self.prefs.ai.iter().any(|entry| entry.id == id && entry.on);
        }
        match id.strip_prefix(OVERLAY) {
            Some(group) => self.settings.overlay.groups.iter().any(|entry| entry.id == group && entry.on),
            None => self.prefs.modules.iter().any(|entry| entry.id == id && entry.on),
        }
    }

    /// Whether module `id`'s setting `field` is in force: the module on, or in force with it off.
    fn choice_on(&self, id: &str, field: Field) -> bool {
        holds_off(field) || self.module_on(id)
    }

    /// The list a row's module (`id`) is in, the readings', the workbench's, the AI component's or the overlay's, and
    /// its id there.
    fn list<'a>(&mut self, id: &'a str) -> (&mut Vec<super::prefs::ModuleEntry>, &'a str) {
        if let Some(bare) = id.strip_prefix(WORKBENCH) {
            return (&mut self.prefs.workbench, bare);
        }
        if id.starts_with(AI) {
            return (&mut self.prefs.ai, id);
        }
        match id.strip_prefix(OVERLAY) {
            Some(group) => (&mut self.settings.overlay.groups, group),
            None => (&mut self.prefs.modules, id),
        }
    }

    /// Whether item `name` of a row's module `id` is chosen.
    fn item_on(&self, id: &str, name: &str) -> bool {
        if let Some(on) = self.settings_item(id, name) {
            return on;
        }
        // (One on in Chinese only: as the language is, unless it was switched.)
        let (list, bare) = match id.strip_prefix(WORKBENCH) {
            Some(bare) => (&self.prefs.workbench, bare),
            None => (&self.prefs.modules, id),
        };
        if prefs::chinese(bare, name) {
            return prefs::by_language(list, bare, name, self.lang);
        }
        if let Some(bare) = id.strip_prefix(WORKBENCH) {
            return prefs::shows_in(&self.prefs.workbench, bare, name);
        }
        if id.starts_with(AI) {
            return prefs::shows_in(&self.prefs.ai, id, name);
        }
        match id.strip_prefix(OVERLAY) {
            Some(group) => super::overlay::shows(&self.settings.overlay.groups, group, name),
            None => self.prefs.shows(id, name),
        }
    }

    /// Turns module `id`'s item `name` on or off (kept as it is saved).
    fn set_item(&mut self, id: &str, name: &str, on: bool) {
        match (id.strip_prefix(OVERLAY), id.strip_prefix(WORKBENCH)) {
            _ if self.settings_item(id, name).is_some() => match name {
                "history" => self.settings.station.history = on,
                "remind" => self.settings.todo_remind = on,
                "names" => self.settings.apps_named = on,
                _ => self.settings.station.recent = on,
            },
            (Some(group), _) => super::overlay::set_item(&mut self.settings.overlay.groups, group, name, on),
            (None, Some(bare)) => prefs::set_item_in(&mut self.prefs.workbench, bare, name, on),
            (None, None) if id.starts_with(AI) => prefs::set_item_in(&mut self.prefs.ai, id, name, on),
            (None, None) => self.prefs.set_item(id, name, on),
        }
    }

    /// The settings of module `id` (bare) its card lists.
    fn fields_here(&self, id: &str) -> impl Iterator<Item = Field> + '_ {
        module_fields(id).iter().copied()
    }

    /// The items of Glance's settings, not of what the panel shows (`id` their module, and the workbench's): the
    /// station's, what is copied kept and the files come lately listed (see `settings::StationSettings`); the to-dos'
    /// reminders (see `remind`).
    fn settings_item(&self, id: &str, name: &str) -> Option<bool> {
        match (id.trim_start_matches(WORKBENCH), name) {
            ("station", "history") => Some(self.settings.station.history),
            ("station", "recent") => Some(self.settings.station.recent),
            ("todo", "remind") => Some(self.settings.todo_remind),
            ("apps", "names") => Some(self.settings.apps_named),
            _ => None,
        }
    }

    /// The items of module `id` this machine has shown it can read: only
    /// those are listed.
    fn items_here(&self, id: &str) -> Vec<String> {
        // (The time module's °F with its weather alone, as that module of the workbench, or of the readings, has it.)
        let (list, bare) = match id.strip_prefix(WORKBENCH) {
            Some(bare) => (&self.prefs.workbench, bare),
            None => (&self.prefs.modules, id),
        };
        if bare == "time" && !prefs::shows_in(list, "time", "weather") {
            return self.items_of(id).into_iter().filter(|name| name != "fahrenheit").collect();
        }
        self.items_of(id)
    }

    /// As `items_here`, whatever the others are switched to.
    fn items_of(&self, id: &str) -> Vec<String> {
        if let Some(bare) = id.strip_prefix(WORKBENCH) {
            return self.items_of(bare);
        }
        if id.starts_with(AI) {
            return prefs::items(id).iter().map(|item| item.name.to_string()).collect();
        }
        if id == "station" {
            return ["history", "recent"].map(String::from).to_vec();
        }
        if id == "todo" {
            return vec!["remind".into()];
        }
        if id == "apps" {
            return vec!["names".into()];
        }
        // An overlay's group of one item has no card: its switch is the item's. (The drives': one for each drive
        // that has told its temperature.)
        if let Some(group) = id.strip_prefix(OVERLAY) {
            let items: Vec<String> = match group {
                "drives" => crate::app().controller.seen.lock().unwrap().drives.iter().map(|(id, _)| super::overlay::drive_item(*id)).collect(),
                _ => super::overlay::GROUPS.iter().find(|(g, _)| *g == group).map_or(Vec::new(), |(_, items)| items.iter().map(|(name, _)| name.to_string()).collect()),
            };
            return if items.len() > 1 { items } else { Vec::new() };
        }
        let app = crate::app();
        let seen = app.controller.seen.lock().unwrap();
        let info = &app.info();
        let gpu = info.gpu_of(id).map(|index| (&info.gpus[index], seen.gpus.get(index).cloned().unwrap_or_default()));
        // A module this machine has shown nothing of (no battery, no board
        // sensors, a GPU not read) has no lane, and nothing to set.
        let present = match id.split(':').next().unwrap_or(id) {
            "battery" => seen.battery,
            "board" => seen.board.is_some(),
            "gpu" => gpu.as_ref().is_some_and(|(_, seen)| seen.present),
            _ => true,
        };
        if !present {
            return Vec::new();
        }
        prefs::items(id)
            .iter()
            .map(|item| item.name)
            .filter(|name| match (id.split(':').next().unwrap_or(id), *name) {
                (_, "chart") => true,
                ("cpu", "temp") => seen.cpu_temp,
                ("cpu", "clock") => seen.cpu_clock,
                ("cpu", "power") => seen.cpu_power,
                ("cpu", "fans") => seen.board.as_ref().is_some_and(|board| !board.turning.is_empty()),
                ("cpu", "ccds") => seen.ccds.len() > 1,
                ("cpu", "threads") => seen.threads > 0,
                ("gpu", name) => gpu.as_ref().is_some_and(|(info, seen)| match name {
                    "temp" => seen.temp,
                    "vram" => info.memory() > 0,
                    "clock" => seen.clock,
                    "power" => seen.power,
                    "fan" => seen.fan,
                    "hotspot" => seen.hot_spot,
                    "memtemp" => seen.memory_temp,
                    "shared" => info.shared_total > 0 && !info.integrated,
                    _ => !seen.engines.is_empty(),
                }),
                ("memory", "dimms") => seen.dimms > 0,
                ("memory", "speed") => info.memory_speed.is_some(),
                ("battery", "power") => seen.battery_power,
                ("battery", "health") => seen.battery_health,
                ("network", "address") => seen.address || seen.ipv6,
                ("network", "gateway") => seen.gateway,
                ("network", "wifi") => seen.wifi,
                ("network", "link") => seen.link,
                ("disk", "drives") => !seen.drives.is_empty() || info.drives.len() > 1,
                ("disk", "rates") => info.drives.len() > 1,
                ("disk", "active") => seen.disk_active,
                ("storage", "volumes") => !seen.volumes.is_empty(),
                ("time", "lyrics") => prefs::LYRICS_OFFERED,
                _ => true,
            })
            .flat_map(|name| match (id, name) {
                // A switch for each sensor the board has shown (for the CPU's, each fan seen turning: a header with
                // none on it reads 0).
                ("board", "temps" | "fans") | ("cpu", "fans") => {
                    let board = seen.board.clone().unwrap_or_default();
                    let sensors = match (id, name) {
                        (_, "temps") => board.temps,
                        ("cpu", _) => board.fans.into_iter().filter(|fan| board.turning.contains(fan)).collect(),
                        _ => board.fans,
                    };
                    sensors.into_iter().map(|sensor| format!("{name}:{sensor}")).collect()
                }
                // A switch for each drive.
                ("storage", "volumes") => seen.volumes.iter().map(|volume| format!("volumes:{volume}")).collect(),
                _ => vec![name.to_string()],
            })
            .collect()
    }

    /// Whether module `id` has a card to open: items, or choices of its own, or keys to give (an AI provider read by its
    /// tool's sign-in alone, as Google's through Antigravity, has none: no chevron that opens nothing).
    fn opens(&self, id: &str) -> bool {
        id == STORAGE || leads_to(id).is_some() || !module_fields(id.trim_start_matches(WORKBENCH)).is_empty() || !self.items_here(id).is_empty() || super::view::ai::provider_of(id).is_some_and(|provider| !provider.fields.is_empty())
    }

    /// The key of the AI provider whose lane is module `id`, its field `field`, and where it is taken from.
    fn ai_key(&self, id: &str, field: usize) -> Option<(&'static crate::ai::providers::Field, crate::ai::keys::Kept)> {
        let field = super::view::ai::provider_of(id)?.fields.get(field)?;
        let kept = self.ai_keys.iter().find(|(of, _)| *of == field.id).map_or(crate::ai::keys::Kept::None, |(_, kept)| *kept);
        Some((field, kept))
    }

    /// A provider's key's row: what it is called, and where it is taken from (only ever sent to its provider).
    fn ai_key_words(&self, id: &str, field: usize) -> Option<(&'static str, String)> {
        let (key, kept) = self.ai_key(id, field)?;
        let lang = self.lang;
        let name = match key.id {
            "volcengine-access" => "Access Key ID",
            "volcengine-secret" => "Secret Access Key",
            "xai-management" => pick(lang, "管理密钥", "Management key"),
            _ => pick(lang, "API 密钥", "API key"),
        };
        if let Some((.., given)) = self.ai_key_failed.as_ref().filter(|(lane, at, _)| lane == id && *at == field) {
            let words = if *given { pick(lang, "密钥未能保存，请重新粘贴", "Couldn't save the key. Paste it again") } else { pick(lang, "密钥未能移除", "Couldn't remove the key") };
            return Some((name, words.into()));
        }
        let provider = super::view::ai::Source::of(id).map_or("", |source| source.name(lang));
        // (A space between Chinese and a Latin name, none before a Chinese one.)
        let to = if provider.starts_with(|c: char| c.is_ascii()) { format!(" {provider}") } else { provider.to_string() };
        let words = match (kept, lang) {
            (crate::ai::keys::Kept::Env(variable), Lang::Zh) => format!("取自环境变量 {variable}，粘贴的密钥优先，仅发送给{to}"),
            (crate::ai::keys::Kept::Env(variable), Lang::En) => format!("Uses the {variable} environment variable unless a key is pasted. Sent only to {provider}"),
            (_, Lang::Zh) => format!("加密保存在本机，仅发送给{to}"),
            (_, Lang::En) => format!("Stored encrypted on this PC. Sent only to {provider}"),
        };
        Some((name, words))
    }

    /// Whether the page of the provider's site its keys are made at is offered beside its key `field` (the provider's
    /// lane module `id`): where that key is not set, and none before it is not (it is offered once).
    fn offers_key_page(&self, id: &str, field: usize) -> bool {
        let unset = |field: usize| self.ai_key(id, field).is_some_and(|(_, kept)| kept == crate::ai::keys::Kept::None);
        unset(field) && !(0..field).any(unset)
    }

    /// How wide the button offering it is (see `button`).
    fn key_page_width(&self) -> f32 {
        self.gfx.measure(pick(self.lang, "获取密钥", "Get a key"), Font::new(Family::Segoe, 14.0, 400.0)) + 2.0 * BUTTON_PAD
    }

    /// One of a provider's keys written in its row (see `Named::Key`): begun empty, the one given never shown.
    fn begin_key(&mut self, id: String, field: usize) {
        self.end_rename(true);
        self.begin_naming(Named::Key(id, field), "", KEY_MOST);
    }

    /// The key written for the provider whose lane is module `id` (its field `field`) kept, where something was
    /// written (nothing: left as it was), its lane turned on; or (none) the one given taken away.
    fn keep_key(&mut self, id: &str, field: usize, written: Option<&str>) {
        let Some((key, _)) = self.ai_key(id, field) else { return };
        let written = written.map(str::trim);
        if written == Some("") {
            return;
        }
        if let Err(error) = crate::ai::keys::give(key.id, written.unwrap_or_default()) {
            // (Its lane, and those kept, as they were.)
            crate::journal::note(format!("An AI provider's key could not be kept ({error})"));
            self.ai_key_failed = Some((id.to_string(), field, written.is_some()));
            self.next_frame = Instant::now();
            return;
        }
        self.ai_key_failed = None;
        if written.is_some() {
            if let Some(entry) = self.prefs.ai.iter_mut().find(|entry| entry.id == id && !entry.on) {
                entry.on = true;
                self.save();
            }
        }
        self.ai_keys = ai_keys_kept();
        crate::ai::keys_changed();
        // (Found now: kept as found, that its lane, turned off later, is not turned on again.)
        if crate::app().follow_ai_found() {
            let now = crate::app().settings.lock().unwrap().clone();
            self.take(now);
            self.claude_limits = crate::ai::statusline::standing();
        }
        self.next_frame = Instant::now();
    }

    /// What an item of module `id` is called, and a word on it.
    fn item_label(&self, id: &str, name: &str) -> (Cow<'static, str>, Option<Cow<'static, str>>) {
        let id = id.trim_start_matches(WORKBENCH);
        match name.split_once(':') {
            // A drive, by its letter.
            Some(("volumes", volume)) => (Cow::Owned(volume.to_string()), None),
            // A disk, by its number and its name.
            Some(("drive", number)) => {
                let named = crate::app().controller.seen.lock().unwrap().drives.iter().find(|(id, _)| id.to_string() == number).map(|(_, name)| name.clone());
                let disk = format!("{} {number}", pick(self.lang, "磁盘", "Disk"));
                (Cow::Owned(named.map_or(disk.clone(), |name| format!("{disk} · {name}"))), None)
            }
            // One of the board's sensors, by its name on the panel (the one the user gave it, if they did).
            Some((group, sensor)) => (Cow::Owned(self.prefs.sensor_name(&crate::app().info().board, group, sensor, self.lang)), None),
            None => {
                let (label, word) = self.module_item_label(id, name);
                (Cow::Borrowed(label), self.item_now(id, name, word).or(word.map(Cow::Borrowed)))
            }
        }
    }

    /// The word on an item that tells what the item shows as it is now, where it does: the network's addresses and its
    /// link speed (after the item's own word `word`, if it has one).
    fn item_now(&self, id: &str, name: &str, word: Option<&'static str>) -> Option<Cow<'static, str>> {
        if id != "network" {
            return None;
        }
        let latest = crate::app().controller.history.latest()?;
        let network = latest.network.as_ref()?;
        let now: Vec<String> = match name {
            "address" => [network.ipv4.clone(), network.ipv6.clone()].into_iter().flatten().collect(),
            "gateway" => network.gateway.clone().into_iter().collect(),
            "link" => (network.link_bps > 0).then(|| crate::ui::text::link_speed(network.link_bps)).into_iter().collect(),
            _ => return None,
        };
        (!now.is_empty()).then(|| Cow::Owned(now_said(self.lang, word, &now)))
    }

    /// What one of the items every module of kind `id` has is called, and a word on it.
    fn module_item_label(&self, id: &str, name: &str) -> (&'static str, Option<&'static str>) {
        let p = |zh, en| pick(self.lang, zh, en);
        match (id.split(':').next().unwrap_or(id), name) {
            ("overlay", "fps") => (p("帧率", "Frame rate"), None),
            ("overlay", "time") => (p("时间", "Time"), None),
            ("station", "history") => (p("记录最近复制", "Record copied items"), Some(p("关闭后不再记录，已有记录保留", "When off, nothing new is recorded. Existing items are kept"))),
            ("station", "recent") => (p("列出最近文件", "List recent files"), None),
            ("apps", "names") => (p("始终显示名称", "Always show names"), Some(p("图标下方显示名称，不再显示角标", "Show names under icons instead of tags"))),
            ("todo", "remind") => (p("到时提醒", "Remind when due"), Some(p("通过 Windows 通知提醒设了日期的待办，Glance 运行时有效", "Windows notifications remind you of dated to-dos while Glance runs"))),
            ("time", "lunar") => (p("农历", "Lunar date"), Some(p("日期后显示农历日、节气与传统节日", "Shows the lunar day, solar term and festival after the date"))),
            ("time", "weather") => (p("天气", "Weather"), Some(p("天气来自 Open-Meteo，城市与地名来自 OpenStreetMap，开启后会发送本机的大致位置", "Weather from Open-Meteo, cities and place names from OpenStreetMap. When on, this PC's approximate location is sent"))),
            ("time", "fahrenheit") => (p("华氏度", "Fahrenheit"), Some(p("温度以 °F 显示", "Temperatures in °F"))),
            ("calendar", "lunar") => (p("农历", "Lunar calendar"), Some(p("在日期下方显示农历日、节气与传统节日", "Shows the lunar day, solar term and festival under each date"))),
            ("calendar", "holidays") => (p("节假日安排", "Holidays in China"), Some(p("标出法定节假日与调休上班日", "Marks public holidays and make-up workdays in China"))),
            ("calendar", "todos") => (p("待办", "To-dos"), Some(p("有日期的待办显示在对应的日期上", "To-dos with a date show on that day"))),
            ("time", "sound") => (p("音量", "Volume"), None),
            ("time", "media") => (p("正在播放", "Now playing"), None),
            ("time", "lyrics") => (p("歌词", "Lyrics"), Some(p("正在演唱的一句与下一句", "The current line and the next"))),
            ("ai", "models") => (p("模型", "Models"), Some(p("各模型今日的用量占比", "Each model's share of today's tokens"))),
            ("ai", "sessions") => (p("会话", "Sessions"), Some(p("今日用过的会话，最近的在前", "Sessions used today, most recent first"))),
            ("lyrics", "translation") => (p("翻译", "Translation"), Some(p("有翻译时显示在当前歌词下方，否则显示下一句", "Shown under the current line when available, otherwise the next line"))),
            ("lyrics", "cover") => (p("封面", "Cover"), None),
            ("lyrics", "title") => (p("歌名与歌手", "Title and artist"), None),
            ("lyrics", "spectrum") => (p("律动条", "Spectrum"), None),
            ("lyrics", "controls") => (p("常驻播放控件", "Always show controls"), Some(p("关闭时，播放控件在鼠标移入后出现", "When off, controls appear when the pointer is over it"))),
            ("overlay", "low") => (p("1% low", "1% low"), Some(p("最近 10 秒内最慢 1% 的帧换算成的帧率", "Frame rate of the slowest 1% of frames in the last 10 seconds"))),
            ("overlay", "frametime") => (p("帧时间", "Frame time"), Some(p("最近 1 秒内最长一帧的耗时", "Longest frame in the last second"))),
            ("overlay", "cpu" | "gpu") => (p("占用", "Use"), None),
            ("overlay", "down") => (p("下载", "Download"), None),
            ("overlay", "up") => (p("上传", "Upload"), None),
            ("overlay", "battery") => (p("电量", "Charge"), None),
            ("overlay", "memory" | "vram") => (p("已用", "In use"), None),
            ("overlay", "memory_percent" | "vram_percent") => (p("占用百分比", "Percent used"), None),
            ("overlay", "battery_power") => (p("功率", "Power"), Some(p("充电或放电的功率", "Charge or discharge rate in watts"))),
            ("overlay", _) if name.ends_with("_temp") => (p("温度", "Temperature"), None),
            ("overlay", _) if name.ends_with("_power") => (p("功耗", "Power"), None),
            ("network" | "disk", "chart") => (p("速率图表", "Rate chart"), None),
            ("battery", "chart") => (p("电量图表", "Charge chart"), None),
            ("battery", "power") => (p("功率", "Power"), Some(p("充电或放电的功率，使用电池时即为整机功耗", "Charge or discharge rate in watts. On battery, this is what the whole machine draws"))),
            ("battery", "health") => (p("健康度", "Health"), Some(p("满电容量与设计容量之比", "Full charge capacity compared with design capacity"))),
            ("game", "chart") => (p("帧率图表", "Frame rate chart"), None),
            ("game", "low") => (p("1% low", "1% low"), Some(p("最近 10 秒内最慢 1% 的帧换算成的帧率", "Frame rate of the slowest 1% of frames in the last 10 seconds"))),
            ("game", "longest") => (p("最长一帧", "Longest frame"), Some(p("最近 1 秒内最长一帧的耗时，卡顿时数值变大", "Longest frame in the last second. Rises when the game stutters"))),
            ("game", "frametimes") => (p("帧时间图表", "Frame time chart"), Some(p("每秒最长一帧的走势，卡顿显示为尖峰", "Longest frame of each second. Stutters show as spikes"))),
            ("game", "usage") => (p("游戏占用", "Game's use"), Some(p("游戏进程自身的 CPU 与 GPU 占用", "CPU and GPU used by the game itself"))),
            ("game", "memory") => (p("游戏内存", "Game's memory"), Some(p("游戏进程自身占用的内存与显存", "Memory and video memory held by the game itself"))),
            ("game", "limit") => (p("GPU 限制", "GPU limit"), Some(p("NVIDIA 显卡的频率是否受功耗或温度限制", "Whether an NVIDIA GPU's clock is limited by power or temperature"))),
            ("game", "mic") => (p("麦克风", "Microphone"), Some(p("默认麦克风是否静音", "Whether the default microphone is muted"))),
            ("game", "time") => (p("游玩时长", "Time played"), Some(p("本次游戏的时长，中断不足 5 分钟时继续计时", "This session's length. Breaks under 5 minutes don't reset it"))),
            ("devices", "notice") => (p("低电量通知", "Low charge notification"), Some(p("设备电量降至 20% 与 10% 时，通过 Windows 通知提醒", "A Windows notification when a device drops to 20%, and again at 10%"))),
            ("wsl", "memory") => (p("内存", "Memory"), Some(p("已用内存与内存上限", "Memory used and the most it may use"))),
            ("wsl", "distros") => (p("运行中的发行版", "Running distributions"), None),
            ("wsl", "gpu") => ("GPU", Some(p("WSL 中的程序占用的 GPU", "GPU used by programs in WSL"))),
            (_, "chart") => (p("占用图表", "Usage chart"), Some(p("关闭后仅显示数值", "When off, only the numbers are shown"))),
            ("system", "uptime") => (p("开机时长", "Uptime"), None),
            ("system", "processes") => (p("进程数", "Processes"), None),
            ("system", "threads") => (p("线程数", "Threads"), None),
            ("system", "handles") => (p("句柄数", "Handles"), None),
            (_, "temp") => (p("温度", "Temperature"), None),
            (_, "clock") => (p("频率", "Clock"), None),
            (_, "power") => (p("功耗", "Power"), None),
            (_, "ccds") => (p("各 CCD 温度", "Each CCD's temperature"), None),
            (_, "threads") => (p("各线程占用", "Each thread's usage"), None),
            (_, "vram") => (p("显存", "Video memory"), None),
            (_, "fan") => (p("风扇", "Fan"), None),
            (_, "hotspot") => (p("热点温度", "Hot spot"), Some(p("芯片上最高一点的温度", "The hottest point on the chip"))),
            (_, "memtemp") => (p("显存温度", "VRAM temperature"), Some(p("显存颗粒中最高的温度", "The hottest of the memory chips"))),
            (_, "shared") => (p("共享显存", "Shared memory"), Some(p("显卡占用的系统内存", "System memory the GPU uses"))),
            (_, "engines") => (p("各引擎", "Engines"), Some(p("3D、复制与视频编解码", "3D, copy and video"))),
            (_, "dimms") => (p("内存条温度", "Module temperatures"), None),
            ("memory", "speed") => (p("内存速率", "Memory speed"), Some(p("低于额定速率时一并显示额定值", "Also shows the rated speed when running below it"))),
            (_, "committed") => (p("已提交", "Committed"), None),
            (_, "cached") => (p("缓存", "Cached"), None),
            (_, "adapter") => (p("网卡型号", "Adapter"), None),
            (_, "wifi") => (p("Wi-Fi 名称", "Wi-Fi name"), Some(p("需要开启 Windows 定位服务", "Requires Windows location services"))),
            (_, "address") => (p("IP 地址", "IP address"), None),
            (_, "gateway") => (p("网关地址", "Gateway"), Some(p("访问互联网时经过的路由器", "The router your internet traffic goes through"))),
            (_, "link") => (p("链路速度", "Link speed"), None),
            (_, "totals") => (p("开机以来的流量", "Traffic since boot"), None),
            (_, "latency") => (p("网络延迟", "Latency"), Some(p("定时向下方所选地址发送 ping 并记录往返时间", "Pings the address chosen below at each refresh and shows the round-trip time"))),
            (_, "loss") => (p("丢包率", "Packet loss"), Some(p("最近 60 次 ping 中未收到回应的比例", "Share of the last 60 pings with no reply"))),
            (_, "drives") => (p("各硬盘温度", "Drive temperatures"), None),
            (_, "rates") => (p("各硬盘读写", "Each drive's read and write"), Some(p("每块硬盘各自的读取与写入速度", "How fast each drive reads and writes"))),
            (_, "active") => (p("活动时间", "Active time"), None),
            _ => (p("其他", "Other"), None),
        }
    }

    // ---- Input ----

    fn hovered(&self) -> Option<Target> {
        let (x, y) = self.pointer?;
        self.targets.iter().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|(_, t)| t.clone())
    }

    fn moved(&mut self, x: f32, y: f32) {
        let was = (self.hovered(), self.over_followed());
        self.pointer = Some((x, y));
        if self.on_words {
            return self.hand_on_words(x, y, super::typing::Hand::Moved);
        }
        if let (Some(held), Some((_, room))) = (self.thumb_held, self.list_thumb) {
            let most = (self.content_height() - self.client().1).max(0.0);
            self.scroll = ((y - held - PAD_TOP) / room.max(1.0)).clamp(0.0, 1.0) * most;
            self.scroll_target = self.scroll;
            self.next_frame = Instant::now();
            return;
        }
        if let Some(disk) = self.disk.as_mut().filter(|_| self.page == Page::Disk) {
            disk.moved(x, y);
        }
        if let Some(history) = self.history.as_mut().filter(|_| self.page == Page::History) {
            history.moved(x, y);
        }
        // Drawn again only where the pointer changes what shows: what it is over (lit), what it has in hand (a
        // slider, a row, a component carried: they follow it), or where what is drawn follows it. Moved over the
        // same, nothing changes: a frame drawn at every move had the window drawn whole as often as the mouse
        // reports, the preview with it.
        let held = self.phone.slid.is_some() || self.phone_moved(x, y) || self.sliding.is_some() || self.drag.is_some() || self.carry.is_some();
        if let Some((part, track, at)) = &mut self.phone.slid {
            *at = part.along(*track, x, y);
        }
        if let Some((field, track)) = self.sliding {
            self.slide(field, track, x);
        }
        if let Some(drag) = &mut self.drag {
            drag.pointer = y + self.scroll;
            self.reorder();
        }
        self.carry_to(x, y);
        if held || was != (self.hovered(), self.over_followed()) || was.1 {
            self.next_frame = Instant::now();
        }
    }

    /// A press at (`x`, `y`) on the organizer's page, the second of a double-click where `double`, taken by it (held
    /// till it is let go of, wherever): whether it was (the pages' list is the window's own).
    fn press_disk(&mut self, x: f32, y: f32, double: bool) -> bool {
        let Some(disk) = self.disk.as_mut().filter(|_| self.page == Page::Disk && x >= NAV) else { return false };
        self.pointer = Some((x, y));
        unsafe { SetCapture(self.hwnd) };
        disk.pressed(x, y, double);
        self.disk_pressed = true;
        true
    }

    /// A press at (`x`, `y`) on the history's page, the second of a double-click where `double`, taken by it (held till
    /// it is let go of, wherever): whether it was.
    fn press_history(&mut self, x: f32, y: f32, double: bool) -> bool {
        let Some(history) = self.history.as_mut().filter(|_| self.page == Page::History && x >= NAV) else { return false };
        self.pointer = Some((x, y));
        unsafe { SetCapture(self.hwnd) };
        history.pressed(x, y, double);
        self.history_pressed = true;
        true
    }

    /// Whether the pointer is where what is drawn follows it (see `follows_pointer`).
    fn over_followed(&self) -> bool {
        self.pointer.is_some_and(|(x, y)| self.follows_pointer.iter().any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h))
    }

    /// A press at `(x, y)` (the window's DIPs), the second of a double press where `twice`.
    fn press(&mut self, x: f32, y: f32, twice: bool) {
        self.stop_drag();
        self.disk.iter_mut().for_each(|disk| disk.focus_out());
        self.history.iter_mut().for_each(|history| history.focus_out());
        self.pointer = Some((x, y));
        // Pressed in the name being written, the caret goes there (with Shift, the selection to there); anywhere else,
        // the name is kept.
        if self.renaming.is_some() {
            if self.over_rename() {
                // (Held, chosen from there as it moves: see `moved`.)
                self.on_words = true;
                unsafe { SetCapture(self.hwnd) };
                self.hand_on_words(x, y, super::typing::Hand::Pressed { extend: super::typing::Held::now().shift, twice });
                return;
            }
            // (A place found for the city written pressed: chosen as it is let go, the list there till then.)
            if !self.naming_held() && !matches!(self.hovered(), Some(Target::WeatherFound(_))) {
                self.end_rename(true);
            }
        }
        // (The list's thumb held: the list scrolled as far as it is dragged, till it is let go.)
        if let Some((grip, _)) = self.list_thumb.filter(|(grip, _)| x >= grip.x && x < grip.x + grip.w && y >= grip.y && y < grip.y + grip.h) {
            self.thumb_held = Some(y - grip.y);
            unsafe { SetCapture(self.hwnd) };
            self.next_frame = Instant::now();
            return;
        }
        if self.page == Page::Phone && self.press_phone(x, y) {
            return;
        }
        self.pressed = self.hovered();
        // (Held down, drawn smaller: see `lights`.)
        self.next_frame = Instant::now();
        // A press anywhere else gives up taking a new shortcut.
        if self.recording.is_some() && !matches!(self.pressed, Some(Target::Shortcut(_) | Target::ClearShortcut(_))) {
            self.record(None);
        }
        // A press moves the focus there too, without showing it.
        if let Some(target) = &self.pressed {
            self.keyboard = false;
            self.focus = Some(self.stop_for(target));
        }
        // A slider takes the value where it is pressed, and follows the
        // pointer until it is let go.
        if let Some(Target::Slider(field)) = self.pressed {
            if let Some((track, _)) = self.targets.iter().find(|(_, target)| *target == Target::Slider(field)) {
                let track = *track;
                self.sliding = Some((field, track));
                self.slide(field, track, x);
                unsafe { SetCapture(self.hwnd) };
            }
        }
        if let Some(target) = self.pressed.clone() {
            if self.take_up(&target, x, y) {
                self.next_frame = Instant::now();
                return;
            }
        }
        if let Some(Target::Grip(id)) = &self.pressed {
            // A card travels closed.
            let id = id.clone();
            self.set_open(&id, false, true);
            let id = &id;
            let top = self.row_top(id);
            self.drag = Some(Drag { id: id.clone(), grab: y + self.scroll - top, pointer: y + self.scroll });
            unsafe { SetCapture(self.hwnd) };
        }
        self.next_frame = Instant::now();
    }

    /// A slider or a module let go (or the pointer taken away mid-drag, by
    /// another window or the window closing): kept where it was left.
    /// Settings changed elsewhere, taken up once nothing is in hand: a slider slid shows its value live through
    /// the panel's settings, a row or a component dragged is kept as it is let go; taken meanwhile, what is in hand
    /// went back where it was.
    fn follow_when_free(&mut self) {
        if OVERLAY_OWED.load(Ordering::Acquire) {
            OVERLAY_OWED.store(false, Ordering::Release);
            self.tab = Tab::Overlay;
            self.turn_to(Page::Monitor);
        }
        if WORKBENCH_OWED.load(Ordering::Acquire) {
            WORKBENCH_OWED.store(false, Ordering::Release);
            self.turn_to(Page::Workbench);
        }
        if !FOLLOW_OWED.load(Ordering::Acquire) || self.sliding.is_some() || self.drag.is_some() || self.carry.is_some() {
            return;
        }
        FOLLOW_OWED.store(false, Ordering::Release);
        let settings = crate::app().settings.lock().unwrap().clone();
        self.take(settings);
        self.next_frame = Instant::now();
    }

    fn let_go(&mut self) {
        self.thumb_held = None;
        // (What was held down springing back: see `lights`.)
        self.next_frame = Instant::now();
        self.on_words = false;
        // A component in hand is put down nowhere: where it came from, it stays. (Taken up and not yet moved too:
        // left, it went on following the pointer with no button held, and the next press put it down.)
        if self.carry.take().is_some() {
            self.pressed = None;
        }
        // The phone's slider held is let go where it was, nothing sent (left, it followed the pointer, and the
        // next press anywhere sent its value). A press held on it is let go of too, nothing done (a PC lifted put back
        // as the helper lists them).
        self.phone.slid = None;
        if let Some(Grip { how: Gripped::Lifted { pc, .. }, .. }) = self.phone.grip.take() {
            // (The PCs back in the order kept, the chip settling into its place there, lowered.)
            if let Some(nearby) = self.nearby.as_mut() {
                crate::pcs::ordered(&mut nearby.paired, &self.settings.pcs_order);
            }
            if let Some(raised) = self.motion.get_mut(PHONE_RAISED) {
                raised.retarget(0.0, SETTLE.0, SETTLE.1, Instant::now());
            }
            self.phone.raised = Some(pc);
            self.next_frame = Instant::now();
        }
        // Shown live as it slid.
        if let Some((field, _)) = self.sliding.take() {
            self.pressed = None;
            self.keep_slider(field);
        }
        if let Some(drag) = self.drag.take() {
            // The held row settles into its place.
            let slot = self.row_top(&drag.id);
            let now = Instant::now();
            let mut settle = Transition::settled(drag.pointer - drag.grab - slot);
            settle.retarget(0.0, SETTLE.0, SETTLE.1, now);
            self.motion.insert(format!("row:{}", drag.id), settle);
            self.pressed = None;
            self.save();
        }
    }

    /// What was changed on the history's page kept in the settings: its recording turned on or off, the readings its
    /// charts show.
    fn keep_history(&mut self) {
        let Some(history) = self.history.as_mut() else { return };
        let (flipped, lines) = (history.take_flip(), history.take_lines());
        let changed = flipped || lines.is_some();
        if flipped {
            self.settings.history ^= true;
        }
        if let Some(lines) = lines {
            self.settings.history_lines = lines;
        }
        if changed {
            self.save();
        }
    }

    fn release(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
        if std::mem::take(&mut self.on_words) {
            super::window::let_go_of_capture(self.hwnd);
            return;
        }
        if self.thumb_held.take().is_some() {
            super::window::let_go_of_capture(self.hwnd);
            self.next_frame = Instant::now();
            return;
        }
        // A press on the organizer's page let go: its own, wherever the pointer is now.
        if std::mem::take(&mut self.disk_pressed) {
            if let Some(disk) = self.disk.as_mut() {
                disk.released(x, y);
            }
            super::window::let_go_of_capture(self.hwnd);
            return;
        }
        // (The history's: its switch pressed turns the recording on or off here, as the settings' switches do.)
        if std::mem::take(&mut self.history_pressed) {
            if let Some(history) = self.history.as_mut() {
                history.released(x, y);
            }
            super::window::let_go_of_capture(self.hwnd);
            self.keep_history();
            return;
        }
        if self.release_phone(x, y) {
            return;
        }
        if self.sliding.is_some() || self.drag.is_some() {
            super::window::let_go_of_capture(self.hwnd);
            self.let_go();
            return;
        }
        if self.carry.is_some() {
            self.put_down();
            self.next_frame = Instant::now();
            return;
        }
        let pressed = self.pressed.take();
        // (Let go, springing back: see `lights`.)
        self.next_frame = Instant::now();
        if pressed.is_none() || pressed != self.hovered() {
            self.next_frame = Instant::now();
            return;
        }
        // The focus follows the choice a click made, or where what it did put it (a box it began writing in).
        let target = pressed.unwrap();
        let before = self.focus.clone();
        self.activate(target.clone());
        if self.focus == before {
            self.focus = Some(self.stop_for(&target));
        }
    }

    /// Does what pressing `target` does.
    fn activate(&mut self, target: Target) {
        match target {
            Target::Skin(skin) => {
                if skin != Skin::named(&self.settings.skin) {
                    self.hold_look();
                }
                self.settings.skin = match skin {
                    Skin::Paper => "paper",
                    Skin::Glass => "glass",
                    Skin::Fluent => "fluent",
                }
                .into();
                self.save();
            }
            Target::Choice(field, index) => self.choose(field, index),
            // (Carried, or pressed and let go: see `put_down`.)
            Target::Library(_) | Target::Chip(..) => {}
            Target::View(_) | Target::Same | Target::Zone(..) | Target::Unplace(..) => {
                self.press_editor(&target);
            }
            Target::Switch(switch) => self.flip(switch),
            Target::Shortcut(which) => self.record(if self.recording == Some(which) { None } else { Some(which) }),
            Target::ClearShortcut(which) => self.set_shortcut(which, None),
            Target::Nav(page) => self.turn_to(page),
            Target::Tab(tab) => self.turn_tab(tab),
            Target::Element(id, name) => {
                let on = self.item_on(id, name);
                self.set_item(id, name, !on);
                self.save();
            }
            Target::CalendarRemove(key) => self.unsubscribe(&key),
            // (Written in as it was left, unless it is being read.)
            Target::SubscribeField if self.subscribing.job.is_none() => self.subscription_write(),
            Target::SubscribeField => {}
            Target::Subscribe => self.subscribe(),
            Target::AddCalendar => self.open_add_menu(),
            Target::AddCancel => self.close_added(true, true),
            Target::DavField(field) if self.dav.job.is_none() => self.dav_write(field),
            Target::DavField(_) => {}
            Target::DavAdd => self.dav_add(),
            Target::WeatherField(card) => {
                let written = self.weather_search.written.clone();
                self.weather_search.card = card;
                self.begin_naming(Named::WeatherPlace, &written, WEATHER_PLACE_MOST);
            }
            Target::WeatherFound(at) => self.choose_place(at),
            Target::SignInAgain(key) => {
                if let Some(provider) = self.settings.calendar_accounts.iter().find(|account| account.key == key).map(|account| account.provider) {
                    self.connect(provider);
                }
            }
            Target::ConnectCancel => self.connecting.cancel.store(true, std::sync::atomic::Ordering::Relaxed),
            Target::ConnectReopen => {
                if let Some(address) = self.connecting.address.lock().unwrap().clone() {
                    crate::folders::open(address);
                }
            }
            Target::Disconnect(key) => self.disconnect(&key),
            Target::Calendar(key) => {
                let hidden = &mut self.settings.calendars_hidden;
                match hidden.iter().position(|kept| *kept == key) {
                    Some(at) => {
                        hidden.remove(at);
                    }
                    None => hidden.push(key),
                }
                self.save();
            }
            Target::Drive(volume) => {
                turn_drive(&mut self.settings.recent_hidden_drives, &self.drives, &volume);
                self.save();
            }
            Target::RecentFolder(folder) => {
                self.settings.recent_folders.retain(|kept| *kept != folder);
                self.save();
            }
            // (One at a time: pressed again while it is up, nothing more.)
            Target::AddRecentFolder if self.choosing_folders.is_none() => self.choose_folders(ChoosingFor::Recent),
            Target::AddRecentFolder => {}
            Target::AddFolder if self.may_add_folder() => self.choose_folders(ChoosingFor::Storage),
            Target::AddFolder => {}
            Target::RaiseFolder(path) => {
                crate::folders::raise(&mut self.settings.storage_folders, &path);
                self.save();
            }
            Target::DropFolder(path) => {
                self.settings.storage_folders.retain(|had| *had != path);
                self.save();
            }
            Target::CheckNow => update::check_now(update::Asker::Settings),
            Target::Module(id) => {
                let (list, bare) = self.list(&id);
                if let Some(entry) = list.iter_mut().find(|entry| entry.id == bare) {
                    entry.on ^= true;
                }
                // (An AI source's, on or off: as the user left it, not turned on as it is found after.)
                if id.starts_with(AI) {
                    crate::settings::switched_by_hand(&id, &mut self.settings.ai_found);
                }
                self.save();
                // (Claude's: Claude Code's status line with it, see `claude_follow`.)
                if id == crate::ai::statusline::SOURCE {
                    self.claude_follow(self.module_on(&id));
                }
                // (A provider's lane on: its account read at once.)
                if id.starts_with(AI) {
                    crate::ai::look_now();
                }
            }
            Target::Expand(id) => match leads_to(&id) {
                Some(page) => self.turn_to(page),
                None => {
                    let open = !self.expanded.contains(&id);
                    self.set_open(&id, open, false);
                }
            },
            Target::More => {
                self.more_open ^= true;
                self.animate("chevron:more".into(), if self.more_open { 180.0 } else { 0.0 }, folding(self.more_open), Instant::now(), false);
            }
            // An item is changed only while its module is on.
            Target::Item(id, name) if self.module_on(&id) => {
                let on = self.item_on(&id, &name);
                self.set_item(&id, &name, !on);
                self.save();
            }
            Target::Item(..) => {}
            Target::Rename(id, name) if self.module_on(&id) => self.begin_rename(id, name),
            Target::Rename(..) => {}
            // The uninstaller asks first and closes Glance itself.
            Target::Uninstall => {
                // Checked again as it is run: the window may have been open a while.
                if let Some(uninstaller) = self.uninstaller.as_deref().and_then(elevation::trusted) {
                    let path = HSTRING::from(uninstaller.as_os_str());
                    unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &path, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
                }
            }
            Target::Update => update::install(),
            Target::Download => {
                let page = HSTRING::from(update::download_page(self.lang));
                unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &page, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
            }
            Target::NoticeRead => {
                if let Some(notice) = crate::notice::unread() {
                    crate::notice::read(&notice.id);
                }
                self.focus = None;
            }
            Target::NoticeLink => {
                if let Some(link) = crate::notice::unread().and_then(|notice| notice.link) {
                    let link = HSTRING::from(link);
                    unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &link, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
                }
            }
            Target::NetEase(work) if self.netease_work.is_none() => self.netease_asked(work),
            Target::AgentConfig => {
                if crate::diagnostics::copy(self.hwnd, &crate::agent::mcp_prompt(self.lang == Lang::Zh)) {
                    self.agent_copied_at = Some(Instant::now());
                }
            }
            Target::AiKey(id, field) => self.begin_key(id, field),
            Target::AiKeyRemove(id, field) => self.keep_key(&id, field, None),
            Target::AiKeyPage(id) => {
                if let Some(provider) = super::view::ai::provider_of(&id) {
                    let page = HSTRING::from(crate::ai::providers::key_page(provider.tool, self.lang == Lang::Zh));
                    unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &page, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
                }
            }
            Target::NetEase(_) => {}
            Target::NetEaseRestart => {
                if let Some(netease) = self.netease.clone() {
                    self.netease_restart = false;
                    std::thread::spawn(move || crate::netease::restart(&netease));
                }
            }
            Target::Diagnostics if self.reporting.is_none() => self.reporting = Some((ReportFor::Copy, std::thread::spawn(crate::diagnostics::report))),
            Target::Diagnostics => {}
            Target::Quit => crate::quit(),
            Target::Guide => self.begin_guide(),
            // Put together first (see `tick`), then shown whole: nothing leaves this PC that was not read and agreed to.
            Target::SendReport if self.sending.is_none() && self.reporting.is_none() => self.reporting = Some((ReportFor::Send, std::thread::spawn(crate::diagnostics::report))),
            Target::SendReport => {}
            Target::MyReports => {
                self.followed = crate::reports::list();
                self.turn_to(Page::Reports);
            }
            Target::Thread(id) => self.open_thread(&id),
            // (Asked for again as the window ticks: see `keep_offer`.)
            Target::Pair => self.offer_failed = false,
            // Asked first: unpaired, the phone neither controls this PC nor sends to it without asking.
            Target::Unpair(id) => {
                let lang = self.lang;
                let name = self.phone_of(&id).map(|phone| phone.name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| pick(lang, "未命名的手机", "Unnamed phone").to_string());
                let title = match lang {
                    Lang::Zh => format!("解除与“{name}”的配对？"),
                    Lang::En => format!("Unpair “{name}”?"),
                };
                let asked = super::ask::Asked {
                    title: &title,
                    intro: pick(
                        lang,
                        "解除后，该手机不能再控制本机，发来的文件也需要重新确认。如需重新使用，请再次添加手机。",
                        "After unpairing, this phone can no longer control this PC, and files it sends need approval again. To use it again, add it again.",
                    ),
                    own: None,
                    option: None,
                    sent: None,
                    from_end: false,
                    yes: pick(lang, "解除配对", "Unpair"),
                    no: pick(lang, "取消", "Cancel"),
                    dark: self.dark,
                };
                if super::ask::show(self.hwnd, &asked).is_some() {
                    self.set_open(&phone_card(&id), false, true);
                    self.phones.retain(|phone| phone.id != id);
                    self.ask_remote(move || crate::phone::unpair(&id));
                }
            }
            Target::OpenPhone(id) => {
                let card = phone_card(&id);
                let open = !self.expanded.contains(&card);
                self.set_open(&card, open, false);
            }
            Target::OpenPc(fingerprint) => {
                let card = pc_card(&fingerprint);
                let open = !self.expanded.contains(&card);
                self.set_open(&card, open, false);
            }
            // (Kept as it is left, for the page to show it so again.)
            Target::OpenAccount(key) => {
                let card = account_card(&key);
                let open = !self.expanded.contains(&card);
                self.set_open(&card, open, false);
                if let Some(account) = self.settings.calendar_accounts.iter_mut().find(|account| account.key == key) {
                    account.open = Some(open);
                    self.save();
                }
            }
            // Shown turned at once, the helper told (and as it then says).
            Target::PcMay(fingerprint, may) => {
                let Some(pc) = self.nearby.as_mut().and_then(|nearby| nearby.paired.iter_mut().find(|pc| pc.fingerprint == fingerprint)) else { return };
                let (word, on) = match may {
                    PcMay::View => {
                        pc.view_me ^= true;
                        ("view", pc.view_me)
                    }
                    // (Not while it may not view this PC, or remote control is not allowed: dimmed then, see `paint`.)
                    PcMay::Control if !pc.view_me || !self.remote => return,
                    PcMay::Control => {
                        pc.control_me ^= true;
                        ("control", pc.control_me)
                    }
                    PcMay::Files => {
                        pc.files ^= true;
                        ("files", pc.files)
                    }
                };
                self.ask_nearby(vec!["paired".into(), fingerprint, word.into(), if on { "on" } else { "off" }.into()]);
            }
            // Asked first: removed, the two PCs no longer view each other, on either side, and its files are asked
            // about again.
            Target::RemovePc(fingerprint) => {
                let lang = self.lang;
                let name = self.paired_pc(&fingerprint).map(|pc| pc.alias.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| pick(lang, "未命名的电脑", "Unnamed PC").to_string());
                let title = match lang {
                    Lang::Zh => format!("移除“{name}”？"),
                    Lang::En => format!("Remove “{name}”?"),
                };
                let asked = super::ask::Asked {
                    title: &title,
                    intro: pick(
                        lang,
                        "移除后，两台电脑都不能再查看对方，发来的文件也需要重新确认。如需重新使用，请再次配对。",
                        "After removing it, neither PC can view the other, and files it sends need approval again. To use it again, pair again.",
                    ),
                    own: None,
                    option: None,
                    sent: None,
                    from_end: false,
                    yes: pick(lang, "移除", "Remove"),
                    no: pick(lang, "取消", "Cancel"),
                    dark: self.dark,
                };
                if super::ask::show(self.hwnd, &asked).is_some() {
                    self.set_open(&pc_card(&fingerprint), false, true);
                    if let Some(nearby) = self.nearby.as_mut() {
                        nearby.paired.retain(|pc| pc.fingerprint != fingerprint);
                    }
                    // (The helper, telling its devices as it removes it, has it settled: see `phone::follow_pcs`.)
                    std::thread::spawn(move || crate::pcs::unpair(&fingerprint));
                }
            }
            Target::PairWith(fingerprint) => self.begin_pairing(fingerprint),
            Target::PairConfirm => {
                if let Some(pairing) = self.pairing.as_mut().filter(|pairing| pairing.code.is_some() && !pairing.confirmed) {
                    pairing.confirmed = true;
                    crate::pcs::confirm(pairing.job);
                }
            }
            Target::PairClose => self.end_pairing(),
            Target::Shade => {}
            // Shown turned at once; the helper told on its thread (one asking at a time: a press while it is asked is
            // not taken), and the phones read again as it answers.
            Target::PhoneMay(id, may) => {
                if self.remote_asked.as_ref().is_some_and(|asked| !asked.is_finished()) {
                    return;
                }
                // (Not while remote control is not allowed: dimmed then, see `paint`.)
                if may == crate::phone::May::Control && !self.remote {
                    return;
                }
                let Some(phone) = self.phones.iter_mut().find(|phone| phone.id == id) else { return };
                let on = match may {
                    crate::phone::May::Control => {
                        phone.control ^= true;
                        phone.control
                    }
                    crate::phone::May::Files => {
                        phone.files ^= true;
                        phone.files
                    }
                };
                self.ask_remote(move || crate::phone::let_phone(&id, may, on));
            }
            Target::TrustFound(fingerprint) => {
                if self.trusting.get(&fingerprint) != Some(&None) {
                    self.trusting.insert(fingerprint.clone(), None);
                    crate::nearby::trust(&fingerprint);
                }
            }
            Target::Manage => self.turn_to(Page::Devices),
            Target::PcName => self.begin_name_pc(),
            // (Gone from the list at once; the helper told, and as it then says.)
            Target::Untrust(fingerprint) => {
                if let Some(nearby) = self.nearby.as_mut() {
                    nearby.trusted.retain(|trusted| trusted.fingerprint != fingerprint);
                }
                self.ask_nearby(vec!["forget".into(), fingerprint]);
            }
            Target::DropAdded(fingerprint) => {
                if let Some(nearby) = self.nearby.as_mut() {
                    nearby.added.retain(|added| added.fingerprint != fingerprint);
                }
                self.ask_nearby(vec!["drop".into(), fingerprint]);
            }
            Target::CopyAddress(given) => {
                let mut text: Vec<u16> = given.encode_utf16().collect();
                text.push(0);
                let bytes = text.iter().flat_map(|unit| unit.to_le_bytes()).collect();
                if crate::clipboard::put(self.hwnd, &[(crate::clipboard::TEXT, bytes)]) {
                    self.address_copied = Some((given, Instant::now()));
                }
            }
            Target::SendKind(_)
            | Target::SendClear
            | Target::SendRemove(_)
            | Target::SendTo(_)
            | Target::SendCancel(_)
            | Target::SendRefresh
            | Target::SendWordsAdd
            | Target::SendWordsCancel
            | Target::SendAddress
            | Target::SendAddressField
            | Target::SendAddressAdd
            | Target::SendAddressCancel => self.send_press(target),
            Target::KeptIn => self.open_kept_menu(),
            Target::ChoiceMenu(field) => self.open_choice_menu(field),
            // The folder chosen, else the station: in the workbench, not its folder (Glance's own keeping, which holds
            // what was copied too).
            Target::OpenStation => match &self.settings.nearby_folder {
                Some(folder) => {
                    let _ = std::fs::create_dir_all(folder);
                    unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &HSTRING::from(folder.as_os_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
                }
                None => crate::app().controller.open_station(),
            },
            // Slid by the pointer, stepped by the arrows; pressing alone does nothing more.
            Target::Grip(_) | Target::Slider(_) => {}
        }
        self.next_frame = Instant::now();
    }

    // ---- Keyboard ----

    /// The focus stop a target belongs to: a row of choices, or the skin
    /// cards, is one stop, at the option chosen.
    fn stop_for(&self, target: &Target) -> Target {
        match target {
            Target::Choice(field, _) => Target::Choice(*field, self.choices(*field).2.unwrap_or(0)),
            Target::Skin(_) => Target::Skin(Skin::named(&self.settings.skin)),
            Target::Grip(id) => Target::Module(id.clone()),
            other => other.clone(),
        }
    }

    /// Every focus stop, in the order the list shows them (scrolled out of
    /// view or not).
    fn stops(&self) -> Vec<Target> {
        // (The pairing dialog over the page: its buttons alone, as they are drawn.)
        if let Some(pairing) = &self.pairing {
            return self.pairing_buttons(pairing).into_iter().rev().filter(|(_, _, kind)| !kind.quiet()).map(|(_, target, _)| target).collect();
        }
        let pages = NAV_ITEMS.iter().filter_map(|item| match item {
            NavItem::Page(page) => Some(Target::Nav(*page)),
            NavItem::Components | NavItem::Rule => None,
        });
        let editor = if self.page == Page::Layout { self.editor_stops() } else { Vec::new() };
        pages.chain(self.layout().into_iter()
            .flat_map(|(row, ..)| match row {
                Row::Skins => vec![Target::Skin(Skin::named(&self.settings.skin))],
                // The screens; then each edge where the pointer stops at
                // it, then where it passes on.
                Row::Library => vec![],
                ref row if self.dimmed(row) => vec![],
                Row::Choice(field) if Self::in_menu(field) => vec![Target::ChoiceMenu(field)],
                Row::Choice(field) => vec![Target::Choice(field, self.choices(field).2.unwrap_or(0))],
                // A switch's own button comes first.
                Row::Shortcut(which) if self.shortcut(which).is_some() => vec![Target::Shortcut(which), Target::ClearShortcut(which)],
                Row::Shortcut(which) => vec![Target::Shortcut(which)],
                Row::Version if update::check() == update::Check::Checking => vec![],
                Row::Version => vec![Target::CheckNow],
                Row::Switch(switch) => vec![Target::Switch(switch)],
                Row::Slider(field) => vec![Target::Slider(field)],
                // A module's row, which opens its card if it has one, then its switch.
                Row::Module(id) if self.opens(&id) => vec![Target::Expand(id.clone()), Target::Module(id)],
                Row::Module(id) => vec![Target::Module(id)],
                // A sensor of the board's switch, then the button that names it.
                Row::Item(id, name) if self.module_on(&id) && self.expanded.contains(&id) && sensor_of(&name).is_some() => vec![Target::Item(id.clone(), name.clone()), Target::Rename(id, name)],
                Row::Item(id, name) if self.module_on(&id) && self.expanded.contains(&id) => vec![Target::Item(id, name)],
                Row::ModuleChoice(id, field) if self.choice_on(&id, field) && self.expanded.contains(&id) && Self::in_menu(field) => vec![Target::ChoiceMenu(field)],
                Row::ModuleChoice(id, field) if self.choice_on(&id, field) && self.expanded.contains(&id) => vec![Target::Choice(field, self.choices(field).2.unwrap_or(0))],
                Row::Item(..) | Row::ModuleChoice(..) => vec![],
                Row::AiKey(id, field) if self.expanded.contains(&id) => match self.ai_key(&id, field).map(|(_, kept)| kept) {
                    Some(crate::ai::keys::Kept::Given) => vec![Target::AiKeyRemove(id.clone(), field), Target::AiKey(id, field)],
                    Some(crate::ai::keys::Kept::None) if self.offers_key_page(&id, field) => vec![Target::AiKeyPage(id.clone()), Target::AiKey(id, field)],
                    Some(crate::ai::keys::Kept::None | crate::ai::keys::Kept::Env(_)) => vec![Target::AiKey(id, field)],
                    None => vec![],
                },
                Row::AiKey(..) => vec![],
                Row::WeatherPlace(id) if !self.expanded.contains(&id) || !self.module_on(&id) => vec![],
                Row::WeatherPlace(id) => vec![Target::WeatherField(id)],
                Row::WeatherFound(id, at) if self.expanded.contains(&id) && self.found_fresh() => vec![Target::WeatherFound(at)],
                Row::WeatherFound(..) | Row::WeatherCredit(_) => vec![],
                Row::AddFolder if self.may_add_folder() && self.expanded.contains(STORAGE) => vec![Target::AddFolder],
                Row::Folder(path) if self.module_on(STORAGE) && self.expanded.contains(STORAGE) => {
                    let first = self.settings.storage_folders.first() == Some(&path);
                    (!first).then(|| Target::RaiseFolder(path.clone())).into_iter().chain([Target::DropFolder(path)]).collect()
                }
                Row::AddFolder | Row::Folder(_) | Row::Gone(_) => vec![],
                Row::Update if update::available().is_some_and(|(_, state)| state == update::State::Downloading) => vec![],
                Row::Update => update::available().map_or(Vec::new(), |(_, state)| update_offer(state, self.lang).1.into_iter().map(|(_, target, _)| target).collect()),
                Row::Notice => self.button_row(&Row::Notice, Instant::now()).map_or(Vec::new(), |(_, _, buttons)| buttons.into_iter().map(|(_, target, _)| target).collect()),
                Row::Diagnostics => vec![Target::SendReport, Target::Diagnostics],
                Row::MyReports => vec![Target::MyReports],
                Row::Report(id) => vec![Target::Thread(id)],
                Row::Uninstall => vec![Target::Uninstall],
                Row::NetEase if self.netease_work.is_some() => vec![],
                Row::NetEase if self.netease_has == crate::netease::Installed::Yes && self.netease_restart && self.netease_failed.is_none() => vec![Target::NetEaseRestart, Target::NetEase(NetEaseWork::Remove)],
                Row::NetEase => match (self.netease_failed.map(|(work, _)| work), self.netease_has) {
                    (Some(work), _) => vec![Target::NetEase(work)],
                    (None, crate::netease::Installed::Yes) => vec![Target::NetEase(NetEaseWork::Remove)],
                    (None, crate::netease::Installed::NoIconRow) => vec![Target::NetEase(NetEaseWork::IconRow), Target::NetEase(NetEaseWork::Remove)],
                    (None, crate::netease::Installed::No) => vec![Target::NetEase(NetEaseWork::Install)],
                },
                Row::Quit => vec![Target::Quit],
                Row::Guide => vec![Target::Guide],
                Row::AgentConfig => vec![Target::AgentConfig],
                Row::PcName => vec![Target::PcName],
                Row::Device(Known::Phone(id)) => vec![Target::OpenPhone(id)],
                Row::Device(Known::Pc(fingerprint)) => vec![Target::OpenPc(fingerprint)],
                Row::Device(Known::Trusted(fingerprint)) if self.pairs(&fingerprint) => vec![Target::PairWith(fingerprint.clone()), Target::Untrust(fingerprint)],
                Row::Device(Known::Trusted(fingerprint)) => vec![Target::Untrust(fingerprint)],
                Row::Device(Known::Added(fingerprint)) if self.pairs(&fingerprint) => vec![Target::PairWith(fingerprint.clone()), Target::DropAdded(fingerprint)],
                Row::Device(Known::Added(fingerprint)) => vec![Target::DropAdded(fingerprint)],
                Row::Addresses if self.nearby_on => self.my_addresses().unwrap_or_default().into_iter().map(|(_, given)| Target::CopyAddress(given)).collect(),
                Row::Addresses => vec![],
                // (Only while its card is open, as a module's items.)
                Row::PhoneMay(id, may) if self.expanded.contains(&phone_card(&id)) => vec![Target::PhoneMay(id, may)],
                Row::Unpair(id) if self.expanded.contains(&phone_card(&id)) => vec![Target::Unpair(id)],
                Row::PhoneMay(..) | Row::Unpair(_) => vec![],
                Row::PcMay(fingerprint, may) if self.expanded.contains(&pc_card(&fingerprint)) => vec![Target::PcMay(fingerprint, may)],
                Row::PcRemove(fingerprint) if self.expanded.contains(&pc_card(&fingerprint)) => vec![Target::RemovePc(fingerprint)],
                Row::PcMay(..) | Row::PcRemove(_) => vec![],
                Row::Found(fingerprint) if self.found_device(&fingerprint).is_some_and(|device| device.pairs) => vec![Target::PairWith(fingerprint)],
                Row::Found(fingerprint) if self.trusting.get(&fingerprint) == Some(&None) => vec![],
                Row::Found(fingerprint) => vec![Target::TrustFound(fingerprint)],
                Row::Manage(_) => vec![Target::Manage],
                Row::NearbyFolder => [Target::KeptIn].into_iter().chain(self.opens_kept().then_some(Target::OpenStation)).collect(),
                Row::Group(_) => vec![],
                Row::More(_) => vec![Target::More],
                Row::Tabs => TABS.iter().map(|tab| Target::Tab(*tab)).collect(),
                Row::Element(id, name) => vec![Target::Element(id, name)],
                Row::Calendar(key) if self.subscribed(&key) => vec![Target::CalendarRemove(key.clone()), Target::Calendar(key)],
                Row::Calendar(key) => vec![Target::Calendar(key)],
                Row::Dav(_) if self.dav.job.is_some() => vec![],
                Row::Dav(field) => vec![Target::DavField(field)],
                Row::Subscribe if self.subscribing.job.is_some() => vec![],
                Row::Subscribe => vec![Target::SubscribeField],
                Row::AddButtons if self.adding() => vec![],
                Row::AddButtons => vec![Target::AddCancel, self.add_target()],
                Row::Account(key) => std::iter::once(Target::OpenAccount(key.clone())).chain(self.account_buttons(&key).into_iter().rev().map(|(_, target)| target)).collect(),
                // (Only while its card is open, as a module's items.)
                Row::AccountCalendar(account, key) if self.expanded.contains(&account_card(&account)) => vec![Target::Calendar(key)],
                Row::AccountCalendar(..) => vec![],
                Row::Connect => self.connect_buttons().into_iter().rev().map(|(_, target)| target).collect(),
                Row::Drive(volume) => vec![Target::Drive(volume)],
                Row::RecentFolder(folder) => vec![Target::RecentFolder(folder)],
                Row::AddRecentFolder if self.choosing_folders.is_some() => vec![],
                Row::AddRecentFolder => vec![Target::AddRecentFolder],
                Row::Title if self.page == Page::Calendar => vec![Target::Nav(Page::Workbench)],
                Row::Title | Row::Note(_) => vec![],
            }))
            .chain(editor)
            .chain(self.send_stops())
            .collect()
    }

    /// A key pressed (`repeat` when it is held down and auto-repeating): Tab
    /// and Shift+Tab move between controls, the arrows change a row's
    /// choice, Space and Enter press, Alt with the up and down arrows moves a
    /// module, Escape closes the window. Returns whether the key was used;
    /// any other combination with Alt is left to the system.
    fn key(&mut self, key: VIRTUAL_KEY, shift: bool, alt: bool, repeat: bool) -> bool {
        self.stop_drag();
        if let Some(which) = self.recording {
            self.take_shortcut(which, key);
            return true;
        }
        // A sensor being named takes the keys (but Tab, which keeps its name and goes on: see `rename_key`).
        if self.writing_words() && !alt {
            return self.words_key(key, shift);
        }
        if self.renaming.is_some() && !alt && self.rename_key(key, shift) {
            return true;
        }
        // The pairing dialog over the page: Esc closes it, and Enter confirms its digits where none of its buttons has
        // the focus (Tab goes round them: see `stops`).
        if self.pairing.is_some() && !alt {
            match key {
                VK_ESCAPE => {
                    self.end_pairing();
                    return true;
                }
                VK_RETURN if self.focus.is_none() => {
                    if !repeat {
                        self.activate(Target::PairConfirm);
                    }
                    self.next_frame = Instant::now();
                    return true;
                }
                _ => {}
            }
        }
        // On a page that draws itself (the organizer's, the history's): its own first, while it has the focus or a card
        // of it is up. Tab past its last stop goes on to the list of pages, and from the list's last onto it.
        if !alt && self.pairing.is_none() {
            let keyed = match self.page {
                Page::Disk => self.disk.as_mut().map(|disk| disk.key(key, shift, repeat)),
                Page::History => self.history.as_mut().map(|history| history.key(key, shift, repeat)),
                _ => None,
            };
            match keyed {
                Some(Keyed::Used) => {
                    self.keep_history();
                    self.focus = None;
                    self.next_frame = Instant::now();
                    return true;
                }
                Some(Keyed::Past { back }) => {
                    let pages = self.stops();
                    self.focus = if back { pages.last().cloned() } else { pages.first().cloned() };
                    self.keyboard = true;
                    self.next_frame = Instant::now();
                    return true;
                }
                Some(Keyed::Not) | None => {}
            }
            if key == VK_TAB && keyed.is_some() {
                let pages = self.stops();
                let at = self.focus.as_ref().and_then(|focus| pages.iter().position(|page| page == focus));
                let leaves = match at {
                    None => shift,
                    Some(at) => at == if shift { 0 } else { pages.len() - 1 },
                };
                let entered = leaves
                    && match self.page {
                        Page::Disk => self.disk.as_mut().is_some_and(|disk| disk.focus_in(shift)),
                        _ => self.history.as_mut().is_some_and(|history| history.focus_in(shift)),
                    };
                if entered {
                    self.focus = None;
                    self.next_frame = Instant::now();
                    return true;
                }
            }
        }
        // (A focus left on what is not shown now, as its page was turned or its rows closed, is let go of: no key acts
        // on what is not there.)
        if self.focus.as_ref().is_some_and(|focus| !self.stops().contains(&self.stop_for(focus))) {
            self.focus = None;
        }
        let moves_module = alt && (key == VK_UP || key == VK_DOWN) && matches!(self.focus, Some(Target::Module(_) | Target::Expand(_)));
        if alt && !moves_module {
            return false;
        }
        // The focus shows once a key that moves it or acts on it is used
        // (not for a key that does nothing here: one of a shortcut, say).
        if matches!(key, VK_TAB | VK_SPACE | VK_RETURN | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) {
            self.keyboard = true;
        }
        self.next_frame = Instant::now();
        let stops = self.stops();
        let at = self.focus.as_ref().and_then(|focus| stops.iter().position(|stop| stop == focus));
        match key {
            VK_TAB if !stops.is_empty() => {
                let next = match (at, shift) {
                    (None, false) => 0,
                    (None, true) => stops.len() - 1,
                    (Some(i), false) => (i + 1) % stops.len(),
                    (Some(i), true) => (i + stops.len() - 1) % stops.len(),
                };
                self.focus = Some(stops[next].clone());
                self.reveal_focus();
            }
            VK_ESCAPE => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            // Holding the key presses once.
            VK_SPACE | VK_RETURN if repeat => {}
            VK_SPACE | VK_RETURN => {
                if let Some(focus) = self.focus.clone() {
                    self.activate(focus);
                }
            }
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                let forward = key == VK_RIGHT || key == VK_DOWN;
                match self.focus.clone() {
                    Some(Target::Module(id) | Target::Expand(id)) if moves_module => self.shift_module(&id, forward),
                    Some(Target::Slider(field)) => {
                        let (_, min, max, step, value) = self.slider(field);
                        let next = (value + if forward { step } else { -step }).clamp(min, max);
                        if next != value {
                            self.set_slider(field, next);
                            self.keep_slider(field);
                        }
                    }
                    Some(Target::Choice(field, index)) => {
                        let count = self.choices(field).1.len();
                        let next = if forward { (index + 1).min(count - 1) } else { index.saturating_sub(1) };
                        if next != index {
                            self.activate(Target::Choice(field, next));
                            self.focus = Some(Target::Choice(field, next));
                        }
                    }
                    Some(Target::Skin(skin)) => {
                        let order = [Skin::Paper, Skin::Glass, Skin::Fluent];
                        let index = order.iter().position(|s| *s == skin).unwrap_or(0);
                        let next = if forward { (index + 1).min(order.len() - 1) } else { index.saturating_sub(1) };
                        if next != index {
                            self.activate(Target::Skin(order[next]));
                            self.focus = Some(Target::Skin(order[next]));
                        }
                    }
                    // Elsewhere the up and down arrows scroll the list.
                    _ if key == VK_UP || key == VK_DOWN => self.scroll_by(if forward { WHEEL / 2.0 } else { -WHEEL / 2.0 }),
                    _ => return false,
                }
            }
            VK_PRIOR | VK_NEXT => {
                let page = self.client().1 * 0.8;
                self.scroll_by(if key == VK_NEXT { page } else { -page });
            }
            _ => return false,
        }
        true
    }

    /// Moves module `id` one place up or down the list.
    fn shift_module(&mut self, id: &str, down: bool) {
        let before = self.row_tops();
        // Past the next module listed with it: one in the fold, or listed
        // there, is passed over.
        let folded = |other: &str| !id.starts_with(OVERLAY) && !id.starts_with(WORKBENCH) && !id.starts_with(AI) && self.folded(other);
        if folded(id) {
            return;
        }
        let skip: Vec<String> = self.prefs.modules.iter().filter(|entry| folded(&entry.id) || entry.id == "lyrics").map(|entry| entry.id.clone()).collect();
        let (list, bare) = self.list(id);
        let Some(at) = list.iter().position(|entry| entry.id == bare) else { return };
        let mut to = at;
        loop {
            to = if down { to + 1 } else { to.wrapping_sub(1) };
            if to >= list.len() {
                return;
            }
            if !skip.contains(&list[to].id) {
                break;
            }
        }
        let entry = list.remove(at);
        list.insert(to, entry);
        self.glide_rows(before, "");
        self.save();
        self.reveal_focus();
    }

    fn scroll_by(&mut self, distance: f32) {
        let most = (self.content_height() - self.client().1).max(0.0);
        self.scroll_target = (self.scroll_target + distance).clamp(0.0, most);
    }

    /// Scrolls the list so the focused control is in view.
    fn reveal_focus(&mut self) {
        if let Some(focus) = self.focus.clone() {
            self.reveal(&focus);
        }
    }

    /// Scrolls the list so control `focus` is in view.
    fn reveal(&mut self, focus: &Target) {
        if self.reveal_send(focus) {
            return;
        }
        let row = self.layout().into_iter().find(|(row, ..)| match (row, focus) {
            (Row::Skins, Target::Skin(_)) | (Row::Update, Target::Update | Target::Download) | (Row::Notice, Target::NoticeRead | Target::NoticeLink) | (Row::Diagnostics, Target::Diagnostics | Target::SendReport) | (Row::Uninstall, Target::Uninstall) | (Row::Quit, Target::Quit) | (Row::Guide, Target::Guide) | (Row::AgentConfig, Target::AgentConfig) => true,
            (Row::Version, Target::CheckNow) => true,
            (Row::Shortcut(a), Target::Shortcut(b) | Target::ClearShortcut(b)) => a == b,
            (Row::Manage(_), Target::Manage) => true,
            (Row::NetEase, Target::NetEase(_) | Target::NetEaseRestart) => true,
            (Row::AiKey(a, i), Target::AiKey(b, j) | Target::AiKeyRemove(b, j)) => a == b && i == j,
            (Row::AiKey(a, i), Target::AiKeyPage(b)) => a == b && self.offers_key_page(a, *i),
            (Row::Unpair(a), Target::Unpair(b)) | (Row::Device(Known::Phone(a)), Target::OpenPhone(b)) | (Row::Device(Known::Trusted(a)), Target::Untrust(b)) | (Row::Device(Known::Added(a)), Target::DropAdded(b)) | (Row::Found(a), Target::TrustFound(b)) => a == b,
            (Row::Addresses, Target::CopyAddress(_)) => true,
            (Row::PhoneMay(a, s), Target::PhoneMay(b, t)) => a == b && s == t,
            (Row::PcMay(a, s), Target::PcMay(b, t)) => a == b && s == t,
            (Row::Device(Known::Pc(a)), Target::OpenPc(b)) | (Row::PcRemove(a), Target::RemovePc(b)) | (Row::Device(Known::Trusted(a) | Known::Added(a)) | Row::Found(a), Target::PairWith(b)) => a == b,
            (Row::PcName, Target::PcName) | (Row::NearbyFolder, Target::OpenStation | Target::KeptIn) => true,
            (Row::MyReports, Target::MyReports) => true,
            (Row::Report(a), Target::Thread(b)) => a == b,
            (Row::Drive(a), Target::Drive(b)) => a == b,
            (Row::RecentFolder(a), Target::RecentFolder(b)) => a == b,
            (Row::AddRecentFolder, Target::AddRecentFolder) | (Row::AddFolder, Target::AddFolder) => true,
            (Row::Folder(a), Target::RaiseFolder(b) | Target::DropFolder(b)) => a == b,
            (Row::Choice(f), Target::Choice(g, _) | Target::ChoiceMenu(g)) => f == g,
            (Row::Switch(s), Target::Switch(t)) => s == t,
            (Row::Element(m, a), Target::Element(n, b)) => m == n && a == b,
            (Row::Calendar(a), Target::Calendar(b) | Target::CalendarRemove(b)) => a == b,
            (Row::Subscribe, Target::SubscribeField) => true,
            (Row::Dav(field), Target::DavField(other)) => field == other,
            (Row::AddButtons, Target::AddCancel | Target::DavAdd | Target::Subscribe) => true,
            (Row::Connect, Target::AddCalendar) => true,
            (Row::WeatherPlace(a), Target::WeatherField(b)) => a == b,
            (Row::WeatherFound(_, a), Target::WeatherFound(b)) => a == b,
            (Row::Account(a), Target::SignInAgain(b) | Target::Disconnect(b) | Target::OpenAccount(b)) => a == b,
            (Row::AccountCalendar(_, a), Target::Calendar(b)) => a == b,
            (Row::Connect, Target::ConnectCancel | Target::ConnectReopen) => true,
            (Row::Title, Target::Nav(Page::Workbench)) => self.page == Page::Calendar,
            (Row::Tabs, Target::Tab(_)) => true,
            (Row::Slider(f), Target::Slider(g)) => f == g,
            (Row::Module(m), Target::Module(n) | Target::Expand(n)) => m == n,
            (Row::Item(m, a), Target::Item(n, b) | Target::Rename(n, b)) => m == n && a == b,
            (Row::ModuleChoice(_, f), Target::Choice(g, _) | Target::ChoiceMenu(g)) => f == g,
            _ => false,
        });
        let Some((_, top, height)) = row else { return };
        let view = self.client().1;
        let margin = 24.0;
        let most = (self.content_height() - view).max(0.0);
        if top - margin < self.scroll_target {
            self.scroll_target = (top - margin).clamp(0.0, most);
        } else if top + height + margin > self.scroll_target + view {
            self.scroll_target = (top + height + margin - view).clamp(0.0, most);
        }
    }

    fn wheel(&mut self, delta: i16) {
        let Some((x, y)) = self.pointer else { return };
        // (Nothing under the pairing dialog moves.)
        if self.pairing.is_some() {
            return;
        }
        if let Some(disk) = self.disk.as_mut().filter(|_| self.page == Page::Disk && x >= NAV) {
            disk.wheel(delta, (x, y));
            return;
        }
        if let Some(history) = self.history.as_mut().filter(|_| self.page == Page::History && x >= NAV) {
            history.wheel(delta, (x, y));
            return;
        }
        // Over the phone's screen, its page is what moves.
        // (Over the row of PCs atop it, that row, along: as the app's is swiped.)
        if let Some((at, k)) = self.phone.at.filter(|(at, _)| self.page == Page::Phone && x >= at.x && x < at.x + at.w && y >= at.y && y < at.y + at.h) {
            if y < at.y + super::phone_art::PCS_ROW * k {
                self.phone.row_shift = (self.phone.row_shift - delta as f32 / 120.0 * WHEEL / k).clamp(0.0, self.phone.row_most);
            } else {
                self.phone.scroll = (self.phone.scroll - delta as f32 / 120.0 * WHEEL / k).clamp(0.0, self.phone.most);
            }
            self.next_frame = Instant::now();
            return;
        }
        if self.send_wheel(delta) {
            return;
        }
        if !(NAV..NAV + self.pane()).contains(&x) {
            return;
        }
        let height = self.client().1;
        let most = (self.content_height() - height).max(0.0);
        self.scroll_target = (self.scroll_target - delta as f32 / 120.0 * WHEEL).clamp(0.0, most);
        self.next_frame = Instant::now();
    }

    /// Where a module's row is laid out (document DIPs).
    fn row_top(&self, id: &str) -> f32 {
        self.layout().iter().find(|(row, ..)| matches!(row, Row::Module(m) if m == id)).map_or(0.0, |(_, y, _)| *y)
    }

    /// Moves the dragged row to where its middle now is; the rows it passes
    /// glide from where they were to where they now belong.
    fn reorder(&mut self) {
        let Some(drag) = &self.drag else { return };
        // (Each row as tall as its words make it.)
        let spans: HashMap<String, (f32, f32)> =
            self.layout().into_iter().filter_map(|(row, y, height)| if let Row::Module(id) = row { Some((id, (y, height))) } else { None }).collect();
        let middle = drag.pointer - drag.grab + spans.get(&drag.id).map_or(0.0, |(_, height)| height / 2.0);
        let before = self.row_tops();
        let id = drag.id.clone();
        let prefix = [OVERLAY, WORKBENCH].into_iter().find(|prefix| id.starts_with(prefix)).unwrap_or("");
        let (list, bare) = self.list(&id);
        let held = list.iter().position(|entry| entry.id == bare).unwrap();
        let entry = list.remove(held);
        let next = list.iter().position(|other| before.get(&format!("{prefix}{}", other.id)).is_some_and(|top| middle < top + spans[&format!("{prefix}{}", other.id)].1 / 2.0)).unwrap_or(list.len());
        list.insert(next, entry);
        if next == held {
            return;
        }
        self.glide_rows(before, &id);
    }

    /// The page's rows listed anew (see `listed`): those come since coming, those taken away going, and how much room each
    /// takes whole kept (to lay one out as it goes), and its picture while it is listed. Whether any is on its way.
    fn list_rows(&mut self, now: Instant) -> bool {
        let mut listed = Vec::new();
        for (row, _, _, (before, height)) in self.laid_out() {
            if matches!(row, Row::Gone(_)) {
                continue;
            }
            let key = row_key(&row);
            let card = row.card().filter(|(_, head)| !head).map(|(card, _)| card);
            listed.push((key.clone(), self.row_quiet(&row)));
            self.row_sizes.insert(key, RowSize { before, height, card });
        }
        let moving = self.listed.list(now, listed);
        let kept: HashSet<&String> = self.listed.rows().map(|(key, _)| key).collect();
        self.row_sizes.retain(|key, _| kept.contains(key));
        self.row_pictures.retain(|key, _| kept.contains(key));
        moving
    }

    /// Where each module's row is laid out (document DIPs).
    fn row_tops(&self) -> HashMap<String, f32> {
        self.layout().into_iter().filter_map(|(row, y, _)| if let Row::Module(id) = row { Some((id, y)) } else { None }).collect()
    }

    /// After the modules' order changed: every row but `moved` glides from
    /// where it was (`before`) to where it now belongs.
    fn glide_rows(&mut self, before: HashMap<String, f32>, moved: &str) {
        let now = Instant::now();
        let after = self.row_tops();
        let id = moved.to_string();
        for (other, was) in before {
            let Some(&now_at) = after.get(&other) else { continue };
            if other == id || now_at == was {
                continue;
            }
            let key = format!("row:{other}");
            let current = self.motion.get(&key).map_or(0.0, |t| t.value(now));
            let mut glide = Transition::settled(was - now_at + current);
            glide.retarget(0.0, GLIDE.0, GLIDE.1, now);
            self.motion.insert(key, glide);
        }
    }

    fn client(&self) -> (f32, f32) {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        ((rect.right - rect.left) as f32 / self.scale, (rect.bottom - rect.top) as f32 / self.scale)
    }

    /// A transition's value, made at `start` if it is new, and sent toward
    /// `to` if that changed (from where it is; with motion reduced, there at once).
    fn animate(&mut self, key: String, to: f32, how: (Duration, Easing), now: Instant, jump: bool) -> f32 {
        let transition = self.motion.entry(key).or_insert_with(|| Transition::settled(to));
        if jump || super::motion::reduced() {
            transition.jump(to);
        } else if transition.target() != to {
            transition.retarget(to, how.0, how.1, now);
        }
        transition.value(now)
    }

    // ---- Drawing ----

    /// Takes up the thread's graphics device for the screen the window is on if it is another (the last was lost, or
    /// the window was moved to a screen another adapter drives: see `gfx::on_screen`), making the window's surface and
    /// the preview's bitmaps again on it.
    fn follow_device(&mut self) -> bool {
        let Ok(current) = gfx::for_window(self.hwnd) else { return false };
        if Rc::ptr_eq(&current, &self.gfx) && self.surface.is_some() {
            return true;
        }
        // All it drew with was the other device's (see `life`). (A window has one composition target: the old one
        // goes first.)
        self.gone();
        let surface = match Surface::new(&current, self.hwnd) {
            Ok(surface) => surface,
            Err(error) => {
                gfx::failed("settings", &current, Some(&error));
                return false;
            }
        };
        self.surface = Some(surface);
        self.gfx = current;
        true
    }

    /// What has come in since it last looked, taken in: desktops read meanwhile (the one shown, if it waited for it;
    /// else kept, unless kept already; the map's in place, if it is still of that screen as it is), and the screen the
    /// preview shows, as it is now, its desktop and those kept wanted till each holds the wallpaper as it is now (read with
    /// those the frame drawn next wants: see `read_wanted`). On every turn of the loop, the window drawn or not (held under the guide, whose small desktops
    /// are the preview's): what it shows taken in is noted as not yet drawn (see `guide_holds_window`).
    fn take_in(&mut self) {
        while let Ok(read) = self.read.1.try_recv() {
            let (lot, ask, desktop) = match read {
                Read::Came { lot, ask, desktop } => (lot, ask, desktop),
                Read::Done(lot) => {
                    self.reads.done(lot);
                    continue;
                }
            };
            if !self.reads.came(lot, &ask) {
                continue;
            }
            // (Drawn with it now, as far as it is drawn: see `guide_holds_window`.)
            self.taken_unseen = true;
            self.next_frame = Instant::now();
            match ask {
                reads::Ask::Stage { screen, work, size } => {
                    let stage = Stage { current: true, ..Stage::new(size, Some(screen), work, Some(desktop)) };
                    let same = |other: &Stage| other.screen == stage.screen && other.work == stage.work && other.size == stage.size;
                    // (What was shown at once, as it was kept: taken again only if the desktop has changed since, and
                    // known to be as it is now either way.)
                    let changed = |other: &Stage| other.desktop.as_ref().is_none_or(|was| stage.desktop.as_ref().is_some_and(|now| now.digest != was.digest));
                    let held = if same(&self.stage) { Some(&mut self.stage) } else { self.kept_stages.iter_mut().find(|kept| same(kept)) };
                    match held {
                        Some(held) if changed(held) => *held = stage,
                        Some(held) => held.current = true,
                        None => self.kept_stages.push(stage),
                    }
                }
                reads::Ask::Map { id, monitor, size } => map_art_came(&mut self.map_art, &id, monitor, size, desktop),
            }
        }
        if let Some(screen) = self.stage_screen() {
            self.show_screen(&screen);
        }
        // (Each one shown or kept, till it holds the wallpaper as it is now: so a refresh asked for is not lost to the
        // screens changing as it is read.)
        for ask in std::iter::once(&self.stage).chain(&self.kept_stages).filter_map(Stage::wanted).collect::<Vec<_>>() {
            self.reads.want(ask);
        }
    }

    fn draw(&mut self, now: Instant) {
        // (The readings its pictures show going to what was read last as they go in it alone: see `view::drawing_for`.)
        let _drawing = crate::ui::view::drawing_for(self.hwnd.0 as isize);
        // (The devices nearby moving only while they are drawn: another page shown, they are not, see `paint_send`.)
        self.send.moving = false;
        let _timed = crate::perf::Timed::start("settings frame", || format!("{:?} {:?}", self.page, self.tab));
        self.take_in();
        self.taken_unseen = false;
        crate::playing::show_in_settings(matches!(self.page, Page::Music | Page::Layout));
        self.sources = crate::playing::music_players();
        if let Some(chosen) = self.settings.music_source.as_ref().filter(|chosen| !self.sources.iter().any(|(id, _)| *id == chosen.id)) {
            self.sources.push((chosen.id.clone(), chosen.name.clone()));
        }
        let dt = self.paced.step(now);
        // (With motion reduced, there at once.)
        let k = if super::motion::reduced() { 1.0 } else { 1.0 - E.powf(-dt / SCROLL_EASE) };
        for (at, to) in [(&mut self.scroll, self.scroll_target), (&mut self.send.scroll, self.send.scroll_to)] {
            *at += (to - *at) * k;
            if (to - *at).abs() < 0.05 {
                *at = to;
            }
        }
        if self.page != Page::Nearby {
            self.send.forget_tip();
        }
        let scrolling = self.scroll != self.scroll_target || self.send.scroll != self.send.scroll_to;
        self.paced.moved(scrolling);
        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let size = ((rect.right - rect.left).max(1) as u32, (rect.bottom - rect.top).max(1) as u32);
        if !self.follow_device() {
            self.next_frame = now + DEVICE_RETRY;
            return;
        }
        // Hidden (made for the guide, about to be shown by it): only the guide drawn (see `guide`).
        if !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            self.next_frame = now + HIDDEN_LOOKED_AT;
            self.draw_guide(now);
            return;
        }
        self.shown();
        self.advance(now);
        let gfx = self.gfx.clone();
        let mut surface = self.surface.take().unwrap();
        let mut creep = None;
        let began = Instant::now();
        let sizing = gfx::sizing(self.by_hand);
        let drawn = surface.draw(&gfx, size, self.scale, |frame| {
            frame.origin(0.0, 0.0);
            creep = self.paint(frame, now);
        });
        drop(sizing);
        // A frame slow enough to be seen, noted (as the widgets' are).
        let took = began.elapsed();
        if took > SLOW_FRAME {
            let ms = |d: Duration| d.as_secs_f32() * 1000.0;
            let (given, ended, handed, spent, card) = (surface.took.given, surface.took.ended, surface.took.handed, surface.took.spent, gfx.drawing_on());
            crate::widget::note_sparingly("settings frame", || {
                format!("settings: a frame took {:.1} ms (its surface given in {:.1}, painted {:.1} (its drawing ended in {:.1}; of it {spent}), handed to the compositor {:.1}, {card})", ms(took), ms(given), ms(took.saturating_sub(given + handed)), ms(ended), ms(handed))
            });
        }
        self.surface = Some(surface);
        self.drawn_size = drawn.is_ok().then_some(size);
        // Not drawn: drawn again shortly (the device gone, on a new one).
        if let Err(error) = &drawn {
            gfx::failed("settings", &self.gfx, Some(error));
            self.next_frame = now + DEVICE_RETRY;
            return;
        }
        self.gfx.sweep();
        self.guide_saw_window_drawn();
        // Sized by hand, and now drawn at rest: what was made for it as it was sized is let go (see `Gfx::settle`).
        if self.by_hand {
            self.was_sized = true;
        } else if std::mem::take(&mut self.was_sized) {
            self.gfx.settle();
        }
        // (A row held still moves only as the pointer does, which asks for a frame itself.)
        let swapping = self.page_swap.is_some() || self.labels.iter().any(|(_, label)| label.before.as_ref().is_some_and(|(_, swap)| swap.at(now).is_some())) || self.surface.as_ref().is_some_and(|surface| surface.holding());
        let pills = self.pills.values().flatten().any(|(_, way)| !way.done(now));
        let moving = self.dots_moving || self.lights_moving || self.rows_moving || self.send.moving || swapping || pills || self.motion.values().any(|t| !t.done(now)) || scrolling || self.layers.turn.turning(now) || self.waving(now).is_some();
        self.settle_thumbs = false;
        self.next_frame = if moving {
            now
        } else if self.page == Page::Disk {
            // (The organizer's page: when it asks for its next frame, just drawn, else now and then for the pages'
            // list.)
            self.disk.as_ref().map_or(now + Duration::from_secs(1), |disk| disk.next_frame().min(now + Duration::from_secs(1)))
        } else if self.page == Page::History {
            self.history.as_ref().map_or(now + Duration::from_secs(1), |history| history.next_frame().min(now + Duration::from_secs(1)))
        } else {
            // Otherwise as often as the preview's charts creep a quarter pixel.
            now + creeping(creep).min(Duration::from_millis(250))
        };
        // (And as the caret of a sensor being named next blinks.)
        if let Some(renaming) = &self.renaming {
            let blinks = (now.duration_since(renaming.blink_from).as_millis() / BLINK.as_millis()) as u32;
            self.next_frame = self.next_frame.min(renaming.blink_from + BLINK * (blinks + 1));
        }
        // (And as the city being written is due to be asked for, or its search answered: see `advance`.)
        if let Some(due) = self.weather_search.due {
            self.next_frame = self.next_frame.min(due);
        }
        if self.weather_search.job.is_some() {
            self.next_frame = self.next_frame.min(now + Duration::from_millis(100));
        }
        // (The desktops wanted as it was drawn read together, those taken in before it was too: see `take_in`.)
        self.read_wanted();
        self.draw_guide(now);
    }

    /// What was under way, taken as it is now, before a frame is drawn: work done on threads of their own (a report put
    /// together, sent, closed; a switch turned; what the remote's helper said) and what is read again now and then.
    /// Not as it is drawn: what is taken may put up a dialog over the window (a report to be sent), which draws as it
    /// waits on it, and its frames, begun while this window's was being drawn, were not drawn, nor this one after
    /// (see `gfx::Frame::whole`).
    fn advance(&mut self, now: Instant) {
        let lang = self.lang;
        // A calendar to subscribe to read: subscribed to, its address written no more, or why not said.
        if self.subscribing.job.as_ref().is_some_and(|job| job.is_finished()) {
            let read = self.subscribing.job.take().unwrap().join().unwrap_or(Err(crate::calendar::subscribe::Why::Unreached));
            match read {
                Ok(subscription) => {
                    if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Subscription) {
                        self.end_rename(false);
                    }
                    self.subscribing = Subscribing::default();
                    self.refocus_added();
                    self.settings.calendar_subscriptions.push(subscription);
                    self.save();
                }
                Err(why) => self.subscribing.said = Some(why),
            }
        }
        if self.subscribing.job.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // A CalDAV server's calendars read: added, what was written let go (the password with it), its rows closed; or
        // why not said.
        if self.dav.job.as_ref().is_some_and(|job| job.is_finished()) {
            let read = self.dav.job.take().unwrap().join().unwrap_or(Err(crate::calendar::subscribe::Why::Unreached));
            match read {
                Ok(added) => {
                    if self.renaming.as_ref().is_some_and(|renaming| matches!(renaming.of, Named::Dav(_))) {
                        self.end_rename(false);
                    }
                    self.dav = Dav::default();
                    self.refocus_added();
                    self.settings.calendar_subscriptions.extend(added);
                    self.save();
                }
                Err(why) => self.dav.said = Some(why),
            }
        }
        if self.dav.job.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // The weather's city being written: asked for as the keys pause (nothing written, nothing found), on a thread
        // of its own, one search at a time; the places found kept where they are for what is written now (else asked
        // again, as written now).
        let search = &mut self.weather_search;
        if let Some(renaming) = self.renaming.as_ref().filter(|renaming| renaming.of == Named::WeatherPlace) {
            let typed = renaming.typing.string().trim().to_string();
            if typed != search.typed {
                search.due = (!typed.is_empty()).then_some(now + WEATHER_ASK_AFTER);
                if typed.is_empty() {
                    (search.asked, search.found, search.said, search.lit, search.pointed) = (String::new(), Vec::new(), None, 0, None);
                }
                search.typed = typed;
            }
        }
        let mut came = false;
        if search.job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            let (asked, job) = search.job.take().unwrap();
            if asked == search.typed {
                came = true;
                let answer = job.join().unwrap_or(Err(crate::weather::SearchWhy::Unreached));
                search.said = answer.as_ref().err().copied();
                // (Not reached, it is asked again as it is written next, though as it was.)
                let reached = search.said != Some(crate::weather::SearchWhy::Unreached);
                (search.asked, search.found, search.lit, search.pointed) = (if reached { asked } else { String::new() }, answer.unwrap_or_default(), 0, None);
            }
        }
        if search.job.is_none() && search.due.is_some_and(|due| now >= due) {
            search.due = None;
            if search.typed != search.asked {
                let (written, zh) = (search.typed.clone(), self.lang == Lang::Zh);
                search.job = Some((written.clone(), std::thread::spawn(move || crate::weather::search(&written, zh))));
            }
        }
        // (The places found brought into sight under the box, as many as fit.)
        if let Some(last) = self.weather_search.found.len().checked_sub(1).filter(|_| came) {
            self.reveal(&Target::WeatherFound(last));
            if let Some(field) = self.renaming.as_ref().map(|_| Target::WeatherField(self.weather_search.card.clone())) {
                self.reveal(&field);
            }
        }

        // An account signed in to: connected (added to the settings, read from then on), or why not said.
        if self.connecting.job.as_ref().is_some_and(|job| job.is_finished()) {
            use crate::calendar::oauth::Why;
            let signed_in = self.connecting.job.take().unwrap().join().unwrap_or(Err(Why::Unreached));
            // (Cancelled as it ended: nothing kept of it.)
            let cancelled = self.connecting.cancel.load(std::sync::atomic::Ordering::Relaxed);
            let connected = match (signed_in, self.connecting.provider) {
                (Ok(_), _) if cancelled => Err(Why::Cancelled),
                (Ok(tokens), Some(provider)) => crate::calendar::account::connect(provider, tokens, &self.settings.calendar_accounts),
                (Ok(_), None) => Err(Why::Cancelled),
                (Err(why), _) => Err(why),
            };
            match connected {
                // (Its card open on its calendars, as it is connected.)
                Ok(crate::calendar::account::Connected::New(account)) => {
                    self.set_open(&account_card(&account.key), true, false);
                    self.settings.calendar_accounts.push(account);
                    self.save();
                }
                Ok(crate::calendar::account::Connected::Again(_)) | Err(crate::calendar::oauth::Why::Cancelled) => {}
                Err(why) => self.connecting.said = Some(why),
            }
            *self.connecting.address.lock().unwrap() = None;
        }
        if self.connecting.job.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // The diagnostics sent: how that went, once it is over.
        if self.sending.as_ref().is_some_and(|sending| sending.is_finished()) {
            self.sent = Some(self.sending.take().unwrap().join().ok().flatten());
        }
        if self.sending.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // What was added to a report: how that went, once it is over.
        if self.adding.as_ref().is_some_and(|(_, adding)| adding.is_finished()) {
            let (id, adding) = self.adding.take().unwrap();
            let sent = adding.join().unwrap_or(false);
            // Its thread's window, open: written in afresh, or what was written kept to be sent again.
            if let Some(window) = self.thread_window(&id) {
                if sent {
                    super::ask::thread::sent(window);
                } else {
                    super::ask::thread::failed(window, pick(lang, "未能发送", "Couldn't send"));
                }
            }
            self.added = Some((id, sent));
            self.followed = crate::reports::list();
            self.follow_thread();
        }
        if self.adding.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // A report closed or opened again: how that went, once it is over.
        if self.turning.as_ref().is_some_and(|(_, _, turning)| turning.is_finished()) {
            let (id, close, turning) = self.turning.take().unwrap();
            let done = turning.join().unwrap_or(false);
            if let Some(window) = self.thread_window(&id) {
                if done {
                    super::ask::thread::writing(window);
                } else {
                    super::ask::thread::failed(window, if close { pick(lang, "未能关闭反馈", "Couldn't close the report") } else { pick(lang, "未能重新打开反馈", "Couldn't reopen the report") });
                }
            }
            self.followed = crate::reports::list();
            self.follow_thread();
        }
        if self.turning.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // The reports sent, as they are now (news is heard on the update check's thread), and the thread open with them.
        if now.duration_since(self.followed_at) > Duration::from_secs(1) {
            self.followed = crate::reports::list();
            self.followed_at = now;
            self.follow_thread();
        }
        // The switches as they are, read.
        if self.reading_switches.as_ref().is_some_and(|reading| reading.is_finished()) {
            if let Ok((autostart, remote, nearby)) = self.reading_switches.take().unwrap().join() {
                self.autostart = autostart;
                self.remote = remote;
                self.nearby_on = nearby;
            }
            *SWITCHES_READ.lock().unwrap() = Some((self.autostart, self.remote, self.nearby_on));
            self.next_frame = now;
        }
        // A switch turned: as it is now.
        if self.switching.as_ref().is_some_and(|(_, _, turning)| turning.is_finished()) {
            let (what, _, turning) = self.switching.take().unwrap();
            let on = turning.join().unwrap_or(false);
            match what {
                SwitchAsked::Startup => self.autostart = on,
                SwitchAsked::Remote => {
                    self.remote = on;
                    self.phones = crate::phone::phones();
                    self.ask_remote(|| ());
                }
                SwitchAsked::Nearby => {
                    self.nearby_on = on;
                    self.ask_nearby(Vec::new());
                }
            }
            *SWITCHES_READ.lock().unwrap() = Some((self.autostart, self.remote, self.nearby_on));
            self.next_frame = now;
        }
        // The diagnostics put together: copied, or shown to be sent.
        if self.reporting.as_ref().is_some_and(|(_, putting)| putting.is_finished()) {
            let (what, putting) = self.reporting.take().unwrap();
            if let Ok(report) = putting.join() {
                match what {
                    ReportFor::Copy => {
                        if crate::diagnostics::copy(self.hwnd, &report) {
                            self.copied_at = Some(Instant::now());
                        }
                    }
                    ReportFor::Send => self.send_report(report),
                    ReportFor::Add => self.add_with_diagnostics(report),
                }
            }
            self.next_frame = now;
        }
        // The remote's helper answered: as it is now, and what was asked of it.
        if self.remote_asked.as_ref().is_some_and(|asked| asked.is_finished()) {
            if let Ok(answer) = self.remote_asked.take().unwrap().join() {
                self.remote_lights = answer.lights;
                self.remote_raised = answer.raised;
                self.remote_screens = answer.screens;
                self.phones = answer.phones;
            }
            self.next_frame = now;
        }
        // Nearby transfer as the helper says it, once it has answered all it was asked (an answer to what was asked
        // before would show it as it was before what was asked since).
        if let Some((_, answered)) = &self.nearby_link {
            let mut said = None;
            while let Ok(answer) = answered.try_recv() {
                self.nearby_waiting = self.nearby_waiting.saturating_sub(1);
                said = Some(answer);
            }
            if let Some(answer) = said.filter(|_| self.nearby_waiting == 0) {
                // (Not answered: as it was last said.)
                if let Some(mut nearby) = answer {
                    // (In the order the user put them: a PC lifted in the phone's row, as the row has them now.)
                    let order = match &self.phone.grip {
                        Some(Grip { how: Gripped::Lifted { .. }, .. }) => self.paired_pcs().iter().map(|pc| pc.fingerprint.clone()).collect(),
                        _ => self.settings.pcs_order.clone(),
                    };
                    crate::pcs::ordered(&mut nearby.paired, &order);
                    self.nearby = Some(nearby);
                }
                self.next_frame = now;
            }
        }
        // Read again while its page shows, once the helper has written what it keeps since (a device trusted from the
        // edge's notice appears): looked at, not read, every second.
        if matches!(self.page, Page::Nearby | Page::Devices | Page::Phone) && self.nearby_at.is_none_or(|at| now.duration_since(at) > Duration::from_secs(1)) {
            let written = crate::phone::phones_written();
            if written != self.nearby_written || self.nearby.is_none() && self.nearby_at.is_none() {
                self.nearby_written = written;
                self.ask_nearby(Vec::new());
            }
            self.nearby_at = Some(now);
            self.next_frame = self.next_frame.min(now + Duration::from_secs(1));
        }
        // (What is done without of the hardware's readings: its row goes once they are read again.)
        if self.page == Page::Monitor && self.tab == Tab::Data && !crate::source::stopped().is_empty() {
            self.next_frame = self.next_frame.min(now + Duration::from_millis(500));
        }
        if self.switching.is_some() || self.reading_switches.is_some() || self.reporting.is_some() || self.remote_asked.is_some() || self.nearby_waiting > 0 || self.offering.is_some() || self.app_asked.is_some() {
            self.next_frame = self.next_frame.min(now + Duration::from_millis(100));
        }
        // The lights' program fetched (or taken away): how that went, once it is over.
        // (Once what was being asked of the remote is over: that would not have heard of this, and another asked
        // meanwhile is not taken.)
        let free = self.remote_asked.is_none();
        if free && self.fetching.as_ref().is_some_and(|fetching| fetching.is_finished()) {
            let done = self.fetching.take().unwrap().join().unwrap_or(false);
            self.fetch_failed = !done;
            self.ask_remote(|| ());
        }
        if free && self.remote_asked.is_none() && self.raising.as_ref().is_some_and(|(_, raising)| raising.is_finished()) {
            let (wanted, raising) = self.raising.take().unwrap();
            self.raise_failed = (!raising.join().unwrap_or(false)).then_some(wanted);
            self.ask_remote(|| ());
        }
        if self.fetching.is_some() || self.raising.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        if self.netease_work.as_ref().is_some_and(|(_, work)| work.is_finished()) {
            let (work, handle) = self.netease_work.take().unwrap();
            match handle.join().unwrap_or(Err(crate::netease::Failed::Put)) {
                Ok((ours, restart)) => {
                    // Whose the loader is now: Glance's only as it put it in (taken back, no longer).
                    if work == NetEaseWork::Remove || ours {
                        self.settings.netease_loader = work == NetEaseWork::Install;
                        self.save();
                    }
                    self.netease_restart = restart;
                    self.netease_failed = None;
                }
                Err(failed) => self.netease_failed = Some((work, failed)),
            }
            self.netease_has = self.netease.as_ref().map_or(crate::netease::Installed::No, crate::netease::installed);
        }
        if self.netease_work.is_some() {
            self.next_frame = now + Duration::from_millis(300);
        }
        // The drives Recent files reads, read again now and then while they are offered (a drive plugged in or taken
        // out comes and goes), taken as they are read.
        if self.reading_drives.as_ref().is_some_and(|reading| reading.is_finished()) {
            if let Ok(drives) = self.reading_drives.take().unwrap().join() {
                self.drives = drives;
            }
            self.next_frame = now;
        }
        if self.page == Page::Workbench && self.settings.station.recent && self.reading_drives.is_none() && self.drives_at.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(2)) {
            self.reading_drives = Some(std::thread::spawn(crate::station::recent::volumes));
            self.drives_at = Some(now);
        }
        // The folder chosen for what devices nearby send, once the chooser is closed (none chosen: as it was).
        if self.choosing_kept.as_ref().is_some_and(|choosing| choosing.is_finished()) {
            let chosen = self.choosing_kept.take().unwrap().join().unwrap_or_default();
            if let Some(folder) = chosen.into_iter().next() {
                self.settings.nearby_folder = Some(folder);
                self.save();
            }
            self.next_frame = now;
        }
        // The folders chosen in Windows' chooser, once it is closed.
        if self.choosing_folders.as_ref().is_some_and(|(_, choosing)| choosing.is_finished()) {
            let (of, choosing) = self.choosing_folders.take().unwrap();
            let chosen = choosing.join().unwrap_or_default();
            match of {
                ChoosingFor::Recent => self.add_recent_folders(chosen),
                ChoosingFor::Storage => self.add_folders(chosen),
            }
            self.next_frame = now;
        }
        // The phones paired, read again now and then while they are shown: one that has just taken the pairing offered
        // appears (and the pairing is offered anew: see `keep_offer`).
        // (Read only once the remote has written them since: looked at, not read, every second.)
        if matches!(self.page, Page::Phone | Page::Devices) && now.duration_since(self.phones_at) > Duration::from_secs(1) {
            let written = crate::phone::phones_written();
            if written != self.phones_written {
                let phones = crate::phone::phones();
                self.phones = phones;
                self.phones_written = written;
            }
            self.phones_at = now;
            self.next_frame = self.next_frame.min(now + Duration::from_secs(1));
        }
        self.keep_offer(now);
        self.keep_pairing(now);
        // The devices found nearby, as the helper last found them (those this PC knows already listed above them), and
        // those being trusted, taken while the devices' page shows: the devices nearby asked to say themselves as it
        // opens and now and then while it shows (one that came since says itself, one that went is forgotten).
        if self.page == Page::Devices {
            let shown = crate::nearby::shown();
            // (Those trusted, and those added by their addresses, are listed in their own groups, a paired phone's page
            // open among the phones.)
            let known: Vec<&str> = self.nearby.iter().flat_map(|nearby| nearby.trusted.iter().map(|trusted| trusted.fingerprint.as_str()).chain(nearby.added.iter().map(|added| added.fingerprint.as_str())).chain(nearby.paired.iter().map(|pc| pc.fingerprint.as_str()))).collect();
            // (A Glance PC that can be paired, found or reached by its address: paired, not trusted.)
            let pairable: Vec<String> = shown.devices.iter().filter(|device| device.pairs).map(|device| device.fingerprint.clone()).collect();
            if pairable != self.pairable {
                self.pairable = pairable;
                self.next_frame = now;
            }
            let found: Vec<crate::nearby::Device> = shown.devices.into_iter().filter(|device| !crate::nearby::web_page(&device.fingerprint) && !known.iter().any(|known| known.eq_ignore_ascii_case(&device.fingerprint))).collect();
            if found != self.found || shown.trusting != self.trusting {
                self.found = found;
                self.trusting = shown.trusting;
                self.next_frame = now;
            }
            if self.announced_at.is_none_or(|at| now.duration_since(at) >= ANNOUNCE_EVERY) {
                crate::nearby::announce();
                self.announced_at = Some(now);
            }
            // (The helper run to find them, and to be found, while the page shows, where it runs for nothing that does
            // (no receiving, no PC paired): a PC is paired from here, both PCs running it, see `nearby::want_to_send`.)
            crate::nearby::want_to_send();
            self.next_frame = self.next_frame.min(now + Duration::from_millis(500));
        } else if self.page != Page::Nearby {
            // (That page asks them itself, see `send_tick`.)
            self.announced_at = None;
        }
    }

    /// Draws everything, and returns how fast the preview's charts move
    /// (physical pixels a second).
    fn paint(&mut self, frame: &Frame, now: Instant) -> Option<f32> {
        // (The guide's demonstration on the layout page moved on, where what it moves to is as last drawn.)
        self.play_drag(now);
        let palette = self.palette.clone();
        let (width, height) = self.client();
        if !self.mica {
            fill(frame, palette.window, 0.0, 0.0, width, height, 0.0);
        }
        let hovered = self.hovered();
        // The pointer come onto the AI page's row: Qiuqiu greets it there, once (see `icons::ai_waving`), unless
        // Windows is told to show no animations.
        if hovered == Some(Target::Nav(Page::Ai)) && self.hovered_now != hovered && !crate::ui::motion::reduced() {
            self.waved = Some(now);
        }
        self.hovered_now = hovered;
        let held = self.pressed.as_ref().filter(|held| self.hovered_now.as_ref() == Some(*held));
        self.lights_moving = self.lights.light(now, self.hovered_now.as_ref(), held);
        self.targets.clear();
        self.follows_pointer.clear();
        self.paint_nav(frame, &palette, now, height);
        self.rows_moving = self.list_rows(now);
        self.pills_seen = std::mem::take(&mut self.pills_drawn);
        self.pills.retain(|key, _| self.pills_seen.contains(key));
        // The page left going, as it was left, or the page turned to coming in after it (see `PageSwap`).
        let swapping = self.page_swap.as_ref().and_then(|swap| swap.swap.at(now));
        if swapping.is_none() {
            self.page_swap = None;
        }
        let under = self.page_swap.as_ref().is_some_and(|swap| swap.under);
        let ((dx, dy), shows) = match swapping {
            Some(crate::ui::motion::Swapping::Out { opacity, .. }) => {
                self.paint_left(frame, &palette, now, height, opacity);
                ((0.0, 0.0), 0.0)
            }
            Some(crate::ui::motion::Swapping::In { opacity, shift, .. }) => (self.turned.shown(shift), opacity),
            None => ((0.0, 0.0), 1.0),
        };
        if self.page == Page::Disk {
            if shows > 0.0 {
                let _moved = frame.moved(Matrix3x2::translation(dx, dy));
                frame.faded(shows, || {
                    if let Some(disk) = self.disk.as_mut() {
                        disk.draw(frame, now);
                    }
                });
            }
            self.paint_played_pointer(frame);
            return None;
        }
        if self.page == Page::History {
            if shows > 0.0 {
                let _moved = frame.moved(Matrix3x2::translation(dx, dy));
                frame.faded(shows, || {
                    let theme = Theme::new(Skin::named(&self.settings.skin), self.dark);
                    let on = self.settings.history;
                    if let Some(history) = self.history.as_mut() {
                        history.draw(frame, now, on, &theme);
                    }
                });
            }
            self.paint_played_pointer(frame);
            return None;
        }
        // The preview before the list (they do not meet): it finds how large the panel can be on its screen, which the
        // panel size's slider reaches to (drawn first, the list's slider took the size before it was found, the
        // largest there is, and its knob jumped as the window first showed).
        self.send.area = None;
        let creep = {
            let _timed = crate::perf::Timed::start("settings preview", String::new);
            self.paint_preview(frame, &palette, width, height)
        };
        self.tell_send_area();
        if under {
            let _clipped = frame.clipped(NAV, 0.0, self.pane(), height);
            self.paint_list(frame, &palette, now, height, Drawn::Head);
        }
        if shows > 0.0 {
            unsafe { frame.dc.PushAxisAlignedClip(&rect(NAV, 0.0, self.pane(), height), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            {
                let _timed = crate::perf::Timed::start("settings list", String::new);
                let _moved = frame.moved(Matrix3x2::translation(dx, dy));
                frame.faded(shows, || self.paint_list(frame, &palette, now, height, if under { Drawn::Under } else { Drawn::Whole }));
            }
            unsafe { frame.dc.PopAxisAlignedClip() };
        }
        self.paint_pairing(frame, &palette, width, height);
        self.paint_played_pointer(frame);
        creep
    }

    /// The page left (see `PageSwap`) as it was left, as clear as `opacity`: drawn as it was the first time (its state
    /// as it was left taken back for that, then put back), and kept so, drawn again as it was after.
    fn paint_left(&mut self, frame: &Frame, palette: &Palette, now: Instant, height: f32, opacity: f32) {
        let Some(swap) = self.page_swap.as_ref() else { return };
        if swap.kept.is_none() {
            let (left, part) = (swap.left.clone(), if swap.under { Drawn::Under } else { Drawn::Whole });
            let shown = Left { page: self.page, tab: self.tab, scroll: self.scroll, raised: std::mem::take(&mut self.raised), more_open: self.more_open };
            let (scroll_target, drag, targets) = (self.scroll_target, self.drag.take(), self.targets.len());
            (self.page, self.tab, self.scroll, self.scroll_target, self.raised, self.more_open) = (left.page, left.tab, left.scroll, left.scroll, left.raised, left.more_open);
            let kept = frame.record().and_then(|recording| {
                if self.page == Page::Disk {
                    if let Some(disk) = self.disk.as_mut() {
                        disk.draw(frame, now);
                    }
                } else {
                    let _clipped = frame.clipped(NAV, 0.0, self.pane(), height);
                    self.paint_list(frame, palette, now, height, part);
                }
                recording.keep()
            });
            (self.page, self.tab, self.scroll, self.scroll_target, self.raised, self.more_open, self.drag) = (shown.page, shown.tab, shown.scroll, scroll_target, shown.raised, shown.more_open, drag);
            // (Nothing of it takes a press: it is going.)
            self.targets.truncate(targets);
            if let Some(swap) = self.page_swap.as_mut() {
                swap.kept = kept;
            }
        }
        if let Some(kept) = self.page_swap.as_ref().and_then(|swap| swap.kept.as_ref()) {
            frame.again(kept, Matrix3x2::identity(), opacity);
        }
    }

    /// The pages' list: the window's name, then each page, the one shown lit and marked in the accent. The components'
    /// own pages come under their heading (a name, not a page), and a rule sets them apart from the phone's and
    /// Glance's own after them.
    fn paint_nav(&mut self, frame: &Frame, palette: &Palette, now: Instant, height: f32) {
        let lang = self.lang;
        let left = 16.0;
        let width = NAV - 2.0 * left + 8.0;
        let title = Font::new(Family::SegoeDisplay, 20.0, 600.0);
        text_centred(frame, pick(lang, "设置", "Settings"), title, palette.text, left + 8.0, PAD_TOP + 18.0, width, Align::Start);
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let heading = Font::new(Family::Segoe, 12.0, 600.0);
        let mut y = PAD_TOP + 52.0;
        // (Each page's row as tall as the window holds them all, down to the least a row of the list is.)
        let pages = NAV_ITEMS.iter().filter(|item| matches!(item, NavItem::Page(_))).count() as f32;
        let between = NAV_ITEMS.iter().map(|item| match item {
            NavItem::Components => NAV_GAP + NAV_HEADING,
            NavItem::Rule => NAV_GAP,
            NavItem::Page(_) => 0.0,
        }).sum::<f32>();
        let item_h = ((height - y - between - 12.0) / pages - 4.0).clamp(NAV_ITEM_LEAST, NAV_ITEM);
        let mut marked = None;
        for item in NAV_ITEMS {
            let page = match item {
                NavItem::Components => {
                    y += NAV_GAP;
                    text_centred(frame, item.name(lang), heading, palette.text3, left + 12.0, y + NAV_HEADING / 2.0, width, Align::Start);
                    y += NAV_HEADING;
                    continue;
                }
                NavItem::Rule => {
                    y += NAV_GAP / 2.0;
                    fill(frame, palette.rule, left + 12.0, y - 0.5, width - 24.0, 1.0, 0.0);
                    y += NAV_GAP / 2.0;
                    continue;
                }
                NavItem::Page(page) => page,
            };
            let r = Rect { x: left, y, w: width, h: item_h };
            y += item_h + 4.0;
            let target = Target::Nav(page);
            // (The reports' page is General's own, the calendar's the workbench's.)
            let own = (page == Page::General && self.page == Page::Reports) || (page == Page::Workbench && self.page == Page::Calendar);
            let shown = page == self.page || own;
            // (The ground of the page shown coming on as a colour changes, the one left going: a hover's under it as
            // far as it is not there.)
            let ground = self.animate(format!("nav:ground:{page:?}"), if shown { 1.0 } else { 0.0 }, (crate::ui::motion::QUICK, crate::ui::motion::MOVE), now, false);
            let lit = self.lit(&target) * (1.0 - ground);
            if lit > 0.0 {
                fill(frame, palette.hover.alpha(lit), r.x, r.y, r.w, r.h, 6.0);
            }
            if ground > 0.0 {
                fill(frame, palette.control.alpha(ground), r.x, r.y, r.w, r.h, 6.0);
            }
            if shown {
                marked = Some(r.y + r.h / 2.0);
            }
            let cy = r.y + r.h / 2.0;
            let at = Point { x: r.x + 22.0, y: cy };
            match self.waving(now).filter(|_| page == Page::Ai) {
                Some(ms) => frame.ai_waving(ms, at, 16.0, palette.text),
                None => frame.icon(page.icon(), at, 16.0, palette.text),
            }
            text_centred(frame, item.name(lang), label, palette.text, r.x + 46.0, cy, r.w - 50.0, Align::Start);
            // A newer Glance is out, the site has a notice unread, or a report sent has news unread: a dot on the page
            // they are seen from.
            if page == Page::General && self.general_has_news() {
                fill(frame, palette.selection, r.x + r.w - 20.0, cy - 3.0, 6.0, 6.0, 3.0);
            }
            // (Its focus drawn here, whatever page is shown: the disk's and the history's have no list to draw it over.)
            if self.keyboard && self.focus.as_ref() == Some(&target) {
                controls::ring(frame, palette, r, -1.0);
            }
            self.targets.push((r, target));
        }
        // The mark on the page shown going to it from the one shown before as Windows' own does (as the monitor's tabs'
        // bar goes: see `TAB_MARK`): its end toward it first, stretching it, its other end after, drawing it in again
        // (at once with Windows' animation effects off, a thing moving while it shows).
        if let Some(middle) = marked {
            let (to_top, to_bottom) = (middle - NAV_MARK / 2.0, middle + NAV_MARK / 2.0);
            let down = self.motion.get(NAV_MARK_TOP).is_some_and(|top| to_top > top.target());
            let (top_how, bottom_how) = if down { (TAB_MARK_TRAILS, TAB_MARK_LEADS) } else { (TAB_MARK_LEADS, TAB_MARK_TRAILS) };
            let top = self.animate(NAV_MARK_TOP.into(), to_top, top_how, now, false);
            let bottom = self.animate(NAV_MARK_BOTTOM.into(), to_bottom, bottom_how, now, false);
            fill(frame, palette.selection, left, top, 3.0, bottom - top, 1.5);
        }
    }

    /// How lit `target` is (0 to 1): its hover's ground coming as the pointer comes onto it, going as it leaves (see
    /// `lights`).
    fn lit(&self, target: &Target) -> f32 {
        self.lights.lit(target, self.hovered_now.as_ref() == Some(target))
    }

    /// How large `target` is drawn as it is held down, of its size (see `lights`).
    fn held_size(&self, target: &Target) -> f32 {
        self.lights.pressed(target)
    }

    /// A button of an icon alone (`icon`, `size` across, in `ink`) in `rect`, pressed as `target`: on a plate as lit as it
    /// is, drawn as large as it is held down.
    #[allow(clippy::too_many_arguments)]
    fn lit_icon(&self, frame: &Frame, palette: &Palette, rect: Rect, target: &Target, icon: Icon, size: f32, ink: Color) {
        let lit = self.lit(target);
        frame.scaled(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, self.held_size(target), |frame| {
            if lit > 0.0 {
                fill(frame, palette.hover.alpha(lit), rect.x, rect.y, rect.w, rect.h, 6.0);
            }
            frame.icon(icon, Point { x: rect.x + rect.w / 2.0, y: rect.y + rect.h / 2.0 }, size, ink);
        });
    }

    /// How far Qiuqiu, the AI page's icon in the pages' list, is into greeting the pointer (ms), while it is.
    fn waving(&self, now: Instant) -> Option<f32> {
        let gone = now.saturating_duration_since(self.waved?);
        (gone < crate::ui::icons::AI_WAVE).then_some(gone.as_secs_f32() * 1000.0)
    }

    /// The page's rows as `part` says, as far as they are scrolled, the focus's ring and the list's thumb over them.
    fn paint_list(&mut self, frame: &Frame, palette: &Palette, now: Instant, height: f32, part: Drawn) {
        let lang = self.lang;
        let left = NAV + PAD_SIDE;
        let width = self.cards();
        let scroll = self.scroll;
        let hovered = self.hovered_now.clone();
        let over = match hovered {
            Some(Target::Slider(field)) => Some(field),
            _ => None,
        };
        self.dots_moving = self.slider_dots.step(now, over, self.sliding.map(|(field, _)| field));
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        let mut dragged = None;
        let placed = self.layout();
        let pictures = RefCell::new(Vec::new());
        // How far each card that opens reaches down (a module's, a phone's): its row, and as it opens, that share of
        // the rows inside it; and where the card's top is. A card's rows follow its head's.
        let mut reach: HashMap<String, f32> = HashMap::new();
        let mut card_top: HashMap<String, f32> = HashMap::new();
        let mut own: HashMap<String, f32> = HashMap::new();
        for (row, top, row_height) in &placed {
            // (A row going that was in a card still there reaches it down as far as its room still takes: its card's
            // ground under it as it goes.)
            let card = match row {
                Row::Gone(key) => self.row_sizes.get(key).and_then(|size| size.card.clone()).filter(|card| card_top.contains_key(card)).map(|card| (card, false)),
                row => row.card(),
            };
            match card {
                Some((id, true)) => {
                    card_top.insert(id.clone(), *top);
                    reach.insert(id.clone(), *row_height);
                    own.insert(id, *row_height);
                }
                Some((id, false)) => {
                    let to = top + row_height - card_top[&id];
                    reach.insert(id, to);
                }
                None => {}
            }
        }
        let open: HashMap<String, f32> = card_top.keys().map(|id| (id.clone(), self.opened(id))).collect();
        for (id, extent) in reach.iter_mut() {
            // (Closed, as tall as the module's own row, its words in as many lines as they take.)
            *extent = own[id] + (*extent - own[id]) * open[id];
        }
        for (row, top, row_height) in placed.into_iter().filter(|(row, ..)| part.has(row)) {
            let y = top - scroll;
            let extent = match row.card() {
                Some((id, true)) => reach[&id],
                _ => row_height,
            };
            if y > height || y + extent + 60.0 < 0.0 {
                continue;
            }
            // A row inside a card shows only within the card as far as it
            // has opened, and takes clicks once it is open.
            // (Its clip taken off as the row is done with, however that comes: see `gfx::Pushed`.)
            let (inside, _clipped) = match row.card() {
                Some((id, false)) => {
                    let glide = self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    let top = card_top[&id] - scroll + glide;
                    (Some(open[&id] >= 1.0), Some(frame.clipped(left, top, width, reach[&id])))
                }
                _ => (None, None),
            };
            let usable = inside.unwrap_or(true);
            // A row of a list, as it comes (as clear as it has come) and as it is drawn, kept to be shown going (see
            // `listed`). One going, as it was last drawn, fading where it is.
            let key = row_key(&row);
            let shows = self.listed.shows(&key);
            if let Row::Gone(key) = &row {
                if let Some((kept, at)) = self.row_pictures.get(key) {
                    frame.again(kept, Matrix3x2::translation(0.0, y - at), shows);
                }
                continue;
            }
            let _kept = (!self.row_quiet(&row)).then(|| frame.record()).flatten().map(|mut recording| {
                recording.seen_through(shows);
                KeptRow { recording: Some(recording), key, at: y, into: &pictures }
            });
            match row {
                Row::More(count) => self.more_row(frame, palette, count, left, y, width, row_height, now),
                // (A page of another's: that one's name before its own, pressed to turn back to it.)
                Row::Title if self.page == Page::Calendar => {
                    let title = Font::new(Family::SegoeDisplay, 28.0, 600.0);
                    let back = Target::Nav(Page::Workbench);
                    let up = NavItem::Page(Page::Workbench).name(lang);
                    let up_w = frame.gfx.measure(up, title);
                    text_centred(frame, up, title, palette.text2.mix(palette.text, self.lit(&back)), left, y + 22.0, up_w + 1.0, Align::Start);
                    self.targets.push((Rect { x: left, y: y + 2.0, w: up_w, h: 40.0 }, back));
                    frame.icon(Icon::ChevronRight, Point { x: left + up_w + 18.0, y: y + 24.0 }, 20.0, palette.text2);
                    text_centred(frame, self.page.name(lang), title, palette.text, left + up_w + 36.0, y + 22.0, width - up_w - 36.0, Align::Start);
                }
                Row::Title => {
                    let title = Font::new(Family::SegoeDisplay, 28.0, 600.0);
                    text_centred(frame, self.page.name(lang), title, palette.text, left, y + 22.0, width, Align::Start);
                }
                // Each tab's name, the one shown marked under its middle by a short bar in the accent, as Windows' own
                // tabs are (a selector bar's).
                Row::Tabs => {
                    let font = |shown: bool| Font::new(Family::Segoe, 14.0, if shown { 600.0 } else { 400.0 });
                    // The first tab's name flush with the cards under it, no rule across.
                    let base = y + row_height - 8.0;
                    let mut x = left;
                    let mut middle = None;
                    for tab in TABS {
                        let name = tab.name(lang);
                        let shown = tab == self.tab;
                        let w = frame.gfx.measure(name, font(true));
                        let target = Target::Tab(tab);
                        let lit = if shown { 0.0 } else { self.lit(&target) };
                        let r = Rect { x: x - 12.0, y, w: w + 24.0, h: row_height - 8.0 };
                        if lit > 0.0 {
                            fill(frame, palette.hover.alpha(lit), r.x, r.y + 4.0, r.w, r.h - 8.0, 6.0);
                        }
                        text_centred(frame, name, font(shown), if shown { palette.text } else { palette.text2.mix(palette.text, lit) }, x, y + (row_height - 8.0) / 2.0, w + 12.0, Align::Start);
                        if shown {
                            middle = Some(x + w / 2.0);
                        }
                        self.targets.push((r, target));
                        x += w + 28.0;
                    }
                    // Another tab chosen, the bar goes to it as Windows' does: its end toward it first, stretching it,
                    // its other end after, drawing it in again.
                    if let Some(middle) = middle {
                        let (to_left, to_right) = (middle - TAB_MARK / 2.0, middle + TAB_MARK / 2.0);
                        let rightward = self.motion.get("tab-mark:left").is_some_and(|edge| to_left > edge.target());
                        let (left_how, right_how) = if rightward { (TAB_MARK_TRAILS, TAB_MARK_LEADS) } else { (TAB_MARK_LEADS, TAB_MARK_TRAILS) };
                        let from = self.animate("tab-mark:left".into(), to_left, left_how, now, false);
                        let to = self.animate("tab-mark:right".into(), to_right, right_how, now, false);
                        fill(frame, palette.selection, from, base - 2.0, to - from, 3.0, 1.5);
                    }
                }
                Row::Element(id, name) => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let (title, word) = self.item_label(id, name);
                    let on = self.item_on(id, name);
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    field_label(frame, palette, &title, word.as_deref(), label, hint, left + ROW_SIDE, y + row_height / 2.0, switch_left - 16.0 - left - ROW_SIDE);
                    let target = Target::Element(id, name);
                    let pressed = self.pressed == Some(target.clone());
                    self.toggle(frame, palette, format!("element:{id}:{name}"), on, true, switch_left, y + row_height / 2.0, now, (pressed, self.lit(&target)));
                    self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                }
                // Opened from the menu of what a calendar is added from: its name and what it says, inset as an item of
                // the accounts', and the box the address is written in.
                Row::Subscribe => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let reading = self.subscribing.job.is_some();
                    let boxed = Rect { x: left + width - ROW_SIDE - KEY_FIELD, y: cy - 14.0, w: KEY_FIELD, h: 28.0 };
                    let said = self.subscribe_said();
                    field_label(frame, palette, pick(lang, "订阅地址", "Calendar address"), Some(&said), label, hint, left + ITEM_INSET, cy, boxed.x - 16.0 - left - ITEM_INSET);
                    if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Subscription) {
                        self.paint_rename(frame, palette, label, boxed.x + 8.0, cy, boxed.w - 8.0, now);
                    } else {
                        let target = Target::SubscribeField;
                        let lit = if reading { 0.0 } else { self.lit(&target) };
                        fill(frame, palette.control.mix(palette.hover, lit), boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
                        stroke_inside(frame, boxed, 6.0, palette.rule);
                        let written = &self.subscribing.written;
                        let (shown, color) = if written.is_empty() { ("https:// 或 webcal://", palette.text3) } else { (written.as_str(), if reading { palette.text3 } else { palette.text }) };
                        let shown = if written.is_empty() && lang == Lang::En { "https:// or webcal://" } else { shown };
                        frame.clip(boxed.x + 8.0, boxed.y, boxed.w - 16.0, boxed.h);
                        text_centred(frame, shown, label, color, boxed.x + 8.0, cy, boxed.w - 16.0, Align::Start);
                        frame.unclip();
                        if !reading {
                            self.targets.push((boxed, target));
                        }
                    }
                }
                // Under them, the buttons adding what is written there and closing the rows, right of the boxes' edge
                // (quiet while it is read).
                Row::AddButtons => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let quiet = if self.adding() { Button::Quiet } else { Button::Plain };
                    let right = self.button(frame, palette, pick(lang, "添加", "Add"), left + width - ROW_SIDE, cy, self.add_target(), quiet);
                    self.button(frame, palette, pick(lang, "取消", "Cancel"), right - 8.0, cy, Target::AddCancel, quiet);
                }
                // A CalDAV server's row: its name and what it says, inset as an item of the accounts', and its box (the
                // password's written unseen).
                Row::Dav(field) => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let reading = self.dav.job.is_some();
                    let boxed = Rect { x: left + width - ROW_SIDE - KEY_FIELD, y: cy - 14.0, w: KEY_FIELD, h: 28.0 };
                    let said = self.dav_said(field);
                    let (name, empty) = self.dav_names(field);
                    field_label(frame, palette, name, Some(&said), label, hint, left + ITEM_INSET, cy, boxed.x - 16.0 - left - ITEM_INSET);
                    if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Dav(field)) {
                        self.paint_rename(frame, palette, label, boxed.x + 8.0, cy, boxed.w - 8.0, now);
                    } else {
                        let target = Target::DavField(field);
                        let lit = if reading { 0.0 } else { self.lit(&target) };
                        fill(frame, palette.control.mix(palette.hover, lit), boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
                        stroke_inside(frame, boxed, 6.0, palette.rule);
                        let written = self.dav.written(field);
                        frame.clip(boxed.x + 8.0, boxed.y, boxed.w - 16.0, boxed.h);
                        if field == DavField::Password && !written.is_empty() {
                            for at in 0..written.encode_utf16().count() {
                                let dot_x = boxed.x + 8.0 + at as f32 * KEY_STEP + (KEY_STEP - KEY_DOT) / 2.0;
                                fill(frame, if reading { palette.text3 } else { palette.text }, dot_x, cy - KEY_DOT / 2.0, KEY_DOT, KEY_DOT, KEY_DOT / 2.0);
                            }
                        } else {
                            let (shown, color) = if written.is_empty() { (empty, palette.text3) } else { (written, if reading { palette.text3 } else { palette.text }) };
                            text_centred(frame, shown, label, color, boxed.x + 8.0, cy, boxed.w - 16.0, Align::Start);
                        }
                        frame.unclip();
                        if !reading {
                            self.targets.push((boxed, target));
                        }
                    }
                }
                // An account's card: its provider's mark (a red dot on it where something of it was not read), the
                // address it is known by over whose it is and how many calendars it has, its buttons, and its chevron.
                // The whole row opens it, as a module's card (the chevron turning over as it does), on its calendars.
                Row::Account(key) => {
                    let Some((name, word)) = self.account_row(&key) else { continue };
                    card(frame, palette, left, y, width, extent, palette.card);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE;
                    let opens = account_card(&key);
                    let open = self.expanded.contains(&opens);
                    let turn = self.animate(format!("chevron:{opens}"), if open { 180.0 } else { 0.0 }, folding(open), now, false);
                    let cx = right - 6.0;
                    frame.place(Matrix3x2::rotation_around(turn, Vector2 { X: cx, Y: cy }));
                    frame.icon(Icon::ChevronDown, Point { x: cx, y: cy }, CHEVRON, palette.text2);
                    frame.origin(0.0, 0.0);
                    right -= CHEVRON_ROOM + 4.0;
                    for (text, target) in self.account_buttons(&key) {
                        right = self.button(frame, palette, text, right, cy, target, Button::Plain) - 8.0;
                    }
                    let mark = match self.settings.calendar_accounts.iter().find(|account| account.key == key).map(|account| account.provider) {
                        Some(crate::calendar::oauth::Provider::Microsoft) => super::marks::Mark::Microsoft,
                        _ => super::marks::Mark::Google,
                    };
                    let at = Point { x: left + 22.0, y: cy };
                    Canvas::mark(frame, mark, at, 16.0, palette.text, 1.0);
                    // (Ringed by the card's ground, apart from the mark's colours.)
                    if self.account_problem(&key) {
                        let dot = Point { x: at.x + 7.0, y: at.y - 7.0 };
                        Canvas::fill_circle(frame, palette.card, dot, 5.0);
                        Canvas::fill_circle(frame, palette.caution, dot, 3.5);
                    }
                    field_label(frame, palette, &name, Some(&word), label, hint, left + ITEM_INSET, cy, right - left - ITEM_INSET);
                    self.targets.push((Rect { x: left, y, w: width, h: row_height }, Target::OpenAccount(key)));
                }
                // In an account's card, under a hairline across it as a module's items are: the calendar's colour,
                // its name over what is said of it (its account's own, how it was last read where that failed), and
                // its switch.
                Row::AccountCalendar(_, key) => {
                    let Some((name, word, _, on)) = self.calendar_row(&key) else { continue };
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let cy = y + row_height / 2.0;
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    let colour = crate::calendar::store::snapshot().calendars.iter().find(|calendar| calendar.key == key).map_or(0, |calendar| calendar.colour);
                    fill(frame, Color::hex(colour, 1.0), left + 22.0 - 5.0, cy - 5.0, 10.0, 10.0, 2.5);
                    field_label(frame, palette, &name, Some(&word), label, hint, left + ITEM_INSET, cy, switch_left - 16.0 - left - ITEM_INSET);
                    let target = Target::Calendar(key.clone());
                    let pressed = self.pressed == Some(target.clone());
                    self.toggle(frame, palette, format!("calendar:{key}"), on, true, switch_left, cy, now, (pressed, self.lit(&target)));
                    if usable {
                        self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                    }
                }
                // What it does (or how the sign-in goes), and its buttons.
                Row::Connect => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE;
                    for (text, target) in self.connect_buttons() {
                        let kind = if target == Target::AddCalendar { Button::Menu } else { Button::Plain };
                        right = self.button(frame, palette, text, right, cy, target, kind) - 8.0;
                    }
                    frame.icon(Icon::CalendarPlus, Point { x: left + 22.0, y: cy }, 16.0, palette.text2);
                    let said = self.connect_said();
                    field_label(frame, palette, pick(lang, "添加日历", "Add a calendar"), Some(&said), label, hint, left + ITEM_INSET, cy, right - left - ITEM_INSET);
                }
                // Its icon by what kind it is, its name and what it is, and its switch.
                Row::Calendar(key) => {
                    let Some((name, word, icon, on)) = self.calendar_row(&key) else { continue };
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    // (One subscribed to: taken away by a button before its switch.)
                    let mut right = switch_left - 16.0;
                    if self.subscribed(&key) {
                        right = self.button(frame, palette, pick(lang, "移除", "Remove"), switch_left - 16.0, cy, Target::CalendarRemove(key.clone()), Button::Plain) - 8.0;
                    }
                    frame.icon(icon, Point { x: left + 22.0, y: cy }, 16.0, palette.text2);
                    field_label(frame, palette, &name, Some(&word), label, hint, left + ITEM_INSET, cy, right - left - ITEM_INSET);
                    let target = Target::Calendar(key.clone());
                    let pressed = self.pressed == Some(target.clone());
                    self.toggle(frame, palette, format!("calendar:{key}"), on, true, switch_left, cy, now, (pressed, self.lit(&target)));
                    self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                }
                Row::Drive(volume) => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let (name, word, listed) = self.drive_row(&volume);
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    field_label(frame, palette, &name, word, label, hint, left + ROW_SIDE, y + row_height / 2.0, switch_left - 16.0 - left - ROW_SIDE);
                    let target = Target::Drive(volume.clone());
                    let pressed = self.pressed == Some(target.clone());
                    self.toggle(frame, palette, format!("drive:{volume}"), listed, true, switch_left, y + row_height / 2.0, now, (pressed, self.lit(&target)));
                    self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                }
                Row::Note(words) => frame.text_wrapped(words, hint, palette.text2, left + 4.0, y + 4.0, width - 8.0),
                Row::Slider(field) => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let (name, min, max, _, value) = self.slider(field);
                    let cy = y + row_height / 2.0;
                    // The value on the right; the track before it; the name
                    // in the room left.
                    let right = left + width - ROW_SIDE;
                    let track = Rect { x: right - SLIDER_VALUE - 12.0 - SLIDER_WIDTH, y, w: SLIDER_WIDTH, h: row_height };
                    text_centred(frame, name, label, palette.text, left + ROW_SIDE, cy, track.x - 12.0 - (left + ROW_SIDE), Align::Start);
                    let shown = format!("{:.0}%", value * 100.0);
                    text_centred(frame, &shown, label, palette.text2, right - SLIDER_VALUE, cy, SLIDER_VALUE, Align::End);
                    let (start, end) = (track.x + SLIDER_THUMB, track.x + track.w - SLIDER_THUMB);
                    // (A slider whose most is its least, the screen holding no more than that: at its start.)
                    let at = start + if max > min { (value - min) / (max - min) * (end - start) } else { 0.0 };
                    fill(frame, palette.switch_stroke.alpha(0.45), start, cy - 2.0, end - start, 4.0, 2.0);
                    fill(frame, palette.switch_on, start, cy - 2.0, at - start, 4.0, 2.0);
                    // As Windows' own (see `thumb`): a ring around a dot in the accent, the dot growing under the
                    // pointer and shrinking as it is held.
                    crate::ui::thumb::draw(frame, Point { x: at, y: cy }, SLIDER_THUMB, self.slider_dots.of(field), palette.switch_knob_ring, palette.card_stroke, palette.switch_on);
                    self.targets.push((track, Target::Slider(field)));
                }
                Row::Skins => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let gap = 12.0;
                    let cell = (width - 2.0 * ROW_SIDE - 2.0 * gap) / 3.0;
                    let names = [
                        (Skin::Paper, pick(lang, "记录纸", "Chart paper")),
                        (Skin::Glass, pick(lang, "磨砂玻璃", "Frosted glass")),
                        (Skin::Fluent, "Windows 11"),
                    ];
                    let current = theme::Skin::named(&self.settings.skin);
                    for (i, (skin, name)) in names.into_iter().enumerate() {
                        let x = left + ROW_SIDE + i as f32 * (cell + gap);
                        let box_ = Rect { x, y: y + 16.0, w: cell, h: 72.0 };
                        let chosen = skin == current;
                        let target = Target::Skin(skin);
                        let lit = if chosen { 0.0 } else { self.lit(&target) };
                        frame.scaled(box_.x + box_.w / 2.0, box_.y + box_.h / 2.0, self.held_size(&target), |frame| {
                            skin_miniature(frame, skin, box_);
                            let ring = if chosen { (palette.selection, 2.0) } else { (palette.card_stroke, 1.0) };
                            if lit > 0.0 {
                                let _ = skins::shadows(frame, &[(box_, 6.0)], &[Shadow { y: 2.0, blur: 8.0, spread: 0.0, color: Color::hex(0, 0.08 * lit) }]);
                            }
                            stroke_outside(frame, box_, 6.0, ring.0, ring.1);
                        });
                        let font = if chosen { Font::new(Family::Segoe, 13.0, 600.0) } else { Font::new(Family::Segoe, 13.0, 400.0) };
                        text_centred(frame, name, font, if chosen { palette.text } else { palette.text2 }, x, y + 16.0 + 72.0 + 10.0 + 9.0, cell, Align::Start);
                        self.targets.push((Rect { x, y: y + 16.0, w: cell, h: 72.0 + 10.0 + 18.0 }, Target::Skin(skin)));
                    }
                }
                Row::Library => self.paint_library(frame, palette, left, y, width, row_height),
                Row::Choice(field) => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let (name, options, chosen) = self.choices(field);
                    let right = left + width - ROW_SIDE;
                    match self.choice_hint(field) {
                        // (How many there are, and a button listing them all again: not one of two.)
                        _ if field == Field::StationHidden => {
                            let cy = y + row_height / 2.0;
                            let restore = self.button(frame, palette, &options[1], right, cy, Target::Choice(field, 1), Button::Plain);
                            let said = frame.gfx.measure(&options[0], label);
                            text_centred(frame, &options[0], label, palette.text2, restore - 12.0 - said, cy, said + 1.0, Align::Start);
                            text_centred(frame, name, label, palette.text, left + ROW_SIDE, cy, restore - 24.0 - said - left - ROW_SIDE, Align::Start);
                        }
                        // (In a list under its button, its word beside it.)
                        hint_word if Self::in_menu(field) => {
                            let enabled = !self.dimmed(&row);
                            let room = width - 2.0 * ROW_SIDE - self.menu_button_width(&options) - 16.0;
                            let colors = if enabled { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                            field_label_in(frame, colors, name, hint_word, label, hint, left + ROW_SIDE, y + row_height / 2.0, room);
                            let shown = self.choice_shown(field);
                            let kind = if enabled { Button::Menu } else { Button::QuietMenu };
                            self.button(frame, palette, &shown, right, y + row_height / 2.0, Target::ChoiceMenu(field), kind);
                        }
                        Some(word) if self.stacked(&options) => {
                            let lines = self.choice_lines(&options, self.choices_room()).len() as f32;
                            let words = row_height - CHOICE_LINE * lines;
                            field_label(frame, palette, name, Some(word), label, hint, left + ROW_SIDE, y + words / 2.0, width - 2.0 * ROW_SIDE);
                            self.segmented(frame, palette, field, &options, chosen, true, right, y + words + CHOICE_LINE / 2.0 - 8.0, self.choices_room(), now);
                        }
                        Some(word) => {
                            let enabled = !self.dimmed(&row);
                            let room = width - 2.0 * ROW_SIDE - self.segmented_width(&options) - 16.0;
                            let colors = if enabled { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                            field_label_in(frame, colors, name, Some(word), label, hint, left + ROW_SIDE, y + row_height / 2.0, room);
                            self.segmented(frame, palette, field, &options, chosen, enabled, right, y + row_height / 2.0, f32::INFINITY, now);
                        }
                        None if self.beside_name(name, &options, self.choices_room()) => {
                            text_centred(frame, name, label, palette.text, left + ROW_SIDE, y + row_height / 2.0, width / 2.0, Align::Start);
                            self.segmented(frame, palette, field, &options, chosen, true, right, y + row_height / 2.0, f32::INFINITY, now);
                        }
                        // (Not beside its name: on lines of their own under it.)
                        None => {
                            let lines = self.choice_lines(&options, self.choices_room()).len() as f32;
                            let words = row_height - CHOICE_LINE * lines;
                            text_centred(frame, name, label, palette.text, left + ROW_SIDE, y + words / 2.0, width - 2.0 * ROW_SIDE, Align::Start);
                            self.segmented(frame, palette, field, &options, chosen, true, right, y + words + CHOICE_LINE / 2.0 - 8.0, self.choices_room(), now);
                        }
                    }
                }
                Row::Switch(switch) => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let (name, detail, on) = self.switch(switch);
                    let on = self.turning_to(switch).unwrap_or(on);
                    let enabled = !self.dimmed(&row);
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    let colors = if enabled { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    field_label_in(frame, colors, name, detail.as_deref(), label, hint, left + ROW_SIDE, y + row_height / 2.0, switch_left - 16.0 - left - ROW_SIDE);
                    let key = format!("switch:{switch:?}");
                    let pressed = self.pressed == Some(Target::Switch(switch));
                    self.toggle(frame, palette, key, on, enabled, left + width - ROW_SIDE - 40.0, y + row_height / 2.0, now, (pressed, self.lit(&Target::Switch(switch))));
                    if enabled {
                        self.targets.push((Rect { x: left, y, w: width, h: row_height }, Target::Switch(switch)));
                    }
                }
                // What this PC is called, written in its box (pressed, it is written there).
                Row::PcName => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let field = Rect { x: left + width - ROW_SIDE - NAME_FIELD, y: cy - 14.0, w: NAME_FIELD, h: 28.0 };
                    let words = pick(lang, "在手机和附近设备上显示", "Shown on phones and nearby devices");
                    field_label_in(frame, (palette.text, palette.text2), pick(lang, "本机名称", "This PC's name"), Some(words), label, hint, left + ROW_SIDE, cy, field.x - 16.0 - left - ROW_SIDE);
                    if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::ThisPc) {
                        self.paint_rename(frame, palette, label, field.x + 8.0, cy, field.w - 8.0, now);
                    } else {
                        let lit = self.lit(&Target::PcName);
                        fill(frame, palette.control.mix(palette.hover, lit), field.x, field.y, field.w, field.h, 6.0);
                        stroke_inside(frame, field, 6.0, palette.rule);
                        frame.clip(field.x + 8.0, field.y, field.w - 16.0, field.h);
                        text_centred(frame, &self.pc_called(), label, palette.text, field.x + 8.0, cy, field.w - 16.0, Align::Start);
                        frame.unclip();
                        self.targets.push((field, Target::PcName));
                    }
                }
                // Where other devices reach this PC: its name and words, then each address on a row of its own under a
                // hairline, written whole (the longest IPv6 one at the least the window is sized to), what network and
                // kind it is under it, what copies it at its right (said copied a while).
                Row::Addresses => {
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let dimmed = self.dimmed(&row);
                    let colors = if dimmed { (palette.text3, palette.text3) } else { (palette.text, palette.text2) };
                    let words_tall = self.words_height(&row).max(ROW);
                    field_label_in(frame, colors, pick(lang, "本机地址", "This PC's addresses"), Some(addresses_words(lang)), label, hint, left + ROW_SIDE, y + words_tall / 2.0, width - 2.0 * ROW_SIDE);
                    let mut line = y + words_tall;
                    let small = Font::new(Family::Segoe, 13.0, 400.0);
                    match self.my_addresses() {
                        Some(addresses) if !addresses.is_empty() => {
                            for (network, given) in addresses {
                                fill(frame, palette.rule, left + 1.0, line, width - 2.0, 1.0, 0.0);
                                let cy = line + ADDRESS_LINE / 2.0;
                                let copied = self.address_copied.as_ref().is_some_and(|(was, at)| *was == given && now.duration_since(*at) < COPIED_FOR);
                                let words = if copied { pick(lang, "已复制", "Copied") } else { pick(lang, "复制", "Copy") };
                                let kind = if dimmed { Button::Quiet } else { Button::Plain };
                                let button_left = self.button(frame, palette, words, left + width - ROW_SIDE, cy, Target::CopyAddress(given.clone()), kind);
                                field_label_in(frame, colors, &given, Some(&network), label, hint, left + ROW_SIDE, cy, button_left - 12.0 - left - ROW_SIDE);
                                line += ADDRESS_LINE;
                            }
                        }
                        shown => {
                            fill(frame, palette.rule, left + 1.0, line, width - 2.0, 1.0, 0.0);
                            let said = if shown.is_some() { pick(lang, "本机未连接到网络", "This PC isn't connected to a network") } else { pick(lang, "正在读取", "Reading") };
                            text_centred(frame, said, small, colors.1, left + ROW_SIDE, line + ADDRESS_LINE / 2.0, width - 2.0 * ROW_SIDE, Align::Start);
                        }
                    }
                    if let Some((_, at)) = &self.address_copied {
                        let left_for = COPIED_FOR.saturating_sub(now.duration_since(*at));
                        if left_for.is_zero() {
                            self.address_copied = None;
                        } else {
                            self.next_frame = self.next_frame.min(now + left_for);
                        }
                    }
                }
                // A device this PC knows: its icon where a module's grip is, its name, and what it is and may do under
                // it. A phone's card opens as a module's does (the whole row opens it, its chevron turning over as it
                // does); a device trusted's button takes it away.
                Row::Device(known) => {
                    let Some((name, detail, buttons)) = self.button_row(&Row::Device(known.clone()), now) else { continue };
                    card(frame, palette, left, y, width, extent, palette.card);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE;
                    let opens = match &known {
                        Known::Phone(id) => Some(phone_card(id)),
                        Known::Pc(fingerprint) => Some(pc_card(fingerprint)),
                        Known::Trusted(_) | Known::Added(_) => None,
                    };
                    if let Some(key) = opens {
                        let open = self.expanded.contains(&key);
                        let turn = self.animate(format!("chevron:{key}"), if open { 180.0 } else { 0.0 }, folding(open), now, false);
                        let cx = right - 6.0;
                        frame.place(Matrix3x2::rotation_around(turn, Vector2 { X: cx, Y: cy }));
                        frame.icon(Icon::ChevronDown, Point { x: cx, y: cy }, CHEVRON, palette.text2);
                        frame.origin(0.0, 0.0);
                        right -= CHEVRON_ROOM + 4.0;
                    }
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, cy, target, kind) - 8.0;
                    }
                    frame.icon(self.device_icon(&known), Point { x: left + 22.0, y: cy }, 16.0, palette.text2);
                    field_label(frame, palette, &name, Some(&detail), label, hint, left + ITEM_INSET, cy, right - 8.0 - left - ITEM_INSET);
                    match known {
                        Known::Phone(id) => self.targets.push((Rect { x: left, y, w: width, h: row_height }, Target::OpenPhone(id))),
                        Known::Pc(fingerprint) => self.targets.push((Rect { x: left, y, w: width, h: row_height }, Target::OpenPc(fingerprint))),
                        Known::Trusted(_) | Known::Added(_) => {}
                    }
                }
                // In a phone's card, each under a hairline across it as a module's items are, their words where those
                // are: a switch for what it may do, and its unpairing, the switch and the button in the column the
                // buttons of the other rows are in.
                Row::PhoneMay(id, may) => {
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let (name, word) = self.phone_may_words(may);
                    let on = self.phone_of(&id).is_some_and(|phone| match may {
                        crate::phone::May::Control => phone.control,
                        crate::phone::May::Files => phone.files,
                    });
                    // (Control dimmed and still while remote control is not allowed: no device controls this PC then.)
                    let enabled = may != crate::phone::May::Control || self.remote;
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    let cy = y + row_height / 2.0;
                    let colors = if enabled { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    field_label_in(frame, colors, name, Some(word), label, hint, left + ITEM_INSET, cy, switch_left - 16.0 - left - ITEM_INSET);
                    let target = Target::PhoneMay(id.clone(), may);
                    let pressed = self.pressed == Some(target.clone());
                    self.toggle(frame, palette, format!("phone:{id}:{may:?}"), on, enabled, switch_left, cy, now, (pressed, self.lit(&target)));
                    if usable && enabled {
                        self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                    }
                }
                Row::PcMay(fingerprint, may) => {
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let (name, word) = self.pc_may_words(may);
                    let on = self.paired_pc(&fingerprint).is_some_and(|pc| match may {
                        PcMay::View => pc.view_me,
                        PcMay::Control => pc.control_me,
                        PcMay::Files => pc.files,
                    });
                    // (Control dimmed and still while it may not view this PC, or remote control is not allowed: it
                    // controls nothing then.)
                    let enabled = may != PcMay::Control || (self.remote && self.paired_pc(&fingerprint).is_some_and(|pc| pc.view_me));
                    let switch_left = left + width - ROW_SIDE - 40.0;
                    let cy = y + row_height / 2.0;
                    let colors = if enabled { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    field_label_in(frame, colors, name, Some(word), label, hint, left + ITEM_INSET, cy, switch_left - 16.0 - left - ITEM_INSET);
                    let target = Target::PcMay(fingerprint.clone(), may);
                    let pressed = self.pressed == Some(target.clone());
                    self.toggle(frame, palette, format!("pc:{fingerprint}:{may:?}"), on, enabled, switch_left, cy, now, (pressed, self.lit(&target)));
                    if usable && enabled {
                        self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                    }
                }
                // (What it says, small, in its name's place.)
                Row::PcRemove(_) => {
                    let Some((said, _, buttons)) = self.button_row(&row, now) else { continue };
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE;
                    let targets = self.targets.len();
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, cy, target, kind) - 8.0;
                    }
                    if !usable {
                        self.targets.truncate(targets);
                    }
                    text_centred(frame, &said, hint, palette.text2, left + ITEM_INSET, cy, right - 8.0 - left - ITEM_INSET, Align::Start);
                }
                Row::Unpair(_) => {
                    let Some((name, detail, buttons)) = self.button_row(&row, now) else { continue };
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE;
                    let targets = self.targets.len();
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, cy, target, kind) - 8.0;
                    }
                    if !usable {
                        self.targets.truncate(targets);
                    }
                    field_label(frame, palette, &name, Some(&detail), label, hint, left + ITEM_INSET, cy, right - 8.0 - left - ITEM_INSET);
                }
                // A device found nearby: as a device trusted is, with the button that trusts it.
                Row::Found(ref fingerprint) => {
                    let Some((name, detail, buttons)) = self.button_row(&row, now) else { continue };
                    let kind = self.found_device(fingerprint).and_then(|device| device.kind.clone());
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE;
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, cy, target, kind) - 8.0;
                    }
                    frame.icon(Icon::of_device(kind.as_deref()), Point { x: left + 22.0, y: cy }, 16.0, palette.text2);
                    field_label(frame, palette, &name, Some(&detail), label, hint, left + ITEM_INSET, cy, right - 8.0 - left - ITEM_INSET);
                }
                Row::Module(id) => {
                    let offset = self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    if self.drag.as_ref().is_some_and(|drag| drag.id == id) {
                        dragged = Some((id, row_height));
                        continue;
                    }
                    self.module_row(frame, palette, &id, left, y + offset, width, row_height, reach[&id], now, false);
                }
                // The rows inside a module's card (drawn with its row) glide
                // with it, each under a hairline; while the module is off they
                // are dimmed and do nothing, and keep their state.
                Row::Item(id, name) => {
                    let y = y + self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let active = self.module_on(&id);
                    let (name_text, detail) = self.item_label(&id, &name);
                    let target = Target::Item(id.clone(), name.clone());
                    let colors = if active { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    let switch_left = left + width - ROW_SIDE - CHEVRON_ROOM - 40.0;
                    let (words_left, cy, room) = (left + ITEM_INSET, y + row_height / 2.0, switch_left - 12.0 - left - ITEM_INSET);
                    let renamed = self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Sensor(id.clone(), name.clone()));
                    if renamed {
                        self.paint_rename(frame, palette, label, words_left, cy, room, now);
                    } else if sensor_of(&name).is_some() && active && usable {
                        // A sensor of the board: its name, and just after it the button that names it, shown as the
                        // pointer is on the row or on it, or as it has the focus.
                        let pen = Target::Rename(id.clone(), name.clone());
                        field_label_in(frame, colors, &name_text, detail.as_deref(), label, hint, words_left, cy, room - PEN - 4.0);
                        let pen_left = words_left + frame.gfx.measure(&name_text, label).min(room - PEN - 4.0) + 4.0;
                        let lit = self.lit(&pen);
                        let focused = self.keyboard && self.focus.as_ref() == Some(&pen);
                        // (Coming and going as the pointer comes onto the row or the pen and leaves.)
                        let shows = if focused { 1.0 } else { lit.max(self.lit(&target)) };
                        if shows > 0.0 {
                            frame.scaled(pen_left + PEN / 2.0, cy, self.held_size(&pen), |frame| {
                                if lit > 0.0 {
                                    fill(frame, palette.hover.alpha(lit), pen_left, cy - PEN / 2.0, PEN, PEN, 6.0);
                                }
                                frame.icon(Icon::SquarePen, Point { x: pen_left + PEN / 2.0, y: cy }, 14.0, palette.text3.mix(palette.text, lit).alpha(shows));
                            });
                        }
                        self.targets.push((Rect { x: pen_left, y: cy - PEN / 2.0, w: PEN, h: PEN }, pen));
                    } else {
                        field_label_in(frame, colors, &name_text, detail.as_deref(), label, hint, words_left, cy, room);
                    }
                    let pressed = self.pressed == Some(target.clone());
                    let on = self.item_on(&id, &name);
                    self.toggle(frame, palette, format!("item:{id}:{name}"), on, active, switch_left, y + row_height / 2.0, now, (pressed, self.lit(&target)));
                    if active && usable {
                        self.targets.push((Rect { x: left, y, w: width, h: row_height }, target));
                    }
                }
                // The folders the storage component tells the sizes of: the button that adds them, and a row for each,
                // its place among them and its removal at its end. In its card, as its items are.
                Row::AddFolder => {
                    let Some((name, detail, buttons)) = self.button_row(&row, now) else { continue };
                    let y = y + self.motion.get(&format!("row:{STORAGE}")).map_or(0.0, |t| t.value(now));
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let cy = y + row_height / 2.0;
                    let mut right = left + width - ROW_SIDE - CHEVRON_ROOM;
                    let targets = self.targets.len();
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, cy, target, kind) - 8.0;
                    }
                    if !usable {
                        self.targets.truncate(targets);
                    }
                    let colors = if self.module_on(STORAGE) { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    field_label_in(frame, colors, &name, Some(&detail), label, hint, left + ITEM_INSET, cy, right - 8.0 - left - ITEM_INSET);
                }
                Row::Folder(path) => {
                    let y = y + self.motion.get(&format!("row:{STORAGE}")).map_or(0.0, |t| t.value(now));
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let cy = y + row_height / 2.0;
                    let active = self.module_on(STORAGE);
                    let colors = if active { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    frame.icon(Icon::Folder, Point { x: left + ITEM_INSET + 8.0, y: cy }, 16.0, colors.1);
                    let right = left + width - ROW_SIDE - CHEVRON_ROOM;
                    let first = self.settings.storage_folders.first() == Some(&path);
                    let buttons = [(Icon::Close, Target::DropFolder(path.clone()), true), (Icon::ChevronUp, Target::RaiseFolder(path.clone()), !first)];
                    for (at, (icon, target, there)) in buttons.into_iter().enumerate() {
                        if !there {
                            continue;
                        }
                        let boxed = Rect { x: right - (at + 1) as f32 * FOLDER_BUTTON, y: cy - FOLDER_BUTTON / 2.0, w: FOLDER_BUTTON, h: FOLDER_BUTTON };
                        let lit = if active { self.lit(&target) } else { 0.0 };
                        frame.scaled(boxed.x + boxed.w / 2.0, cy, if active { self.held_size(&target) } else { 1.0 }, |frame| {
                            if lit > 0.0 {
                                fill(frame, palette.hover.alpha(lit), boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
                            }
                            frame.icon(icon, Point { x: boxed.x + boxed.w / 2.0, y: cy }, 14.0, colors.1.mix(palette.text, lit));
                        });
                        if active && usable {
                            self.targets.push((boxed, target));
                        }
                    }
                    let words_left = left + ITEM_INSET + FOLDER_PICTURE;
                    field_label_in(frame, colors, &crate::folders::called(&path), Some(&path), label, hint, words_left, cy, right - 2.0 * FOLDER_BUTTON - 12.0 - words_left);
                }
                // Where the weather is shown for: its words, and the box a city is written in (showing the city chosen;
                // written in, the choices are listed under it, automatic among them: see `weather_choices`).
                Row::WeatherPlace(id) => {
                    let y = y + self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let cy = y + row_height / 2.0;
                    let active = self.module_on(&id);
                    let typing = self.weather_typed_in(&id);
                    let boxed = Rect { x: left + width - ROW_SIDE - CHEVRON_ROOM - KEY_FIELD, y: cy - 14.0, w: KEY_FIELD, h: 28.0 };
                    let words_right = boxed.x - 12.0;
                    // (The pointer off the places found: the next it comes onto lit.)
                    if !matches!(hovered, Some(Target::WeatherFound(_))) {
                        self.weather_search.pointed = None;
                    }
                    let said = self.weather_said();
                    let colors = if active { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    field_label_in(frame, colors, pick(lang, "位置", "Location"), Some(&said), label, hint, left + ITEM_INSET, cy, words_right - left - ITEM_INSET);
                    let placeholder = pick(lang, "搜索城市", "Search for a city");
                    if typing {
                        self.paint_rename(frame, palette, label, boxed.x + 8.0, cy, boxed.w - 8.0, now);
                        if self.renaming.as_ref().is_some_and(|renaming| renaming.typing.text.is_empty() && !renaming.composing) {
                            text_centred(frame, placeholder, label, palette.text3, boxed.x + 10.0, cy, boxed.w - 18.0, Align::Start);
                        }
                    } else {
                        let target = Target::WeatherField(id.clone());
                        let lit = if active { self.lit(&target) } else { 0.0 };
                        fill(frame, palette.control, boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
                        fill(frame, palette.hover.alpha(lit), boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
                        stroke_inside(frame, boxed, 6.0, palette.rule);
                        let (shown, color) = match &self.settings.weather_place {
                            Some(place) => (place.name.as_str(), if active { palette.text } else { palette.text3 }),
                            None => (placeholder, palette.text3),
                        };
                        frame.clip(boxed.x + 8.0, boxed.y, boxed.w - 16.0, boxed.h);
                        text_centred(frame, shown, label, color, boxed.x + 8.0, cy, boxed.w - 16.0, Align::Start);
                        frame.unclip();
                        if active && usable {
                            self.targets.push((boxed, target));
                        }
                    }
                }
                // One of the places found for the city written: its name and the regions it lies in, lit as the arrows
                // or the pointer are on it.
                Row::WeatherFound(id, at) => {
                    let y = y + self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    let choices = self.weather_choices();
                    let Some(choice) = choices.get(at).copied() else { continue };
                    let (name, within, fresh) = match choice {
                        Choice::Automatic => (pick(lang, "自动定位", "Automatic").to_string(), pick(lang, "使用 Windows 的定位服务", "Uses Windows' location").to_string(), true),
                        Choice::Found(found) => {
                            let Some(found) = self.weather_search.found.get(found) else { continue };
                            // (Found for what was written a moment ago: dimmed, not to be chosen.)
                            (found.name.clone(), found.within.clone(), self.found_fresh())
                        }
                    };
                    let target = Target::WeatherFound(at);
                    let row = Rect { x: left + ITEM_INSET - 8.0, y: y + 4.0, w: width - ITEM_INSET - ROW_SIDE - CHEVRON_ROOM + 8.0, h: row_height - 8.0 };
                    // (The one the pointer is on is the one lit, Enter taking it, as in a menu.)
                    if fresh && hovered.as_ref() == Some(&target) && self.weather_search.pointed != Some(at) {
                        (self.weather_search.lit, self.weather_search.pointed) = (at, Some(at));
                    }
                    // Each fades in as it comes to be listed, and what is lit is marked by one plate gliding from choice
                    // to choice, drawn under the first.
                    let shown = self.weather_choice_shown(&choices, at, now);
                    if at == 0 && fresh {
                        let lit = self.weather_search.lit.min(choices.len() - 1) as f32;
                        let along = self.animate("weather:lit".into(), lit, FLIP, now, shown < 1.0);
                        fill(frame, palette.hover.alpha(shown), row.x, row.y + along * row_height, row.w, row.h, 6.0);
                    }
                    let within = (!within.is_empty()).then_some(within);
                    let colors = if fresh { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
                    field_label_in(frame, (colors.0.alpha(shown), colors.1.alpha(shown)), &name, within.as_deref(), label, hint, left + ITEM_INSET, y + row_height / 2.0, row.x + row.w - 8.0 - left - ITEM_INSET);
                    if usable && fresh {
                        self.targets.push((row, target));
                    }
                }
                // Whose the places found are.
                Row::WeatherCredit(id) => {
                    let y = y + self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    let words = pick(lang, "地点数据来自 OpenStreetMap 与 GeoNames", "Places from OpenStreetMap and GeoNames");
                    text_centred(frame, words, hint, palette.text3, left + ITEM_INSET, y + row_height / 2.0, width - ITEM_INSET - ROW_SIDE, Align::Start);
                }
                // One of an AI provider's keys: what it is and where it is taken from, its box (pressed, it is written
                // there, unseen), and the removal of one given.
                Row::AiKey(id, field) => {
                    let y = y + self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let (Some((_, kept)), Some((name, words))) = (self.ai_key(&id, field), self.ai_key_words(&id, field)) else { continue };
                    let cy = y + KEY_TOP + 14.0;
                    let boxed = Rect { x: left + width - ROW_SIDE - CHEVRON_ROOM - KEY_FIELD, y: cy - 14.0, w: KEY_FIELD, h: 28.0 };
                    let writing = self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Key(id.clone(), field));
                    // Tinted in the accent a moment, opened at from its lane's line saying it is not set.
                    let flash = self.motion.get(&format!("flash:key:{id}")).map_or(0.0, |flash| flash.value(now));
                    if flash > 0.0 {
                        fill(frame, palette.selection.alpha(0.14 * flash), left + 1.0, y + 1.0, width - 2.0, row_height - 2.0, 6.0);
                    }
                    let mut name_right = boxed.x - 12.0;
                    if kept == crate::ai::keys::Kept::Given && !writing {
                        name_right = self.button(frame, palette, pick(lang, "移除", "Remove"), boxed.x - 8.0, cy, Target::AiKeyRemove(id.clone(), field), Button::Plain) - 12.0;
                    }
                    let words_left = left + ITEM_INSET;
                    text_centred(frame, name, label, palette.text, words_left, cy, name_right - words_left, Align::Start);
                    // The page its keys are made at offered at the end of its words' line, under its box (offered while
                    // it is written too: it is where one is to be had), its words short of it.
                    let mut words_top = boxed.y + boxed.h + 6.0;
                    let mut words_right = boxed.x + boxed.w;
                    if self.offers_key_page(&id, field) {
                        words_top += KEY_PAGE_GAP;
                        words_right = self.button(frame, palette, pick(lang, "获取密钥", "Get a key"), boxed.x + boxed.w, words_top + 10.0, Target::AiKeyPage(id.clone()), Button::Plain) - 12.0;
                    }
                    frame.text_wrapped(&words, hint, palette.text2, words_left, words_top, words_right - words_left);
                    if writing {
                        self.paint_rename(frame, palette, label, boxed.x + 8.0, cy, boxed.w - 8.0, now);
                    } else {
                        // (Taken from a variable: one pasted here is taken before it.)
                        let target = Target::AiKey(id.clone(), field);
                        let lit = self.lit(&target);
                        fill(frame, palette.control.mix(palette.hover, lit), boxed.x, boxed.y, boxed.w, boxed.h, 6.0);
                        stroke_inside(frame, boxed, 6.0, palette.rule);
                        let (shown, color) = match kept {
                            crate::ai::keys::Kept::Env(_) => (pick(lang, "环境变量", "Environment variable"), palette.text3),
                            crate::ai::keys::Kept::Given => (pick(lang, "已设置", "Set"), palette.text),
                            crate::ai::keys::Kept::None => (pick(lang, "粘贴密钥", "Paste the key"), palette.text3),
                        };
                        frame.clip(boxed.x + 8.0, boxed.y, boxed.w - 16.0, boxed.h);
                        text_centred(frame, shown, label, color, boxed.x + 8.0, cy, boxed.w - 16.0, Align::Start);
                        frame.unclip();
                        self.targets.push((boxed, target));
                    }
                }
                Row::ModuleChoice(id, field) => {
                    let y = y + self.motion.get(&format!("row:{id}")).map_or(0.0, |t| t.value(now));
                    fill(frame, palette.rule, left + 1.0, y, width - 2.0, 1.0, 0.0);
                    let active = self.choice_on(&id, field);
                    let (name, options, chosen) = self.choices(field);
                    let color = if active { palette.text } else { palette.text3 };
                    let right = left + width - ROW_SIDE - CHEVRON_ROOM;
                    let targets = self.targets.len();
                    let room = self.module_choices_room();
                    if Self::in_menu(field) {
                        // (Its word beside its button: see `words_height`.)
                        let words_room = room - self.menu_button_width(&options) - 16.0;
                        field_label_in(frame, (color, if active { palette.text2 } else { palette.text3 }), name, self.choice_hint(field), label, hint, left + ITEM_INSET, y + row_height / 2.0, words_room);
                        let shown = self.choice_shown(field);
                        let kind = if active { Button::Menu } else { Button::QuietMenu };
                        self.button(frame, palette, &shown, right, y + row_height / 2.0, Target::ChoiceMenu(field), kind);
                    } else if let Some(word) = self.choice_hint(field) {
                        let words = row_height - CHOICE_LINE * self.choice_lines(&options, room).len() as f32;
                        field_label_in(frame, (color, if active { palette.text2 } else { palette.text3 }), name, Some(word), label, hint, left + ITEM_INSET, y + words / 2.0, room);
                        self.segmented(frame, palette, field, &options, chosen, active, right, y + words + CHOICE_LINE / 2.0 - 8.0, room, now);
                    } else if self.beside_name(name, &options, room) {
                        text_centred(frame, name, label, color, left + ITEM_INSET, y + row_height / 2.0, width / 2.0 - ITEM_INSET, Align::Start);
                        self.segmented(frame, palette, field, &options, chosen, active, right, y + row_height / 2.0, f32::INFINITY, now);
                    } else {
                        // (Not beside its name: on lines of their own under it.)
                        text_centred(frame, name, label, color, left + ITEM_INSET, y + ITEM_ROW / 2.0, room, Align::Start);
                        self.segmented(frame, palette, field, &options, chosen, active, right, y + ITEM_ROW + CHOICE_LINE / 2.0 - 8.0, room, now);
                    }
                    if !usable {
                        self.targets.truncate(targets);
                    }
                }
                Row::Group(name) => {
                    let small = Font::new(Family::Segoe, 13.0, 600.0);
                    text_centred(frame, name, small, palette.text2, left + 4.0, y + row_height / 2.0, width, Align::Start);
                }
                Row::Notice => {
                    let Some((name, detail, buttons)) = self.button_row(&row, now) else { continue };
                    // Tinted in the accent a moment, opened at from its notification.
                    let flash = self.motion.get("flash:notice").map_or(0.0, |flash| flash.value(now));
                    card(frame, palette, left, y, width, row_height, view::over(palette.card, palette.selection.alpha(0.14 * flash)));
                    let mut right = left + width - ROW_SIDE;
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, y + row_height / 2.0, target, kind) - 8.0;
                    }
                    // Its icon in the accent, beside its title (the first line of its words: see `field_label`).
                    let words_left = left + ROW_SIDE + NOTICE_ICON_ROOM;
                    let room = (right - 8.0 - words_left).max(40.0);
                    let top = y + row_height / 2.0 - (22.0 + frame.gfx.wrapped_height(&detail, hint, room)) / 2.0;
                    frame.icon(Icon::Megaphone, Point { x: left + ROW_SIDE + 8.0, y: top + 10.0 }, 16.0, palette.selection);
                    field_label(frame, palette, &name, Some(&detail), Font::new(Family::Segoe, 14.0, 600.0), hint, words_left, y + row_height / 2.0, room);
                }
                Row::Update | Row::Version | Row::Shortcut(_) | Row::Diagnostics | Row::Guide | Row::AgentConfig | Row::MyReports | Row::Report(_) | Row::Uninstall | Row::Quit | Row::Manage(_) | Row::NetEase | Row::RecentFolder(_) | Row::AddRecentFolder | Row::NearbyFolder => {
                    let Some((name, detail, buttons)) = self.button_row(&row, now) else { continue };
                    card(frame, palette, left, y, width, row_height, palette.card);
                    let mut right = left + width - ROW_SIDE;
                    for (text, target, kind) in buttons {
                        right = self.button(frame, palette, &text, right, y + row_height / 2.0, target, kind) - 8.0;
                    }
                    let colors = if self.dimmed(&row) { (palette.text3, palette.text3) } else { (palette.text, palette.text2) };
                    field_label_in(frame, colors, &name, Some(&detail), label, hint, left + ROW_SIDE, y + row_height / 2.0, right - 8.0 - left - ROW_SIDE);
                }
                // (Drawn as it was, above.)
                Row::Gone(_) => {}
            }
        }
        for (key, kept, at) in pictures.into_inner() {
            self.row_pictures.insert(key, (kept, at));
        }
        if part == Drawn::Head {
            return;
        }
        // The dragged row passes over the others.
        if let Some((id, row_height)) = dragged {
            let drag = self.drag.as_ref().unwrap();
            let y = drag.pointer - drag.grab - scroll;
            self.module_row(frame, palette, &id, left, y, width, row_height, row_height, now, true);
        }
        // The focus, shown once the keyboard is in use.
        if self.keyboard {
            if let Some(focus) = self.focus.as_ref().filter(|focus| !matches!(focus, Target::Nav(_))) {
                if let Some((r, target)) = self.targets.iter().find(|(_, target)| target == focus) {
                    // A skin's target holds its label flush with the card's
                    // edge, so its ring keeps some room; the rest hug theirs.
                    let room = if matches!(target, Target::Skin(_)) { 8.0 } else { -1.0 };
                    controls::ring(frame, palette, *r, room);
                }
            }
        }
        // A hairline of a thumb beside the cards shows where in the list the view is, a little wider with the pointer
        // over the list.
        let content = self.content_height();
        if content > height {
            let (top, room) = (PAD_TOP, height - 2.0 * PAD_TOP);
            let thumb = (room * height / content).max(24.0);
            let at = top + (room - thumb) * self.scroll / (content - height);
            let middle = NAV + PAD_SIDE + self.cards() + LIST_GAP / 3.0;
            let grip = Rect { x: middle - 6.0, y: at, w: 12.0, h: thumb };
            self.list_thumb = Some((grip, room - thumb));
            let over = self.thumb_held.is_some() || self.pointer.is_some_and(|(x, _)| (NAV..NAV + self.pane()).contains(&x));
            let on = self.thumb_held.is_some() || self.pointer.is_some_and(|(x, y)| x >= grip.x && x < grip.x + grip.w && y >= grip.y && y < grip.y + grip.h);
            let over = self.animate("list:thumb".into(), if over { 1.0 } else { 0.0 }, if over { super::motion::HOVER_IN } else { super::motion::HOVER_OUT }, now, false);
            let on = self.animate("list:thumb on".into(), if on { 1.0 } else { 0.0 }, if on { super::motion::HOVER_IN } else { super::motion::HOVER_OUT }, now, false);
            let w = 2.0 + 2.0 * over + 2.0 * on;
            fill(frame, palette.text3.alpha(0.45 + 0.25 * over), middle - w / 2.0, at, w, thumb, w / 2.0);
        } else {
            self.list_thumb = None;
        }
    }

    /// A module's row, and when its card is open (`reach` below the row's
    /// top), the card around the rows inside it: one rounded box.
    /// The fold of the modules few want: its name, what is in it, and a
    /// chevron that turns over as it opens.
    #[allow(clippy::too_many_arguments)]
    fn more_row(&mut self, frame: &Frame, palette: &Palette, count: usize, left: f32, y: f32, width: f32, height: f32, now: Instant) {
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        card(frame, palette, left, y, width, height, palette.card);
        let cy = y + height / 2.0;
        let turn = self.animate("chevron:more".into(), if self.more_open { 180.0 } else { 0.0 }, folding(self.more_open), now, false);
        let cx = left + width - ROW_SIDE - 6.0;
        frame.place(Matrix3x2::rotation_around(turn, Vector2 { X: cx, Y: cy }));
        frame.icon(Icon::ChevronDown, Point { x: cx, y: cy }, CHEVRON, palette.text2);
        frame.origin(0.0, 0.0);
        let names: Vec<String> = self.prefs.modules.iter().filter(|entry| self.folded(&entry.id) && prefs::offered(&entry.id)).map(|entry| self.module(&entry.id).0).collect();
        let title = if self.lang == Lang::Zh { format!("开发工具（{count}）") } else { format!("Developer tools ({count})") };
        let text_left = left + ITEM_INSET;
        field_label_line(frame, palette, &title, Some(&names.join(pick(self.lang, "、", ", "))), label, hint, text_left, cy, cx - 24.0 - text_left);
        self.targets.push((Rect { x: left, y, w: width, h: height }, Target::More));
    }

    #[allow(clippy::too_many_arguments)]
    fn module_row(&mut self, frame: &Frame, palette: &Palette, id: &str, left: f32, y: f32, width: f32, height: f32, reach: f32, now: Instant, held: bool) {
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        if held {
            let shape = Rect { x: left, y, w: width, h: height };
            let _ = skins::shadows(frame, &[(shape, CARD_RADIUS)], &[Shadow { y: 4.0, blur: 16.0, spread: 0.0, color: Color::hex(0, 0.12) }]);
            // Opaque while it passes over the other rows.
            fill(frame, palette.window, left, y, width, height, CARD_RADIUS);
            card(frame, palette, left, y, width, height, palette.card);
            stroke_inside(frame, shape, CARD_RADIUS, palette.selection);
        } else {
            // The whole card, its rows inside it in the same shade, as
            // Windows' own settings draw an open one.
            card(frame, palette, left, y, width, reach, palette.card);
        }
        let on = self.module_on(id);
        let (title, detail) = self.module(id);
        // The grip: six dots, to drag the row by (none in the fold, where a
        // module has no place among the others).
        let grip = Rect { x: left + 12.0, y: y + height / 2.0 - 16.0, w: 20.0, h: 32.0 };
        let draggable = !self.folded(id);
        let lit = if held { 1.0 } else { self.lit(&Target::Grip(id.to_string())) };
        if draggable && lit > 0.0 {
            fill(frame, palette.hover.alpha(lit), grip.x, grip.y, grip.w, grip.h, 4.0);
        }
        for (dx, dy) in [(-2.0, -5.0), (2.0, -5.0), (-2.0, 0.0), (2.0, 0.0), (-2.0, 5.0), (2.0, 5.0)].into_iter().filter(|_| draggable) {
            Canvas::fill_circle(frame, palette.text3, Point { x: grip.x + 10.0 + dx, y: grip.y + 16.0 + dy }, 1.2);
        }
        let text_left = left + ITEM_INSET;
        // The switch, and right of it, if the module has a card to open, a
        // chevron that turns over as it opens.
        let opens = self.opens(id);
        let open = self.expanded.contains(id);
        let cy = y + height / 2.0;
        let switch_left = left + width - ROW_SIDE - CHEVRON_ROOM - 40.0;
        if leads_to(id).is_some() {
            frame.icon(Icon::ChevronRight, Point { x: left + width - ROW_SIDE - 6.0, y: cy }, CHEVRON, palette.text2);
        } else if opens {
            let turn = self.animate(format!("chevron:{id}"), if open { 180.0 } else { 0.0 }, folding(open), now, false);
            let cx = left + width - ROW_SIDE - 6.0;
            frame.place(Matrix3x2::rotation_around(turn, Vector2 { X: cx, Y: cy }));
            frame.icon(Icon::ChevronDown, Point { x: cx, y: cy }, CHEVRON, palette.text2);
            frame.origin(0.0, 0.0);
        }
        field_label(frame, palette, &title, detail.as_deref(), label, hint, text_left, cy, switch_left - 12.0 - text_left);
        let pressed = self.pressed == Some(Target::Module(id.to_string()));
        self.toggle(frame, palette, format!("module:{id}"), on, true, switch_left, cy, now, (pressed, self.lit(&Target::Module(id.to_string()))));
        if !held {
            // The grip drags, the switch switches, and the rest of the row
            // opens and closes the card (or, with none, switches too).
            if draggable {
                self.targets.push((grip, Target::Grip(id.to_string())));
            }
            let switch_area = Rect { x: switch_left - 12.0, y, w: 40.0 + 24.0, h: height };
            self.targets.push((switch_area, Target::Module(id.to_string())));
            let row = Rect { x: left, y, w: width, h: height };
            self.targets.push((row, if opens { Target::Expand(id.to_string()) } else { Target::Module(id.to_string()) }));
        }
    }

    /// A button right-aligned at `right` and centred on `cy`, pressed as
    /// `target`: outlined in the card's hairline, or, the one thing a row
    /// asks for, filled in the accent; returns where its left edge is.
    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, frame: &Frame, palette: &Palette, text: &str, right: f32, cy: f32, target: Target, kind: Button) -> f32 {
        let font = Font::new(Family::Segoe, 14.0, 400.0);
        let chevron = if kind.menu() { MENU_CHEVRON } else { 0.0 };
        // Its words changed (copied, a choice made), the words it said go, then those it says come, as content chosen
        // in place of other content does, the button growing or shrinking to them as a small thing moves.
        let now = Instant::now();
        let relabelled = self.label_says(&target, text, now);
        let w = self.animate(format!("button-w:{target:?}"), frame.gfx.measure(text, font) + 2.0 * BUTTON_PAD + chevron, SLIDE, now, false);
        let (said, seen) = match &relabelled {
            Some((before, crate::ui::motion::Swapping::Out { opacity, .. })) => (before.as_str(), *opacity),
            Some((_, crate::ui::motion::Swapping::In { opacity, .. })) => (text, *opacity),
            None => (text, 1.0),
        };
        let said_w = frame.gfx.measure(said, font);
        let rect = Rect { x: right - w, y: cy - 16.0, w, h: 32.0 };
        let (lit, size) = if kind.quiet() { (0.0, 1.0) } else { (self.lit(&target), self.held_size(&target)) };
        // (Taking a shortcut's keys: outlined in the accent till they come, its ground lit.)
        let taking = kind == Button::Taking;
        let (weight, lit) = (if kind == Button::Accent { Weight::Main } else { Weight::Plain }, if taking { 1.0 } else { lit });
        controls::button(frame, palette, rect, weight, (lit, size), |frame, ink| {
            if taking {
                stroke_inside(frame, rect, controls::ROUND, palette.selection);
            }
            let ink = if kind.quiet() { palette.text2 } else { ink };
            text_centred(frame, said, font, ink.alpha(seen), rect.x + (w - chevron - said_w) / 2.0, cy, said_w + 1.0, Align::Start);
            if kind.menu() {
                frame.icon(Icon::ChevronDown, Point { x: rect.x + rect.w - 16.0 - 6.0, y: cy }, 14.0, if kind.quiet() { palette.text2.alpha(0.5) } else { palette.text2 });
            }
        });
        if !kind.quiet() {
            self.targets.push((rect, target));
        }
        rect.x
    }

    /// What the button pressed as `target` says now, `words`, taken (see `labels`): where they changed since it was last
    /// drawn, the words they take the place of, and how the two show as one gives way to the other, while they do.
    fn label_says(&mut self, target: &Target, words: &str, now: Instant) -> Option<(String, crate::ui::motion::Swapping<u8>)> {
        use crate::ui::motion::{Swap, Swapping};
        let Some(at) = self.labels.iter().position(|(was, _)| was == target) else {
            self.labels.push((target.clone(), Label { words: words.to_string(), before: None }));
            return None;
        };
        let label = &mut self.labels[at].1;
        if label.words != words {
            // (Changed again while the words before went on going: those go on going.)
            let was = label.before.take();
            let swap = Swap::after(was.as_ref().map(|(_, swap)| swap), 0, 1, now);
            let before = match was {
                Some((before, going)) if matches!(going.at(now), Some(Swapping::Out { .. })) => before,
                _ => label.words.clone(),
            };
            label.words = words.to_string();
            label.before = Some((before, swap));
        }
        let (before, swap) = label.before.as_ref()?;
        match swap.at(now) {
            Some(swapping) => Some((before.clone(), swapping)),
            None => {
                label.before = None;
                None
            }
        }
    }

    /// A row of options with one thumb that slides under the chosen one,
    /// right-aligned at `right` and centred on `cy`; unless `enabled`, dimmed
    /// and not to be pressed.
    #[allow(clippy::too_many_arguments)]
    /// Its first line centred on `cy`, each right-aligned at `right`, as many to a line as fit in `room` (see
    /// `choice_lines`), a line under another `CHOICE_LINE` apart.
    #[allow(clippy::too_many_arguments)]
    fn segmented(&mut self, frame: &Frame, palette: &Palette, field: Field, options: &[String], chosen: Option<usize>, enabled: bool, right: f32, cy: f32, room: f32, now: Instant) {
        let font = Font::new(Family::Segoe, 13.0, 400.0);
        let widths = self.choice_widths(options);
        // Each choice where it is: its left, its width, and the middle of its line.
        let mut spans = Vec::new();
        for (line, range) in lines_of(&widths, room).into_iter().enumerate() {
            let total = widths[range.clone()].iter().sum::<f32>() + 4.0;
            let (x0, line_cy) = (right - total, cy + line as f32 * CHOICE_LINE);
            controls::segments(frame, palette, x0, line_cy, total);
            let mut x = x0 + 2.0;
            for w in &widths[range] {
                spans.push((x, *w, line_cy));
                x += w;
            }
        }
        if let Some(index) = chosen {
            let (to_x, to_w, to_cy) = spans[index];
            let jump = self.settle_thumbs;
            let tx = self.animate(format!("thumb-x:{field:?}"), to_x - right, SLIDE, now, jump);
            let tw = self.animate(format!("thumb-w:{field:?}"), to_w, SLIDE, now, jump);
            let ty = self.animate(format!("thumb-y:{field:?}"), to_cy - cy, SLIDE, now, jump);
            controls::segment_chosen(frame, palette, right + tx, cy + ty, tw);
        }
        for (i, ((sx, sw, line_cy), option)) in spans.iter().zip(options).enumerate() {
            let target = Target::Choice(field, i);
            let lit = if chosen == Some(i) { 1.0 } else { self.lit(&target) };
            if enabled && chosen != Some(i) {
                controls::segment_lit(frame, palette, *sx, *line_cy, *sw, lit);
            }
            let color = if enabled { palette.text2.mix(palette.text, lit) } else { palette.text3 };
            let text_w = frame.gfx.measure(option, font);
            text_centred(frame, option, font, color, sx + (sw - text_w) / 2.0, *line_cy, *sw, Align::Start);
            if enabled {
                self.targets.push((Rect { x: *sx, y: line_cy - 16.0, w: *sw, h: 32.0 }, target));
            }
        }
    }

    /// A switch, 40 × 22, with its left edge at `x` and centred on `cy`;
    /// unless `enabled`, in the greys of one that does nothing for now.
    /// Under the pointer (`lit` as far as it has come), as Windows 11's:
    /// off, its track under the hover's ground (deeper on light, lighter
    /// on dark) and its knob grown; on, its track a shade clearer and its
    /// knob a little larger.
    #[allow(clippy::too_many_arguments)]
    fn toggle(&mut self, frame: &Frame, palette: &Palette, key: String, on: bool, enabled: bool, x: f32, cy: f32, now: Instant, (pressed, lit): (bool, f32)) {
        let dim = 1.0 - self.animate(format!("{key}:enabled"), if enabled { 1.0 } else { 0.0 }, FLIP, now, false).clamp(0.0, 1.0);
        let t = self.animate(key.clone(), if on { 1.0 } else { 0.0 }, FLIP, now, false).clamp(0.0, 1.0);
        let held = pressed && enabled;
        let how = if held { crate::ui::motion::PRESS_IN } else { (crate::ui::motion::QUICK, crate::ui::motion::MOVE) };
        let held = self.animate(format!("{key}:held"), if held { 1.0 } else { 0.0 }, how, now, false);
        controls::switch(frame, palette, x, cy, controls::Switched { at: t, dim, lit: if enabled { lit } else { 0.0 }, held, on });
    }

    /// The overlay's preview: the whole screen, and the overlay where it was
    /// put, showing the readings chosen (an example game's frames, with none
    /// running).
    /// The phone app as a phone would show it for this PC now, in the
    /// middle of `area`: as tall as the room, in a phone's dark outline.
    /// Whether anything in it moves.
    fn paint_phone(&mut self, frame: &Frame, area: Rect) -> bool {
        // The PC shown: one paired with no longer, this PC again.
        if self.phone.pc.as_ref().is_some_and(|pc| self.paired_pc(pc).is_none()) {
            self.show_phone_pc(0);
        }
        // A PC's chip held, or lifted, whose PC is paired with no longer: let go of, nothing done.
        if self.phone.grip.as_ref().and_then(|grip| grip.chip_pc.as_ref()).is_some_and(|pc| self.paired_pc(pc).is_none()) {
            (self.phone.grip, self.phone.pressed) = (None, None);
            super::window::let_go_of_capture(self.hwnd);
        }
        // A PC's chip held a while, not moved: lifted, to be put elsewhere in the row (not this PC's, always first).
        let lift = self.phone.grip.as_ref().filter(|grip| matches!(grip.how, Gripped::Pressed) && self.phone.held_since.elapsed() >= super::buttons::LINGER).and_then(|grip| {
            let pc = grip.chip_pc.clone()?;
            let at = self.paired_pcs().iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(&pc))?;
            Some((pc, grip.from.0 - self.phone.chips.get(at + 1)?.x))
        });
        if let (Some((pc, grab)), Some(grip)) = (lift, self.phone.grip.as_mut()) {
            grip.how = Gripped::Lifted { pc, grab };
            // (The one let go of before and still settling is lowered at once: this one is raised.)
            (self.phone.pressed, self.phone.raised) = (None, None);
            // (Raised as it is lifted, as the app's grows.)
            let mut raising = Transition::settled(0.0);
            raising.retarget(1.0, PHONE_LIFT, SETTLE.1, Instant::now());
            self.motion.insert(PHONE_RAISED.into(), raising);
        }
        // Held toward either end of the row, it moves along by itself, the chip put where it comes to.
        let since = std::mem::replace(&mut self.phone.painted, Instant::now()).elapsed().as_secs_f32().min(0.1);
        if let (Some(Grip { how: Gripped::Lifted { .. }, .. }), Some((x, _)), Some((_, k))) = (&self.phone.grip, self.pointer, self.phone.at) {
            let (row, edge) = (self.phone.row, 32.0 * k);
            let toward = if x < row.x + edge { -1.0 } else if x > row.x + row.w - edge { 1.0 } else { 0.0 };
            if toward != 0.0 {
                self.phone.row_shift = (self.phone.row_shift + toward * 320.0 * since).clamp(0.0, self.phone.row_most);
                self.lifted_to(x);
            }
        }
        // The outline round it; the whole no taller or wider than the room, nor larger than a phone is.
        let (bezel, margin) = (10.0, 24.0);
        let (wide, tall) = super::phone_art::SCREEN;
        let k = ((area.h - 2.0 * margin - 2.0 * bezel) / tall).min((area.w - 2.0 * margin - 2.0 * bezel) / wide).min(1.0);
        if k <= 0.0 {
            return false;
        }
        let (w, h) = (wide * k, tall * k);
        let (x, y) = (area.x + (area.w - w) / 2.0, area.y + (area.h - h) / 2.0);
        fill(frame, Color::hex(0x15181D, 1.0), x - bezel, y - bezel, w + 2.0 * bezel, h + 2.0 * bezel, 26.0 * k + bezel);
        let own = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
        self.hear_phone();
        let held = self.phone.slid.as_ref().map(|(part, _, at)| (part, *at));
        // How it is, as its remote answers (this PC's, with its remote on; another's, with its remote on there: else it
        // says it is off), and what a phone would be told of it (this PC's as Glance reads it now; another's as its
        // remote tells it).
        let off = match &self.phone.pc {
            None => !self.remote,
            Some(_) => self.phone.state.as_ref().is_some_and(|state| state["remote"].as_bool() == Some(false)),
        };
        let unanswered = match (off, self.phone.why) {
            (true, _) => super::phone_art::Unanswered::Off,
            (false, None) => super::phone_art::Unanswered::Asking,
            (false, Some(crate::pcs::page::Why::Unreached)) => super::phone_art::Unanswered::Unreached,
            (false, Some(crate::pcs::page::Why::Outdated)) => super::phone_art::Unanswered::Outdated,
            (false, Some(crate::pcs::page::Why::Refused)) => super::phone_art::Unanswered::Refused,
        };
        let state = self.phone.state.as_ref().filter(|_| !off);
        let reads = match &self.phone.pc {
            None => {
                let app = crate::app();
                app.controller.history.latest().map_or(serde_json::Value::Null, |sample| crate::remote::figures(&sample, &app.info()))
            }
            Some(_) => state.and_then(|state| state.get("reads")).cloned().unwrap_or(serde_json::Value::Null),
        };
        // (The ring is shut with the lights' card: where they are off, or the remote does not answer.)
        if !state.is_some_and(|state| state["lights"].as_bool() == Some(true) && state["night"].as_bool() != Some(true)) {
            self.phone.making = None;
            self.phone.removing = false;
        }
        // A colour held a while: the colours kept can be taken away (and it is not chosen as it is let go).
        if matches!(self.phone.pressed, Some(super::phone_art::Part::Colour(_))) && self.phone.held_since.elapsed() >= super::buttons::LINGER {
            self.phone.pressed = None;
            self.phone.making = None;
            self.phone.removing = true;
        }
        let others: Vec<String> = self.paired_pcs().iter().map(|pc| if pc.alias.is_empty() { pick(self.lang, "未命名的电脑", "Unnamed PC").to_string() } else { pc.alias.clone() }).collect();
        let chosen = self.phone.pc.as_ref().and_then(|pc| self.paired_pcs().iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(pc))).map_or(0, |at| at + 1);
        let name = if chosen > 0 { others[chosen - 1].clone() } else { own.clone() };
        let lifted = match &self.phone.grip {
            Some(Grip { how: Gripped::Lifted { pc, grab }, .. }) => self.paired_pcs().iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)).zip(self.pointer).map(|(at, (x, _))| (at + 1, x - grab)),
            _ => None,
        };
        // (Each chip gliding to its place, from where it was drawn; one raised over the others: lifted, or settling.)
        let now = Instant::now();
        // Where each chip comes to in the row, from its start, as it is laid out now: one put elsewhere (another put in
        // its place, or the row's PCs changed) glides there from where it was, from this frame on (the one lifted
        // follows the pointer).
        let lifted_pc = match &self.phone.grip {
            Some(Grip { how: Gripped::Lifted { pc, .. }, .. }) => Some(pc.clone()),
            _ => None,
        };
        let widths = super::phone_art::chip_widths(frame, &super::phone_art::chip_names(self.lang, &own, &others), chosen);
        let mut slots = Vec::new();
        let mut from = widths.first().map_or(0.0, |wide| wide + 8.0);
        for (pc, wide) in self.paired_pcs().iter().zip(widths.iter().skip(1)) {
            slots.push((pc.fingerprint.clone(), from * k));
            from += wide + 8.0;
        }
        for (pc, slot) in &slots {
            let was = self.phone.slots.insert(pc.clone(), *slot);
            if let Some(was) = was.filter(|was| (was - slot).abs() > 0.5 && lifted_pc.as_deref() != Some(pc.as_str())) {
                let key = phone_pc_glide(pc);
                let from = was - slot + self.motion.get(&key).map_or(0.0, |glide| glide.value(now));
                let mut glide = Transition::settled(from);
                glide.retarget(0.0, SETTLE.0, SETTLE.1, now);
                self.motion.insert(key, glide);
            }
        }
        self.phone.slots.retain(|pc, _| slots.iter().any(|(slot_pc, _)| slot_pc == pc));
        let offsets: Vec<f32> = std::iter::once(0.0).chain(self.paired_pcs().iter().map(|pc| self.motion.get(&phone_pc_glide(&pc.fingerprint)).map_or(0.0, |glide| glide.value(now)) / k)).collect();
        let up = self.motion.get(PHONE_RAISED).map_or(0.0, |raised| raised.value(now));
        let raised_pc = match &self.phone.grip {
            Some(Grip { how: Gripped::Lifted { pc, .. }, .. }) => Some(pc.clone()),
            _ => self.phone.raised.clone().filter(|_| up > 0.0),
        };
        let raised = raised_pc.and_then(|raised| self.paired_pcs().iter().position(|pc| pc.fingerprint.eq_ignore_ascii_case(&raised))).map(|at| (at + 1, up));
        let row = super::phone_art::Row { own: &own, others: &others, chosen, shift: self.phone.row_shift, lifted, offsets: &offsets, raised };
        // (With motion reduced, its fans still and its lights as bright as they get.)
        let seconds = if super::motion::reduced() { super::phone_art::STILL } else { self.phone_from.elapsed().as_secs_f32() };
        let painted = super::phone_art::paint(frame, Rect { x, y, w, h }, self.lang, &name, Some(&row), &reads, state, unanswered, seconds, self.phone.scroll, held, self.phone.making.as_ref(), self.phone.removing);
        self.phone.at = Some((Rect { x, y, w, h }, k));
        self.phone.most = (painted.tall - tall).max(0.0);
        self.phone.scroll = self.phone.scroll.min(self.phone.most);
        self.phone.row_most = painted.row_most;
        self.phone.row_shift = self.phone.row_shift.min(painted.row_most);
        self.phone.row_start = painted.chips.get(1).map_or(0.0, |chip| chip.x + row.shift.min(painted.row_most) * k);
        (self.phone.row, self.phone.chips) = (painted.row, painted.chips);
        self.phone.parts = painted.parts;
        // (Drawn again soon whether or not its fans turn: how the PC is, is asked meanwhile.)
        true
    }

    /// Asks the remote of the PC the page shows, on a thread of its own (it answers when it has done it: the window goes
    /// on meanwhile): this PC's own, or another's through this PC's helper as a phone asks it (see `pcs::page`).
    fn ask_phone(&mut self, method: &str, path: &str, body: String) {
        let answers = self.phone.link.get_or_insert_with(std::sync::mpsc::channel).0.clone();
        let pc = self.phone.pc.clone();
        let asker = self.phone.askers.entry(pc.clone()).or_insert_with(|| {
            let (ask, asked) = std::sync::mpsc::channel::<Asking>();
            std::thread::spawn(move || {
                // (Till the window goes.)
                for (shown, method, path, body) in asked {
                    let said = match &pc {
                        Some(pc) => crate::pcs::page::ask(pc, &method, &path, &body).map_err(Some),
                        None => crate::phone::said(&method, &path, &body).ok_or(None),
                    };
                    if answers.send((shown, pc.clone(), method == "GET", said)).is_err() {
                        break;
                    }
                }
            });
            ask
        });
        let _ = asker.send((self.phone.shown, method.to_string(), path.to_string(), body));
        self.phone.waiting += 1;
        self.phone.asked = Some(Instant::now());
    }

    /// Takes what the remote has answered, and asks it again how the PC is once that is due.
    fn hear_phone(&mut self) {
        if self.phone.pc.is_none() && !self.remote {
            self.phone.state = None;
            return;
        }
        while let Some((shown, pc, looked, answer)) = self.phone.link.as_ref().and_then(|(_, answered)| answered.try_recv().ok()) {
            // (Of a PC the page no longer shows, or showed before: not how it is now.)
            if shown != self.phone.shown || pc != self.phone.pc {
                continue;
            }
            self.phone.waiting = self.phone.waiting.saturating_sub(1);
            // (What a look answers while something else was asked since is not how it is now: the last answer stands.)
            if self.phone.waiting == 0 && self.phone.slid.is_none() {
                match answer {
                    Ok(state) => (self.phone.state, self.phone.why) = (Some(state), None),
                    // Another PC not answering how it is: why, till it answers as it is asked again.
                    Err(why) if looked && pc.is_some() => (self.phone.state, self.phone.why) = (None, why),
                    Err(_) => {}
                }
            }
        }
        // (Asked at once as it is shown, then no more often than that, whatever it answered.)
        if self.phone.waiting == 0 && self.phone.asked.is_none_or(|asked| asked.elapsed() >= PHONE_ASKED_EVERY) {
            self.ask_phone("GET", "/v1/state", String::new());
        }
    }

    /// What of the phone's page is at a point of the window.
    fn phone_part(&self, x: f32, y: f32) -> Option<(Rect, super::phone_art::Part)> {
        self.phone.parts.iter().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).cloned()
    }

    /// A press on the phone's page: a slider follows the pointer from there; anything else is done when it is let go on it.
    /// A press on the phone's page: a slider follows the pointer from there. Anything else is held: moved, the page (or
    /// the row of PCs atop, pressed there) follows the pointer, held a while on a PC's chip, that PC is lifted to be put
    /// elsewhere in the row, and let go of still, what was pressed is done.
    fn press_phone(&mut self, x: f32, y: f32) -> bool {
        let within = |r: &Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        if !self.phone.at.is_some_and(|(at, _)| within(&at)) {
            return false;
        }
        unsafe { SetCapture(self.hwnd) };
        self.next_frame = Instant::now();
        let part = self.phone_part(x, y);
        if let Some((track, part)) = part.clone().filter(|(_, part)| part.slides()) {
            let at = part.along(track, x, y);
            self.phone.slid = Some((part, track, at));
            return true;
        }
        let on_row = within(&self.phone.row);
        let chip = self.phone.chips.iter().position(|chip| on_row && within(chip));
        let chip_pc = chip.and_then(|place| place.checked_sub(1)).and_then(|at| self.paired_pcs().get(at)).map(|pc| pc.fingerprint.clone());
        self.phone.grip = Some(Grip { from: (x, y), scroll: self.phone.scroll, shift: self.phone.row_shift, on_row, chip_pc, how: Gripped::Pressed });
        self.phone.pressed = part.map(|(_, part)| part);
        self.phone.held_since = Instant::now();
        true
    }

    /// The pointer moved with a press held on the phone's page (see `press_phone`): whether one is.
    fn phone_moved(&mut self, x: f32, y: f32) -> bool {
        let (Some(grip), Some((_, k))) = (self.phone.grip.as_mut(), self.phone.at) else { return false };
        if matches!(grip.how, Gripped::Pressed) {
            const DRAG_FROM: f32 = 4.0;
            if (x - grip.from.0).hypot(y - grip.from.1) <= DRAG_FROM {
                return true;
            }
            // (What was pressed is not done: the page was moved.)
            grip.how = Gripped::Moving;
            self.phone.pressed = None;
        }
        match &grip.how {
            Gripped::Moving if grip.on_row => self.phone.row_shift = (grip.shift - (x - grip.from.0) / k).clamp(0.0, self.phone.row_most),
            Gripped::Moving => self.phone.scroll = (grip.scroll - (y - grip.from.1) / k).clamp(0.0, self.phone.most),
            _ => self.lifted_to(x),
        }
        true
    }

    /// The PC lifted in the row of PCs atop the phone's page put where it is held (the pointer at `x` in the window):
    /// at the place in the row its left edge is nearest to, the others laid out without it (each list of the PCs
    /// paired in that order once it is let go).
    fn lifted_to(&mut self, x: f32) {
        let (Some(Grip { how: Gripped::Lifted { pc, grab }, .. }), Some((_, k))) = (&self.phone.grip, self.phone.at) else { return };
        let Some(nearby) = self.nearby.as_mut() else { return };
        let Some(from) = nearby.paired.iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)) else { return };
        // (Each chip's width as last drawn, by its place: the own chip first.)
        let widths: Vec<f32> = (0..nearby.paired.len()).map(|at| self.phone.chips.get(at + 1).map_or(0.0, |chip| chip.w)).collect();
        let left = x - grab;
        let mut slot = self.phone.row_start - self.phone.row_shift * k;
        let (mut best, mut nearest) = (0, f32::MAX);
        let mut place = 0;
        for at in (0..widths.len()).filter(|at| *at != from).chain(std::iter::once(usize::MAX)) {
            if (slot - left).abs() < nearest {
                (best, nearest) = (place, (slot - left).abs());
            }
            if at == usize::MAX {
                break;
            }
            slot += widths[at] + 8.0 * k;
            place += 1;
        }
        if best != from {
            let moved = nearby.paired.remove(from);
            nearby.paired.insert(best, moved);
            // (The chips' places follow: their widths are read by place till the row is drawn again.)
            if from + 1 < self.phone.chips.len() && best + 1 < self.phone.chips.len() {
                let chip = self.phone.chips.remove(from + 1);
                self.phone.chips.insert(best + 1, chip);
            }
        }
    }

    /// The phone's page let go of at a point: what was slid is asked for as it was left, what was pressed is done.
    fn release_phone(&mut self, x: f32, y: f32) -> bool {
        use super::phone_art::Part;
        use serde_json::json;
        let mut pressed_pc = None;
        if let Some(grip) = self.phone.grip.take() {
            pressed_pc = grip.chip_pc.clone();
            super::window::let_go_of_capture(self.hwnd);
            self.next_frame = Instant::now();
            match grip.how {
                // The PCs paired listed from now in the order the row has them. The chip settles into its place from
                // where it was let go, lowered as it does.
                Gripped::Lifted { pc, grab } => {
                    let now = Instant::now();
                    if let Some(slot) = self.paired_pcs().iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(&pc)).and_then(|at| self.phone.chips.get(at + 1)) {
                        let mut glide = Transition::settled(x - grab - slot.x);
                        glide.retarget(0.0, SETTLE.0, SETTLE.1, now);
                        self.motion.insert(phone_pc_glide(&pc), glide);
                    }
                    if let Some(raised) = self.motion.get_mut(PHONE_RAISED) {
                        raised.retarget(0.0, SETTLE.0, SETTLE.1, now);
                    }
                    self.phone.raised = Some(pc);
                    self.settings.pcs_order = self.paired_pcs().iter().map(|pc| pc.fingerprint.clone()).collect();
                    self.save();
                    return true;
                }
                Gripped::Moving => return true,
                Gripped::Pressed if self.phone.pressed.is_none() => return true,
                Gripped::Pressed => {}
            }
        }
        let state = self.phone.state.clone().unwrap_or(serde_json::Value::Null);
        let flag = |name: &str| state.get(name).and_then(serde_json::Value::as_bool);
        if let Some((part, _, at)) = self.phone.slid.take() {
            super::window::let_go_of_capture(self.hwnd);
            // A colour being made: the lights take it as it is left.
            if let (Part::Hue | Part::Depth, Some(making)) = (&part, self.phone.making.as_mut()) {
                match part {
                    Part::Hue => making.hue = at * 360.0,
                    _ => making.depth = at,
                }
                let made = making.hex();
                if let Some(state) = self.phone.state.as_mut() {
                    state["light"]["color"] = json!(made);
                }
                self.ask_phone("POST", "/v1/lights", json!({ "on": true, "color": made }).to_string());
                self.next_frame = Instant::now();
                return true;
            }
            let (path, body) = match part {
                Part::Brightness => ("/v1/lights", json!({ "on": true, "brightness": (5.0 + at * 95.0).round() as u32 })),
                Part::MonitorBrightness(index) => ("/v1/monitor", json!({ "index": index, "brightness": (at * 100.0).round() as u32 })),
                _ => ("/v1/volume", json!({ "level": (at * 100.0).round() as u32 })),
            };
            // (Shown as asked for till the remote says how it is.)
            if let Some(state) = self.phone.state.as_mut() {
                match &part {
                    Part::Brightness => state["light"]["brightness"] = json!((5.0 + at * 95.0).round()),
                    Part::MonitorBrightness(index) => state["monitors"][*index]["brightness"] = json!((at * 100.0).round()),
                    _ => state["volume"] = json!((at * 100.0).round()),
                }
            }
            self.ask_phone("POST", path, body.to_string());
            self.next_frame = Instant::now();
            return true;
        }
        let Some(part) = self.phone.pressed.take() else { return false };
        if self.phone_part(x, y).map(|(_, part)| part) != Some(part.clone()) {
            return true;
        }
        let (path, body) = match &part {
            // (The phone's PCs are this PC's devices: a PC added, or its settings, there.)
            Part::Add | Part::Settings => {
                self.turn_to(Page::Devices);
                return true;
            }
            // (The PC pressed: another put in its place since, nothing.)
            Part::Pc(place) => {
                if *place == 0 || self.paired_pcs().get(place - 1).is_some_and(|pc| pressed_pc.as_ref().is_some_and(|pressed| pressed.eq_ignore_ascii_case(&pc.fingerprint))) {
                    self.show_phone_pc(*place);
                }
                return true;
            }
            Part::Night => ("/v1/night", json!({ "on": flag("night") != Some(true) })),
            Part::Screen => ("/v1/screen", json!({ "on": flag("screen") == Some(false) })),
            Part::Lights => ("/v1/lights", json!({ "on": flag("lights") == Some(false) })),
            Part::Power(id) => ("/v1/power", json!({ "plan": id })),
            Part::Colour(colour) => {
                self.phone.making = None;
                ("/v1/lights", json!({ "on": true, "color": colour }))
            }
            // The ring opened from the colour in use, or shut as it is.
            Part::Make => {
                self.phone.making = match self.phone.making {
                    Some(_) => None,
                    None => Some(super::phone_art::Making::from(state["light"]["color"].as_str().unwrap_or("FFFFFF"))),
                };
                self.next_frame = Instant::now();
                return true;
            }
            // Kept with the others, for this PC's settings and every phone, where it is not one of them already.
            Part::Use => {
                let Some(making) = self.phone.making.take() else { return true };
                self.next_frame = Instant::now();
                let (made, mut kept) = (making.hex(), super::phone_art::kept_colours(&state));
                if kept.contains(&made) {
                    return true;
                }
                kept.push(made);
                ("/v1/colours", json!({ "colours": kept }))
            }
            Part::Remove(colour) => {
                let kept: Vec<String> = super::phone_art::kept_colours(&state).into_iter().filter(|one| one != colour).collect();
                ("/v1/colours", json!({ "colours": kept }))
            }
            Part::Done => {
                self.phone.removing = false;
                self.next_frame = Instant::now();
                return true;
            }
            // Given up: the lights go back to the colour they had.
            Part::GiveUp => {
                let Some(making) = self.phone.making.take() else { return true };
                self.next_frame = Instant::now();
                if state["light"]["color"].as_str().is_some_and(|now| now.eq_ignore_ascii_case(&making.was)) {
                    return true;
                }
                ("/v1/lights", json!({ "on": true, "color": making.was }))
            }
            Part::Effect(effect) => ("/v1/lights", json!({ "on": true, "effect": effect })),
            Part::Monitor(index) => ("/v1/monitor", json!({ "index": index, "on": state["monitors"][*index]["on"].as_bool() == Some(false) })),
            Part::Keys(level) => ("/v1/keys", json!({ "level": level })),
            Part::Mute => ("/v1/volume", json!({ "muted": flag("muted") != Some(true) })),
            Part::Media(what) => ("/v1/media", json!({ "do": what })),
            // Sleep is asked about first: everything on the PC stops.
            Part::Sleep => {
                let lang = self.lang;
                let asked = super::ask::Asked {
                    title: pick(lang, "让电脑进入睡眠？", "Put the PC to sleep?"),
                    intro: pick(
                        lang,
                        "下载、远程连接和正在运行的程序都将暂停。手机无法唤醒电脑，需在电脑上按键盘或电源键。只需关闭屏幕与灯光时，请使用夜间模式。",
                        "Downloads, remote connections and running programs will pause. The phone can't wake the PC: press a key or the power button on the PC. To turn off only the screens and lights, use night mode.",
                    ),
                    own: None,
                    option: None,
                    sent: None,
                    from_end: false,
                    yes: pick(lang, "睡眠", "Sleep"),
                    no: pick(lang, "取消", "Cancel"),
                    dark: self.dark,
                };
                let agreed = super::ask::show(self.hwnd, &asked).is_some();
                if !agreed {
                    return true;
                }
                ("/v1/sleep", json!({}))
            }
            Part::Brightness | Part::MonitorBrightness(_) | Part::Volume | Part::Hue | Part::Depth => return true,
        };
        // Shown as asked for at once, till the remote says how it is: it takes a moment to do it and answer.
        if let Some(state) = self.phone.state.as_mut() {
            match &part {
                Part::Night => state["night"] = body["on"].clone(),
                Part::Screen => state["screen"] = body["on"].clone(),
                Part::Lights => state["lights"] = body["on"].clone(),
                Part::Power(id) => {
                    for mode in state["power"].as_array_mut().into_iter().flatten() {
                        mode["on"] = json!(mode["id"].as_str() == Some(id));
                    }
                }
                Part::Colour(_) | Part::GiveUp => state["light"]["color"] = body["color"].clone(),
                Part::Use | Part::Remove(_) => state["colours"] = body["colours"].clone(),
                Part::Effect(effect) => state["light"]["effect"] = json!(effect),
                Part::Monitor(index) => state["monitors"][*index]["on"] = body["on"].clone(),
                Part::Keys(level) => state["keys"]["level"] = json!(level),
                Part::Mute => state["muted"] = body["muted"].clone(),
                Part::Media("toggle") => state["media"]["playing"] = json!(state["media"]["playing"].as_bool() == Some(false)),
                _ => {}
            }
        }
        self.ask_phone("POST", path, body.to_string());
        self.next_frame = Instant::now();
        true
    }

    /// The PC at `place` in the phone's row of PCs shown on its page (0: this PC; else the one paired at `place` - 1):
    /// asked how it is anew, the page atop, nothing in hand.
    fn show_phone_pc(&mut self, place: usize) {
        self.phone.pc = place.checked_sub(1).and_then(|at| self.paired_pcs().get(at)).map(|pc| pc.fingerprint.clone());
        (self.phone.state, self.phone.waiting, self.phone.why) = (None, 0, None);
        (self.phone.shown, self.phone.asked) = (self.phone.shown + 1, None);
        // (What was in hand was of the PC shown before: let go of, nothing done.)
        let held = self.phone.slid.take().is_some() | self.phone.grip.take().is_some();
        self.phone.pressed = None;
        if held {
            super::window::let_go_of_capture(self.hwnd);
        }
        self.phone.making = None;
        self.phone.removing = false;
        self.phone.scroll = 0.0;
        self.next_frame = Instant::now();
    }

    fn paint_overlay_preview(&mut self, frame: &Frame, area: Rect) {
        let overlay = &self.settings.overlay;
        let readings = {
            let Some(sample) = crate::app().controller.history.latest() else {
                fill(frame, self.palette.card, area.x, area.y, area.w, area.h, 8.0);
                stroke_inside(frame, area, 8.0, self.palette.card_stroke);
                return;
            };
            let app = crate::app();
            let drives: Vec<u32> = app.controller.seen.lock().unwrap().drives.iter().map(|(id, _)| *id).collect();
            super::overlay::preview(&sample, &app.info(), &overlay.chosen(&drives), self.lang)
        };
        let frames = super::overlay::preview_frames();
        let (sw, sh) = self.stage.size;
        let size = overlay.size.clamp(SIZES.0, SIZES.1);
        let width = |text: &str, font| frame.gfx.measure(text, font);
        let line = |font| frame.gfx.baseline(font);
        let metrics = super::overlay::Metrics { width: &width, line: &line };
        let shape = overlay.shape(sw / size);
        let glass = |k: f32| {
            let px = self.scale * k * size;
            (px, super::overlay::size(&readings, shape, px, &metrics), super::overlay::radius(&readings, shape, px, &metrics))
        };
        // At its own size, as on screen: the part of the screen around it
        // that the preview holds (all of a screen smaller than that); smaller
        // only where the overlay, shadow and all, is wider or taller than
        // the preview.
        let k = (area.w / sw).min(area.h / sh).max(1.0);
        let (_, (gw, gh), _) = glass(k);
        let room = 2.0 * super::overlay::MARGIN;
        let k = k.min(area.w / (gw * size + room)).min(area.h / (gh * size + room));
        let (px, (gw, gh), _) = glass(k);
        let (w, h) = (gw * size, gh * size);
        // (Up to the screen's edges, as on the screen: see `overlay::room`.)
        let x = overlay.at.0.clamp(0.0, 1.0) * (sw - w).max(0.0);
        let y = overlay.at.1.clamp(0.0, 1.0) * (sh - h).max(0.0);
        let view = |at: f32, length: f32, room: f32, extent: f32| (at + length / 2.0 - room / 2.0 / k).clamp(0.0, (extent - room / k).max(0.0));
        let (vx, vy) = (view(x, w, area.w, sw), view(y, h, area.h, sh));
        let (ox, oy) = (area.x - vx * k + ((area.w - sw * k) / 2.0).max(0.0), area.y - vy * k + ((area.h - sh * k) / 2.0).max(0.0));
        // In the preview's frame, as the panel's preview is (see `framed`): what of the screen shows in the middle of it.
        let framed = area;
        let area = self.shown_of(area, k, ox - area.x, oy - area.y);
        self.framed(frame, framed);
        // (Inside the preview's rounded corners.)
        let Ok(mask) = (unsafe { frame.gfx.factory.CreateRoundedRectangleGeometry(&rounded(area, 8.0)) }) else { return };
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: rect(area.x, area.y, area.w, area.h),
            geometricMask: std::mem::ManuallyDrop::new(windows::core::Interface::cast(&mask).ok()),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            ..Default::default()
        };
        unsafe { frame.dc.PushLayer(&layer, None) };
        if self.stage.bitmap.as_ref().is_none_or(|(key, _)| *key != 1.0f32.to_bits()) {
            self.stage.bitmap = self.stage.desktop.as_ref().and_then(|desktop| desktop.bitmap(&frame.dc, 1.0).ok()).map(|b| (1.0f32.to_bits(), b));
        }
        if let Some((_, bitmap)) = &self.stage.bitmap {
            unsafe {
                frame.dc.DrawBitmap(bitmap, Some(&rect(ox, oy, sw * k, sh * k)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            }
        }
        // The glass, tinted for the screen around it, over the screen behind
        // it blurred as the compositor blurs it.
        let screen = Matrix3x2::scale(k, k) * Matrix3x2::translation(ox, oy);
        let placed = Matrix3x2::scale(size, size) * Matrix3x2::translation(x, y) * screen;
        let around = super::overlay::MARGIN + 16.0;
        let whole = |v: f32| v.round() as i32;
        let hole = RECT { left: whole(x), top: whole(y), right: whole(x + w), bottom: whole(y + h) };
        let ring = RECT { left: whole(x - around), top: whole(y - around), right: whole(x + w + around), bottom: whole(y + h + around) };
        let frost = 1.0 - overlay.clear.clamp(0.0, 1.0);
        let glass = super::overlay::Glass { presence: frost, ..self.stage.glass(ring, hole, super::overlay::held_to(self.prefs.theme)) };
        // (Its tint alone over the screen as it is: the overlay does not blur what is behind it.)
        frame.place(placed);
        frame.crisp_text();
        super::overlay::shadow(frame, &readings, shape, glass, false, px);
        super::overlay::paint(frame, &readings, &frames, shape, glass, super::overlay::words(glass), overlay.outline, super::overlay::Hand::Free, px);
        frame.origin(0.0, 0.0);
        unsafe { frame.dc.PopLayer() };
        drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
        stroke_inside(frame, framed, 8.0, self.palette.card_stroke);
    }

    /// What plays, with the elements chosen, slid out from the edge that opens it on the screen the window opened on
    /// (as large as it was made there: see `MusicRooms`), as the readings' and the workbench's previews show theirs;
    /// the example while no music plays. Returns how soon it is to be drawn again (as the preview's charts' speed: see
    /// `paint`), while something plays.
    fn paint_music_preview(&mut self, frame: &Frame, area: Rect) -> Option<f32> {
        let edge = self.preview_edge();
        let (sw, sh) = self.stage.size;
        let shows = super::music::Shows::from(&self.settings.view);
        let size = super::music::rests_at(self.settings.music_rooms.at(edge == Edge::Top), &shows);
        let zoom = self.panel_size().clamp(SIZES.0, SIZES.1);
        let (pw, ph) = (size.0 * zoom, size.1 * zoom);
        let inset = Theme::new(Skin::named(&self.settings.skin), false).inset * zoom;
        let along = |at: f32, length: f32, extent: f32| (at - length / 2.0).min(extent - GAP - length).max(GAP);
        let pos = match edge {
            Edge::Left => (inset, along(sh / 2.0, ph, sh)),
            Edge::Right => (sw - inset - pw, along(sh / 2.0, ph, sh)),
            Edge::Top => (along(sw / 2.0, pw, sw), inset),
        };
        let (k, stage_x, stage_y) = self.staged(area, edge, pw, false);
        let (ox, oy) = (area.x + stage_x, area.y + stage_y);
        let framed = area;
        let area = self.shown_of(area, k, stage_x, stage_y);
        let palette = self.palette.clone();
        self.framed(frame, framed);
        self.stage_picture(frame, area, 8.0, (ox, oy), k, zoom);
        unsafe { frame.dc.PushAxisAlignedClip(&rect(area.x, area.y, area.w, area.h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        let (at, scale) = ((ox + pos.0 * k, oy + pos.1 * k), zoom * k);
        let pointer = self.pointer.map(|(x, y)| ((x - at.0) / scale, (y - at.1) / scale)).filter(|(x, y)| *x >= 0.0 && *y >= 0.0 && *x < size.0 && *y < size.1);
        self.follows_pointer.push(Rect { x: at.0, y: at.1, w: size.0 * scale, h: size.1 * scale });
        let local = Matrix3x2::scale(scale, scale) * Matrix3x2::translation(at.0, at.1);
        // In the theme the desktop under it gives, and on the skin, the skin's ground under it (the desktop behind it as
        // the stage's bitmap was made: `zoom` of its DIPs a DIP of what plays).
        let behind = RECT { left: pos.0 as i32, top: pos.1 as i32, right: (pos.0 + pw) as i32, bottom: (pos.1 + ph) as i32 };
        let (theme, frost) = self.stage.look(Skin::named(&self.settings.skin), self.prefs.theme, behind);
        let ground = super::music::Ground::of(&shows, theme.dark);
        if let super::music::Ground::Skin { .. } = ground {
            frame.origin(0.0, 0.0);
            self.stage.music_ground(frame, &mut self.music_ground, &theme, frost, size, Some((pos, zoom)), local, self.scale * scale);
        }
        frame.place(local);
        let family = theme.body.family;
        let now = Instant::now();
        let painted = if super::music::heard() {
            self.music.paint(frame, size, &shows, ground, family, self.scale * scale, pointer, now, false)
        } else {
            self.music.paint_example(frame, size, &shows, ground, family, self.scale * scale, pointer, now, self.example_from.elapsed().as_secs_f64())
        };
        frame.origin(0.0, 0.0);
        unsafe { frame.dc.PopAxisAlignedClip() };
        stroke_inside(frame, framed, 8.0, palette.card_stroke);
        (painted.busy || painted.due.is_some() || !super::music::heard()).then_some(MUSIC_PREVIEW_PACE)
    }

    /// The preview: the panel as it will look over the desktop, running live.
    /// The devices' page's stage in `area` (the window's DIPs, its frame drawn): what it shows chosen at its top (the
    /// pairing code, or the code that leads to the phone app), the code in its white square under that, and how it is
    /// used under that; the pairing code with when it is offered anew (see `keep_offer`). Gives where what it shows ends.
    fn paint_adding(&mut self, frame: &Frame, palette: &Palette, area: Rect, now: Instant) -> f32 {
        let lang = self.lang;
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        let cx = area.x + area.w / 2.0;
        frame.clip(area.x, area.y, area.w, area.h);
        let running = self.remote || self.nearby_on;
        // The page may be opened at this PC's IPv6 address or its IPv4 one, as chosen under the code. (As the last code
        // said, while the next is asked for: switched, only the code changes.)
        let either = self.stage_shows == CodeFor::Pairing && running && self.pair_either;
        // When the code shown, or the one asked for, began to last (it is counted from when it was asked for).
        let counted_from = self.offer.as_ref().map(|(_, at)| *at).or_else(|| self.offering.as_ref().map(|(at, _)| *at));
        // How it is used: by an Android phone, and by an iPhone.
        let steps = match self.stage_shows {
            CodeFor::Pairing => [
                (pick(lang, "安卓手机", "Android"), pick(lang, "在 Glance APP 中点按“添加电脑”扫描", "In the Glance app, tap Add a PC and scan this code")),
                (
                    pick(lang, "iPhone 或未装 APP 的手机", "iPhone, or a phone without the app"),
                    if either {
                        pick(lang, "用相机扫描，在浏览器中打开遥控页面，可添加到主屏幕。手机与电脑不在同一网段时，改用 IPv6 后再扫描", "Scan with the camera to open the remote in the browser. It can be added to the home screen. If the phone is on another network than this PC, switch to IPv6 first")
                    } else {
                        pick(lang, "用相机扫描，在浏览器中打开遥控页面，可添加到主屏幕", "Scan with the camera to open the remote in the browser. It can be added to the home screen")
                    },
                ),
            ],
            CodeFor::App => [
                (pick(lang, "安卓手机", "Android"), pick(lang, "扫描下载 Glance APP，装好后在“配对码”中添加", "Scan to get the Glance app, then add the phone with the pairing code")),
                (pick(lang, "iPhone", "iPhone"), pick(lang, "无需安装，扫配对码即可在浏览器中使用", "No app needed. Scan the pairing code to use it in the browser")),
            ],
        };
        let steps_w = STEPS.min(area.w - 48.0).max(120.0);
        // (The iPhone's step names where the page is opened, where it may be at either address: beside its name, its row as
        // tall as that choice; under it, where the two do not fit side by side.)
        let (_, pair_by, pair_by_chosen) = self.choices(Field::PairBy);
        let choice_w = self.segmented_width(&pair_by);
        let beside = frame.gfx.measure(steps[1].0, hint) + 12.0 + choice_w <= steps_w - 28.0;
        let named_tall = |at: usize| match (either && at == 1, beside) {
            (false, _) => 20.0,
            (true, true) => PAIR_BY_TALL,
            (true, false) => 20.0 + PAIR_BY_TALL,
        };
        let steps_tall: f32 = steps.iter().enumerate().map(|(at, (_, words))| named_tall(at) + frame.gfx.wrapped_height(words, hint, steps_w - 28.0) + 12.0).sum();
        let under = match self.stage_shows {
            CodeFor::Pairing if running && self.offer_failed => 32.0,
            CodeFor::Pairing if counted_from.is_some() => 42.0,
            CodeFor::Pairing => 0.0,
            CodeFor::App => 20.0,
        };
        // Where the stage is short, less room between what it shows, and the code smaller (as small as a phone's camera
        // still reads it off a screen well): all of it shown.
        let content = |gaps: f32, code: f32| gaps * (40.0 + 24.0 + 16.0 + 24.0 + 24.0) + 32.0 + code + under + steps_tall;
        let gaps = if content(1.0, CODE) <= area.h { 1.0 } else { 0.5 };
        let size = (area.h - content(gaps, 0.0)).clamp(CODE_LEAST, CODE);
        let (_, options, chosen) = self.choices(Field::Adding);
        let mut y = area.y + 40.0 * gaps;
        let total = self.segmented_width(&options);
        self.segmented(frame, palette, Field::Adding, &options, chosen, true, cx + total / 2.0, y + 16.0, f32::INFINITY, now);
        y += 32.0 + 24.0 * gaps;
        // The code: dark on white whatever the theme (what a phone's camera reads); else, in its square, why there is
        // none.
        let square = Rect { x: cx - size / 2.0, y, w: size, h: size };
        fill(frame, Color::hex(0xFFFFFF, 1.0), square.x, square.y, square.w, square.h, 8.0);
        stroke_inside(frame, square, 8.0, palette.card_stroke);
        let (code, missing) = match self.stage_shows {
            CodeFor::Pairing if !running => (None, pick(lang, "请先开启“允许遥控本机”或“接收附近设备的文件”，再添加手机", "Turn on Allow remote control or Receive files from nearby devices first, then add a phone")),
            CodeFor::Pairing if self.offer_failed => (None, pick(lang, "未能生成配对码", "Couldn't create the pairing code")),
            CodeFor::Pairing => (self.offer.as_ref().map(|(offer, _)| &offer.code), pick(lang, "正在生成配对码", "Creating the pairing code")),
            CodeFor::App => match &self.app_code {
                Some(Some(code)) => (Some(code), ""),
                Some(None) => (None, pick(lang, "未能生成二维码", "Couldn't create the QR code")),
                None => (None, pick(lang, "正在生成二维码", "Creating the QR code")),
            },
        };
        match code {
            Some(code) => paint_code(frame, code, square),
            None => {
                let room = size - 40.0;
                let ink = Color::hex(0x000000, 0.6);
                let w = frame.gfx.measure(missing, hint);
                if w <= room {
                    text_centred(frame, missing, hint, ink, cx - w / 2.0, square.y + size / 2.0, w + 1.0, Align::Start);
                } else {
                    let tall = frame.gfx.wrapped_height(missing, hint, room);
                    frame.text_wrapped(missing, hint, ink, square.x + 20.0, square.y + (size - tall) / 2.0, room);
                }
            }
        }
        y += size + 16.0 * gaps;
        // Under it: when the pairing code is offered anew, and what else does that; where the app is to be had; or
        // what asks for the pairing code again.
        let centred = |frame: &Frame, words: &str, font: Font, color: Color, cy: f32| {
            let w = frame.gfx.measure(words, font);
            text_centred(frame, words, font, color, cx - w / 2.0, cy, w + 1.0, Align::Start);
        };
        match self.stage_shows {
            CodeFor::Pairing if running && self.offer_failed => {
                let w = frame.gfx.measure(pick(lang, "重试", "Try again"), Font::new(Family::Segoe, 14.0, 400.0)) + 32.0;
                self.button(frame, palette, pick(lang, "重试", "Try again"), cx + w / 2.0, y + 16.0, Target::Pair, Button::Plain);
                y += 32.0;
            }
            CodeFor::Pairing => {
                if let Some(at) = counted_from {
                    let left = crate::phone::OFFER_LASTS.saturating_sub(now.duration_since(at)).as_secs();
                    let said = match lang {
                        Lang::Zh => format!("{} 分 {:02} 秒后刷新", left / 60, left % 60),
                        Lang::En => format!("Refreshes in {}:{:02}", left / 60, left % 60),
                    };
                    let font = Font::new(Family::Segoe, 14.0, 400.0);
                    let w = 14.0 + 6.0 + frame.gfx.measure(&said, font);
                    frame.icon(Icon::Update, Point { x: cx - w / 2.0 + 7.0, y: y + 10.0 }, 14.0, palette.text2);
                    text_centred(frame, &said, font, palette.text, cx - w / 2.0 + 20.0, y + 10.0, w, Align::Start);
                    centred(frame, pick(lang, "一部手机配对后立即刷新，离开此页后失效", "Works once, while this page is open"), hint, palette.text2, y + 32.0);
                    y += 42.0;
                }
            }
            CodeFor::App => {
                centred(frame, "glancepc.com/app", hint, palette.text2, y + 10.0);
                y += 20.0;
            }
        }
        y += 24.0 * gaps;
        let width = steps_w;
        let (left, words_left) = (cx - width / 2.0, cx - width / 2.0 + 28.0);
        for (at, (name, words)) in steps.into_iter().enumerate() {
            let named = named_tall(at);
            let cy = if either && at == 1 && beside { y + named / 2.0 } else { y + 10.0 };
            frame.icon(Icon::Smartphone, Point { x: left + 8.0, y: cy }, 16.0, palette.text2);
            // Where the page is opened: at the end of the iPhone's name, or under it.
            if either && at == 1 {
                let (right, choice_cy) = if beside { (left + width, cy) } else { (words_left + choice_w, y + 20.0 + PAIR_BY_TALL / 2.0) };
                self.segmented(frame, palette, Field::PairBy, &pair_by, pair_by_chosen, true, right, choice_cy, f32::INFINITY, now);
            }
            let room = if either && at == 1 && beside { width - 28.0 - choice_w - 12.0 } else { width - 28.0 };
            text_centred(frame, name, hint, palette.text, words_left, cy, room, Align::Start);
            frame.text_wrapped(words, hint, palette.text2, words_left, y + named, width - 28.0);
            y += named + frame.gfx.wrapped_height(words, hint, width - 28.0) + 12.0;
        }
        frame.unclip();
        y
    }

    /// The pairing on the devices' page's stage kept as it is to be: offered as the page shows with a helper running
    /// (the remote's, or nearby transfer's), offered anew once it has lasted its time or a phone has taken it (the one
    /// before taken back first), and taken back as the page is left or the helper stops. And the window drawn again as
    /// what is said of when it is offered anew changes.
    fn keep_offer(&mut self, now: Instant) {
        if self.page == Page::Devices && self.stage_shows == CodeFor::App && self.app_code.is_none() && self.app_asked.is_none() {
            self.app_asked = Some(std::thread::spawn(crate::phone::app_code));
        }
        if self.app_asked.as_ref().is_some_and(|asked| asked.is_finished()) {
            self.app_code = Some(self.app_asked.take().unwrap().join().ok().flatten());
            self.next_frame = now;
        }
        if !(self.page == Page::Devices && self.remote_there && (self.remote || self.nearby_on)) {
            self.withdraw_offer();
            self.offer_failed = false;
            return;
        }
        if self.offering.as_ref().is_some_and(|(_, offering)| offering.is_finished()) {
            let (asked_at, offering) = self.offering.take().unwrap();
            let offer = offering.join().ok().flatten();
            self.offer_failed = offer.is_none();
            if let Some(offer) = &offer {
                self.pair_either = offer.either;
            }
            // (It lasts from when it was asked for, a moment before the remote began to count.)
            self.offer = offer.map(|offer| (offer, asked_at));
            self.next_frame = now;
        }
        // (Or at an address other than the one chosen, where this PC has both.)
        let lapsed = self.offer.as_ref().is_some_and(|(offer, at)| now.duration_since(*at) >= crate::phone::OFFER_LASTS || self.phones.iter().any(|phone| phone.id == offer.id) || (offer.either && offer.v6 != self.pair_v6));
        if self.offering.is_none() && !self.offer_failed && (self.offer.is_none() || lapsed) {
            let before = self.offer.take().map(|(offer, _)| offer.id);
            let v6 = self.pair_v6;
            self.offering = Some((
                now,
                std::thread::spawn(move || {
                    if let Some(id) = before {
                        crate::phone::withdraw(&id);
                    }
                    crate::phone::offer(v6)
                }),
            ));
            self.next_frame = now;
        }
        if let Some((_, at)) = &self.offer {
            let left = crate::phone::OFFER_LASTS.saturating_sub(now.duration_since(*at));
            self.next_frame = self.next_frame.min(now + Duration::from_nanos(u64::from(left.subsec_nanos())) + Duration::from_millis(1));
        }
    }

    /// The pairing dialog opened for the Glance PC of `fingerprint`, and the pairing asked for (a dialog open already:
    /// as it is).
    fn begin_pairing(&mut self, fingerprint: String) {
        if self.pairing.is_some() {
            return;
        }
        let alias = [self.found_device(&fingerprint).map(|device| &device.alias), self.trusted(&fingerprint).map(|trusted| &trusted.alias), self.added(&fingerprint).map(|added| &added.alias)]
            .into_iter()
            .flatten()
            .find(|alias| !alias.is_empty())
            .cloned()
            .unwrap_or_else(|| pick(self.lang, "未命名的电脑", "Unnamed PC").to_string());
        let job = crate::nearby::job();
        crate::pcs::pair(job, &fingerprint);
        self.pairing = Some(PairDialog { job, fingerprint, alias, state: crate::pcs::Pairing::Reaching, code: None, confirmed: false });
        self.focus = None;
        self.next_frame = Instant::now();
    }

    /// The pairing dialog closed, its pairing given up where it still goes on.
    fn end_pairing(&mut self) {
        if let Some(pairing) = self.pairing.take() {
            crate::pcs::give_up(pairing.job);
        }
        self.focus = None;
        self.next_frame = Instant::now();
    }

    /// The pairing dialog kept as the helper tells its pairing goes, looked at ten times a second while it is open:
    /// paired, it closes, the PC's card opened among the devices paired (as the helper then says them).
    fn keep_pairing(&mut self, now: Instant) {
        let Some(pairing) = self.pairing.as_mut() else { return };
        if let Some(state) = crate::nearby::shown().pairings.get(&pairing.job).filter(|state| **state != pairing.state) {
            if let crate::pcs::Pairing::Code { code } = state {
                pairing.code = Some(code.clone());
            }
            pairing.state = state.clone();
            self.next_frame = now;
        }
        if pairing.state == crate::pcs::Pairing::Paired {
            let fingerprint = pairing.fingerprint.clone();
            self.end_pairing();
            self.set_open(&pc_card(&fingerprint), true, false);
            self.ask_nearby(Vec::new());
            return;
        }
        self.next_frame = self.next_frame.min(now + Duration::from_millis(100));
    }

    /// The pairing dialog's buttons, from its right: the one that closes it (cancelling the pairing while it goes on),
    /// and till the digits are confirmed, the one that confirms them (pressed only once they show).
    fn pairing_buttons(&self, pairing: &PairDialog) -> Vec<(&'static str, Target, Button)> {
        let lang = self.lang;
        if pairing.state.over() {
            return vec![(pick(lang, "关闭", "Close"), Target::PairClose, Button::Plain)];
        }
        // (Confirmed, only the other PC is waited for: no more to confirm.)
        let cancel = (pick(lang, "取消", "Cancel"), Target::PairClose, Button::Plain);
        match pairing.state {
            crate::pcs::Pairing::Code { .. } if !pairing.confirmed => vec![cancel, (pick(lang, "配对", "Pair"), Target::PairConfirm, Button::Accent)],
            crate::pcs::Pairing::Reaching => vec![cancel, (pick(lang, "配对", "Pair"), Target::PairConfirm, Button::Quiet)],
            _ => vec![cancel],
        }
    }

    /// The pairing dialog over the whole window, all under it shaded and out of reach: with which PC, how the pairing
    /// goes, the digits to compare (large, from when they come till it is over), and its buttons.
    fn paint_pairing(&mut self, frame: &Frame, palette: &Palette, width: f32, height: f32) {
        // Opened, it comes as what a press brings up does, fading in from a little larger, the shade under it darkening
        // with it. Closed, it goes as it was last drawn, fading as it grows a little, the shade with it. (With Windows'
        // animation effects off, both fading in place.)
        let (now, open) = (Instant::now(), self.pairing.is_some());
        let reduced = crate::ui::motion::reduced();
        let ways = if reduced { ((crate::ui::motion::REDUCED, crate::ui::motion::LINEAR), (crate::ui::motion::REDUCED, crate::ui::motion::LINEAR)) } else { ((crate::ui::motion::LARGE, crate::ui::motion::POP), (crate::ui::motion::leaving(crate::ui::motion::LARGE), crate::ui::motion::LEAVE)) };
        let way = self.motion.entry(PAIR_SHOWN.into()).or_insert_with(|| Transition::settled(0.0));
        way.toward(if open { 1.0 } else { 0.0 }, now, ways.0, ways.1);
        let shown = way.value(now);
        let seen = shown.clamp(0.0, 1.0);
        let grown = if reduced { 1.0 } else { 1.0 + PAIR_LARGER * (1.0 - shown) };
        let about = |(w, h): (f32, f32)| Matrix3x2::translation(-w / 2.0, -h / 2.0) * Matrix3x2::scale(grown, grown) * Matrix3x2::translation(w / 2.0, h / 2.0);
        if seen > 0.0 {
            fill(frame, Color::hex(0x000000, (if self.dark { 0.45 } else { 0.3 }) * seen), 0.0, 0.0, width, height, 0.0);
        }
        if !open {
            match self.pairing_picture.as_ref().filter(|_| seen > 0.0) {
                Some(kept) => {
                    frame.again(kept, about((width, height)), seen);
                    // (Going, it is pressed nowhere, nor is what is under it till it is gone.)
                    self.targets.clear();
                    self.targets.push((Rect { x: 0.0, y: 0.0, w: width, h: height }, Target::Shade));
                }
                None => self.pairing_picture = None,
            }
            return;
        }
        let recording = frame.record();
        self.paint_pairing_dialog(frame, palette, width, height);
        self.pairing_picture = recording.and_then(gfx::Recording::keep);
        if let Some(kept) = &self.pairing_picture {
            frame.again(kept, about((width, height)), seen);
        }
        // (Its buttons pressed where they are drawn, as large as they are drawn as it comes: the shade under them all
        // of the window still.)
        if grown != 1.0 {
            let (cx, cy) = (width / 2.0, height / 2.0);
            for (rect, target) in &mut self.targets {
                if *target != Target::Shade {
                    *rect = Rect { x: cx + (rect.x - cx) * grown, y: cy + (rect.y - cy) * grown, w: rect.w * grown, h: rect.h * grown };
                }
            }
        }
    }

    /// The pairing dialog itself, over the shade (see `paint_pairing`).
    fn paint_pairing_dialog(&mut self, frame: &Frame, palette: &Palette, width: f32, height: f32) {
        let Some(pairing) = self.pairing.as_ref() else { return };
        let lang = self.lang;
        let alias = &pairing.alias;
        let title = match lang {
            Lang::Zh => format!("与 {alias} 配对"),
            Lang::En => format!("Pair with {alias}"),
        };
        let said = |zh: String, en: String| if lang == Lang::Zh { zh } else { en };
        let line = match &pairing.state {
            crate::pcs::Pairing::Reaching => pick(lang, "正在连接", "Connecting").to_string(),
            crate::pcs::Pairing::Code { .. } if !pairing.confirmed => said(format!("确认下面的数字与 {alias} 上显示的相同"), format!("Make sure {alias} shows the same digits")),
            crate::pcs::Pairing::Code { .. } | crate::pcs::Pairing::Waiting => said(format!("等待 {alias} 允许"), format!("Waiting for {alias} to allow")),
            crate::pcs::Pairing::Declined => said(format!("{alias} 拒绝了配对"), format!("{alias} declined")),
            crate::pcs::Pairing::Busy => said(format!("{alias} 正在与其他设备配对"), format!("{alias} is pairing with another device")),
            crate::pcs::Pairing::Paired | crate::pcs::Pairing::Cancelled | crate::pcs::Pairing::Failed { .. } => pick(lang, "未能配对", "Couldn't pair").to_string(),
        };
        // (Three and three, as both PCs show them.)
        let digits = pairing.code.as_ref().filter(|_| !pairing.state.over()).map(|code| {
            let (first, last) = code.split_at(code.len() / 2);
            format!("{first} {last}")
        });
        let buttons = self.pairing_buttons(pairing);
        self.targets.clear();
        let (title_font, hint, digits_font) = (Font::new(Family::SegoeDisplay, 18.0, 600.0), Font::new(Family::Segoe, HINT, 400.0), Font::new(Family::SegoeDisplay, 34.0, 600.0));
        let w = PAIR_DIALOG.min(width - 32.0);
        let inner = w - 2.0 * PAIR_PAD;
        let line_tall = frame.gfx.wrapped_height(&line, hint, inner);
        let h = PAIR_PAD + 24.0 + 8.0 + line_tall + if digits.is_some() { 16.0 + 44.0 } else { 0.0 } + 24.0 + 32.0 + PAIR_PAD;
        let (x, y) = ((width - w) / 2.0, ((height - h) / 2.0).max(16.0));
        Canvas::shadow(frame, Color::hex(0x000000, 0.28), x, y, w, h, 8.0, 24.0, 8.0);
        // (On a ground of its own, lighter than the window's in dark, as Windows' dialogs are.)
        fill(frame, Color::hex(if self.dark { 0x2B2B2B } else { 0xF9F9F9 }, 1.0), x, y, w, h, 8.0);
        stroke_inside(frame, Rect { x, y, w, h }, 8.0, palette.card_stroke);
        let mut at = y + PAIR_PAD;
        text_centred(frame, &title, title_font, palette.text, x + PAIR_PAD, at + 12.0, inner, Align::Start);
        at += 24.0 + 8.0;
        frame.text_wrapped(&line, hint, palette.text2, x + PAIR_PAD, at, inner);
        at += line_tall;
        if let Some(digits) = &digits {
            at += 16.0;
            let digits_w = frame.gfx.measure(digits, digits_font);
            text_centred(frame, digits, digits_font, palette.text, x + (w - digits_w) / 2.0, at + 22.0, digits_w + 1.0, Align::Start);
            at += 44.0;
        }
        at += 24.0;
        let mut right = x + w - PAIR_PAD;
        for (text, target, kind) in buttons {
            right = self.button(frame, palette, text, right, at + 16.0, target, kind) - 8.0;
        }
        if self.keyboard {
            if let Some((r, _)) = self.focus.as_ref().and_then(|focus| self.targets.iter().find(|(_, target)| target == focus)) {
                stroke_outside(frame, Rect { x: r.x - 1.0, y: r.y - 1.0, w: r.w + 2.0, h: r.h + 2.0 }, 5.0, palette.text, 2.0);
            }
        }
        self.targets.push((Rect { x: 0.0, y: 0.0, w: width, h: height }, Target::Shade));
    }

    /// The pairing offered on the devices' page's stage taken back, and one being asked for once it comes (on a thread
    /// of their own): the page is left, or the window closes.
    fn withdraw_offer(&mut self) {
        let offer = self.offer.take().map(|(offer, _)| offer.id);
        let offering = self.offering.take().map(|(_, offering)| offering);
        if offer.is_none() && offering.is_none() {
            return;
        }
        std::thread::spawn(move || {
            let came = offering.and_then(|offering| offering.join().ok().flatten()).map(|offer| offer.id);
            for id in offer.into_iter().chain(came) {
                crate::phone::withdraw(&id);
            }
        });
    }

    fn paint_preview(&mut self, frame: &Frame, palette: &Palette, width: f32, height: f32) -> Option<f32> {
        let lang = self.lang;
        let x0 = NAV + self.pane();
        let head = Font::new(Family::SegoeDisplay, 20.0, 600.0);
        let title = match self.page {
            Page::Layout => pick(lang, "屏幕", "Screens"),
            Page::Nearby => pick(lang, "发送", "Send"),
            Page::Devices => pick(lang, "添加手机", "Add a phone"),
            _ => pick(lang, "预览", "Preview"),
        };
        text_centred(frame, title, head, palette.text, x0, PAD_TOP + 18.0, 200.0, Align::Start);
        let detail = match self.page {
            Page::Layout => pick(lang, "屏幕的排列与 Windows 设置一致，桌面为当前壁纸", "Screens are arranged as in Windows, over your wallpaper"),
            Page::Phone => pick(lang, "手机上的 Glance", "Glance on the phone"),
            Page::Devices => pick(lang, "配对后，手机可控制本机，发来的文件也直接接收", "Once paired, the phone can control this PC and its files are accepted automatically"),
            Page::Nearby => "",
            Page::Music => pick(lang, "正在播放的内容", "Now playing"),
            _ => pick(lang, "实时数据", "Live readings"),
        };
        let title_w = frame.gfx.measure(title, head);
        let area = Rect { x: x0, y: PAD_TOP + 40.0, w: width - x0 - PAD_SIDE, h: height - PAD_TOP - 40.0 - PAD_TOP };
        // (No wider than the preview under it: where it is narrow, cut short with an ellipsis.)
        let detail_x = x0 + title_w + 12.0;
        text_centred(frame, detail, Font::new(Family::Segoe, 12.0, 400.0), palette.text2, detail_x, PAD_TOP + 20.0, (area.x + area.w - detail_x).max(0.0), Align::Start);
        if area.w <= 0.0 || area.h <= 0.0 {
            return None;
        }
        // (The panel's and the music's previews frame what of the screen they show: see `shown_of`.)
        let overlay = self.page == Page::Monitor && self.tab == Tab::Overlay;
        if matches!(self.page, Page::Layout | Page::Phone | Page::Devices) {
            fill(frame, palette.card, area.x, area.y, area.w, area.h, 8.0);
            stroke_inside(frame, area, 8.0, palette.card_stroke);
        }
        if self.page == Page::Devices {
            self.paint_adding(frame, palette, area, Instant::now());
            return None;
        }

        if overlay {
            self.paint_overlay_preview(frame, area);
            return None;
        }
        if self.page == Page::Music {
            return self.paint_music_preview(frame, area);
        }
        if self.page == Page::Layout {
            return self.paint_layout(frame, palette, area, Instant::now());
        }
        if self.page == Page::Nearby {
            self.paint_send(frame, palette, area, Instant::now());
            return None;
        }
        // The phone's page: the phone app as a phone shows it, in a phone's outline.
        if self.page == Page::Phone {
            // (Its fans turn: drawn again some thirty times a second while they do.)
            return self.paint_phone(frame, area).then_some(7.5);
        }

        // The readings (or the workbench), laid out for the screen the window opened on, centred along the edge they
        // open from.
        let part = self.previewed();
        let prefs = self.prefs.clone().holding(part);
        let edge = self.preview_edge();
        self.panel_on_stage(frame, area, Some((edge, &prefs, part)), false, 1.0).0
    }

    /// How the stage is shown in `area` with a panel `pw` wide (stage DIPs) slid out from `edge`: how large a stage
    /// DIP is drawn, and where the stage's corner is in the area. The whole screen (`whole`), else the whole height of
    /// it with the whole panel and a strip of desktop beside it (along the top, either side of it). In the middle of
    /// the area, what of it is left plain (the preview's frame is the whole area: see `framed`).
    fn staged(&self, area: Rect, edge: Edge, pw: f32, whole: bool) -> (f32, f32, f32) {
        let (sw, sh) = self.stage.size;
        let fit = (area.w / sw).min(area.h / sh).min(1.0);
        let middle = |room: f32, length: f32| ((room - length) / 2.0).max(0.0);
        match (whole, edge) {
            (true, _) => (fit, (area.w - sw * fit) / 2.0, (area.h - sh * fit) / 2.0),
            (false, Edge::Left | Edge::Right) => {
                let k = (area.h / sh).min(area.w / (pw + PREVIEW_MARGIN).min(sw)).min(1.0);
                // A screen that fits whole, in the middle; one that does not, its side the panel is on.
                let x = if sw * k <= area.w { middle(area.w, sw * k) } else if edge == Edge::Left { 0.0 } else { area.w - sw * k };
                (k, x, middle(area.h, sh * k))
            }
            // The panel in the middle of the top, with as much desktop either side of it as the sides' previews have
            // beside theirs, and the whole height of the screen under it. (Its whole width shown, a wide screen made
            // the panel small.)
            (false, Edge::Top) => {
                let k = (area.h / sh).min(area.w / (pw + 2.0 * PREVIEW_MARGIN).min(sw)).min(1.0);
                (k, (area.w - sw * k) / 2.0, middle(area.h, sh * k))
            }
        }
    }

    /// The preview's frame, the whole of `area`: plain where the screen drawn in it leaves room (see `staged`).
    fn framed(&self, frame: &Frame, area: Rect) {
        fill(frame, self.palette.card, area.x, area.y, area.w, area.h, 8.0);
    }

    /// Where the stage's whole screen is drawn in `area` (as `panel_on_stage` draws it whole).
    fn whole_stage(&self, area: Rect) -> Rect {
        let (sw, sh) = self.stage.size;
        let (k, x, y) = self.staged(area, Edge::Left, 0.0, true);
        Rect { x: area.x + x, y: area.y + y, w: sw * k, h: sh * k }
    }

    /// What of the stage shows in `area`, drawn `k` DIPs to one of its own with its corner at `(x, y)` in the area
    /// (as `staged` places it): what is drawn of it is clipped to that, in the preview's frame (see `framed`).
    fn shown_of(&self, area: Rect, k: f32, x: f32, y: f32) -> Rect {
        let (sw, sh) = self.stage.size;
        let (left, top) = (area.x + x.max(0.0), area.y + y.max(0.0));
        let (right, bottom) = ((area.x + x + sw * k).min(area.x + area.w), (area.y + y + sh * k).min(area.y + area.h));
        Rect { x: left, y: top, w: right - left, h: bottom - top }
    }

    /// The stage's desktop in `area` and, where `panel` is one, that part's panel showing its prefs slid out from its edge
    /// (as large, and in as many columns, as that part's are, whichever page shows it; as far as `out`: 1 all the way, 0
    /// just past the edge), running live: the whole screen (`whole`), else the whole height of it
    /// with the whole panel and a strip of desktop beside it. Returns how fast the panel's charts move (physical pixels
    /// a second), and where the screen was drawn.
    fn panel_on_stage(&mut self, frame: &Frame, area: Rect, panel: Option<(Edge, &Prefs, Part)>, whole: bool, out: f32) -> (Option<f32>, Rect) {
        let staged = self.stage_panel(frame, area, panel, Staging { whole, out, ..Staging::default() });
        (staged.plot, staged.screen)
    }

    /// The stage's desktop in `area` and on it the panel `panel` (its edge, what it shows, what it is), as `staging` has
    /// it (see `Staging`): as `panel_on_stage` draws it, or as large as the guide's plays make it, or put down on the
    /// screen as a widget pulled off it, whole or one lane of it. What was drawn, where (see `Staged`).
    pub(super) fn stage_panel(&mut self, frame: &Frame, area: Rect, panel: Option<(Edge, &Prefs, Part)>, staging: Staging) -> Staged {
        let Staging { whole, out, size, at, lane: only, opacity, desktop, draw, shown: staged_as } = staging;
        let lang = self.lang;
        let (sw, sh) = self.stage.size;
        let fit = (area.w / sw).min(area.h / sh).min(1.0);
        let Some((edge, prefs, part)) = panel else {
            let (ox, oy) = (area.x + (area.w - sw * fit) / 2.0, area.y + (area.h - sh * fit) / 2.0);
            let screen = Rect { x: ox, y: oy, w: sw * fit, h: sh * fit };
            if draw && desktop {
                let (clip, radius) = screen_shown(screen);
                self.stage_picture(frame, clip, radius, (ox, oy), fit, 1.0);
            }
            return Staged { plot: None, screen, panel: None, lanes: Vec::new(), bar: None, head: 0.0 };
        };
        // (The AI component laid out across from a top edge, as the panel lays it out: see `Panel::lays_across`.)
        let laid = prefs.clone().laid_across(part == Part::Ai && edge == Edge::Top);
        let prefs = &laid;
        let app = crate::app();
        let skin = Skin::named(&self.settings.skin);
        let interval = self.settings.interval_ms as f64;
        let samples = app.controller.history.samples();
        let samples = &samples[..];
        if samples.is_empty() {
            if !whole && draw && desktop {
                fill(frame, self.palette.card, area.x, area.y, area.w, area.h, 8.0);
                stroke_inside(frame, area, 8.0, self.palette.card_stroke);
            }
            return Staged { plot: None, screen: Rect { x: area.x, y: area.y, w: area.w, h: area.h }, panel: None, lanes: Vec::new(), bar: None, head: 0.0 };
        }
        let wall = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0;
        let pen = wall - interval - PEN_LAG_MS;
        let measure = Theme::new(skin, false);
        // The preview shows what the panel would hold if it opened now.
        let seen = app.controller.seen.lock().unwrap().clone();
        let probe = Scene { music_apart: false, hint: None, thumbs: &crate::ui::view::RESTING, info: &app.info(), prefs, theme: &measure, lang, history: samples, seen: &seen, pen_ms: pen, scrolls: crate::ui::view::Scrolls::default(), tab: crate::ui::view::Tab::default(), hover: None, pinned: false, overlay: crate::app().controller.overlay_wanted(), buttons: true, newer: update::available().is_some(), settings_lit: None, sound_open: false, naming: None, pcs: None };
        let lanes = view::lanes(&probe);
        let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&measure)).collect();
        // (Quick launch as its rail, as the panel lays it out.)
        let rail = lanes.iter().position(|lane| lane.id() == "apps");
        let columns = self.settings.columns_of(part);
        // The AI component as its edges open it: its dock (down its edge, across a top one) where it opens so and has
        // sources to dock, as the panel lays it out (see `Panel::arrange_lanes`); else its lanes.
        let shows = crate::ui::forms::shows(&probe);
        let dock = match shows {
            crate::ui::forms::Shows::Ai(count, today) if part == Part::Ai && self.settings.ai_form == crate::settings::AiForm::Dock && count > 0 => Some(crate::ui::forms::Small::Dock { across: edge == Edge::Top, today }),
            _ => None,
        };
        // What it is (another drawn in its place is not turned into: see `render::Turn::follow`).
        let what = {
            let mut key = DefaultHasher::new();
            (part, edge, whole, size.is_some(), at.is_some(), only, dock).hash(&mut key);
            key.finish()
        };
        // No larger than the screen holds it, as the panel is made (see `Panel::dragged`).
        let size = size.unwrap_or_else(|| self.settings.panel_size_on(part, self.stage.screen.as_deref())).clamp(SIZES.0, SIZES.1);
        let wide = view::wide(&probe);
        let size = size.min(arrange::largest(&measure, edge, &heights, wide, (sw, sh), columns, size, rail).max(SIZES.0));
        let (layout, zoom, small) = match dock {
            Some(dock) => {
                let heights = view::heights(&probe);
                let lanes: Vec<(&str, arrange::Heights)> = heights.iter().map(|(id, height)| (id.as_str(), *height)).collect();
                let want = arrange::Want::Kept(arrange::Choice { form: arrange::Form::Small(dock), scale: 1.0, extra: (0.0, 0.0) });
                let opening = arrange::Opening::new(&measure, edge, &lanes, wide, shows, (sw, sh), columns, size, want, seen.clone(), 0.0);
                let small = opening.small().map(|small| (small, opening.size));
                (opening.layout, opening.zoom, small)
            }
            None => {
                let (layout, zoom) = arrange::arrange(&measure, edge, heights, wide, (sw, sh), columns, size, rail);
                // (As the panel is: see `Panel`'s opening.)
                (layout.giving(view::gives(&probe)), zoom, None)
            }
        };
        // How large it is drawn, its own DIPs: its dock's size, else its lanes'.
        let extent = |layout: &view::Layout| small.map_or((layout.width(), layout.height()), |(_, size)| size);
        let (pw, ph) = (extent(&layout).0 * zoom, extent(&layout).1 * zoom);
        let along = |at: f32, length: f32, extent: f32| (at - length / 2.0).min(extent - GAP - length).max(GAP);
        // (Slid in, as far past the edge as its shadow reaches.)
        let away = 1.0 - out;
        let boxes = layout.lanes();
        // Its corner on the screen, laid out as `layout` at `zoom`: against its edge, or where it is put down (where
        // one lane of it is, that lane's).
        let corner = |layout: &view::Layout, zoom: f32| {
            let (pw, ph, inset) = (extent(layout).0 * zoom, extent(layout).1 * zoom, measure.inset * zoom);
            match (at, only.and_then(|lane| layout.lanes().get(lane).copied())) {
                (Some(at), Some(lane)) => (at.0 - lane.x * zoom, at.1 - lane.y * zoom),
                (Some(at), None) => at,
                (None, _) => match edge {
                    Edge::Left => (inset - away * (pw + inset + GAP), along(sh / 2.0, ph, sh)),
                    Edge::Right => (sw - inset - pw + away * (pw + inset + GAP), along(sh / 2.0, ph, sh)),
                    Edge::Top => (along(sw / 2.0, pw, sw), inset - away * (ph + inset + GAP)),
                },
            }
        };
        let pos = corner(&layout, zoom);
        let (k, stage_x, stage_y) = self.staged(area, edge, pw, whole);
        let (ox, oy) = (area.x + stage_x, area.y + stage_y);
        let shown = |x: f32, y: f32, w: f32, h: f32| Rect { x: ox + x * k, y: oy + y * k, w: w * k, h: h * k };
        let screen = Rect { x: ox, y: oy, w: sw * k, h: sh * k };
        let staged = |plot| Staged {
            plot,
            screen,
            panel: Some(shown(pos.0, pos.1, pw, ph)),
            // (A dock has neither lanes nor a bar.)
            lanes: if small.is_some() { Vec::new() } else { boxes.iter().map(|lane| shown(pos.0 + lane.x * zoom, pos.1 + lane.y * zoom, lane.w * zoom, lane.h * zoom)).collect() },
            bar: small.is_none().then(|| layout.bar()).map(|bar| shown(pos.0 + bar.x * zoom, pos.1 + bar.y * zoom, bar.w * zoom, bar.h * zoom)),
            head: (measure.pad_top + view::HEAD_BAND) * zoom * k,
        };
        if !draw {
            return staged(None);
        }
        // The desktop behind the panel decides its theme when it follows the
        // backdrop, and how frosted glass is.
        let behind = RECT { left: pos.0 as i32, top: pos.1 as i32, right: (pos.0 + pw) as i32, bottom: (pos.1 + ph) as i32 };
        let (theme, frost) = self.stage.look(skin, prefs.theme, behind);
        let scene = Scene { music_apart: false, hint: None, thumbs: &crate::ui::view::RESTING, info: &app.info(), prefs, theme: &theme, lang, history: samples, seen: &seen, pen_ms: pen, scrolls: crate::ui::view::Scrolls::default(), tab: crate::ui::view::Tab::default(), hover: None, pinned: false, overlay: crate::app().controller.overlay_wanted(), buttons: true, newer: update::available().is_some(), settings_lit: None, sound_open: false, naming: None, pcs: None };
        let lanes = view::lanes(&scene);

        let framed = area;
        // The whole screen inside its own rounded corners, a strip of it inside the preview's frame's.
        let (area, radius) = if whole { screen_shown(screen) } else { (self.shown_of(area, k, stage_x, stage_y), 8.0) };
        if !whole && desktop {
            self.framed(frame, framed);
        }
        // Clipped to the screen, and where one lane of it is drawn, to that lane inside its corners; as opaque as `opacity`.
        let lane = only.and_then(|lane| boxes.get(lane)).map(|lane| shown(pos.0 + lane.x * zoom, pos.1 + lane.y * zoom, lane.w * zoom, lane.h * zoom));
        let clips: Vec<(Rect, f32)> = std::iter::once((area, radius)).chain(lane.map(|lane| (lane, theme.radius * zoom * k))).collect();
        let last = clips.len() - 1;
        let layers: Vec<D2D1_LAYER_PARAMETERS1> = clips
            .iter()
            .enumerate()
            .map(|(at, (clip, radius))| {
                let mask = unsafe { frame.gfx.factory.CreateRoundedRectangleGeometry(&rounded(*clip, *radius)) };
                D2D1_LAYER_PARAMETERS1 {
                    contentBounds: rect(clip.x, clip.y, clip.w, clip.h),
                    geometricMask: std::mem::ManuallyDrop::new(mask.ok().map(|m| windows::core::Interface::cast(&m).unwrap())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: if at == last { opacity } else { 1.0 },
                    ..Default::default()
                }
            })
            .collect();
        for layer in &layers {
            unsafe { frame.dc.PushLayer(layer, None) };
        }
        // The desktop in the panel's units, which a zoomed panel shrinks (made even where it is drawn already: the
        // panel's glass is frosted from it).
        if desktop {
            self.stage_picture(frame, area, radius, (ox, oy), k, zoom);
        } else {
            self.stage_bitmap(frame, zoom);
        }
        let local = Matrix3x2::scale(zoom, zoom) * Matrix3x2::translation(pos.0, pos.1) * Matrix3x2::scale(k, k) * Matrix3x2::translation(ox, oy);
        // The stage's desktop is a pixel a DIP: a panel DIP covers `zoom` of them.
        let backdrop = self.stage.bitmap.as_ref().map(|(_, bitmap)| (bitmap, Vector2 { X: pos.0 / zoom, Y: pos.1 / zoom }, self.stage.desktop.as_ref().map_or(0, |desktop| desktop.digest), zoom));
        let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small, size: extent(&layout), at: (0.0, 0.0), edge: at.is_none().then_some(edge), backdrop, frost, rough: false };
        let scale = self.scale * zoom * k;
        let cache = match staged_as {
            Shown::Preview => &mut self.layers,
            Shown::Guide => &mut self.guide_layers,
            Shown::Torn(at) => &mut self.torn_layers[at],
        };
        // Laid out otherwise than it was drawn last, it turns into the new layout as the panel does, what it turns from
        // where it was on the screen.
        let drawn = match cache.turn.follow(what, &lanes, &layout, zoom, Instant::now(), !crate::ui::motion::reduced() && small.is_none()) {
            Some(t) => cache.turn.draw(frame, &picture, &mut cache.layers, local, scale, t, |old, old_zoom| {
                let was = corner(old, old_zoom);
                ((was.0 - pos.0) / zoom, (was.1 - pos.1) / zoom)
            }),
            None => cache.layers.draw(frame, &picture, local, scale),
        };
        for layer in layers.into_iter().rev() {
            unsafe { frame.dc.PopLayer() };
            drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
        }
        if !whole && desktop {
            stroke_inside(frame, framed, 8.0, self.palette.card_stroke);
        }
        match drawn {
            Ok(drawn) if drawn.grounded => self.gfx.clear_caches(),
            Ok(_) => {}
            // (Not shown, the frame: see `Frame::fail`.)
            Err(error) => frame.fail(error),
        }
        let staged_speed = layout.plot_width(&theme, &lanes).filter(|_| small.is_none()).map(|width| width * self.scale * zoom * k / prefs.chart_seconds as f32);
        cache.turn.keep(lanes);
        staged(staged_speed)
    }

    /// The stage's desktop made a bitmap for a panel's `zoom` (a zoomed panel's units shrink it), where it is not yet.
    fn stage_bitmap(&mut self, frame: &Frame, zoom: f32) {
        let zoom_key = zoom.to_bits();
        if self.stage.bitmap.as_ref().is_none_or(|(key, _)| *key != zoom_key) {
            self.stage.bitmap = self.stage.desktop.as_ref().and_then(|desktop| desktop.bitmap(&frame.dc, zoom).ok()).map(|b| (zoom_key, b));
        }
    }

    /// The stage's desktop at `at`, `k` DIPs to one of its own, clipped to `area` inside its corners rounded by `radius`:
    /// made a bitmap for the panel's `zoom` (a zoomed panel's units shrink it), as it is drawn under it.
    fn stage_picture(&mut self, frame: &Frame, area: Rect, radius: f32, at: (f32, f32), k: f32, zoom: f32) {
        let (sw, sh) = self.stage.size;
        self.stage_bitmap(frame, zoom);
        let bitmap = self.stage.bitmap.as_ref().map(|(_, bitmap)| bitmap);
        desktop_at(frame, bitmap, self.palette.switch_off, area, radius, Rect { x: at.0, y: at.1, w: sw * k, h: sh * k });
    }
}

/// Where a screen drawn whole at `screen` is clipped to and its corners' radius: itself, its corners rounded as the
/// layout's map rounds each screen it draws (the same in DIPs however large it is drawn), so that its desktop, a panel
/// on it and its outline all keep inside them.
fn screen_shown(screen: Rect) -> (Rect, f32) {
    (screen, MAP_RADIUS * 2.0)
}

/// A desktop drawn at `at`, clipped to `area` inside its corners rounded by `radius`: `bitmap`, or where there is none
/// (not read yet, or given up: see `reads`), `none` all over, as the layout's map shows a screen whose desktop it has
/// not.
fn desktop_at(frame: &Frame, bitmap: Option<&ID2D1Bitmap1>, none: Color, area: Rect, radius: f32, at: Rect) {
    let Ok(mask) = (unsafe { frame.gfx.factory.CreateRoundedRectangleGeometry(&rounded(area, radius)) }) else { return };
    let layer = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect(area.x, area.y, area.w, area.h),
        geometricMask: std::mem::ManuallyDrop::new(windows::core::Interface::cast(&mask).ok()),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        ..Default::default()
    };
    unsafe { frame.dc.PushLayer(&layer, None) };
    match bitmap {
        Some(bitmap) => unsafe { frame.dc.DrawBitmap(bitmap, Some(&rect(at.x, at.y, at.w, at.h)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None) },
        None => fill(frame, none, at.x, at.y, at.w, at.h, 0.0),
    }
    unsafe { frame.dc.PopLayer() };
    drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
}

fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect(r.x, r.y, r.w, r.h), radiusX: radius, radiusY: radius }
}

/// (Through the frame's own fill, put on whole pixels as everything Glance draws is: drawn straight, the settings'
/// rails and cards were spread over pixels, softer than the rest, and a slider's knob stood half a pixel off its rail.)
fn fill(frame: &Frame, color: Color, x: f32, y: f32, w: f32, h: f32, radius: f32) {
    Canvas::fill_rounded(frame, color, x, y, w, h, radius.min(w / 2.0).min(h / 2.0));
}

/// The picture `bitmap` filling the box `r`, its corners rounded, as
/// opaque as `opacity`.
fn picture_rounded(frame: &Frame, bitmap: &ID2D1Bitmap1, r: Rect, radius: f32, opacity: f32) {
    let (x, y, w, h) = frame.on_pixels(r.x, r.y, r.w, r.h);
    let r = Rect { x, y, w, h };
    let Ok(mask) = (unsafe { frame.gfx.factory.CreateRoundedRectangleGeometry(&rounded(r, radius)) }) else { return };
    let layer = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect(r.x, r.y, r.w, r.h),
        geometricMask: std::mem::ManuallyDrop::new(windows::core::Interface::cast(&mask).ok()),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity,
        ..Default::default()
    };
    unsafe {
        frame.dc.PushLayer(&layer, None);
        frame.dc.DrawBitmap(bitmap, Some(&rect(r.x, r.y, r.w, r.h)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        frame.dc.PopLayer();
    }
    drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
}

/// A one-DIP border drawn inside the box, as CSS's `border`.
fn stroke_inside(frame: &Frame, r: Rect, radius: f32, color: Color) {
    Canvas::stroke_rounded(frame, crate::ui::canvas::Fill::Solid(color), r.x, r.y, r.w, r.h, radius, 1.0);
}

/// A ring `width` DIPs wide just outside the box, as CSS's `box-shadow: 0 0 0 width`.
fn stroke_outside(frame: &Frame, r: Rect, radius: f32, color: Color, width: f32) {
    Canvas::stroke_rounded(frame, crate::ui::canvas::Fill::Solid(color), r.x - width, r.y - width, r.w + 2.0 * width, r.h + 2.0 * width, radius + width, width);
}

/// A row's card: filled, with a hairline border.
fn card(frame: &Frame, palette: &Palette, x: f32, y: f32, w: f32, h: f32, color: Color) {
    fill(frame, color, x, y, w, h, CARD_RADIUS);
    stroke_inside(frame, Rect { x, y, w, h }, CARD_RADIUS, palette.card_stroke);
}

/// QR code `code`'s dark cells in `square` (its white drawn), a margin of four cells round them.
fn paint_code(frame: &Frame, code: &crate::phone::Code, square: Rect) {
    let cell = square.w / (code.0.len() as f32 + 8.0);
    for (down, row) in code.0.iter().enumerate() {
        // (Each run of dark cells as one piece, and a hair over the row below: no seams between them.)
        let mut across = 0;
        while across < row.len() {
            let run = row[across..].iter().take_while(|dark| **dark).count();
            if run > 0 {
                fill(frame, Color::hex(0x000000, 1.0), square.x + (across as f32 + 4.0) * cell, square.y + (down as f32 + 4.0) * cell, run as f32 * cell, cell + 0.3, 0.0);
            }
            across += run.max(1);
        }
    }
}

/// One line of text centred on `cy`.
#[allow(clippy::too_many_arguments)]
fn text_centred(frame: &Frame, text: &str, font: Font, color: Color, x: f32, cy: f32, width: f32, align: Align) {
    let (ascent, descent) = frame.gfx.baseline(font);
    frame.text(text, font, color, x, cy - (ascent + descent) / 2.0, width, align);
}

/// Choices `widths` wide, line by line: each line as many whole as fit in `room` (the track's 4 DIPs of rim
/// included), one at least.
fn lines_of(widths: &[f32], room: f32) -> Vec<std::ops::Range<usize>> {
    let mut lines = Vec::new();
    let (mut start, mut taken) = (0, 4.0);
    for (at, width) in widths.iter().enumerate() {
        if at > start && taken + width > room {
            lines.push(start..at);
            (start, taken) = (at, 4.0);
        }
        taken += width;
    }
    if start < widths.len() {
        lines.push(start..widths.len());
    }
    lines
}

/// A row's label, and below it, if there is one, its hint, centred together on `cy`.
#[allow(clippy::too_many_arguments)]
/// An item's word with what it shows now, `now` (each address, the speed) after it, in the words of `lang`.
fn now_said(lang: Lang, word: Option<&str>, now: &[String]) -> String {
    let now = match lang {
        Lang::Zh => format!("当前为 {}", now.join("，")),
        Lang::En => format!("Now {}", now.join(", ")),
    };
    match word {
        Some(word) if lang == Lang::Zh => format!("{word}，{now}"),
        Some(word) => format!("{word}. {now}"),
        None => now,
    }
}

fn field_label(frame: &Frame, palette: &Palette, label: &str, hint: Option<&str>, label_font: Font, hint_font: Font, x: f32, cy: f32, width: f32) {
    field_label_in(frame, (palette.text, palette.text2), label, hint, label_font, hint_font, x, cy, width);
}

/// A row's label and hint in the colours given (label, hint), the hint
/// broken into as many lines as `width` makes it (an empty hint is none).
#[allow(clippy::too_many_arguments)]
fn field_label_in(frame: &Frame, colors: (Color, Color), label: &str, hint: Option<&str>, label_font: Font, hint_font: Font, x: f32, cy: f32, width: f32) {
    match hint.filter(|hint| !hint.is_empty()) {
        None => text_centred(frame, label, label_font, colors.0, x, cy, width, Align::Start),
        Some(hint) => {
            // A 20 DIP line, 2 apart, then the hint's lines.
            let width = width.max(40.0);
            let top = cy - (22.0 + frame.gfx.wrapped_height(hint, hint_font, width)) / 2.0;
            text_centred(frame, label, label_font, colors.0, x, top + 10.0, width, Align::Start);
            frame.text_wrapped(hint, hint_font, colors.1, x, top + 22.0, width);
        }
    }
}

/// This computer's name, as Windows has it: what this PC is called where it is named nothing.
fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

/// A day (seconds since 1970) as a device's row says since when it is trusted: "11月14日", "Nov 14".
fn day_said(lang: Lang, at: u64) -> String {
    let day = crate::ui::text::Local::at(at * 1000);
    match lang {
        Lang::Zh => format!("{}月{}日", day.month, day.day),
        Lang::En => day.date(lang).split_once(", ").map_or(String::new(), |(_, date)| date.to_string()),
    }
}

/// The icon of a device of LocalSend's `kind` ("mobile", "desktop", "laptop", "web", "headless", "server").
/// What a device of LocalSend's `kind` is, in a word.
fn kind_word(lang: Lang, kind: Option<&str>) -> &'static str {
    match kind {
        Some("mobile") => pick(lang, "手机", "Phone"),
        Some("desktop" | "laptop") => pick(lang, "电脑", "Computer"),
        Some("web") => pick(lang, "浏览器", "Browser"),
        _ => pick(lang, "设备", "Device"),
    }
}

/// What the card of the phone paired of `id` is known by among the cards that open (as a module's by its id: see
/// `Ui::opened`).
fn phone_card(id: &str) -> String {
    format!("phone:{id}")
}

/// What the card of the calendars' account of `key` is known by among the cards that open (see `phone_card`).
fn account_card(key: &str) -> String {
    format!("account:{key}")
}

/// What the card of the PC paired of `fingerprint` is known by among the cards that open (see `phone_card`).
fn pc_card(fingerprint: &str) -> String {
    format!("pc:{}", fingerprint.to_ascii_uppercase())
}

/// What a paired PC's card says of it, at `now` (ms since 1970): when it was paired, when it last viewed this PC (where
/// it has), and where it was last reached (where it was).
fn pc_said(lang: Lang, pc: &crate::pcs::Paired, now: u64) -> String {
    // (Its day and time: "今天 20:15", "Today 20:15" told after a word as "today 20:15".)
    let when = |at: u64| {
        let said = crate::ui::text::day_time(at * 1000, now, lang);
        match lang {
            Lang::Zh => said,
            Lang::En => ["Today", "Yesterday"].iter().find_map(|day| said.strip_prefix(day).map(|rest| format!("{}{rest}", day.to_lowercase()))).unwrap_or(said),
        }
    };
    let mut said = Vec::new();
    if pc.since > 0 {
        said.push(match lang {
            Lang::Zh => format!("{} 配对", when(pc.since)),
            Lang::En => format!("Paired {}", when(pc.since)),
        });
    }
    if pc.viewed > 0 {
        said.push(match lang {
            Lang::Zh => format!("{} 查看过本机", when(pc.viewed)),
            Lang::En => format!("Viewed this PC {}", when(pc.viewed)),
        });
    }
    if let Some(at) = pc.addresses.first() {
        said.push(at.ip().to_string());
    }
    said.join(" · ")
}

/// Whose a device is, as its page says it: Glance's on a phone or a PC, or LocalSend's.
fn maker(lang: Lang, glance: bool, kind: Option<&str>) -> &'static str {
    match (glance, kind) {
        (true, Some("mobile")) => pick(lang, "Glance 手机", "Glance phone"),
        (true, _) => pick(lang, "Glance 电脑", "Glance PC"),
        (false, _) => "LocalSend",
    }
}

/// A row's label and hint, each on one line, cut short if they do not fit (an empty hint is none).
#[allow(clippy::too_many_arguments)]
fn field_label_line(frame: &Frame, palette: &Palette, label: &str, hint: Option<&str>, label_font: Font, hint_font: Font, x: f32, cy: f32, width: f32) {
    match hint.filter(|hint| !hint.is_empty()) {
        None => text_centred(frame, label, label_font, palette.text, x, cy, width, Align::Start),
        Some(hint) => {
            // A 20 DIP line, 2 apart, then a 16 DIP one.
            let top = cy - 19.0;
            text_centred(frame, label, label_font, palette.text, x, top + 10.0, width, Align::Start);
            text_centred(frame, hint, hint_font, palette.text2, x, top + 22.0 + 8.0, width, Align::Start);
        }
    }
}

/// A miniature of each skin, drawn the same whichever is active.
fn skin_miniature(frame: &Frame, skin: Skin, r: Rect) {
    let dc = &frame.dc;
    let inner = (r.x + 10.0, r.w - 20.0);
    let cy = r.y + r.h / 2.0;
    match skin {
        Skin::Paper => {
            fill(frame, Color::hex(0xEEF2EC, 1.0), r.x, r.y, r.w, r.h, 6.0);
            // Three ruled lines, the middle one in the signal colour.
            for (i, color) in [0x16221E, 0xD23F1C, 0x16221E].into_iter().enumerate() {
                let y = cy + (i as f32 - 1.0) * 13.5;
                fill(frame, Color::hex(color, 1.0), inner.0, y - 0.75, inner.1, 1.5, 0.0);
            }
        }
        Skin::Glass => {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: Color::hex(0x7AA7FF, 1.0).d2d() },
                D2D1_GRADIENT_STOP { position: 0.55, color: Color::hex(0xC79BFF, 1.0).d2d() },
                D2D1_GRADIENT_STOP { position: 1.0, color: Color::hex(0xFFB38A, 1.0).d2d() },
            ];
            let span = (r.w + r.h) * std::f32::consts::FRAC_1_SQRT_2 / 2.0 * std::f32::consts::FRAC_1_SQRT_2;
            let (cx, my) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            unsafe {
                if let Ok(stops) = ID2D1RenderTarget::CreateGradientStopCollection(dc, &stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                    let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 { X: cx - span, Y: my - span },
                        endPoint: Vector2 { X: cx + span, Y: my + span },
                    };
                    if let Ok(brush) = dc.CreateLinearGradientBrush(&line, None, &stops) {
                        let (x, y, w, h) = frame.on_pixels(r.x, r.y, r.w, r.h);
                        dc.FillRoundedRectangle(&rounded(Rect { x, y, w, h }, 6.0), &brush);
                    }
                }
            }
            for i in 0..3 {
                let y = cy - 19.0 + i as f32 * 14.0;
                let pill = Rect { x: inner.0, y, w: inner.1, h: 10.0 };
                fill(frame, Color::hex(0xFFFFFF, 0.35), pill.x, pill.y, pill.w, pill.h, 5.0);
                stroke_inside(frame, pill, 5.0, Color::hex(0xFFFFFF, 0.4));
                fill(frame, Color::hex(0xFFFFFF, 0.9), pill.x + 4.0, pill.y, pill.w - 8.0, 1.0, 0.0);
            }
        }
        Skin::Fluent => {
            fill(frame, Color::hex(0xECEEF2, 1.0), r.x, r.y, r.w, r.h, 6.0);
            for i in 0..3 {
                let y = cy - 8.5 + i as f32 * 7.0;
                let (w, color) = if i == 0 { (inner.1 * 0.6, theme::accent(false)) } else { (inner.1, Color::hex(0xC8CCD2, 1.0)) };
                fill(frame, color, inner.0, y, w, 3.0, 1.5);
            }
        }
    }
}

/// Pictures of every page (and each of the monitor's tabs) at the least, the usual and a wide size of the window,
/// drawn off screen (the window made, not shown), to see that nothing reaches past what holds it. Into
/// `target/settings`: `cargo test --release --lib --features studio draws_every_page -- --ignored`.
#[cfg(all(test, feature = "studio"))]
mod pictures {
    use super::*;

    impl Ui {
        /// Page `page` turned to and shown as it is once it has come in (see `PageSwap`), the pages' list marking it as
        /// it does once its mark has gone to it, for its pictures.
        fn turned_to(&mut self, page: Page) {
            self.turn_to(page);
            self.page_swap = None;
            self.motion.retain(|key, _| !key.starts_with("nav:"));
        }
    }

    /// Nearby transfer as if its helper were there and said it so (`on`, or off): this PC named as its computer is, a
    /// paired phone's device trusted and a computer trusted since 10 November; devices found nearby.
    fn pretend_nearby(ui: &mut Ui, on: bool) {
        if let Some(reading) = ui.reading_switches.take() {
            let _ = reading.join();
        }
        ui.remote_there = true;
        ui.nearby_on = on;
        ui.remote = true;
        let trusted = |fingerprint: &str, alias: &str, kind: &str, since: u64, phone: Option<&str>, glance: bool| crate::phone::Trusted { fingerprint: fingerprint.into(), alias: alias.into(), kind: Some(kind.into()), since, phone: phone.map(str::to_string), glance };
        ui.nearby = Some(crate::phone::Nearby {
            name: "DESKTOP-7Q2K8LM".into(),
            trusted: vec![
                trusted("AA", "Galaxy Z Fold6", "mobile", 1_762_300_000, Some("p1"), true),
                trusted("BB", "MacBook Air", "desktop", 1_762_732_800, None, false),
                trusted("CC", "书房电脑", "desktop", 1_763_078_400, None, true),
            ],
            others_refused: false,
            added: Vec::new(),
            paired: Vec::new(),
        });
        // The phones paired: one with the app, one by its browser that only sees how this PC is (the first opened).
        let phone = |id: &str, name: &str, control: bool, web: bool| crate::phone::Phone { id: id.into(), name: name.into(), control, files: !web, web };
        ui.phones = vec![phone("p1", "Galaxy Z Fold6", true, false), phone("p2", "iPhone", false, true)];
        ui.phones_written = crate::phone::phones_written();
        ui.phones_at = Instant::now();
        ui.set_open(&phone_card("p1"), true, true);
        // A pairing offered a minute and a half ago (its code made up: a QR code's finders, and cells at random).
        let cells = (0..25)
            .map(|down: usize| {
                (0..25)
                    .map(|across: usize| {
                        let finder = [(0, 0), (0, 18), (18, 0)].into_iter().find(|(top, left)| (*top..top + 7).contains(&down) && (*left..left + 7).contains(&across));
                        match finder {
                            Some((top, left)) => {
                                let (d, a) = (down - top, across - left);
                                d == 0 || d == 6 || a == 0 || a == 6 || ((2..5).contains(&d) && (2..5).contains(&a))
                            }
                            None => (down * 31 + across * 17 + down * across * 7) % 5 < 2,
                        }
                    })
                    .collect()
            })
            .collect();
        ui.offer = Some((crate::phone::Offer { id: "made up".into(), code: crate::phone::Code(cells), v6: false, either: true }, Instant::now() - Duration::from_secs(98)));
        ui.pair_either = true;
        // Found nearby: two trusted already (not listed among those found), and two not.
        let found = |fingerprint: &str, alias: &str, model: &str, kind: &str, glance: bool| crate::nearby::Device { fingerprint: fingerprint.into(), alias: alias.into(), model: Some(model.into()), kind: Some(kind.into()), glance, pairs: false };
        crate::nearby::pretend_devices(vec![
            found("BB", "MacBook Air", "macOS", "desktop", false),
            found("AA", "Galaxy Z Fold6", "Samsung", "mobile", true),
            found("DD", "Xiaomi 14", "Xiaomi", "mobile", true),
            found("EE", "iPad", "iPadOS", "mobile", false),
        ]);
    }

    /// The calendar's page with a calendar subscribed to and two accounts, Google's open on its calendars (each by its
    /// colour, its own said), Outlook's closed with a red dot on its mark for a calendar of it not read. In both themes
    /// and languages.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_calendar_accounts() {
        use crate::calendar::store::{self, Calendar, Kind, State, LOCAL};
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let _window = Made(make(gfx.clone(), None, None).unwrap());
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        let calendar = |key: &str, name: &str, colour: u32, kind: Kind| Calendar { key: key.into(), name: name.into(), colour, kind, writable: true, shown: true, records: Default::default(), zones: Default::default(), state: State::Ready, primary: false, holidays_of: None };
        store::pretend(vec![
            calendar(LOCAL, "本机", 0x8A8F98, Kind::Local),
            calendar("timetable", "课表", 0x7CB342, Kind::Subscription),
            Calendar { primary: true, ..calendar("acc-a:01", "lin.wei@gmail.com", 0x039BE5, Kind::Google) },
            calendar("acc-a:02", "美国节假日", 0x0B8043, Kind::Google),
            calendar("acc-a:03", "家庭", 0xF4511E, Kind::Google),
            Calendar { primary: true, ..calendar("acc-b:01", "日历", 0x3F51B5, Kind::Outlook) },
            Calendar { state: State::Problem("无法读取".into()), ..calendar("acc-b:02", "生日", 0x8E24AA, Kind::Outlook) },
        ]);
        crate::calendar::account::pretend_standing(vec![("acc-a".into(), Ok(())), ("acc-b".into(), Ok(()))]);
        // (As it is, then with the rows of a CalDAV server and of a calendar's address opened from the menu.)
        for (opened, lang, dark) in ["", "dav", "address"].into_iter().flat_map(|opened| [Lang::Zh, Lang::En].into_iter().flat_map(move |lang| [false, true].map(|dark| (opened, lang, dark)))) {
            {
                with_ui(|ui| {
                    use crate::calendar::oauth::Provider;
                    let account = |key: &str, provider: Provider, email: &str, open: bool| crate::settings::CalendarAccount { key: key.into(), provider, email: email.into(), who: key.into(), open: Some(open) };
                    ui.settings.calendar_accounts = vec![account("acc-a", Provider::Google, "lin.wei@gmail.com", true), account("acc-b", Provider::Microsoft, "lin.wei@outlook.com", false)];
                    ui.settings.calendar_subscriptions = vec![crate::settings::CalendarSubscription { key: "timetable".into(), name: "课表".into(), colour: 0x7CB342, site: "calendar.example.edu".into() }];
                    ui.settings.calendars_hidden = vec!["acc-a:03".into()];
                    ui.lang = lang;
                    ui.palette = Palette::new(dark);
                    ui.turned_to(Page::Workbench);
                    ui.turned_to(Page::Calendar);
                    (ui.dav.open, ui.subscribing.open) = (opened == "dav", opened == "address");
                    // (Scrolled down to them.)
                    let down = if opened.is_empty() { 0.0 } else { 600.0 };
                    (ui.scroll, ui.scroll_target) = (down, down);
                });
                for _ in 0..6 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(60));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx.draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
                let theme = if dark { "dark" } else { "light" };
                let opened = if opened.is_empty() { String::new() } else { format!("-{opened}") };
                crate::studio::save_png(&out.join(format!("calendar-accounts{opened}-{}-{theme}.png", if lang == Lang::Zh { "zh" } else { "en" })), size.0, size.1, &pixels).unwrap();
            }
        }
        crate::calendar::account::pretend_standing(Vec::new());
        store::pretend(Vec::new());
    }

    /// Adding a device by its address, drawn as it goes: the address card (three networks' addresses, the IPv6 one
    /// first), the box written in, tried, failing and finding the device listed already, a card added opening and
    /// ringing, a device added not answering; and the devices' page's group of those added. In both themes.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_adding_by_address() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let window = Made(make(gfx.clone(), None, None).unwrap());
        let hwnd = window.0;
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        unsafe {
            let _ = SetWindowPos(hwnd, None, 0, 0, (SIZE.0 * scale) as i32, (SIZE.1 * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let me = |network: &str, address: &str| crate::nearby::MyAddress { network: network.into(), address: address.parse().unwrap() };
        let added = |fingerprint: &str, alias: &str, at: &str| crate::phone::Added { fingerprint: fingerprint.into(), alias: alias.into(), model: Some("Windows".into()), kind: Some("desktop".into()), glance: true, addresses: vec![at.parse().unwrap()], since: 1_764_200_000 };
        let kept = vec![added("FF", "实验室电脑", "[2001:da8:215:4a07::1c]:53320"), added("GG", "图书馆电脑", "10.21.160.8:53320")];
        for dark in [false, true] {
            for (name, page, case) in [
                ("address-card", Page::Nearby, ""),
                ("address-narrow", Page::Nearby, "narrow"),
                ("address-narrow-en", Page::Nearby, "narrow-en"),
                ("address-writing", Page::Nearby, "writing"),
                ("address-trying", Page::Nearby, "trying"),
                ("address-unreachable", Page::Nearby, "unreachable"),
                ("address-listed", Page::Nearby, "listed"),
                ("address-added", Page::Nearby, "added"),
                ("address-devices", Page::Devices, ""),
                // (The pairing code at the least size, its page's address chosen beside the iPhone's step, in English.)
                ("pairing-narrow-en", Page::Devices, "narrow-en"),
            ] {
                // (At the least the window is sized to, too: an address the longest IPv6 one is, written whole.)
                let (w, h) = if case.starts_with("narrow") { MIN_SIZE } else { SIZE };
                unsafe {
                    let _ = SetWindowPos(hwnd, None, 0, 0, (w * scale) as i32, (h * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                with_ui(|ui| {
                    ui.turned_to(page);
                    pretend_nearby(ui, true);
                    ui.palette = Palette::new(dark);
                    if let Some(nearby) = ui.nearby.as_mut() {
                        nearby.added = kept.clone();
                    }
                    crate::nearby::pretend_addresses(Some(crate::nearby::Me { port: 53320, addresses: vec![me("以太网", "2408:8207:2461:9e30:8e06:5faa:54d2:b4c7"), me("以太网", "10.21.134.57"), me("WLAN", "172.20.8.31")] }), kept.clone());
                    // (The first added found nearby, the second not answering.)
                    let found = |fingerprint: &str, alias: &str, model: &str, kind: &str, glance: bool| crate::nearby::Device { fingerprint: fingerprint.into(), alias: alias.into(), model: Some(model.into()), kind: Some(kind.into()), glance, pairs: false };
                    crate::nearby::pretend_devices(vec![found("AA", "Galaxy Z Fold6", "Samsung", "mobile", true), found("DD", "Xiaomi 14", "Xiaomi", "mobile", true), found("FF", "实验室电脑", "Windows", "desktop", true)]);
                    ui.lang = if case == "narrow-en" { Lang::En } else { Lang::Zh };
                    if !case.is_empty() && !case.starts_with("narrow") {
                        let written = if case == "unreachable" { "10.21.140.12" } else { "2001:da8:215:4a07::1c" };
                        send::pretend_adding(ui, written, case, "FF");
                    }
                });
                // (Drawn a while: the box opened; a card added part open and ringing.)
                let frames = if case == "added" { 2 } else { 6 };
                for _ in 0..frames {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(60));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx.draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
                let theme = if dark { "dark" } else { "light" };
                crate::studio::save_png(&out.join(format!("{name}-{theme}.png")), size.0, size.1, &pixels).unwrap();
                with_ui(|ui| {
                    ui.close_adder();
                    ui.send = send::Pane::default();
                });
            }
        }
    }

    /// PCs paired, drawn: the devices' page with a PC paired (its card open: its switches, when it was paired and viewed
    /// this PC, where it was reached), a Glance PC trusted before pairing was there and one found nearby, each with
    /// Pair; and the pairing dialog over it as the pairing goes (connecting, the digits, waiting for the other PC,
    /// declined, the other PC busy, failed), in English too. In both themes.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_pairing_pcs() {
        use crate::pcs::Pairing;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let window = Made(make(gfx.clone(), None, None).unwrap());
        let hwnd = window.0;
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        // (Paired yesterday evening, viewed this PC an hour ago: as said at the time it is drawn.)
        let now = crate::station::now_ms() / 1000;
        let paired = crate::pcs::Paired { fingerprint: "KK".into(), alias: "WORKSTATION".into(), since: now - 20 * 3600, viewed: now - 3600, addresses: vec!["10.0.0.144:53320".parse().unwrap()], ..Default::default() };
        let found = |fingerprint: &str, alias: &str, model: &str, kind: &str, glance: bool, pairs: bool| crate::nearby::Device { fingerprint: fingerprint.into(), alias: alias.into(), model: Some(model.into()), kind: Some(kind.into()), glance, pairs };
        let dialog = |state: Pairing, code: bool, confirmed: bool| PairDialog { job: 1, fingerprint: "LL".into(), alias: "LAB-PC".into(), state, code: code.then(|| "482913".to_string()), confirmed };
        let code = || Pairing::Code { code: "482913".into() };
        for dark in [false, true] {
            for (name, lang, pairing) in [
                ("pcs-devices", Lang::Zh, None),
                ("pcs-devices-en", Lang::En, None),
                ("pair-reaching", Lang::Zh, Some(dialog(Pairing::Reaching, false, false))),
                ("pair-code", Lang::Zh, Some(dialog(code(), true, false))),
                ("pair-code-en", Lang::En, Some(dialog(code(), true, false))),
                ("pair-waiting", Lang::Zh, Some(dialog(Pairing::Waiting, true, true))),
                ("pair-declined", Lang::Zh, Some(dialog(Pairing::Declined, true, true))),
                ("pair-busy", Lang::Zh, Some(dialog(Pairing::Busy, false, false))),
                ("pair-failed-en", Lang::En, Some(dialog(Pairing::Failed { why: "timed out".into() }, true, false))),
            ] {
                unsafe {
                    let _ = SetWindowPos(hwnd, None, 0, 0, (SIZE.0 * scale) as i32, (SIZE.1 * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                with_ui(|ui| {
                    ui.turned_to(Page::Devices);
                    pretend_nearby(ui, true);
                    ui.palette = Palette::new(dark);
                    ui.dark = dark;
                    ui.lang = lang;
                    if let Some(nearby) = ui.nearby.as_mut() {
                        nearby.paired = vec![paired.clone()];
                    }
                    ui.set_open(&phone_card("p1"), false, true);
                    ui.set_open(&pc_card("KK"), true, true);
                    // (书房电脑, trusted, can be paired now; LAB-PC is found nearby.)
                    // (Set as the window takes them while it shows: it is not shown here.)
                    ui.found = vec![found("LL", "LAB-PC", "Windows", "desktop", true, true), found("EE", "iPad", "iPadOS", "mobile", false, false)];
                    ui.pairable = vec!["CC".into(), "LL".into()];
                    // (In English, scrolled down to those trusted and found.)
                    let down = if name == "pcs-devices-en" { 480.0 } else { 0.0 };
                    (ui.scroll, ui.scroll_target) = (down, down);
                    ui.pairing = pairing;
                });
                for _ in 0..6 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(60));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx.draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
                let theme = if dark { "dark" } else { "light" };
                crate::studio::save_png(&out.join(format!("{name}-{theme}.png")), size.0, size.1, &pixels).unwrap();
                with_ui(|ui| ui.pairing = None);
            }
        }
    }

    #[test]
    #[ignore = "makes a settings window on this PC's graphics card"]
    fn previews_the_ai_component_as_its_edges_open_it() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0;
        let history = (0..10).map(|i| crate::studio::made_up(&info, now_ms - (10 - i) as f64 * 1000.0, i as u64, 0.4, None)).collect();
        crate::pictured(info, history);
        let gfx = gfx::held().unwrap();
        let _window = Made(make(gfx.clone(), None, None).unwrap());
        let area = Rect { x: 0.0, y: 0.0, w: 700.0, h: 900.0 };
        // The panel the preview shows, as large as the AI page shows it with the form `form` chosen, and the dock's
        // size as designed for the sources it docks there.
        let staged = |form: crate::settings::AiForm| {
            let mut drawn = None;
            gfx.draw_offscreen((700, 900), 1.0, |frame| {
                drawn = with_ui(|ui| {
                    ui.turned_to(Page::Ai);
                    ui.settings.ai_form = form;
                    let prefs = ui.prefs.clone().holding(Part::Ai);
                    let edge = ui.preview_edge();
                    let dock = view::ai::dock_size(edge == Edge::Top, view::ai::docked(&prefs).len(), view::ai::shows_today(&prefs));
                    let panel = ui.stage_panel(frame, area, Some((edge, &prefs, Part::Ai)), Staging { draw: false, ..Staging::default() }).panel.unwrap();
                    (panel, dock)
                });
            })
            .unwrap();
            drawn.unwrap()
        };
        let (card, _) = staged(crate::settings::AiForm::Card);
        let (dock, designed) = staged(crate::settings::AiForm::Dock);
        // (Its window gone first: a test ended with it still up does not end.)
        assert!(designed.0 > 0.0 && designed.1 > 0.0);
        // Its dock, shaped as the dock is (however large the preview draws it), not its card.
        assert!((dock.w / dock.h - designed.0 / designed.1).abs() < 0.01, "dock {:?} designed {designed:?}", (dock.w, dock.h));
        assert!((card.w / card.h - designed.0 / designed.1).abs() > 0.1, "card {:?}", (card.w, card.h));
    }

    /// The disk organizer turned to a drive on no disk of this PC's (one mounted by a program of its own, one on the
    /// network) not read, and one being read, and one not answering as it is: in both languages and both themes.
    /// The calendar's page coming in from the workbench's, at a quarter, half and three quarters of its time:
    /// `target/settings/turn-<share>.png`.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_a_page_coming_in() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let _gone = Made(hwnd);
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        with_ui(|ui| ui.turn_to(Page::Workbench));
        for share in [25u64, 50, 75] {
            let at = with_ui(|ui| {
                ui.page = Page::Workbench;
                ui.page_swap = None;
                ui.turn_to(Page::Calendar);
                Instant::now() + (crate::ui::motion::SWAP_OUT + crate::ui::motion::SWAP_IN) * share as u32 / 100
            })
            .unwrap();
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let pixels = gfx
                .draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, at)
                    });
                })
                .unwrap();
            crate::studio::save_png(&out.join(format!("turn-{share}.png")), size.0, size.1, &pixels).unwrap();
        }
    }

/// A made-up day of readings, `at` its last second: a PC busy in the evening, its CPU held back by its heat and its
    /// card by its power before it stopped three minutes past five hours ago (and a minute after, it was back), and a
    /// start Windows logged for it with three hardware errors of the processor before it.
    /// The busiest programs of each five seconds of a made-up day before `at`, a game running hot in the ten minutes
    /// before the stop at `stop`.
    fn made_up_programs(at: u32, stop: u32) -> Vec<crate::busiest::Moment> {
        use crate::busiest::{Moment, Program, PERIOD};
        let names = [("Cyberpunk2077.exe", 38.0, 9.1e9, 2e6, Some(97.0)), ("chrome.exe", 6.0, 2.4e9, 4e5, Some(3.0)), ("Code.exe", 3.0, 1.3e9, 1e5, None), ("MsMpEng.exe", 2.0, 3.1e8, 6e6, None), ("dwm.exe", 1.5, 1.9e8, 0.0, Some(8.0)), ("OneDrive.exe", 0.8, 1.6e8, 2.5e6, None), ("Discord.exe", 0.9, 4.2e8, 3e4, Some(1.0)), ("glance.exe", 0.6, 1.1e8, 2e4, Some(0.5)), ("explorer.exe", 0.4, 2.2e8, 1e4, None), ("steam.exe", 0.3, 3.3e8, 5e4, None)];
        let day = at + 1 - crate::history::SECONDS;
        (day / PERIOD * PERIOD + PERIOD..=at - PERIOD)
            .step_by(PERIOD as usize)
            .map(|moment| {
                let gaming = moment + 600 >= stop && moment < stop;
                let wave = ((moment as f32 / 37.0).sin() + 1.0) / 2.0;
                let programs = names
                    .iter()
                    .filter(|(name, ..)| gaming || !name.starts_with("Cyberpunk"))
                    .map(|(name, cpu, mem, io, gpu)| Program { name: name.to_string(), cpu: cpu * (0.6 + 0.8 * wave), mem: *mem, io: io * wave, gpu: *gpu })
                    .collect();
                Moment { at: moment, programs: crate::busiest::busiest(programs) }
            })
            .collect()
    }

    fn made_up_day(at: u32) -> (Vec<crate::history::Second>, Vec<crate::history::Restart>, Vec<crate::history::HardwareError>) {
        use crate::history::{Field, HardwareError, Limit, Part, Restart, Second, FIELDS};
        let stop = at - 5 * 3600 + 180;
        let back = stop + 150;
        let mut seed = 7u32;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 1000) as f32 / 1000.0
        };
        let mut seconds = Vec::new();
        for second in at + 1 - crate::history::SECONDS..=at {
            if second > stop && second < back {
                continue;
            }
            let hours = ((second % 86_400) as f32 / 3600.0 + 8.0) % 24.0;
            let busy = if second > stop - 3000 && second <= stop {
                0.85 + 0.15 * (second - (stop - 3000)) as f32 / 3000.0
            } else if second >= back {
                0.08
            } else if (20.0..23.0).contains(&hours) {
                0.6
            } else if (9.0..12.0).contains(&hours) {
                0.35
            } else {
                0.07
            };
            let heat = if second <= stop && second + 600 > stop { (600 - (stop - second)) as f32 / 100.0 } else { 0.0 };
            let mut values = [None; FIELDS];
            let mut put = |field: Field, value: f32| values[field as usize] = Some(value);
            let cpu_temp = 34.0 + 54.0 * busy + heat + noise() * 2.5;
            let gpu_power = 14.0 + 296.0 * busy + noise() * 18.0;
            put(Field::CpuTemp, cpu_temp);
            put(Field::CpuPower, 22.0 + 200.0 * busy + noise() * 14.0);
            put(Field::CpuGhz, 3.2 + 2.2 * busy + noise() * 0.2 - if cpu_temp >= 95.0 { 0.5 } else { 0.0 });
            put(Field::CpuLoad, 3.0 + 86.0 * busy + noise() * 6.0);
            put(Field::GpuTemp, 33.0 + 46.0 * busy + heat * 0.5 + noise() * 2.0);
            put(Field::GpuHotSpot, 43.0 + 56.0 * busy + heat * 0.5 + noise() * 2.0);
            put(Field::GpuMemoryTemp, 40.0 + 40.0 * busy + noise() * 2.0);
            put(Field::GpuPower, gpu_power);
            put(Field::GpuMhz, 210.0 + 2550.0 * busy + noise() * 60.0);
            put(Field::GpuLoad, 2.0 + 96.0 * busy);
            put(Field::GpuFan, 900.0 * busy + 600.0);
            put(Field::CpuFan, 540.0 + 1500.0 * busy + noise() * 40.0);
            put(Field::MemoryLoad, 40.0 + 30.0 * busy);
            put(Field::BoardTemp, 30.0 + 20.0 * busy);
            put(Field::DriveTemp, 36.0 + 8.0 * busy);
            let cpu_limit = Some(if cpu_temp >= 95.0 { Limit::Thermal } else { Limit::Free });
            let gpu_limit = Some(if gpu_power >= 300.0 { Limit::Power } else { Limit::Free });
            seconds.push(Second { at: second, interval_ms: 1000, cpu_limit, gpu_limit, values });
        }
        let restarts = vec![Restart { logged: (back as u64 - 40) * 1000, bug_check: None }];
        let errors = (1..=3).map(|n| HardwareError { logged: (stop as u64 - 200 * n) * 1000, part: Part::Processor, fatal: false }).collect();
        (seconds, restarts, errors)
    }

    /// The history's page with a made-up day: light and dark, in Chinese and in English; the ten minutes before the
    /// stop, and a minute of them zoomed to, the pointer over the charts: `target/settings/history-*.png`.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_history() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let _gone = Made(hwnd);
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
        let (seconds, restarts, errors) = made_up_day(at);
        let stop = seconds.iter().rev().find(|second| second.at < (restarts[0].logged / 1000) as u32).unwrap().at;
        let (w, h) = SIZE;
        unsafe {
            let _ = SetWindowPos(hwnd, None, 0, 0, (w * scale) as i32, (h * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        for (lang, dark, looking, skin) in [
            (Lang::Zh, false, "before", "glass"),
            (Lang::Zh, true, "before", "glass"),
            (Lang::En, false, "before", "glass"),
            (Lang::Zh, false, "zoomed", "glass"),
            (Lang::Zh, false, "day", "glass"),
            (Lang::Zh, false, "programs", "glass"),
            (Lang::En, true, "programs", "glass"),
            (Lang::Zh, false, "before", "paper"),
            (Lang::Zh, false, "panes", "glass"),
            (Lang::Zh, true, "panes", "glass"),
        ] {
            with_ui(|ui| {
                ui.lang = lang;
                ui.dark = dark;
                ui.palette = Palette::new(dark);
                ui.settings.history = true;
                ui.settings.skin = skin.into();
                ui.turn_to(Page::History);
                ui.page = Page::History;
                let history = ui.history.as_mut().unwrap();
                history.restyle(dark, lang);
                history.pretend(seconds.clone(), restarts.clone(), errors.clone(), at);
                history.pretend_programs(made_up_programs(at, stop), Some(stop - 100));
                match looking {
                    "zoomed" => history.pretend_looking(Some((stop - 50, stop + 10)), Some((900.0, 560.0))),
                    "day" => history.pretend_looking(Some((at + 1 - crate::history::SECONDS, at + 1)), Some((700.0, 600.0))),
                    "programs" => history.pretend_scrolled(true),
                    // (Lines of each group, each group's on its own chart, the pointer over the graphics card's.)
                    "panes" => {
                        use crate::history::Field;
                        history.pretend_chosen(&[Field::CpuTemp, Field::CpuPower, Field::CpuLoad, Field::GpuTemp, Field::GpuHotSpot, Field::GpuPower, Field::MemoryLoad, Field::NetDown]);
                        history.pretend_scrolled(false);
                        history.pretend_looking(None, Some((1000.0, 470.0)));
                    }
                    _ => {}
                }
            });
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let paint = |frame: &Frame| {
                with_ui(|ui| {
                    fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                    ui.paint(frame, Instant::now() + Duration::from_secs(5))
                });
            };
            // (Drawn twice: the pointer's targets are as the first drew them.)
            gfx.draw_offscreen(size, scale, paint).unwrap();
            let pixels = gfx.draw_offscreen(size, scale, paint).unwrap();
            let theme = if dark { "dark" } else { "light" };
            crate::studio::save_png(&out.join(format!("history-{looking}-{}-{theme}-{skin}.png", lang.pick("zh", "en"))), size.0, size.1, &pixels).unwrap();
        }
    }

    /// The history's page showing a paired PC's (made up as the day of `draws_the_history`): as it answered, its
    /// picker's menu open, and each reason it may not show (not answering, not allowing this PC, an older Glance,
    /// recording off with nothing kept): `target/settings/history-pc-*.png`.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_another_pcs_history() {
        use crate::pcs::disk::Unread;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let _gone = Made(hwnd);
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
        let (seconds, restarts, errors) = made_up_day(at);
        let (w, h) = SIZE;
        unsafe {
            let _ = SetWindowPos(hwnd, None, 0, 0, (w * scale) as i32, (h * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        for (shot, lang, dark, answer, menu) in [
            ("read", Lang::Zh, false, Ok(true), false),
            ("read", Lang::En, true, Ok(true), false),
            ("menu", Lang::Zh, false, Ok(true), true),
            ("lost", Lang::Zh, false, Err(Unread::NotReached), false),
            ("refused", Lang::Zh, false, Err(Unread::Refused), false),
            ("old", Lang::Zh, false, Err(Unread::Old), false),
            ("off", Lang::Zh, false, Ok(false), false),
            ("lost", Lang::En, true, Err(Unread::NotReached), false),
        ] {
            with_ui(|ui| {
                ui.lang = lang;
                ui.dark = dark;
                ui.palette = Palette::new(dark);
                ui.settings.history = true;
                ui.settings.skin = "glass".into();
                ui.turn_to(Page::History);
                ui.page = Page::History;
                let history = ui.history.as_mut().unwrap();
                history.restyle(dark, lang);
                history.pretend(seconds.clone(), restarts.clone(), errors.clone(), at);
                history.pretend_remote("WEIYI-270KP", answer, menu, at);
            });
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let paint = |frame: &Frame| {
                with_ui(|ui| {
                    fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                    ui.paint(frame, Instant::now() + Duration::from_secs(5))
                });
            };
            gfx.draw_offscreen(size, scale, paint).unwrap();
            let pixels = gfx.draw_offscreen(size, scale, paint).unwrap();
            let theme = if dark { "dark" } else { "light" };
            crate::studio::save_png(&out.join(format!("history-pc-{shot}-{}-{theme}.png", lang.pick("zh", "en"))), size.0, size.1, &pixels).unwrap();
        }
    }

    /// Pictures of the history's page for a post about it, into `target/studio/xhs-history`: the made-up day of
    /// `draws_the_history`, its stop a blue screen (0x124, a fatal processor error among those logged), the window 1180
    /// by 760 DIPs pictured at three times its size, light and dark, named `<theme>-<shot>.png`: `stop` (the page's
    /// top, the ten minutes before the stop shown with the CPU's and the card's lines), `pointer` (the pointer over the
    /// card's chart), `programs` (a second clicked, the page scrolled to its busiest programs) and `day` (the whole day).
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn history_post() {
        use crate::history::Field;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let _gone = Made(hwnd);
        let out = std::path::PathBuf::from(format!("{}/target/studio/xhs-history", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
        let (seconds, mut restarts, mut errors) = made_up_day(at);
        restarts[0].bug_check = Some(0x124);
        errors[0].fatal = true;
        let stop = seconds.iter().rev().find(|second| second.at < (restarts[0].logged / 1000) as u32).unwrap().at;
        let (w, h) = (1180.0, 760.0);
        let on_screen = with_ui(|ui| ui.scale).unwrap();
        unsafe {
            let _ = SetWindowPos(hwnd, None, 0, 0, (w * on_screen) as i32, (h * on_screen) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let scale = 3.0;
        for dark in [false, true] {
            for shot in ["stop", "pointer", "programs", "day"] {
                with_ui(|ui| {
                    ui.lang = Lang::Zh;
                    ui.dark = dark;
                    ui.palette = Palette::new(dark);
                    ui.settings.history = true;
                    ui.settings.skin = "glass".into();
                    ui.turn_to(Page::History);
                    ui.page = Page::History;
                    let history = ui.history.as_mut().unwrap();
                    history.restyle(dark, Lang::Zh);
                    history.pretend(seconds.clone(), restarts.clone(), errors.clone(), at);
                    history.pretend_programs(made_up_programs(at, stop), (shot == "programs").then_some(stop - 100));
                    history.pretend_chosen(&[Field::CpuTemp, Field::CpuPower, Field::GpuTemp, Field::GpuPower]);
                    history.pretend_scrolled(shot == "programs");
                    match shot {
                        "pointer" => history.pretend_looking(None, Some((860.0, 470.0))),
                        "day" => history.pretend_looking(Some((at + 1 - crate::history::SECONDS, at + 1)), None),
                        _ => history.pretend_looking(None, None),
                    }
                });
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let paint = |frame: &Frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now() + Duration::from_secs(5))
                    });
                };
                // (Drawn twice: the pointer's targets are as the first drew them.)
                gfx.draw_offscreen(size, scale, paint).unwrap();
                let pixels = gfx.draw_offscreen(size, scale, paint).unwrap();
                crate::studio::save_png(&out.join(format!("{}-{shot}.png", if dark { "dark" } else { "light" })), size.0, size.1, &pixels).unwrap();
            }
        }
    }

    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_drives_not_read() {
        use crate::disk::act::{Drive, Read};
        use crate::drives::Backing;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let _gone = Made(hwnd);
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        let drive = |root: &str, label: &str, backing: Backing, read: Read| Drive { root: root.into(), label: label.into(), total: if read == Read::Not { 0 } else { 1 << 40 }, free: if read == Read::Not { 0 } else { 640 << 30 }, backing, read };
        let cases = [
            ("unknown", Backing::Unknown, Read::Not, false),
            ("network", Backing::Network, Read::Not, false),
            ("reading", Backing::Unknown, Read::Reading { found: 48_213, stalled: false }, true),
            ("stalled", Backing::Unknown, Read::Reading { found: 48_213, stalled: true }, true),
        ];
        for (w, h) in [MIN_SIZE, SIZE] {
            unsafe {
                let _ = SetWindowPos(hwnd, None, 0, 0, (w * scale) as i32, (h * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            for (lang, dark) in [(Lang::Zh, false), (Lang::Zh, true), (Lang::En, false)] {
                for (name, backing, read, listing) in cases {
                    with_ui(|ui| {
                        ui.lang = lang;
                        ui.dark = dark;
                        ui.palette = Palette::new(dark);
                        ui.turned_to(Page::Disk);
                        let drives = vec![
                            drive("C:\\", "Windows", Backing::Disk, Read::Whole),
                            drive("D:\\", if backing == Backing::Network { "lab-share" } else { "ECNU09" }, backing, read),
                            drive("E:\\", "Data", Backing::Disk, Read::Whole),
                        ];
                        if let Some(disk) = ui.disk.as_mut() {
                            disk.restyle(dark, lang);
                            disk.pretend(drives, "D:\\", listing);
                        }
                    });
                    for _ in 0..8 {
                        with_ui(|ui| ui.draw(Instant::now()));
                        std::thread::sleep(Duration::from_millis(60));
                    }
                    let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                    let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                    let pixels = gfx
                        .draw_offscreen(size, scale, |frame| {
                            with_ui(|ui| {
                                fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                                ui.paint(frame, Instant::now())
                            });
                        })
                        .unwrap();
                    let theme = if dark { "dark" } else { "light" };
                    let lang = if lang == Lang::Zh { "zh" } else { "en" };
                    crate::studio::save_png(&out.join(format!("disk-{name}-{lang}-{theme}-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
                }
            }
        }
    }

    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_every_page() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        // This machine's names, and two minutes of made-up readings up to now.
        let info = crate::metrics::Sampler::new().info.clone();
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0;
        let history = (0..120).map(|i| crate::studio::made_up(&info, now_ms - (120 - i) as f64 * 1000.0, i as u64, 0.4, None)).collect();
        crate::pictured(info, history);
        // Reports sent from here, followed (see `Page::Reports`).
        crate::reports::pretend(now_ms as u64, &[]);
        // The calendars: this PC's, an account's two (one hidden) and an address subscribed to, its last reading failed.
        {
            use crate::calendar::store::{pretend, Calendar, Kind, State, LOCAL};
            let calendar = |key: &str, name: &str, kind: Kind, writable: bool, shown: bool, state: State| Calendar { key: key.into(), name: name.into(), colour: 0x4ea1ff, kind, writable, shown, records: Default::default(), zones: Default::default(), state, primary: false, holidays_of: None };
            pretend(vec![
                calendar(LOCAL, "本机日历", Kind::Local, true, true, State::Ready),
                calendar("google:work", "工作", Kind::Google, true, true, State::Ready),
                calendar("google:birthdays", "生日", Kind::Google, false, false, State::Ready),
                calendar("timetable", "课程表", Kind::Subscription, false, true, State::Stale("无法连接到服务器".into())),
            ]);
        }
        // The station holding a few things (files of this repository, pictured as Explorer shows them).
        {
            use crate::station::shelf::{Item, What};
            let file = |name: &str| std::path::PathBuf::from(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).components().collect::<std::path::PathBuf>();
            let item = |id: u64, what: What, copied: bool| Item { id, what, added_ms: 0, pinned: id == 2, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
            crate::station::thumbs::start(|| {});
            crate::station::run::pretend(vec![
                item(1, What::Files { paths: vec![file("icons/128x128@2x.png")], kept: Vec::new() }, false),
                item(2, What::Text { text: "会议改到周四下午三点
地点：二楼小会议室
记得带上季度报表".into() }, false),
                item(3, What::Link { url: "https://github.com/lulu-loopp/glance/releases".into() }, false),
                item(4, What::Files { paths: vec![file("Cargo.toml"), file("README.md"), file("LICENSE")], kept: Vec::new() }, false),
                item(5, What::Text { text: "cargo build --profile fast".into() }, true),
                item(6, What::Link { url: "https://glancepc.com/app".into() }, true),
                item(7, What::Files { paths: vec![file("README.zh-CN.md")], kept: Vec::new() }, true),
            ], crate::settings::ShelfView::Cards);
        }
        let gfx = gfx::held().unwrap();
        let window = Made(make(gfx.clone(), None, None).unwrap());
        let hwnd = window.0;
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let shown = [
            (Page::Layout, Tab::Shown, "layout"),
            (Page::Ai, Tab::Shown, "ai"),
            (Page::Ai, Tab::Shown, "ai-keys"),
            (Page::Look, Tab::Shown, "look"),
            (Page::Monitor, Tab::Shown, "monitor-shown"),
            (Page::Monitor, Tab::Data, "monitor-data"),
            (Page::Monitor, Tab::Overlay, "monitor-overlay"),
            (Page::Monitor, Tab::Shown, "monitor-network"),
            (Page::Workbench, Tab::Shown, "workbench"),
            (Page::Workbench, Tab::Shown, "workbench-cards"),
            (Page::Music, Tab::Shown, "music"),
            (Page::Devices, Tab::Shown, "devices"),
            (Page::Phone, Tab::Shown, "phone"),
            (Page::Nearby, Tab::Shown, "nearby"),
            (Page::Disk, Tab::Shown, "disk"),
            (Page::General, Tab::Shown, "general"),
            (Page::Reports, Tab::Shown, "reports"),
            (Page::Calendar, Tab::Shown, "calendar"),
        ];
        let scale = with_ui(|ui| ui.scale).unwrap();
        for (w, h) in [MIN_SIZE, SIZE, (1700.0, 900.0)] {
            unsafe {
                let _ = SetWindowPos(hwnd, None, 0, 0, (w * scale) as i32, (h * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            for (page, tab, name) in shown {
                with_ui(|ui| {
                    ui.tab = tab;
                    ui.turned_to(page);
                    if matches!(page, Page::Nearby | Page::Devices | Page::Phone) {
                        pretend_nearby(ui, true);
                    }
                    // (As where Claude Code is on the PC, Glance its status line as the Claude source is on: its
                    // settings in a test are none.)
                    if page == Page::Ai {
                        ui.claude_limits = crate::ai::statusline::Standing::In;
                    }
                    // (Two parts of the hardware done without, see `guard`.)
                    crate::source::pretend_stopped(if name == "monitor-data" { vec![crate::guard::Step::Cpu, crate::guard::Step::Memory] } else { Vec::new() });
                    if page == Page::Calendar {
                        ui.settings.calendars_hidden = vec!["google:birthdays".into()];
                        ui.settings.calendar_subscriptions = vec![crate::settings::CalendarSubscription { key: "timetable".into(), name: "课程表".into(), colour: 0x79d7a6, site: "jw.example.edu.cn".into() }];
                        ui.subscribing.written = "webcal://p.example.com/holidays.ics".into();
                        ui.subscribing.said = Some(crate::calendar::subscribe::Why::Status(404));
                    }
                    // Cards opened whose choices are in lists under buttons (see `in_menu`): the network's ping target,
                    // the web search's engine, the to-do's reminders. (The others folded, as they open at first.)
                    let opened: &[&str] = match name {
                        "monitor-network" => &["network"],
                        "workbench-cards" => &["workbench:search", "workbench:todo"],
                        _ => &[],
                    };
                    for id in ui.expanded.clone() {
                        ui.set_open(&id, false, true);
                    }
                    for id in opened {
                        ui.set_open(id, true, true);
                        if let Some(entry) = ui.prefs.workbench.iter_mut().find(|entry| format!("{WORKBENCH}{}", entry.id) == *id) {
                            entry.on = true;
                        }
                    }
                    // Two providers' cards opened, their keys as made up: one given, one from a variable, one not set;
                    // scrolled to the foot (opened after the others are folded).
                    if name == "ai-keys" {
                        use crate::ai::keys::Kept;
                        ui.ai_keys = vec![("deepseek", Kept::Given), ("volcengine-access", Kept::Env("VOLCENGINE_ACCESS_KEY_ID")), ("volcengine-secret", Kept::None)];
                        for id in ["ai:deepseek", "ai:volcengine"] {
                            ui.set_open(id, true, true);
                            if let Some(entry) = ui.prefs.ai.iter_mut().find(|entry| entry.id == id) {
                                entry.on = true;
                            }
                        }
                        ui.scroll_by(100_000.0);
                    }
                    if name == "monitor-network" {
                        if let Some((_, y, _)) = ui.layout().into_iter().find(|(row, ..)| matches!(row, Row::Module(id) if id == "network")) {
                            ui.scroll_by(y - 120.0 - ui.scroll_target);
                        }
                    }
                });
                // Drawn a while (the desktops read meanwhile, what moves come to rest), then pictured.
                for _ in 0..12 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(80));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx.draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        // (On the window's own ground: Mica is the system's, not drawn.)
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
                crate::studio::save_png(&out.join(format!("{name}-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
            }
            // A release found whose installer did not pass its check, and one not downloaded: each with the site's
            // download page beside trying again.
            for (state, name) in [(update::State::Rejected, "general-update-rejected"), (update::State::Failed, "general-update-failed")] {
                update::pretend(Some(("0.4.4", state)));
                with_ui(|ui| ui.turned_to(Page::General));
                for _ in 0..12 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(80));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx.draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
                crate::studio::save_png(&out.join(format!("{name}-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
            }
            update::pretend(None);
            // Nearby transfer off: its rows dimmed, this PC not among the devices the phone lists. Its name being written.
            for (name, on, naming) in [("nearby-off", false, false), ("nearby-naming", true, true)] {
                with_ui(|ui| {
                    ui.turned_to(Page::Nearby);
                    pretend_nearby(ui, on);
                    if naming {
                        ui.begin_name_pc();
                        if let Some(renaming) = ui.renaming.as_mut() {
                            renaming.typing.put(&"书房的电脑".encode_utf16().collect::<Vec<u16>>());
                        }
                    }
                });
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let picture = || {
                    gfx.draw_offscreen(size, scale, |frame| {
                        with_ui(|ui| {
                            fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                            ui.paint(frame, Instant::now())
                        });
                    })
                    .unwrap()
                };
                // (Painted as it comes to rest: its switch slides from where it was.)
                for _ in 0..12 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    let _ = picture();
                    std::thread::sleep(Duration::from_millis(80));
                }
                crate::studio::save_png(&out.join(format!("{name}-{}.png", w as u32)), size.0, size.1, &picture()).unwrap();
                with_ui(|ui| ui.end_rename(false));
            }
            // The sending pane: files, a folder and words chosen, a sending to each device going its own way (one
            // going, one waited on, one sent); the words being written; something dragged over it.
            for name in ["nearby-send", "nearby-writing", "nearby-drop"] {
                with_ui(|ui| {
                    ui.turned_to(Page::Nearby);
                    pretend_nearby(ui, true);
                    let file = |name: &str| std::path::PathBuf::from(format!("{}/{name}", env!("CARGO_MANIFEST_DIR")));
                    let sendings = vec![
                        ("AA", crate::nearby::Sending::Going { done: 6_200_000, of: 14_000_000 }),
                        ("DD", crate::nearby::Sending::Waiting),
                        ("BB", crate::nearby::Sending::Sent),
                    ];
                    send::pretend(ui, vec![file("Cargo.toml"), file("README.md"), file("docs"), file("icons/128x128@2x.png")], "会议改到周四下午三点，地点在二楼小会议室", sendings);
                    if name == "nearby-writing" {
                        ui.activate(Target::SendKind(2));
                        if let Some(renaming) = ui.renaming.as_mut() {
                            renaming.typing.put(&"晚上七点在楼下见\n记得带上充电器和那本书".encode_utf16().collect::<Vec<u16>>());
                        }
                    }
                    ui.send.over = name == "nearby-drop";
                });
                for _ in 0..12 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(80));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let paint = |frame: &Frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                };
                // (Drawn a few times: what opened or came since is on its way as it is first drawn.)
                for _ in 0..4 {
                    gfx.draw_offscreen(size, scale, paint).unwrap();
                    std::thread::sleep(Duration::from_millis(150));
                }
                let pixels = gfx.draw_offscreen(size, scale, paint).unwrap();
                crate::studio::save_png(&out.join(format!("{name}-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
                with_ui(|ui| {
                    ui.end_rename(false);
                    ui.send = send::Pane::default();
                    crate::nearby::pretend_sendings(HashMap::new());
                });
            }
            // A notice of Glance's site, at the top of the updates, with its link and without.
            for (name, link) in [("general-notice", Some("https://glancepc.com/#download")), ("general-notice-plain", None)] {
                crate::notice::pretend(Some((
                    "pictured",
                    ("更新方式变更", "Glance 0.5.0 改用新的签名证书，当前版本无法自动更新到该版本。请从官网下载安装一次，之后的更新将恢复自动进行。"),
                    ("A change to updating", "Glance 0.5.0 is signed with a new certificate, which this version cannot check. Download it once from the website. Later updates will be automatic again."),
                    link,
                )));
                with_ui(|ui| ui.turned_to(Page::General));
                for _ in 0..12 {
                    with_ui(|ui| ui.draw(Instant::now()));
                    std::thread::sleep(Duration::from_millis(80));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx.draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
                crate::studio::save_png(&out.join(format!("{name}-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
            }
            crate::notice::pretend(None);
            // Recent files' group, scrolled to: only some folders (one chosen), a drive left out and away, a folder
            // not listed (the window's own settings, not kept).
            with_ui(|ui| {
                ui.turned_to(Page::Workbench);
                ui.settings.recent_only = true;
                ui.settings.recent_folders = vec![std::path::PathBuf::from(r"D:\Photos")];
                ui.settings.recent_hidden = vec![std::path::PathBuf::from(r"D:\Photos\Private")];
                ui.settings.recent_hidden_drives = vec![crate::settings::HiddenDrive { volume: r"\\?\Volume{0}\".into(), label: "Phone backup".into(), letter: 'Z' }];
            });
            for _ in 0..12 {
                with_ui(|ui| {
                    ui.scroll_target = (ui.content_height() - ui.client().1).max(0.0);
                    ui.draw(Instant::now());
                });
                std::thread::sleep(Duration::from_millis(80));
            }
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let pixels = gfx.draw_offscreen(size, scale, |frame| {
                with_ui(|ui| {
                    fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                    ui.paint(frame, Instant::now())
                });
            })
            .unwrap();
            crate::studio::save_png(&out.join(format!("workbench-recent-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
            with_ui(|ui| {
                ui.settings.recent_only = false;
                ui.settings.recent_folders.clear();
                ui.settings.recent_hidden.clear();
                ui.settings.recent_hidden_drives.clear();
                ui.scroll_target = 0.0;
            });
            // The board's card open, scrolled to: a sensor the user named, the pointer on its row (the button that names
            // it shown), and another being named, words written in it (the window's own settings, not kept).
            let board = crate::app().info().board.clone();
            with_ui(|ui| {
                ui.tab = Tab::Shown;
                ui.turned_to(Page::Monitor);
                ui.prefs.name_sensor(&board, "temps", "vrm", "供电模块");
                ui.set_open("board", true, true);
            });
            for _ in 0..12 {
                with_ui(|ui| {
                    ui.scroll_target = (ui.row_top("board") - 24.0).clamp(0.0, (ui.content_height() - ui.client().1).max(0.0));
                    ui.draw(Instant::now());
                });
                std::thread::sleep(Duration::from_millis(80));
            }
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            // (Painted once to learn where the rows are: `draw` paints nothing of a window not shown.)
            gfx.draw_offscreen(size, scale, |frame| {
                with_ui(|ui| ui.paint(frame, Instant::now()));
            })
            .unwrap();
            with_ui(|ui| {
                let row = ui.targets.iter().find(|(_, target)| *target == Target::Item("board".into(), "temps:vrm".into())).map(|(r, _)| *r).unwrap();
                ui.pointer = Some((row.x + row.w / 2.0, row.y + row.h / 2.0));
                ui.begin_rename("board".into(), "fans:system_fan_2".into());
                for unit in "机箱后部".encode_utf16() {
                    ui.rename_char(unit);
                }
            });
            let pixels = gfx.draw_offscreen(size, scale, |frame| {
                with_ui(|ui| {
                    fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                    ui.paint(frame, Instant::now())
                });
            })
            .unwrap();
            crate::studio::save_png(&out.join(format!("monitor-board-named-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
            with_ui(|ui| {
                ui.end_rename(false);
                ui.prefs.name_sensor(&board, "temps", "vrm", "");
                ui.pointer = None;
                ui.set_open("board", false, true);
                ui.scroll_target = 0.0;
            });
            // The workbench carried from the library over an edge: of every screen small (the first screen's left),
            // and of one screen large (its right); and so again with the workbench in two columns, smaller, the readings in
            // three (what the layout page draws is the workbench's size and columns, not theirs).
            for (large, name, sized) in [(false, "layout-carry", false), (true, "layout-carry-one", false), (true, "layout-carry-sized", true)] {
                // (Painted to learn where things are: `draw` paints nothing of a window not shown.)
                let painted = || {
                    let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                    gfx.draw_offscreen(((cw * scale).round() as u32, (ch * scale).round() as u32), scale, |frame| {
                        with_ui(|ui| ui.paint(frame, Instant::now()));
                    })
                    .unwrap();
                };
                with_ui(|ui| {
                    ui.turned_to(Page::Layout);
                    ui.view = None;
                    if sized {
                        ui.settings.set_columns(crate::settings::Part::Monitor, Some(3));
                        ui.settings.set_columns(crate::settings::Part::Workbench, Some(2));
                        let screen = ui.stage.screen.clone();
                        ui.settings.size_panel(crate::settings::Part::Workbench, screen.as_deref(), 0.85);
                    }
                });
                painted();
                with_ui(|ui| {
                    // (A screen's picture, the largest of what shows one: the buttons above them show one too.)
                    let screen = ui.targets.iter().filter(|(_, target)| matches!(target, Target::View(Some(_)))).max_by(|a, b| (a.0.w * a.0.h).total_cmp(&(b.0.w * b.0.h))).map(|(r, target)| (*r, target.clone())).unwrap();
                    if large {
                        ui.press_editor(&screen.1);
                    }
                    ui.carry = Some(layout_page::Carry { part: crate::settings::Part::Workbench, from: None, start: (0.0, 0.0), moved: true });
                    ui.pointer = Some((screen.0.x + 8.0, screen.0.y + screen.0.h / 2.0));
                });
                painted();
                if large {
                    with_ui(|ui| {
                        let zone = ui.targets.iter().find_map(|(r, target)| matches!(target, Target::Zone(_, Edge::Right)).then_some(*r)).unwrap();
                        ui.pointer = Some((zone.x + zone.w - 20.0, zone.y + zone.h / 2.0));
                    });
                }
                // (What moves comes to rest as it is painted.)
                for _ in 0..12 {
                    painted();
                    std::thread::sleep(Duration::from_millis(80));
                }
                let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
                let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
                let pixels = gfx
                    .draw_offscreen(size, scale, |frame| {
                        with_ui(|ui| {
                            fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                            ui.paint(frame, Instant::now())
                        });
                    })
                    .unwrap();
                crate::studio::save_png(&out.join(format!("{name}-{}.png", w as u32)), size.0, size.1, &pixels).unwrap();
                with_ui(|ui| {
                    ui.carry = None;
                    ui.pointer = None;
                    ui.view = None;
                    ui.shown_edge = None;
                });
            }
        }
    }

    /// How soon the window, shown cloaked to pour out, can be pictured as it is: pictured at once, after a frame of the
    /// compositor and after a while (pictures in target/genie-wait, times said), never seen meanwhile.
    #[test]
    #[ignore = "makes a window of this session's (cloaked) and writes pictures to look at"]
    fn how_soon_it_is_pictured() {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        let device = pretended();
        let hwnd = device.hwnd();
        let out = std::path::PathBuf::from(format!("{}/target/genie-wait", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        for round in 0..2 {
            super::super::genie::hide_to_open(hwnd);
            let began = Instant::now();
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let shown = began.elapsed();
            let mut said = format!("round {round}: shown in {:.1} ms", shown.as_secs_f32() * 1000.0);
            for (name, wait) in [("at-once", 0u32), ("flushed", 1), ("later", 2)] {
                match wait {
                    1 => unsafe {
                        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
                    },
                    2 => std::thread::sleep(Duration::from_millis(400)),
                    _ => {}
                }
                let at = began.elapsed();
                let (picture, _) = super::super::genie::picture_of(hwnd).unwrap();
                said += &format!(", {name} at {:.1} ms", at.as_secs_f32() * 1000.0);
                crate::studio::save_png(&out.join(format!("{round}-{name}.png")), picture.size.0, picture.size.1, &picture.pixels).unwrap();
            }
            println!("{said}");
            unsafe {
                let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
            }
        }
    }

    /// Asked for at a page (the overlay's, the workbench's, the reports', the updates'), the window is at it as it is
    /// made, before it is first drawn: it pours out showing that page, not the one shown last. (Made unseen here, it is
    /// not drawn till shown: see `draw`.)
    #[test]
    fn the_settings_are_at_the_page_asked_for_from_their_first_frame() {
        let mut gfx = pretended();
        gfx.close();
        for (to, page) in [(To::Overlay, Page::Monitor), (To::Workbench, Page::Workbench), (To::Reports, Page::Reports), (To::Updates, Page::General)] {
            let window = Made(make(gfx.clone(), None, Some(to)).unwrap());
            let at = with_ui(|ui| ui.page).unwrap();
            drop(window);
            assert_eq!(at, page);
        }
    }

    /// A notice of Glance's site is shown at the top of the updates, a dot beside the general page's name, till it is
    /// read: told in a notification once, and not again once read. Its link, where it has one, offered beside reading
    /// it. Opened at from its notification, the window is at the updates, the notice marked.
    #[test]
    fn a_notice_is_shown_till_read() {
        let _gfx = pretended();
        let outcome = std::panic::catch_unwind(|| {
            let app = crate::app();
            app.change(|settings| {
                settings.notices_told.clear();
                settings.notices_read.clear();
            });
            // No other news on the page: the dot the notice's alone.
            with_ui(|ui| {
                ui.followed.clear();
                ui.turned_to(Page::General);
            });
            crate::notice::pretend(None);
            assert!(!with_ui(|ui| ui.rows().iter().any(|row| matches!(row, Row::Notice)) || ui.general_has_news()).unwrap());
            assert!(!crate::notice::tell(Lang::Zh));
            crate::notice::pretend(Some(("test-notice", ("更新方式变更", "请从官网下载安装一次。"), ("A change to updating", "Download it once."), Some("https://glancepc.com/#download"))));
            with_ui(|ui| {
                let rows = ui.rows();
                let at = rows.iter().position(|row| matches!(row, Row::Notice)).expect("the notice shown");
                assert!(matches!(rows[at - 1], Row::Group(_)) && matches!(rows[at + 1], Row::Version), "first of the updates");
                assert!(ui.general_has_news());
                let (title, text, buttons) = ui.button_row(&Row::Notice, Instant::now()).unwrap();
                assert_eq!((title.as_str(), text.as_str()), ("更新方式变更", "请从官网下载安装一次。"));
                assert_eq!(buttons.into_iter().map(|(_, target, _)| target).collect::<Vec<_>>(), vec![Target::NoticeRead, Target::NoticeLink]);
            })
            .unwrap();
            // Told once.
            assert!(crate::notice::tell(Lang::Zh));
            assert!(!crate::notice::tell(Lang::Zh));
            // Opened at from it: the general page, the notice marked.
            with_ui(|ui| {
                ui.turned_to(Page::Look);
                ui.turn_as_asked(To::Updates);
                assert_eq!(ui.page, Page::General);
                assert!(ui.motion.get("flash:notice").is_some_and(|flash| flash.value(Instant::now()) > 0.5));
            })
            .unwrap();
            // Read: gone, and the dot with it, and not told again.
            with_ui(|ui| ui.activate(Target::NoticeRead));
            assert!(!with_ui(|ui| ui.rows().iter().any(|row| matches!(row, Row::Notice)) || ui.general_has_news()).unwrap());
            assert!(app.settings.lock().unwrap().notices_read.contains(&"test-notice".to_string()));
            assert!(!crate::notice::tell(Lang::Zh));
            // Without a link, reading it alone is offered.
            crate::notice::pretend(Some(("test-notice-2", ("维护", "官网维护。"), ("Maintenance", "The site is down."), None)));
            let targets = with_ui(|ui| ui.button_row(&Row::Notice, Instant::now()).unwrap().2.into_iter().map(|(_, target, _)| target).collect::<Vec<_>>()).unwrap();
            assert_eq!(targets, vec![Target::NoticeRead]);
        });
        crate::notice::pretend(None);
        if let Err(failed) = outcome {
            std::panic::resume_unwind(failed);
        }
    }

    /// Asked for at an AI provider's key (from the line of its lane saying it is not set), the window is at the AI page,
    /// the provider's card opened, its first key not set being written, marked a moment. A key not set has the page of
    /// the provider's site its keys are made at offered beside it (beside its first such key alone); one given, taking it
    /// away. Each provider has that page, in China and abroad.
    #[test]
    fn a_providers_key_is_asked_for_where_it_is_set() {
        use crate::ai::keys::Kept;
        let _gfx = pretended();
        let id = "ai:volcengine";
        with_ui(|ui| {
            for open in ui.expanded.clone() {
                ui.set_open(&open, false, true);
            }
            ui.turned_to(Page::Look);
            *AI_KEY_ASKED.lock().unwrap() = Some(id.into());
            ui.turn_as_asked(To::AiKey);
            assert_eq!(ui.page, Page::Ai);
            assert!(ui.expanded.contains(id));
            let field = (0..2).find(|field| ui.ai_key(id, *field).is_some_and(|(_, kept)| kept == Kept::None)).unwrap_or(0);
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Key(id.into(), field)));
            assert!(ui.motion.get(&format!("flash:key:{id}")).is_some_and(|flash| flash.value(Instant::now()) > 0.5));
            ui.end_rename(false);
            let page = Target::AiKeyPage(id.into());
            let before = |ui: &Ui, field: usize| {
                let stops = ui.stops();
                let at = stops.iter().position(|stop| *stop == Target::AiKey(id.into(), field)).unwrap();
                (stops[at - 1] == page, stops.iter().filter(|stop| **stop == page).count())
            };
            ui.ai_keys = vec![("volcengine-access", Kept::Given), ("volcengine-secret", Kept::None)];
            assert_eq!(before(ui, 1), (true, 1));
            ui.ai_keys = vec![("volcengine-access", Kept::None), ("volcengine-secret", Kept::None)];
            assert_eq!(before(ui, 0), (true, 1));
            ui.ai_keys = vec![("volcengine-access", Kept::Env("VOLCENGINE_ACCESS_KEY_ID")), ("volcengine-secret", Kept::Given)];
            assert_eq!(before(ui, 0).1, 0);
        })
        .unwrap();
        // (Each provider read by keys: those read by a sign-in alone have none to make.)
        for provider in crate::ai::providers::ALL.iter().filter(|provider| !provider.fields.is_empty()) {
            for zh in [true, false] {
                assert!(crate::ai::providers::key_page(provider.tool, zh).starts_with("https://"), "{:?}", provider.tool);
            }
        }
        assert_eq!(crate::ai::providers::key_page(crate::ai::Tool::Kimi, true), "https://www.kimi.com/code/console");
    }

    /// What search looks for on the web with is chosen in search's card on the workbench's page, with search on the
    /// workbench or not (its shortcut opens it as well), and on no other page. The time's card has the lunar date on in
    /// Chinese.
    #[test]
    fn web_search_is_chosen_with_search() {
        let gfx = pretended();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let search = format!("{WORKBENCH}search");
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            for on in [true, false] {
                with_ui(|ui| {
                    ui.turned_to(Page::Workbench);
                    for entry in ui.prefs.workbench.iter_mut().filter(|entry| entry.id == "search") {
                        entry.on = on;
                    }
                    ui.settings.web_search = WebSearch::Bing;
                    assert!(ui.opens(&search));
                    ui.set_open(&search, true, true);
                });
                let paint = || {
                    gfx.draw_offscreen((cw.ceil() as u32, ch.ceil() as u32), 1.0, |frame| {
                        with_ui(|ui| ui.paint(frame, Instant::now()));
                    })
                    .unwrap()
                };
                paint();
                with_ui(|ui| {
                    ui.focus = Some(Target::ChoiceMenu(Field::WebSearch));
                    ui.reveal_focus();
                    ui.scroll = ui.scroll_target;
                });
                paint();
                with_ui(|ui| {
                    // (Its engines in a list under a button saying the one chosen: see `in_menu`.)
                    assert!(ui.stops().contains(&Target::ChoiceMenu(Field::WebSearch)), "on: {on}");
                    assert!(ui.targets.iter().any(|(_, target)| *target == Target::ChoiceMenu(Field::WebSearch)), "on: {on}, its button drawn");
                    assert!(!ui.targets.iter().any(|(_, target)| matches!(target, Target::Choice(Field::WebSearch, _))), "on: {on}");
                    assert_eq!(ui.choice_shown(Field::WebSearch), WebSearch::Bing.name(ui.lang));
                    // (Its word beside the button, as tall as the row it is in.)
                    let row = ui.layout().into_iter().find(|(row, ..)| matches!(row, Row::ModuleChoice(_, Field::WebSearch))).unwrap();
                    assert!(row.2 >= ui.words_height(&row.0));
                    for page in [Page::Layout, Page::General] {
                        ui.turned_to(page);
                        assert!(!ui.rows().iter().any(|row| matches!(row, Row::Choice(Field::WebSearch))));
                    }
                    let zh = ui.lang == Lang::Zh;
                    assert_eq!((ui.item_on("workbench:time", "lunar"), ui.item_on("time", "lunar")), (zh, zh));
                })
                .unwrap();
            }
        }));
        if let Err(failed) = outcome {
            std::panic::resume_unwind(failed);
        }
    }

    /// Switching where the pairing code opens the page changes the code alone: while the code at the other address is
    /// asked for, the switch stays beside the iPhone's step and what says when the code is offered anew stays under it,
    /// the stage laid as it was. (The code was taken away, the stage drawn up without them, then down again.)
    #[test]
    fn switching_the_address_changes_the_code_alone() {
        let gfx = pretended();
        let offer = |v6: bool| crate::phone::Offer { id: "made up".into(), code: crate::phone::Code(vec![vec![true; 21]; 21]), v6, either: true };
        let ends = || {
            with_ui(|ui| {
                let (cw, ch) = ui.client();
                let palette = ui.palette.clone();
                let area = Rect { x: 0.0, y: 0.0, w: 520.0, h: ch };
                let mut end = 0.0;
                gfx.draw_offscreen(((cw * ui.scale) as u32, (ch * ui.scale) as u32), ui.scale, |frame| end = ui.paint_adding(frame, &palette, area, Instant::now())).unwrap();
                end
            })
            .unwrap()
        };
        with_ui(|ui| {
            ui.turned_to(Page::Devices);
            ui.remote = true;
            ui.stage_shows = CodeFor::Pairing;
            // (As `keep_offer` takes a code come.)
            ui.offer = Some((offer(false), Instant::now()));
            ui.pair_either = true;
        });
        let offered = ends();
        // Switched to IPv6: the code at IPv4 taken back, the one at IPv6 asked for (as `keep_offer` does).
        with_ui(|ui| {
            ui.choose(Field::PairBy, 1);
            assert!(ui.pair_v6);
            ui.offer = None;
            ui.offering = Some((Instant::now(), std::thread::spawn(|| None)));
        });
        assert_eq!(ends(), offered, "while the code at IPv6 is asked for");
        with_ui(|ui| {
            ui.offering = None;
            ui.offer = Some((offer(true), Instant::now()));
        });
        assert_eq!(ends(), offered, "with the code at IPv6");
    }

    /// Choices too many or too long to sit side by side are offered in a list under a button saying the one chosen
    /// (asked by the owner, 11-30): the music's source, the web search's engine, the ping's target, how long before a
    /// to-do with a time it is told of, the hour all-day to-dos are told at. Short ones stay side by side. How long
    /// before a to-do is said in its choices ("提前 5 分钟"), not in its name in brackets.
    #[test]
    fn long_or_many_choices_are_offered_in_a_list() {
        for field in [Field::MusicSource, Field::WebSearch, Field::PingTarget, Field::TodoLead, Field::TodoDayAt] {
            assert!(Ui::in_menu(field), "{field:?}");
        }
        for field in [Field::Theme, Field::Push, Field::Interval, Field::RateUnit, Field::StationKeep] {
            assert!(!Ui::in_menu(field), "{field:?}");
        }
        let _gfx = pretended();
        with_ui(|ui| {
            let lang = ui.lang;
            let (name, options, _) = ui.choices(Field::TodoLead);
            assert!(!name.contains('（') && !name.contains('('), "{name}");
            let said: Vec<String> = crate::settings::TODO_LEADS
                .iter()
                .map(|&lead| match (lead, lang) {
                    (0, Lang::Zh) => "准时".to_string(),
                    (0, _) => "On time".to_string(),
                    (lead, Lang::Zh) => format!("提前 {lead} 分钟"),
                    (lead, _) => format!("{lead} min before"),
                })
                .collect();
            assert_eq!(options, said);
        })
        .unwrap();
    }

    /// The music's source is chosen in a list under a button on the music's page, its word beside it: drawn as a
    /// button (no choices side by side), turned to by the keys, the row as tall as its word.
    #[test]
    fn the_music_source_is_chosen_from_a_list() {
        let gfx = pretended();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            with_ui(|ui| {
                ui.turned_to(Page::Music);
                ui.sources = vec![("MSEdge".into(), "Microsoft Edge".into()), ("cloudmusic.exe".into(), "网易云音乐".into())];
                ui.settings.music_source = None;
            });
            gfx.draw_offscreen((cw.ceil() as u32, ch.ceil() as u32), 1.0, |frame| {
                with_ui(|ui| ui.paint(frame, Instant::now()));
            })
            .unwrap();
            with_ui(|ui| {
                assert!(ui.stops().contains(&Target::ChoiceMenu(Field::MusicSource)));
                assert!(ui.targets.iter().any(|(_, target)| *target == Target::ChoiceMenu(Field::MusicSource)), "its button drawn");
                assert!(!ui.targets.iter().any(|(_, target)| matches!(target, Target::Choice(Field::MusicSource, _))));
                let row = ui.layout().into_iter().find(|(row, ..)| matches!(row, Row::Choice(Field::MusicSource))).unwrap();
                assert!(row.2 >= ui.words_height(&row.0), "{} under its word's {}", row.2, ui.words_height(&row.0));
                let labels: Vec<String> = ui.choice_menu(Field::MusicSource).iter().map(|item| item.label.to_string()).collect();
                assert_eq!(labels[1..], ["Microsoft Edge", "网易云音乐"]);
                ui.menu_chosen(MenuOf::Choice(Field::MusicSource), Some(2));
                assert_eq!(ui.settings.music_source.as_ref().map(|source| source.id.as_str()), Some("cloudmusic.exe"));
                ui.settings.music_source = None;
            })
            .unwrap();
        }));
        if let Err(failed) = outcome {
            std::panic::resume_unwind(failed);
        }
    }

    /// The hour all-day to-dos are told at is chosen in a menu under a button saying it, in the to-do's card: each hour
    /// of the day, from 00:00 to 23:00 (it was 06:00 to 22:00), the one chosen marked, not six hours side by side. Chosen there, it is kept; one written by
    /// hand that is none of them is said on the button, none marked.
    #[test]
    fn the_all_day_hour_is_chosen_from_a_menu() {
        let gfx = pretended();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let todo = format!("{WORKBENCH}todo");
            with_ui(|ui| {
                ui.turned_to(Page::Workbench);
                ui.settings.todo_day_at = "09:00".into();
                for entry in ui.prefs.workbench.iter_mut().filter(|entry| entry.id == "todo") {
                    entry.on = true;
                }
                ui.set_open(&todo, true, true);
            });
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let paint = || {
                gfx.draw_offscreen((cw.ceil() as u32, ch.ceil() as u32), 1.0, |frame| {
                    with_ui(|ui| ui.paint(frame, Instant::now()));
                })
                .unwrap()
            };
            paint();
            // (Its row turned to, as the keys turn to it: below the window's first view.)
            with_ui(|ui| {
                ui.focus = Some(Target::ChoiceMenu(Field::TodoDayAt));
                ui.reveal_focus();
                ui.scroll = ui.scroll_target;
            });
            paint();
            with_ui(|ui| {
                let stops = ui.stops();
                assert!(stops.contains(&Target::ChoiceMenu(Field::TodoDayAt)), "{stops:?}");
                assert!(!stops.iter().any(|stop| matches!(stop, Target::Choice(Field::TodoDayAt, _))));
                // (The lead before a to-do with a time in a list too: its choices say how long before.)
                assert!(stops.contains(&Target::ChoiceMenu(Field::TodoLead)), "{stops:?}");
                assert!(!stops.iter().any(|stop| matches!(stop, Target::Choice(Field::TodoLead, _))));
                assert!(ui.targets.iter().any(|(_, target)| *target == Target::ChoiceMenu(Field::TodoDayAt)), "its button drawn");
                let items = ui.choice_menu(Field::TodoDayAt);
                let labels: Vec<&str> = items.iter().map(|item| item.label.as_ref()).collect();
                assert_eq!(labels, (0..=23).map(|hour| format!("{hour:02}:00")).collect::<Vec<_>>());
                assert_eq!(items.iter().filter(|item| item.checked).map(|item| item.label.as_ref()).collect::<Vec<_>>(), ["09:00"]);
                assert_eq!(ui.choice_shown(Field::TodoDayAt), "09:00");
                // Chosen in the menu: kept.
                ui.menu_chosen(MenuOf::Choice(Field::TodoDayAt), Some(23));
                assert_eq!(ui.settings.todo_day_at, "23:00");
                ui.menu_chosen(MenuOf::Choice(Field::TodoDayAt), Some(0));
                assert_eq!(ui.settings.todo_day_at, "00:00");
                ui.menu_chosen(MenuOf::Choice(Field::TodoDayAt), None);
                assert_eq!(ui.settings.todo_day_at, "00:00");
                // One written by hand, none of them: said, none ticked.
                ui.settings.todo_day_at = "09:30".into();
                assert_eq!(ui.choice_shown(Field::TodoDayAt), "09:30");
                assert!(!ui.choice_menu(Field::TodoDayAt).iter().any(|item| item.checked));
                ui.settings.todo_day_at = "09:00".into();
                ui.save();
            })
            .unwrap();
            assert_eq!(crate::app().settings.lock().unwrap().todo_day_at, "09:00");
        }));
        if let Err(failed) = outcome {
            std::panic::resume_unwind(failed);
        }
    }

    /// A page comes in as Windows' Settings bring theirs: one opened from a row of another from the right, back to that
    /// one from the left, any of the pages' list from a little below, moving all the way and no further. The page left
    /// going first. Turned again before the page left has gone, that one goes on going (never shown again whole), and
    /// the page turned to last comes in after it.
    #[test]
    fn a_page_comes_in_as_it_is_turned_to() {
        use crate::ui::motion::{Swapping, SWAP_SHIFT};
        assert_eq!(Turn::to(Page::Calendar, Page::Workbench), Turn::FromRight);
        assert_eq!(Turn::to(Page::Workbench, Page::Calendar), Turn::FromLeft);
        assert_eq!(Turn::to(Page::Reports, Page::General), Turn::FromRight);
        assert_eq!(Turn::to(Page::Music, Page::Workbench), Turn::Rise);
        assert_eq!(Turn::to(Page::Music, Page::Calendar), Turn::Rise);
        assert_eq!(Turn::FromRight.shown(1.0), (SWAP_SHIFT, 0.0));
        assert_eq!(Turn::FromLeft.shown(0.5), (-SWAP_SHIFT / 2.0, 0.0));
        assert_eq!(Turn::Rise.shown(0.0), (0.0, 0.0));
        let _gfx = pretended();
        with_ui(|ui| {
            ui.turn_to(Page::Workbench);
            ui.page_swap = None;
            ui.activate(Target::Expand(CALENDAR.into()));
            assert_eq!(ui.turned, Turn::FromRight);
            let swap = ui.page_swap.as_ref().expect("the workbench's page going");
            assert_eq!((swap.left.page, swap.swap.to()), (Page::Workbench, Page::Calendar));
            let now = Instant::now();
            assert!(matches!(swap.swap.at(now), Some(Swapping::Out { from: Page::Workbench, .. })));
            ui.turn_to(Page::Music);
            let swap = ui.page_swap.as_ref().unwrap();
            assert_eq!((swap.left.page, swap.swap.to()), (Page::Workbench, Page::Music));
        })
        .unwrap();
    }

    /// The history's switch and its readings changed with the keyboard are kept at once, as pressed with the pointer.
    #[test]
    fn what_a_key_changes_in_the_history_is_kept() {
        let _gfx = pretended();
        with_ui(|ui| {
            ui.turn_to(Page::History);
            let was = ui.settings.history;
            ui.history.as_mut().unwrap().pretend_focus();
            assert!(ui.key(VK_SPACE, false, false, false));
            assert_eq!(ui.settings.history, !was);
            ui.key(VK_SPACE, false, false, false);
            assert_eq!(ui.settings.history, was);
        })
        .unwrap();
    }

    /// Another of the monitor's tabs shown: what is under the tabs goes and the other's comes, the title and the tabs
    /// staying. A page turned to meanwhile takes all of it.
    #[test]
    fn a_tab_swaps_what_is_under_the_tabs_alone() {
        let _gfx = pretended();
        with_ui(|ui| {
            ui.turn_to(Page::Monitor);
            ui.page_swap = None;
            ui.turn_tab(Tab::Shown);
            ui.page_swap = None;
            ui.turn_tab(Tab::Data);
            let swap = ui.page_swap.as_ref().expect("the tab left going");
            assert!(swap.under && swap.left.tab == Tab::Shown && swap.left.page == Page::Monitor);
            assert!(Drawn::Head.has(&Row::Title) && Drawn::Head.has(&Row::Tabs) && !Drawn::Head.has(&Row::Quit));
            assert!(!Drawn::Under.has(&Row::Tabs) && Drawn::Under.has(&Row::Quit) && Drawn::Whole.has(&Row::Tabs));
            ui.turn_to(Page::Music);
            let swap = ui.page_swap.as_ref().unwrap();
            assert!(!swap.under && swap.left.tab == Tab::Data);
        })
        .unwrap();
    }

    /// Rows a switch or a choice brings make their room and give it back, as a list's do. What a page always has does not
    /// (its title, its tabs).
    #[test]
    fn rows_a_switch_brings_come_and_go() {
        let _gfx = pretended();
        with_ui(|ui| {
            for row in [Row::Subscribe, Row::AddButtons, Row::Choice(Field::CalendarHome), Row::Guide] {
                assert!(!ui.row_quiet(&row), "{}", row_key(&row));
            }
            assert!(ui.row_quiet(&Row::Title) && ui.row_quiet(&Row::Tabs));
        })
        .unwrap();
    }

    /// The pane that sends is in the keyboard's reach: its stops down it and from its left, one scrolled out of view
    /// brought into it.
    #[test]
    fn the_pane_that_sends_has_stops() {
        let _gfx = pretended();
        with_ui(|ui| {
            ui.turn_to(Page::Nearby);
            let at = |x: f32, y: f32, h: f32| Rect { x, y, w: 40.0, h };
            ui.send.pretend_places(vec![(Target::SendKind(1), at(50.0, 0.0, 80.0)), (Target::SendKind(0), at(0.0, 0.0, 80.0)), (Target::SendTo("AA".into()), at(200.0, 900.0, 32.0)), (Target::SendAddress, at(180.0, 300.0, 28.0)), (Target::SendRefresh, at(220.0, 300.0, 28.0))], 400.0, 700.0);
            let stops = ui.stops();
            assert_eq!(stops[stops.len() - 5..], [Target::SendKind(0), Target::SendKind(1), Target::SendAddress, Target::SendRefresh, Target::SendTo("AA".into())]);
            ui.reveal(&Target::SendTo("AA".into()));
            assert_eq!(ui.send.scroll_to, 948.0 - 400.0);
            ui.reveal(&Target::SendKind(0));
            assert_eq!(ui.send.scroll_to, 0.0);
            ui.turn_to(Page::Music);
            assert!(!ui.stops().contains(&Target::SendRefresh));
        })
        .unwrap();
    }

    /// An AI provider's row opens where it has keys to give (Grok's management key), and has no chevron where it has
    /// none (Google's and Cursor's, read by their tools' sign-ins alone).
    #[test]
    fn an_ai_row_opens_only_where_it_has_keys() {
        let _gfx = pretended();
        with_ui(|ui| {
            assert!(ui.opens("ai:grok") && ui.opens("ai:deepseek"));
            assert!(!ui.opens("ai:google") && !ui.opens("ai:cursor"));
        })
        .unwrap();
    }

    /// The calendar's row on the workbench's page leads to its page, where its settings are: its calendars each shown or
    /// not (kept by their keys, this PC's own not among them), where new events go (offered where more than one calendar may take them), the weekday
    /// its weeks start on, and how long before an event begins it is told of (or not at all). Its title turns back.
    #[test]
    fn the_calendar_s_settings_are_on_its_own_page() {
        use crate::calendar::store::{self, Calendar, Kind, State, LOCAL};
        let _gfx = pretended();
        let calendar = |key: &str, kind: Kind, writable: bool| Calendar { key: key.into(), name: key.into(), colour: 0, kind, writable, shown: true, records: Default::default(), zones: Default::default(), state: State::Ready, primary: false, holidays_of: None };
        store::pretend(vec![calendar(LOCAL, Kind::Local, true), calendar("timetable", Kind::Subscription, false)]);
        with_ui(|ui| {
            ui.turned_to(Page::Workbench);
            assert!(ui.opens(CALENDAR));
            ui.activate(Target::Expand(CALENDAR.into()));
            assert_eq!(ui.page, Page::Calendar);
            assert!(!ui.expanded.contains(CALENDAR));
            let rows = ui.rows();
            let calendars: Vec<&str> = rows.iter().filter_map(|row| if let Row::Calendar(key) = row { Some(key.as_str()) } else { None }).collect();
            // (This PC's own is not listed: always shown, offered as where new events go where there is a choice.)
            assert_eq!(calendars, ["timetable"]);
            // (One calendar alone may take new events: nothing to choose.)
            assert!(!rows.iter().any(|row| matches!(row, Row::Choice(Field::CalendarHome))));
            ui.activate(Target::Calendar("timetable".into()));
            assert_eq!(ui.settings.calendars_hidden, ["timetable"]);
            assert!(!ui.calendar_row("timetable").unwrap().3);
            ui.activate(Target::Calendar("timetable".into()));
            assert!(ui.settings.calendars_hidden.is_empty());
            ui.choose(Field::WeekStart, 1);
            assert!(ui.prefs.calendar.sunday_first);
            ui.choose(Field::WeekStart, 0);
            assert!(!ui.prefs.calendar.sunday_first);
            let (_, options, chosen) = ui.choices(Field::EventLead);
            assert_eq!((options.len(), chosen), (crate::settings::EVENT_LEADS.len() + 1, Some(2)));
            ui.choose(Field::EventLead, 0);
            assert_eq!(ui.settings.event_lead, None);
            ui.choose(Field::EventLead, 3);
            assert_eq!(ui.settings.event_lead, Some(10));
            ui.choose(Field::EventLead, 2);
            assert_eq!(ui.settings.event_lead, Some(5));
            // One subscribed to taken away by its button, with what was chosen of it.
            ui.settings.calendar_subscriptions = vec![crate::settings::CalendarSubscription { key: "timetable".into(), name: "t".into(), colour: 0, site: "a.b".into() }];
            ui.settings.calendars_hidden = vec!["timetable".into()];
            let stops = ui.stops();
            assert!(stops.contains(&Target::CalendarRemove("timetable".into())) && !stops.contains(&Target::CalendarRemove(LOCAL.into())), "{stops:?}");
            // (The address's row closed till it is chosen from the menu of what a calendar is added from.)
            assert!(stops.contains(&Target::AddCalendar) && !stops.contains(&Target::SubscribeField), "{stops:?}");
            ui.menu_chosen(MenuOf::AddCalendar, Some(3));
            assert!(ui.rows().iter().any(|row| matches!(row, Row::Subscribe)));
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Subscription));
            ui.end_rename(false);
            let stops = ui.stops();
            // (Its buttons on a row of their own under it, after its box in the keyboard's order.)
            let at = |target: Target| stops.iter().position(|stop| *stop == target).unwrap();
            assert!(at(Target::SubscribeField) < at(Target::AddCancel) && at(Target::AddCancel) < at(Target::Subscribe), "{stops:?}");
            assert!(ui.rows().iter().skip_while(|row| !matches!(row, Row::Subscribe)).nth(1).is_some_and(|row| matches!(row, Row::AddButtons)));
            ui.activate(Target::CalendarRemove("timetable".into()));
            assert!(ui.settings.calendar_subscriptions.is_empty() && ui.settings.calendars_hidden.is_empty());
            // An address written that is none: why said, nothing added. Nothing written: written in.
            ui.subscribing.written = "calendar.ics".into();
            ui.activate(Target::Subscribe);
            while ui.subscribing.job.as_ref().is_some_and(|job| !job.is_finished()) {
                std::thread::sleep(Duration::from_millis(10));
            }
            ui.advance(Instant::now());
            assert_eq!(ui.subscribing.said, Some(crate::calendar::subscribe::Why::Scheme));
            assert!(ui.settings.calendar_subscriptions.is_empty());
            ui.subscribing.written.clear();
            ui.activate(Target::Subscribe);
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Subscription));
            ui.end_rename(false);
            // A CalDAV server added: its rows opened under the accounts' from the menu (the address's closed), its
            // address written in at once; Enter on to the next box, the password written unseen; added with a box
            // empty, that box written in; an address that is none said so, nothing added; closed by its cancel, what
            // was written let go.
            ui.subscribing.written = "https://a.example/b.ics".into();
            ui.menu_chosen(MenuOf::AddCalendar, Some(2));
            assert!(!ui.rows().iter().any(|row| matches!(row, Row::Subscribe)) && ui.subscribing.written.is_empty());
            let rows = ui.rows();
            let connect = rows.iter().position(|row| matches!(row, Row::Connect)).unwrap();
            assert!(matches!(rows[connect + 1..connect + 5], [Row::Dav(DavField::Server), Row::Dav(DavField::User), Row::Dav(DavField::Password), Row::AddButtons]), "{:?}", &rows[connect..]);
            assert_eq!(rows.iter().filter(|row| matches!(row, Row::AddButtons)).count(), 1);
            let stops = ui.stops();
            let at = |target: Target| stops.iter().position(|stop| *stop == target).unwrap();
            assert!(at(Target::DavField(DavField::Password)) < at(Target::AddCancel) && at(Target::AddCancel) < at(Target::DavAdd) && !stops.contains(&Target::Subscribe), "{stops:?}");
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Dav(DavField::Server) && !renaming.masked()));
            ui.renaming.as_mut().unwrap().typing.put(&"caldav.example".encode_utf16().collect::<Vec<u16>>());
            ui.rename_key(VK_RETURN, false);
            assert_eq!(ui.dav.server, "caldav.example");
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Dav(DavField::User)));
            assert_eq!(ui.focus, Some(Target::DavField(DavField::User)));
            ui.renaming.as_mut().unwrap().typing.put(&"u@example.com".encode_utf16().collect::<Vec<u16>>());
            ui.rename_key(VK_RETURN, false);
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Dav(DavField::Password) && renaming.masked()));
            ui.end_rename(false);
            ui.activate(Target::DavAdd);
            assert!(ui.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Dav(DavField::Password)));
            ui.end_rename(false);
            ui.dav.password = "made-up".into();
            ui.activate(Target::DavAdd);
            while ui.dav.job.as_ref().is_some_and(|job| !job.is_finished()) {
                std::thread::sleep(Duration::from_millis(10));
            }
            ui.advance(Instant::now());
            assert_eq!(ui.dav.said, Some(crate::calendar::subscribe::Why::Address));
            assert!(ui.settings.calendar_subscriptions.is_empty() && ui.dav.open);
            assert!(ui.stops().contains(&Target::AddCancel));
            // While what was written is read, the menu opens neither the address's rows nor these afresh. Read and
            // added, the rows go with what was written and the focus left on them, nothing of it acted on by a key.
            let (go, wait) = std::sync::mpsc::channel::<()>();
            ui.dav.job = Some(std::thread::spawn(move || {
                let _ = wait.recv();
                Ok(Vec::new())
            }));
            ui.menu_chosen(MenuOf::AddCalendar, Some(3));
            ui.menu_chosen(MenuOf::AddCalendar, Some(2));
            assert!(!ui.subscribing.open && ui.dav.open && ui.renaming.is_none() && ui.dav.password == "made-up");
            ui.focus = Some(Target::DavAdd);
            go.send(()).unwrap();
            while ui.dav.job.as_ref().is_some_and(|job| !job.is_finished()) {
                std::thread::sleep(Duration::from_millis(10));
            }
            ui.advance(Instant::now());
            assert!(!ui.dav.open && ui.dav.password.is_empty() && ui.renaming.is_none());
            assert_eq!(ui.focus, Some(Target::AddCalendar));
            ui.focus = Some(Target::Subscribe);
            ui.key(VK_RETURN, false, false, false);
            assert!(ui.renaming.is_none() && ui.subscribing.job.is_none());
            ui.menu_chosen(MenuOf::AddCalendar, Some(2));
            assert_eq!(ui.focus, Some(Target::DavField(DavField::Server)));
            ui.end_rename(false);
            ui.activate(Target::AddCancel);
            assert!(!ui.rows().iter().any(|row| matches!(row, Row::Dav(_))) && ui.dav.server.is_empty() && ui.dav.password.is_empty());
            ui.activate(Target::Nav(Page::Workbench));
            assert_eq!(ui.page, Page::Workbench);
        });
        // Two that may take new events: chosen, the one chosen kept by its key.
        store::pretend(vec![calendar(LOCAL, Kind::Local, true), calendar("google:work", Kind::Google, true)]);
        with_ui(|ui| {
            ui.turned_to(Page::Calendar);
            assert!(ui.rows().iter().any(|row| matches!(row, Row::Choice(Field::CalendarHome))));
            assert_eq!(ui.choices(Field::CalendarHome).2, Some(0));
            ui.choose(Field::CalendarHome, 1);
            assert_eq!(ui.settings.calendar_home.as_deref(), Some("google:work"));
            assert_eq!(ui.choices(Field::CalendarHome).2, Some(1));
            ui.settings.calendar_home = None;
        });
        // An account: its card, its calendars in it while it is open (the only account's open as the page is turned
        // to), then the row that connects another. New events go to its own calendar, none chosen. Disconnected, it
        // goes with what was chosen of its calendars.
        use crate::calendar::oauth::Provider;
        let primary = Calendar { primary: true, ..calendar("acc-a:01", Kind::Google, true) };
        store::pretend(vec![calendar(LOCAL, Kind::Local, true), primary, calendar("acc-a:02", Kind::Google, false)]);
        let account_of = |key: &str, email: &str| crate::settings::CalendarAccount { key: key.into(), provider: Provider::Google, email: email.into(), who: key.into(), open: None };
        with_ui(|ui| {
            ui.settings.calendar_accounts = vec![account_of("acc-a", "a@gmail.com")];
            ui.turned_to(Page::Workbench);
            ui.turned_to(Page::Calendar);
            ui.settings.calendars_hidden = vec!["acc-a:02".into()];
            ui.settings.calendar_home = Some("acc-a:02".into());
            let rows = ui.rows();
            let at = |found: &dyn Fn(&Row) -> bool| rows.iter().position(found).unwrap();
            let calendar_at = |wanted: &str| at(&|row: &Row| matches!(row, Row::AccountCalendar(account, key) if account == "acc-a" && key == wanted));
            let account = at(&|row: &Row| matches!(row, Row::Account(key) if key == "acc-a"));
            let connect = at(&|row: &Row| matches!(row, Row::Connect));
            assert!(!rows.iter().any(|row| matches!(row, Row::Calendar(key) if key == LOCAL) || matches!(row, Row::Subscribe)));
            assert_eq!(account + 1, calendar_at("acc-a:01"));
            assert!(calendar_at("acc-a:02") < connect);
            assert_eq!(ui.calendar_row("acc-a:01").unwrap().1, pick(ui.lang, "主日历", "Primary calendar"));
            // (Whose it is said by its card: none of its other calendars says so again.)
            assert_eq!(ui.calendar_row("acc-a:02").unwrap().1, "");
            let (name, word) = ui.account_row("acc-a").unwrap();
            assert_eq!(name, "a@gmail.com");
            assert!(word.starts_with("Google · "), "{word}");
            // Closed by its row: its calendars go, and it is kept closed.
            ui.activate(Target::OpenAccount("acc-a".into()));
            ui.set_open(&account_card("acc-a"), false, true);
            assert!(!ui.rows().iter().any(|row| matches!(row, Row::AccountCalendar(..))));
            assert!(!ui.stops().contains(&Target::Calendar("acc-a:01".into())));
            assert_eq!(ui.settings.calendar_accounts[0].open, Some(false));
            ui.turned_to(Page::Workbench);
            ui.turned_to(Page::Calendar);
            assert!(!ui.expanded.contains(&account_card("acc-a")));
            ui.activate(Target::OpenAccount("acc-a".into()));
            ui.set_open(&account_card("acc-a"), true, true);
            assert!(ui.stops().contains(&Target::Calendar("acc-a:01".into())));
            assert_eq!(store::home_of(&store::snapshot(), None).map(|c| c.key.clone()).as_deref(), Some("acc-a:01"));
            let stops = ui.stops();
            for wanted in [Target::Disconnect("acc-a".into()), Target::AddCalendar] {
                assert!(stops.contains(&wanted), "{wanted:?}");
            }
            ui.activate(Target::Disconnect("acc-a".into()));
            assert!(ui.settings.calendar_accounts.is_empty() && ui.settings.calendars_hidden.is_empty() && ui.settings.calendar_home.is_none());
        });
        // Two accounts: their cards closed as the page is turned to, but the one left open.
        with_ui(|ui| {
            ui.settings.calendar_accounts = vec![account_of("acc-a", "a@gmail.com"), crate::settings::CalendarAccount { open: Some(true), ..account_of("acc-b", "b@gmail.com") }];
            ui.turned_to(Page::Workbench);
            ui.turned_to(Page::Calendar);
            assert!(!ui.expanded.contains(&account_card("acc-a")) && ui.expanded.contains(&account_card("acc-b")));
            assert!(ui.stops().contains(&Target::OpenAccount("acc-a".into())));
        });
        // Two accounts: new events go to the own calendar of the one connected first, whichever was read first.
        let account = |key: &str| account_of(key, "");
        store::pretend(vec![Calendar { primary: true, ..calendar("acc-b:01", Kind::Google, true) }, Calendar { primary: true, ..calendar("acc-a:01", Kind::Google, true) }]);
        let mut settings = crate::settings::Settings::default();
        settings.calendar_accounts = vec![account("acc-a"), account("acc-b")];
        crate::calendar::account::follow_settings(&settings);
        assert_eq!(store::home_of(&store::snapshot(), None).map(|c| c.key.clone()).as_deref(), Some("acc-a:01"));
        crate::calendar::account::follow_settings(&crate::settings::Settings::default());
        store::pretend(Vec::new());
    }

    /// The preview's charts set how soon the window is drawn again: the readings' creep along, and a workbench with
    /// none (quick launch alone, on its rail, the rest turned off) has none to set it. Its lane's width was taken for a
    /// chart's, too narrow for one, and the time till the next frame came out below nothing: Glance stopped.
    #[test]
    fn a_workbench_without_charts_sets_no_pace() {
        let gfx = pretended();
        let creep = |page: Page| {
            with_ui(|ui| ui.turned_to(page));
            with_ui(|ui| {
                let (cw, ch) = ui.client();
                let mut creep = None;
                gfx.draw_offscreen(((cw * ui.scale) as u32, (ch * ui.scale) as u32), ui.scale, |frame| creep = ui.paint(frame, Instant::now())).unwrap();
                ui.draw(Instant::now());
                creep
            })
            .unwrap()
        };
        assert!(creep(Page::Monitor).is_some_and(|speed| speed > 0.0));
        // (Turned off as their switches do, kept to the window alone: these settings are this PC's own.)
        with_ui(|ui| {
            for entry in &mut ui.prefs.workbench {
                entry.on = entry.id == "apps";
            }
            ui.settings.view = crate::ui::prefs::kept(&ui.prefs, &ui.settings.view);
            let settings = ui.settings.clone();
            ui.take(settings);
            assert_eq!(ui.prefs.workbench.iter().filter(|entry| entry.on).map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["apps"]);
        });
        assert_eq!(creep(Page::Workbench), None);
        assert_eq!(super::creeping(None), Duration::from_millis(250));
    }

    /// A window of a test's, destroyed as this goes, however the test went: left open as the test thread ends, it gives
    /// its device back as the thread's own data goes, under the loader's lock, where the graphics driver may wait for
    /// ever (the test hung the run instead of failing).
    struct Made(HWND);

    impl Drop for Made {
        fn drop(&mut self) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0);
            }
        }
    }

    /// What `pretended` made, held while its test runs: the window (see `Made`), going first, then the device, then the
    /// lock on what tests pretend (Glance pictured, its reports and notices, its settings), so that no test pretends
    /// otherwise meanwhile.
    struct Pretended {
        window: Option<Made>,
        gfx: gfx::Held,
        _pretending: std::sync::MutexGuard<'static, ()>,
    }

    impl Pretended {
        /// The window, while it is (see `close`).
        fn hwnd(&self) -> HWND {
            self.window.as_ref().expect("the window not closed").0
        }

        /// The window destroyed now.
        fn close(&mut self) {
            self.window = None;
        }
    }

    impl std::ops::Deref for Pretended {
        type Target = Rc<Gfx>;
        fn deref(&self) -> &Rc<Gfx> {
            &self.gfx
        }
    }

    /// Glance pictured with made-up readings, the settings window made (not shown), and reports sent from here
    /// pretended (see `reports::pretend`), the first carrying pictures taken of that window: the device, the window.
    fn pretended() -> Pretended {
        let pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let history = (0..120).map(|i| crate::studio::made_up(&info, now_ms as f64 - (120 - i) as f64 * 1000.0, i as u64, 0.4, None)).collect();
        crate::pictured(info, history);
        crate::reports::pretend(now_ms, &[]);
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let gfx = Pretended { window: Some(Made(hwnd)), gfx, _pretending: pretending };
        // Pictures taken of the window's pages, as a user takes them of what is wrong.
        let scale = with_ui(|ui| ui.scale).unwrap();
        let mut taken = Vec::new();
        for (at, page) in [Page::Monitor, Page::General, Page::Look].into_iter().enumerate() {
            with_ui(|ui| ui.turned_to(page));
            for _ in 0..6 {
                with_ui(|ui| ui.draw(Instant::now()));
                std::thread::sleep(Duration::from_millis(80));
            }
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let pixels = gfx
                .draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
            let file = crate::test_path(&format!("thread-picture-{at}.png"));
            crate::studio::save_png(&file, size.0, size.1, &pixels).unwrap();
            taken.push(std::mem::take(&mut super::super::picture::from_file(&file.to_string_lossy(), (1, 1)).unwrap().jpeg));
            std::fs::remove_file(&file).unwrap();
        }
        crate::reports::pretend(now_ms, &taken);
        with_ui(|ui| {
            ui.turned_to(Page::Reports);
            ui.followed = crate::reports::list();
        });
        gfx
    }

    /// A report's thread as its window draws it (see `ask::thread`), in Chinese and in English, light and dark,
    /// scrolled to its newest: into `target/settings` (`thread-zh-light.png` and the rest), with
    /// `cargo test --release --lib --features studio draws_a_report_s_thread -- --ignored`.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_a_report_s_thread() {
        let gfx = pretended();
        let out = std::path::PathBuf::from(format!("{}/target/settings", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let report = crate::reports::list().into_iter().find(|report| report.id == "KQRH9F").unwrap();
        let scale = with_ui(|ui| ui.scale).unwrap();
        for (lang, said) in [(Lang::Zh, "zh"), (Lang::En, "en")] {
            for (dark, shade) in [(false, "light"), (true, "dark")] {
                let ((w, h), pixels) = super::super::ask::thread::pictured(&gfx, thread_of(lang, &report), &thread_talk(lang, dark), scale);
                crate::studio::save_png(&out.join(format!("thread-{said}-{shade}.png")), w, h, &pixels).unwrap();
            }
            // Opened again by the user after the fix: its button closes it.
            let mut reopened = report.clone();
            let fixed = reopened.thread.last().unwrap().clone();
            reopened.thread.push(crate::reports::Message { n: fixed.n + 1, ts: fixed.ts + 1_800_000, kind: crate::reports::Kind::Open, version: String::new(), mine: true, ..fixed });
            let ((w, h), pixels) = super::super::ask::thread::pictured(&gfx, thread_of(lang, &reopened), &thread_talk(lang, false), scale);
            crate::studio::save_png(&out.join(format!("thread-{said}-reopened.png")), w, h, &pixels).unwrap();
        }
    }

    /// Opens a report's thread (its latest reply and fix not yet read) in its window on this PC's desktop, for `FOR`
    /// seconds (8 if not set) or till it is closed, to be looked at and tried:
    /// `cargo test --lib --features studio shows_a_report_s_thread -- --ignored` (`DARK` set: dark, `EN` set: in
    /// English).
    #[test]
    #[ignore = "puts a window up on this PC's desktop"]
    fn shows_a_report_s_thread() {
        let _gfx = pretended();
        with_ui(|ui| {
            ui.dark = std::env::var("DARK").is_ok();
            if std::env::var("EN").is_ok() {
                ui.lang = Lang::En;
            }
            ui.open_thread("KQRH9F");
        });
        // The settings' thread's own turn at the messages, as `up` gives it, while the thread is open.
        let until = Instant::now() + Duration::from_secs(std::env::var("FOR").ok().and_then(|s| s.parse().ok()).unwrap_or(8));
        let mut msg = MSG::default();
        while Instant::now() < until && with_ui(|ui| ui.thread.is_some()).unwrap_or(false) {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            tick(Instant::now());
            std::thread::sleep(Duration::from_millis(15));
        }
        with_ui(|ui| ui.close_thread());
    }

    /// A system drive made up as a PC's might be, near full (1 TB, the C: of a PC used for games, videos and chats),
    /// its files written up to `now` (a file time), the places on that PC (see `disk::Places`, the user 小林), and how much of
    /// it is used.
    fn made_up_drive(now: i64, lang: Lang) -> (crate::search::index::Index, crate::disk::Places, u64) {
        use crate::disk::made_up::{drive, File, Folder, Thing, FILE};
        use std::path::PathBuf;
        // (Its names in `lang`, as a PC whose user speaks it might hold them.)
        let zh = matches!(lang, Lang::Zh);
        let say = |chinese: &'static str, english: &'static str| if zh { chinese } else { english };
        let user = say("小林", "Alex");
        const MB: u64 = 1 << 20;
        const GB: u64 = 1 << 30;
        const DAY: i64 = 864_000_000_000;
        const HIDDEN_SYSTEM: u32 = 0x2 | 0x4;
        const CLOUD: u32 = 0x40_0000;
        // (Sizes and times at random, the same each time.)
        let seed = std::cell::Cell::new(0x2545_F491_4F6C_DD1Du64);
        let between = |least: u64, most: u64| {
            let mut x = seed.get();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            seed.set(x);
            least + x % (most - least + 1)
        };
        let file = |name: &str, bytes: u64, days_ago: i64| File(name.into(), bytes, now - days_ago * DAY, FILE);
        let folder = |name: &str, things: Vec<Thing>| Folder(name.into(), things);
        // `count` files named by `name` (from their number), each `least` to `most` MB, written within the days
        // `from` to `to` ago.
        let many = |count: usize, name: &dyn Fn(usize) -> String, (least, most): (u64, u64), (from, to): (u64, u64)| -> Vec<Thing> {
            (0..count).map(|at| File(name(at), between(least * MB, most * MB), now - between(from, to) as i64 * DAY, FILE)).collect()
        };
        // A game: its program, and `packs` packs of its data, each `least` to `most` GB.
        let game = |name: &str, program: &str, packs: usize, (least, most): (u64, u64)| {
            let mut things: Vec<Thing> = (0..packs).map(|at| File(format!("pak{at:02}.pak"), between(least * GB, most * GB), now - between(60, 400) as i64 * DAY, FILE)).collect();
            things.push(file(program, 180 * MB, 60));
            folder(name, things)
        };
        let things = vec![
            folder(
                "Windows",
                vec![
                    folder("WinSxS", many(900, &|at| format!("amd64_component_{at:04}.dll"), (8, 20), (60, 700))),
                    folder("System32", many(600, &|at| format!("module{at:03}.dll"), (4, 14), (60, 700))),
                    folder("Installer", many(40, &|at| format!("{:x}.msi", 0x3a7f0 + at), (60, 260), (100, 900))),
                    folder("SoftwareDistribution", vec![folder("Download", many(12, &|at| format!("windows11.0-kb50{at:02}.msu"), (150, 420), (5, 60)))]),
                    folder("Temp", many(60, &|at| format!("tmp{at:04}.tmp"), (2, 40), (1, 120))),
                ],
            ),
            File("pagefile.sys".into(), 24 * GB, now - DAY, FILE | HIDDEN_SYSTEM),
            File("hiberfil.sys".into(), 13 * GB, now - DAY, FILE | HIDDEN_SYSTEM),
            folder(
                "Program Files",
                vec![
                    folder("Adobe", vec![folder("Adobe Premiere Pro 2025", many(70, &|at| format!("lib{at:02}.dll"), (60, 140), (90, 300))), folder("Adobe Photoshop 2025", many(50, &|at| format!("plugin{at:02}.dll"), (50, 110), (90, 300)))]),
                    folder("Microsoft Office", many(60, &|at| format!("office{at:02}.dll"), (30, 90), (30, 400))),
                    folder("NVIDIA Corporation", many(30, &|at| format!("nv{at:02}.dll"), (30, 80), (20, 90))),
                    folder(say("WeGameApps", "Epic Games"), vec![game(say("星海纪元", "Skyforge Tactics"), "game.exe", 14, (2, 4)), game(say("山河行", "Long Road"), "launcher.exe", 10, (2, 4))]),
                ],
            ),
            folder(
                "Program Files (x86)",
                vec![folder(
                    "Steam",
                    vec![folder(
                        "steamapps",
                        vec![
                            folder(
                                "common",
                                vec![
                                    game("Starfall Odyssey", "Starfall.exe", 34, (2, 4)),
                                    game("Rift Racers", "RiftRacers.exe", 16, (2, 4)),
                                    game("Ironvale", "Ironvale.exe", 11, (2, 4)),
                                    game("Hollow Lantern", "Lantern.exe", 3, (2, 4)),
                                ],
                            ),
                            folder("shadercache", many(40, &|at| format!("cache{at:02}.bin"), (60, 200), (1, 60))),
                        ],
                    )],
                )],
            ),
            folder("ProgramData", vec![folder("Package Cache", many(80, &|at| format!("setup{at:02}.cab"), (20, 70), (100, 800)))]),
            folder(
                "Users",
                vec![folder(
                    user,
                    vec![
                        folder(
                            "Videos",
                            vec![
                                folder(say("录屏", "Screen recordings"), many(24, &|at| format!("{} 2025-{:02}-{:02} {:02}-{:02}.mp4", say("录屏", "Screen recording"), at % 12 + 1, at % 27 + 1, 20 + at % 4, at * 7 % 60), (1500, 5600), (30, 400))),
                                folder(say("旅行 vlog 素材", "Travel vlog footage"), many(110, &|at| format!("C{:04}.MP4", 1201 + at), (400, 1500), (380, 760))),
                                folder(say("成片", "Final cuts"), many(14, &|at| if zh { format!("vlog 第{}期.mp4", at + 1) } else { format!("Vlog episode {}.mp4", at + 1) }, (800, 2600), (20, 700))),
                            ],
                        ),
                        folder("Pictures", vec![folder(say("相机导入", "Camera import"), vec![folder("JPG", many(4200, &|at| format!("IMG_{:04}.JPG", 1000 + at), (4, 9), (10, 1100))), folder("RAW", many(600, &|at| format!("DSC{:05}.ARW", 2000 + at), (20, 30), (300, 900)))]), folder("Screenshots", many(420, &|at| format!("{} {at:03}.png", say("屏幕截图", "Screenshot")), (1, 3), (1, 500)))]),
                        folder("Music", many(260, &|at| format!("track {at:03}.flac"), (20, 45), (200, 1400))),
                        folder(
                            "Documents",
                            vec![
                                folder(
                                    "WeChat Files",
                                    vec![folder(
                                        "wxid_k2v8m3",
                                        vec![
                                            folder(
                                                "FileStorage",
                                                vec![
                                                    folder("Video", many(500, &|at| format!("{:08x}.mp4", 0x51a3c0 + at * 37), (10, 70), (3, 1300))),
                                                    folder("File", many(500, &|at| format!("{} {at:03}.pdf", say("资料", "Notes")), (2, 40), (3, 1300))),
                                                    folder("Image", many(3000, &|at| format!("{:08x}.dat", 0x7e1200 + at * 13), (1, 4), (1, 1300))),
                                                ],
                                            ),
                                            folder("Msg", many(20, &|at| format!("MSG{at}.db"), (100, 600), (0, 10))),
                                        ],
                                    )],
                                ),
                                folder(say("毕业论文", "Thesis"), vec![file(say("论文终稿.docx", "Thesis final.docx"), 18 * MB, 520), file(say("答辩.pptx", "Defense.pptx"), 240 * MB, 510), file(say("数据.xlsx", "Data.xlsx"), 36 * MB, 530)]),
                                folder(say("工作", "Work"), many(300, &|at| format!("{}{at:03}.{}", if zh { ["周报 ", "方案 ", "报价单 "] } else { ["Weekly report ", "Proposal ", "Quote "] }[at % 3], ["pptx", "pdf", "xlsx"][at % 3]), (1, 30), (2, 600))),
                            ],
                        ),
                        folder(
                            "Downloads",
                            vec![
                                file("Win11_24H2_Chinese_Simplified_x64.iso", 5_800 * MB, 640),
                                file(say("课程录播合集.zip", "Course recordings.zip"), 4_600 * MB, 410),
                                file(say("设计素材包.rar", "Design assets.rar"), 2_300 * MB, 300),
                                file("ubuntu-24.04-desktop-amd64.iso", 5_900 * MB, 560),
                                folder(say("安装包", "Installers"), many(30, &|at| format!("setup_{at:02}.exe"), (80, 900), (5, 900))),
                            ],
                        ),
                        folder("Desktop", vec![file(say("剪辑工程备份.zip", "Edit project backup.zip"), 3_100 * MB, 90), file(say("待整理.mp4", "To sort.mp4"), 1_700 * MB, 40)]),
                        folder(
                            "AppData",
                            vec![
                                folder(
                                    "Local",
                                    vec![
                                        folder("Temp", many(200, &|at| format!("~tmp{at:03}.tmp"), (5, 80), (1, 300))),
                                        folder(say("JianyingPro", "CapCut"), vec![folder("User Data", vec![folder("Projects", many(50, &|at| format!("{} {at:02}.mp4", say("草稿", "Draft")), (300, 1100), (10, 500)))])]),
                                        folder("Google", vec![folder("Chrome", vec![folder("User Data", many(50, &|at| format!("cache_{at:02}"), (30, 110), (0, 60)))])]),
                                    ],
                                ),
                                folder("Roaming", vec![folder("Tencent", many(40, &|at| format!("data{at:02}.db"), (30, 120), (0, 200)))]),
                            ],
                        ),
                        folder("OneDrive", vec![folder(say("照片备份", "Photo backup"), (0..300).map(|at| File(format!("IMG_{:04}.HEIC", 4000 + at), 3 * MB, now - (100 + at as i64) * DAY, FILE | if at % 3 == 0 { 0 } else { CLOUD })).collect()), file(say("简历.pdf", "Resume.pdf"), 2 * MB, 30)]),
                    ],
                )],
            ),
            folder("$Recycle.Bin", vec![folder("S-1-5-21-1001", many(30, &|at| format!("$R{at:04}.mp4"), (60, 300), (2, 30)))]),
        ];
        let places = crate::disk::Places {
            windows: Some(PathBuf::from("C:\\Windows")),
            kept: ["Program Files", "Program Files (x86)", "ProgramData", "Users", "Users\\小林", "Users\\小林\\Desktop", "Users\\小林\\Documents", "Users\\小林\\Downloads", "Users\\小林\\Pictures", "Users\\小林\\Videos", "Users\\小林\\Music", "Users\\小林\\AppData\\Roaming", "Users\\小林\\AppData\\Local"]
                .iter()
                .map(|path| PathBuf::from(format!("C:\\{}", path.replace("小林", user))))
                .collect(),
            onedrive: vec![PathBuf::from(format!("C:\\Users\\{user}\\OneDrive"))],
        };
        // (What is used: all listed but what is in the cloud alone, and 22 GB the index does not list.)
        fn listed(things: &[Thing]) -> u64 {
            things
                .iter()
                .map(|thing| match thing {
                    File(_, bytes, _, attributes) if attributes & 0x40_0000 == 0 => *bytes,
                    File(..) => 0,
                    Folder(_, within) => listed(within),
                })
                .sum()
        }
        let used = listed(&things) + 22 * GB;
        (drive(things), places, used)
    }

    /// Pictures of the disk organizer for a post about it and the README, into `target/studio/xhs-disk` (Chinese) and
    /// `target/studio/xhs-disk-en` (English): a drive made up in each language (see `made_up_drive`), the window three
    /// times its size, dark and light.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn disk_post() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        for lang in [Lang::Zh, Lang::En] {
            disk_pictures(lang, Pictures::Post);
        }
    }

    /// Pictures of the disk organizer as the website's desk plays it, into `target/studio/desk-disk` (Chinese) and
    /// `target/studio/desk-disk-en` (English), dark: the drive, a folder's block pointed at and pressed, the large old
    /// files asked for, and three of them queued by their rows' buttons, one by one.
    #[test]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn disk_desk() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        crate::pictured(info, Vec::new());
        for lang in [Lang::Zh, Lang::En] {
            disk_pictures(lang, Pictures::Desk);
        }
    }

    /// Which pictures `disk_pictures` makes: a post's (each part of the page, dark and light) or the desk's.
    #[derive(Clone, Copy, PartialEq)]
    enum Pictures {
        Post,
        Desk,
    }

    /// `disk_post`'s or `disk_desk`'s pictures in `lang`.
    fn disk_pictures(lang: Lang, pictures: Pictures) {
        let (index, places, used) = made_up_drive(crate::disk::now(), lang);
        const DRIVE: u64 = 1_000_202_039_296;
        crate::search::pretend_drives(Some(vec![("C:\\".into(), "Windows".into(), index)]));
        crate::disk::Places::pretend(Some(places));
        crate::disk::space::pretend(vec![("C:\\".into(), crate::disk::space::Space { total: DRIVE, free: DRIVE - used })]);
        let gfx = gfx::held().unwrap();
        let hwnd = make(gfx.clone(), None, None).unwrap();
        let folder_name = if pictures == Pictures::Post { "xhs-disk" } else { "desk-disk" };
        let out = std::path::PathBuf::from(format!("{}/target/studio/{folder_name}{}", env!("CARGO_MANIFEST_DIR"), if matches!(lang, Lang::Zh) { "" } else { "-en" }));
        std::fs::create_dir_all(&out).unwrap();
        // (The window 1180 by 760 DIPs at its screen's scale, pictured at three times its size: parts of it are cut out
        // and shown large.)
        let (w, h) = (1180.0, 760.0);
        let on_screen = with_ui(|ui| ui.scale).unwrap();
        unsafe {
            let _ = SetWindowPos(hwnd, None, 0, 0, (w * on_screen) as i32, (h * on_screen) as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let scale = 3.0;
        // The window as it is painted now (the window not shown, painted off screen).
        let painted = || {
            let (cw, ch) = with_ui(|ui| ui.client()).unwrap();
            let size = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let pixels = gfx
                .draw_offscreen(size, scale, |frame| {
                    with_ui(|ui| {
                        fill(frame, ui.palette.window, 0.0, 0.0, cw, ch, 0.0);
                        ui.paint(frame, Instant::now())
                    });
                })
                .unwrap();
            (size, pixels)
        };
        let picture = |name: &str| {
            let (size, pixels) = painted();
            crate::studio::save_png(&out.join(format!("{name}.png")), size.0, size.1, &pixels).unwrap();
        };
        // Two seconds of frames, as the window would paint them: what comes in as it is first painted (a tag, a card,
        // the foot as what it holds changes) is in place after.
        let settle = || {
            for _ in 0..25 {
                with_ui(|ui| {
                    if let Some(disk) = ui.disk.as_mut() {
                        disk.take_shown();
                    }
                    ui.draw(Instant::now())
                });
                let _ = painted();
                std::thread::sleep(Duration::from_millis(80));
            }
        };
        // The pointer moved to (`x`, `y`) (DIPs in the window), or pressed and let go there; a folder turned to; the
        // pointer gone.
        let hover = |x: f32, y: f32| {
            with_ui(|ui| ui.moved(x, y));
            settle();
        };
        let click = |x: f32, y: f32| {
            with_ui(|ui| {
                ui.moved(x, y);
                ui.press_disk(x, y, false);
                if let Some(disk) = ui.disk.as_mut() {
                    disk.released(x, y);
                }
                ui.disk_pressed = false;
            });
            settle();
        };
        let folder = |path: &str| {
            with_ui(|ui| ui.disk.as_mut().unwrap().turn(&crate::ui::disk::Asked { pc: None, root: Some("C:\\".into()), folder: Some(path.into()), place: None }));
            settle();
        };
        // What is under (`x`, `y`) dragged to the foot, as a hand drags it: gathered there.
        let gather = |x: f32, y: f32| {
            with_ui(|ui| {
                ui.moved(x, y);
                ui.press_disk(x, y, false);
            });
            let (to_x, to_y) = (680.0, 668.0);
            for step in 1..=12 {
                let t = step as f32 / 12.0;
                with_ui(|ui| ui.moved(x + (to_x - x) * t, y + (to_y - y) * t));
                std::thread::sleep(Duration::from_millis(16));
            }
            with_ui(|ui| {
                if let Some(disk) = ui.disk.as_mut() {
                    disk.released(to_x, to_y);
                }
                ui.disk_pressed = false;
            });
            settle();
        };
        // (As the window is told the pointer left it.)
        let away = || {
            with_ui(|ui| {
                ui.pointer = None;
                if let Some(disk) = ui.disk.as_mut() {
                    disk.left();
                }
            });
            settle();
        };
        // The desk's: each picture what shows once the pointer has done what is said, where the desk's pointer does it
        // (DIPs in the window). The rows' queue buttons are at their right ends, in the middle of each row.
        let desk: Vec<(&str, Box<dyn Fn()>)> = vec![
            ("drive", Box::new(|| {})),
            ("hover-block", Box::new(|| hover(300.0, 330.0))),
            ("folder", Box::new(|| click(300.0, 330.0))),
            ("hover-preset", Box::new(|| hover(1068.0, 151.0))),
            ("preset", Box::new(|| click(1068.0, 151.0))),
            ("hover-1", Box::new(|| hover(1000.0, 274.0))),
            ("add-1", Box::new(|| click(1103.0, 274.0))),
            ("hover-2", Box::new(|| hover(1000.0, 318.0))),
            ("add-2", Box::new(|| click(1103.0, 318.0))),
            ("hover-4", Box::new(|| hover(1000.0, 406.0))),
            ("add-4", Box::new(|| click(1103.0, 406.0))),
            ("away", Box::new(|| away())),
        ];
        let post: Vec<(&str, Box<dyn Fn()>)> = vec![
            ("drive", Box::new(|| {})),
            ("hover-block", Box::new(|| hover(300.0, 330.0))),
            ("hover-row", Box::new(|| hover(990.0, 273.0))),
            ("types", Box::new(|| click(988.0, 201.0))),
            ("types-row", Box::new(|| hover(990.0, 273.0))),
            ("ages", Box::new(|| click(1054.0, 201.0))),
            ("ages-row", Box::new(|| hover(990.0, 273.0))),
            (
                "folder",
                Box::new(|| {
                    click(910.0, 201.0);
                    away();
                    folder(&format!("C:\\Users\\{}", if matches!(lang, Lang::Zh) { "小林" } else { "Alex" }));
                }),
            ),
            (
                "preset",
                Box::new(|| {
                    away();
                    click(1068.0, 151.0);
                    away();
                }),
            ),
            ("preset-row", Box::new(|| hover(990.0, 273.0))),
            (
                "gather",
                Box::new(|| {
                    gather(990.0, 273.0);
                    gather(990.0, 317.0);
                    gather(990.0, 405.0);
                    away();
                }),
            ),
            (
                "system",
                Box::new(|| {
                    click(1068.0, 151.0);
                    folder("C:\\");
                    click(800.0, 430.0);
                }),
            ),
        ];
        let (stage, themes) = match pictures {
            Pictures::Post => (post, &[(ThemePref::Dark, "dark"), (ThemePref::Light, "light")][..]),
            Pictures::Desk => (desk, &[(ThemePref::Dark, "dark")][..]),
        };
        for &(theme, name) in themes {
            with_ui(|ui| {
                ui.prefs.theme = theme;
                ui.prefs.language = if matches!(lang, Lang::Zh) { LanguagePref::Zh } else { LanguagePref::En };
                ui.lang = lang;
                ui.restyle();
                ui.turned_to(Page::Disk);
            });
            settle();
            for (step, act) in &stage {
                act();
                picture(&format!("{name}-{step}"));
            }
            // (The card left open closed, as Esc closes it, and the drive shown from its root.)
            with_ui(|ui| ui.disk.as_mut().unwrap().escape());
            away();
            folder("C:\\");
        }
        // (The window gone first: its graphics let go of here, not as the thread ends, and its organizer looking for
        // the drives no more as they are this PC's again.)
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
        }
        crate::search::pretend_drives(None);
        crate::disk::Places::pretend(None);
        crate::disk::space::pretend(Vec::new());
    }
}

#[cfg(test)]
mod tests {
    /// An item's word tells what it shows now after the item's own word (each address, the speed), or alone.
    #[test]
    fn an_items_word_tells_what_it_shows_now() {
        let now = ["10.0.0.19".to_string(), "2603:6010::19".to_string()];
        assert_eq!(super::now_said(Lang::Zh, None, &now), "当前为 10.0.0.19，2603:6010::19");
        assert_eq!(super::now_said(Lang::En, None, &now), "Now 10.0.0.19, 2603:6010::19");
        assert_eq!(super::now_said(Lang::Zh, Some("访问互联网时经过的路由器"), &now[..1]), "访问互联网时经过的路由器，当前为 10.0.0.19");
        assert_eq!(super::now_said(Lang::En, Some("The router"), &now[..1]), "The router. Now 10.0.0.19");
    }

    use super::*;

    /// The devices counted trusted are those whose files are taken without asking: phones and PCs paired (each
    /// while its switch is on) as well as the devices trusted, a paired one counted once.
    #[test]
    fn the_paired_row_counts_phones_and_pcs() {
        assert_eq!(paired_said(3, 1, Lang::Zh), "已配对 3 部手机和 1 台电脑");
        assert_eq!(paired_said(3, 0, Lang::Zh), "已配对 3 部手机");
        assert_eq!(paired_said(0, 2, Lang::Zh), "已配对 2 台电脑");
        assert_eq!(paired_said(0, 0, Lang::Zh), "没有配对的设备");
        assert_eq!(paired_said(1, 1, Lang::En), "1 phone and 1 PC paired");
        assert_eq!(paired_said(2, 0, Lang::En), "2 phones paired");
    }

    #[test]
    fn the_devices_trusted_count_paired_pcs_as_phones() {
        let phone = |files| crate::phone::Phone { id: "p".into(), name: "Pixel".into(), control: true, files, web: false };
        let pc = |fingerprint: &str, files| crate::pcs::Paired { fingerprint: fingerprint.into(), files, ..Default::default() };
        let trusted = |fingerprint: &str, phone: Option<&str>| crate::phone::Trusted { fingerprint: fingerprint.into(), alias: String::new(), kind: None, since: 0, phone: phone.map(Into::into), glance: false };
        let nearby = crate::phone::Nearby { paired: vec![pc("AA", true), pc("BB", false)], trusted: vec![trusted("aa", None), trusted("CC", None), trusted("DD", Some("p"))], ..Default::default() };
        assert_eq!(trusted_count(&[phone(true), phone(false)], Some(&nearby)), 3);
        assert_eq!(trusted_count(&[phone(true)], None), 1);
    }

    /// A desktop's board not read says why (see the diagnostics). Read, its name.
    #[test]
    fn a_desktops_board_not_read_says_where_to_see_why() {
        for lang in [Lang::Zh, Lang::En] {
            let desktop = board_said(false, "MAG B650", lang).unwrap();
            assert!(desktop.contains(pick(lang, "诊断信息", "diagnostics")), "{desktop}");
            assert_eq!(board_said(true, "LENOVO LNVNB161216", lang).as_deref(), Some("LENOVO LNVNB161216"));
            assert_eq!(board_said(true, "", lang), None);
        }
    }

    /// A module the machine cannot have is not listed: no battery seen, a laptop's board with nothing read. A desktop's
    /// board not read is, and a laptop's whose fans were read, and every other module.
    #[test]
    fn a_module_this_machine_cannot_have_is_not_listed() {
        let mut seen = crate::ui::seen::Seen::default();
        assert!(!offered("battery", &seen, true));
        assert!(!offered("board", &seen, true));
        assert!(offered("board", &seen, false));
        assert!(offered("cpu", &seen, true));
        seen.battery = true;
        seen.board = Some(crate::ui::seen::BoardSeen { temps: Vec::new(), fans: vec!["cpu_fan".into()], turning: Vec::new() });
        assert!(offered("battery", &seen, true));
        assert!(offered("board", &seen, true));
    }

    /// An update that cannot be taken here, its installer not downloaded or not passing its check, is offered from
    /// the site's download page as well (a release Glance cannot check, whatever its signature, is still had so):
    /// first where trying again will not help. One that can be taken, or is being, is not.
    #[test]
    fn an_update_not_taken_here_is_offered_from_the_site() {
        for lang in [Lang::Zh, Lang::En] {
            let targets = |state| update_offer(state, lang).1.into_iter().map(|(_, target, _)| target).collect::<Vec<_>>();
            assert_eq!(targets(update::State::Rejected), vec![Target::Download, Target::Update]);
            assert_eq!(targets(update::State::Failed), vec![Target::Update, Target::Download]);
            assert_eq!(targets(update::State::Ready), vec![Target::Update]);
            assert_eq!(targets(update::State::Downloading), vec![Target::Update]);
        }
        assert_eq!(update::download_page(Lang::Zh), "https://glancepc.com/#download");
        assert_eq!(update::download_page(Lang::En), "https://glancepc.com/en/#download");
    }

    /// The memory's lights are offered once the lights' program is there, on no laptop: there the sensors run no
    /// OpenRGB with an administrator's rights, and the switch could only fail.
    #[test]
    fn offers_the_memorys_lights_on_no_laptop() {
        use Switch::{RemoteLights, RemoteRaised, RemoteScreens};
        assert_eq!(remote_switches(true, false), [RemoteLights, RemoteRaised, RemoteScreens]);
        assert_eq!(remote_switches(false, false), [RemoteLights, RemoteScreens]);
        assert_eq!(remote_switches(true, true), [RemoteLights, RemoteScreens]);
        assert_eq!(remote_switches(false, true), [RemoteLights, RemoteScreens]);
    }

    /// Recent files' drives: those it reads now and those left out that are away (as last seen), by their letters,
    /// none twice. One left out by its volume, kept with its label and letter, and listed again (a drive left out
    /// and away listed again too, one neither read nor left out not made up).
    #[test]
    fn offers_and_turns_drives() {
        use crate::settings::HiddenDrive;
        use crate::station::recent::Volume;
        let volume = |letter: char, volume: &str, label: &str| Volume { letter, volume: volume.into(), label: label.into() };
        let drives = [volume('D', "vol-d", "Data"), volume('C', "vol-c", "")];
        let mut hidden = vec![HiddenDrive { volume: "vol-e".into(), label: "Backup".into(), letter: 'E' }];
        let letters = |offered: Vec<Volume>| offered.into_iter().map(|drive| (drive.letter, drive.volume)).collect::<Vec<_>>();
        assert_eq!(letters(drives_offered(&drives, &hidden)), [('C', "vol-c".to_string()), ('D', "vol-d".into()), ('E', "vol-e".into())]);
        turn_drive(&mut hidden, &drives, "vol-d");
        assert_eq!(hidden[1], HiddenDrive { volume: "vol-d".into(), label: "Data".into(), letter: 'D' });
        assert_eq!(drives_offered(&drives, &hidden).len(), 3);
        turn_drive(&mut hidden, &drives, "vol-d");
        turn_drive(&mut hidden, &drives, "vol-e");
        turn_drive(&mut hidden, &drives, "vol-x");
        assert!(hidden.is_empty());
    }

    /// What the preview measures of its desktop is what the desktop is where it is asked: kept while it is asked of
    /// the same place, measured again for another.
    #[test]
    fn the_preview_measures_its_desktop_where_asked() {
        // Black on the left half, white on the right.
        let whole = RECT { left: 0, top: 0, right: 64, bottom: 32 };
        let pixels: Vec<u8> = (0..32).flat_map(|_| (0..64).flat_map(|x| if x < 32 { [0, 0, 0, 255] } else { [255, 255, 255, 255] })).collect();
        let desktop = Capture::from_pixels(whole, pixels);
        let mut stage = Stage::new((64.0, 32.0), None, whole, desktop.copied());
        let (left, right) = (RECT { right: 32, ..whole }, RECT { left: 32, ..whole });
        assert_eq!(Some(stage.tone(left)), desktop.luminance(left, 1.0));
        assert_eq!(stage.tone(left), (0.0, 0.0));
        assert_eq!(Some(stage.tone(right)), desktop.luminance(right, 1.0));
        assert!(stage.tone(right).0 > 0.99);
        // (Both kept: each frame may ask of several.)
        assert_eq!(stage.measured.tones.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [right, left]);
        let (ring, hole) = (whole, RECT { left: 8, top: 8, right: 56, bottom: 24 });
        assert_eq!(stage.glass(ring, hole, None), super::super::overlay::glass(&mut desktop.luminances(ring, hole, 1).unwrap(), None, None).0);
        assert_eq!(stage.glass(ring, hole, None), stage.glass(ring, hole, None));
        let dark = Some(super::super::overlay::Tone::Dark);
        assert_eq!(stage.glass(ring, hole, dark), super::super::overlay::glass(&mut desktop.luminances(ring, hole, 1).unwrap(), None, dark).0);
        // Not read yet: grey.
        assert_eq!(Stage::new((64.0, 32.0), None, whole, None).tone(left), (0.5, 0.0));
    }

    /// The map keeps each screen's picture by its name and where it is, another screen's left as it is: two screens of
    /// one name (as two alike displays were once known, see `screens::told_apart`), drawn frame after frame, have each
    /// desktop read once and each picture holding its own. A picture sized afresh beyond what it holds is read again
    /// at the new size, and again at the old one when it is sized back (it no longer holds that).
    #[test]
    fn the_map_reads_each_screen_s_desktop_once() {
        let (mut arts, mut reads) = (Vec::new(), reads::Reads::default());
        let wide = RECT { left: 0, top: 0, right: 3840, bottom: 2160 };
        let tall = RECT { left: -2160, top: -1071, right: 0, bottom: 2769 };
        let now = Instant::now();
        let mut read = Vec::new();
        let mut frames = |arts: &mut Vec<MapArt>, reads: &mut reads::Reads, wanted: &[(RECT, (u32, u32))]| {
            for _ in 0..10 {
                for &(monitor, size) in wanted {
                    map_art_of(arts, reads, "same", monitor, size, false);
                }
                // (A lot read at once, as it is between two frames.)
                let Some((lot, asks)) = reads.lot(now) else { continue };
                for ask in &asks {
                    assert!(reads.came(lot, ask));
                    let reads::Ask::Map { id, monitor, size } = ask.clone() else { panic!("the map asks for its own") };
                    let pixels = [40u8, 80, 120, 255].repeat((size.0 * size.1) as usize);
                    map_art_came(arts, &id, monitor, size, Capture::from_pixels(RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }, pixels));
                }
                reads.done(lot);
                read.extend(asks);
            }
        };
        frames(&mut arts, &mut reads, &[(wide, (384, 216)), (tall, (216, 384))]);
        frames(&mut arts, &mut reads, &[(wide, (100, 56)), (tall, (216, 384))]);
        frames(&mut arts, &mut reads, &[(wide, (384, 216)), (tall, (216, 384))]);
        let map = |monitor: RECT, size: (u32, u32)| reads::Ask::Map { id: "same".into(), monitor, size };
        assert_eq!(read, [map(wide, (384, 216)), map(tall, (216, 384)), map(wide, (100, 56)), map(wide, (384, 216))]);
        assert_eq!(arts.iter().map(|art| (art.monitor, art.read_at)).collect::<Vec<_>>(), [(wide, Some((384, 216))), (tall, Some((216, 384)))]);
        assert!(arts.iter().all(|art| art.desktop.is_some()));
    }

    /// A screen whose desktop has not been read (or was given up) is drawn plain, as the layout's map draws it, in the
    /// preview and the layout's one screen alike, inside its frame's rounded corners and nowhere else.
    #[test]
    fn a_desktop_not_read_is_drawn_plain() {
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = Gfx::new().unwrap();
        let pixels = gfx.draw_offscreen((100, 60), 1.0, |frame| desktop_at(frame, None, Color::hex(0xFF0000, 1.0), Rect { x: 10.0, y: 10.0, w: 80.0, h: 40.0 }, 8.0, Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 })).unwrap();
        let at = |x: usize, y: usize| <[u8; 4]>::try_from(&pixels[(y * 100 + x) * 4..][..4]).unwrap();
        assert_eq!(at(50, 30), [0, 0, 255, 255]);
        assert_eq!(at(12, 30), [0, 0, 255, 255]);
        // (Outside its frame, and in its rounded corner.)
        assert_eq!(at(5, 30), [0, 0, 0, 0]);
        assert_eq!(at(10, 10), [0, 0, 0, 0]);
    }

    /// A desktop the preview holds is read again once the wallpaper changes, and is still wanted however often the
    /// screens change while it is read (what was being read then is not taken): it is wanted till it holds the
    /// wallpaper as it is now, not only while it holds none.
    #[test]
    fn a_wallpaper_refresh_outlives_the_screens_changing() {
        let whole = RECT { left: 0, top: 0, right: 64, bottom: 32 };
        let desktop = Capture::from_pixels(whole, [40u8, 80, 120, 255].repeat(64 * 32));
        let mut stage = Stage { current: true, ..Stage::new((64.0, 32.0), Some("a".into()), whole, Some(desktop)) };
        assert_eq!(stage.wanted(), None);
        // The wallpaper changed (see `Ui::desktops_changed`), then the screens as it was read.
        stage.current = false;
        let (mut reads, now) = (reads::Reads::default(), Instant::now());
        let ask = reads::Ask::Stage { screen: "a".into(), work: whole, size: (64.0, 32.0) };
        reads.want(stage.wanted().expect("read again"));
        assert_eq!(reads.lot(now), Some((0, vec![ask.clone()])));
        reads.forget();
        assert!(!reads.came(0, &ask));
        reads.done(0);
        reads.want(stage.wanted().expect("still read again"));
        assert_eq!(reads.lot(now), Some((1, vec![ask])));
    }

    /// A screen drawn whole, as the layout's one screen view and the guide draw it, has its corners rounded as the
    /// map of every screen rounds each: its desktop (or the plain fill where it has none) is not drawn in its corner,
    /// as the map's is not.
    #[test]
    fn a_screen_drawn_whole_is_rounded_as_the_map_draws_it() {
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = Gfx::new().unwrap();
        let screen = Rect { x: 10.0, y: 10.0, w: 80.0, h: 40.0 };
        let red = Color::hex(0xFF0000, 1.0);
        let drawn = |paint: &dyn Fn(&Frame)| gfx.draw_offscreen((100, 60), 1.0, paint).unwrap();
        let whole = drawn(&|frame| {
            let (clip, radius) = screen_shown(screen);
            desktop_at(frame, None, red, clip, radius, screen);
        });
        let map = drawn(&|frame| fill(frame, red, screen.x, screen.y, screen.w, screen.h, MAP_RADIUS * 2.0));
        let at = |pixels: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&pixels[(y * 100 + x) * 4..][..4]).unwrap();
        for pixels in [&whole, &map] {
            assert_eq!(at(pixels, 10, 10), [0, 0, 0, 0]);
            assert_eq!(at(pixels, 89, 49), [0, 0, 0, 0]);
            assert_eq!(at(pixels, 50, 30), [0, 0, 255, 255]);
            assert_eq!(at(pixels, 10, 30), [0, 0, 255, 255]);
        }
    }

    /// Choices wider than their room go on as many lines as they take, each whole, in order.
    #[test]
    fn choices_too_wide_go_on_lines() {
        assert_eq!(super::lines_of(&[50.0, 60.0, 70.0], f32::INFINITY), vec![0..3]);
        assert_eq!(super::lines_of(&[50.0, 60.0, 70.0], 120.0), vec![0..2, 2..3]);
        assert_eq!(super::lines_of(&[50.0, 60.0, 70.0], 100.0), vec![0..1, 1..2, 2..3]);
        // (One wider than all the room still has a line.)
        assert_eq!(super::lines_of(&[500.0, 20.0], 100.0), vec![0..1, 1..2]);
        assert!(super::lines_of(&[], 100.0).is_empty());
    }
}
