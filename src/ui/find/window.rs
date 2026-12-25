//! The search window: a sheet centred on the screen the pointer is on, a little above its middle, called up by the
//! shortcut and gone as anything else comes to the front. What is typed is looked for as it is typed (on a thread of
//! its own: a drive's names are many), and shown under the kinds to choose from; the keyboard and the mouse open what
//! is chosen, show it in Explorer, copy it, or drag it out. Drawn in the skin the panel is (its glass over the screen
//! frosted, Windows 11's acrylic, chart paper), light or dark as the panel is.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_BACK, VK_C, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_LWIN, VK_MENU, VK_RWIN, VK_TAB, VK_UP};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCaretBlinkTime, GetCursorPos, GetForegroundWindow, GetMessageW, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, PeekMessageW, PostMessageW,
    RegisterClassW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, ASFW_ANY, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_IBEAM, MSG, PM_REMOVE, SWP_NOACTIVATE, SW_HIDE, SW_SHOW,
    SW_SHOWNORMAL, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SYSCHAR, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::pages::{Opens, PAGES};
use super::results::{self, Group, Kind, Line, More, PcHead, Row, Scope, Shown, Sources, View, What};
use crate::pcs::seek;
use crate::search::{Order, Sort};
use crate::settings::WebSearch;
use std::collections::HashMap;
use crate::station::recent::Kind as FileKind;
use crate::station::run::{self, Ask, FilesAct};
use crate::ui::canvas::{fitted_middle, Align, Canvas, Color, Family, Font, Point};
use crate::ui::gfx::{self, Frame, Gfx, Surface};
use crate::ui::icons::Icon;
use crate::ui::look;
use crate::ui::menu::{self, Colours, Item, Look, Mark, Menu};
use crate::ui::text::Lang;
use crate::ui::theme::{self, Skin, Theme};
use crate::ui::typing::{caret_at, place_at, Held, Place, Typing};
use crate::ui::view::Rect;

/// Its window is shown, or hidden (see `toggle`); what was asked for was found (see `work`); the Start menu was read
/// (its programs looked for again); it was left (another window came to the front, or the mouse went to a menu).
const TOGGLE: u32 = WM_APP + 1;
const FOUND: u32 = WM_APP + 2;
const LISTED: u32 = WM_APP + 3;
const LEFT: u32 = WM_APP + 4;
/// The look at the name picked (see `ui::look`) shows another of those it may (WPARAM its place among them), or went.
const LOOKED: u32 = WM_APP + 5;
/// Files and folders found were told of (their sizes, when they changed: see `tell`).
const TOLD: u32 = WM_APP + 6;
/// It is shown, and the first name in it that may be looked at larger is (see `preview`).
const PREVIEW: u32 = WM_APP + 7;
/// The screens changed (told by the system: see `procedure`).
const SCREENS: u32 = WM_APP + 8;
/// What paired PCs found, or how a fetch from one goes, changed (see `pcs::seek::watch`).
const PAIRED: u32 = WM_APP + 9;
/// What files hold, found as far as it is (see `search::content`); a file moved to the Recycle Bin from a row, or put
/// back (see `RECYCLED`).
const CONTENTS: u32 = WM_APP + 10;
const RECYCLED_TOLD: u32 = WM_APP + 11;

/// Its timers: the caret's blinking; a look at what may have changed while it shows (the drives' indexing, the
/// pictures made for its rows); a frame of the mark of the kind chosen sliding to it.
const CARET: usize = 1;
const WATCH: usize = 2;
const WATCH_EVERY: u32 = 250;
const SLIDING: usize = 3;
/// A frame of a fetch's ring turning (see `Finder::paint_fetch`).
const TURNING: usize = 4;
/// A frame of what the pointer is over lighting up or going out, or of what it let go of springing back (see
/// `motion::Lights`).
const LIGHTING: usize = 5;
/// A frame of it coming in as it opens (see `Finder::came`).
const COMING: usize = 6;
/// The pointer followed as it rests on the order's or the PCs' button, or a list opened so is up (see ollow_rests).
const RESTING: usize = 7;
const RESTING_EVERY: u32 = 30;

/// Its measures (DIPs): how wide its sheet is; the field written in, the row of kinds, a heading, a name, the best
/// name, the line saying how many more there are, the foot; how tall the list grows before it scrolls; the room round
/// the sheet for its shadow; how much a turn of the wheel scrolls.
const WIDTH: f32 = 680.0;
const FIELD: f32 = 56.0;
const CHIPS: f32 = 40.0;
const HEAD: f32 = 30.0;
const ROW: f32 = 44.0;
/// A file found by what it holds: its name, its folder, and its line holding the words.
const CONTENT_ROW: f32 = 62.0;
/// A row's buttons (see `RowButton`): each as wide as a fetch's, this far apart.
const ROW_BUTTON_GAP: f32 = 2.0;
/// How long a file moved to the Recycle Bin may be put back from the foot.
const UNDO_FOR: Duration = Duration::from_secs(5);
const BEST: f32 = 60.0;
const OTHERS: f32 = 32.0;
const FOOT: f32 = 30.0;
const LIST_MOST: f32 = 440.0;
const LIST_PAD: f32 = 4.0;
const NONE_FOUND: f32 = 72.0;
const SHADOW: f32 = 24.0;
const WHEEL: f32 = 3.0 * ROW;
/// The list's rows inset from the sheet's sides, and where an icon and the words after it stand.
const INSET: f32 = 6.0;
const ICON: f32 = 20.0;
const BEST_ICON: f32 = 32.0;
const TEXT_LEFT: f32 = 52.0;
const BEST_TEXT_LEFT: f32 = 62.0;
/// Room on the right of a file's row for its size and when it changed.
const META: f32 = 150.0;
/// The key that looks for what is typed on the web, said on its row (see `procedure`).
const WEB_KEY: &str = "Alt+Enter";
/// How far down its screen's room the sheet's top is.
const DOWN: f32 = 0.16;
/// The most that may be typed (UTF-16 units).
const TYPED_MOST: usize = 260;
/// How long a name moves from where it was to where it is as the order changes (as a list reorders), and how long one
/// not shown before takes to come up (as a small thing comes). With Windows' animation effects off, the names are in
/// their places at once, one not shown before fading in there.
const SLIDE_FOR: Duration = crate::ui::motion::STANDARD;
const COME_UP_FOR: Duration = crate::ui::motion::STANDARD;

/// The orders the files and folders can be put in, as the menu offers them.
const SORTS: [Sort; 4] = [Sort::Match, Sort::Written, Sort::Name, Sort::Size];

/// How far the order's button is from the sheet's right edge, and at the least from the kinds before it (DIPs).
const SORT_RIGHT: f32 = 14.0;
const SORT_GAP: f32 = 8.0;
/// The scope's button (see `Finder::paint_scope`): the room inside it before its icon and after its chevron, its icon
/// and its chevron, between them and its name; the widest its name is shown (DIPs).
const SCOPE_PAD: f32 = 8.0;
const SCOPE_ICON: f32 = 15.0;
const SCOPE_CHEVRON: f32 = 13.0;
const SCOPE_SPACE: f32 = 5.0;
const SCOPE_NAME_MOST: f32 = 110.0;
/// Room on the right of a paired PC's row for its fetch button, and how wide that is (DIPs).
const FETCH_ROOM: f32 = 36.0;
const FETCH: f32 = 30.0;

/// How long a word that something was done (copied) stays in the foot.
const TOLD_FOR: std::time::Duration = std::time::Duration::from_millis(1600);

/// Its window, made with its thread when it is first asked for (see `toggle`).
static WINDOW: OnceLock<Option<isize>> = OnceLock::new();

/// Shows the search window, or hides it where it is up in front: from any thread (the shortcut's, the workbench's).
pub fn toggle() {
    post(TOGGLE);
}

/// Shows the search window, and the first name in it that may be looked at larger looked at, as its preview's shortcut
/// there does: from any thread (the guide's, which shows the shortcut).
pub fn preview() {
    post(PREVIEW);
}

/// Tells its window `message`, made with its thread first where it is not yet.
fn post(message: u32) {
    let made = WINDOW.get_or_init(|| {
        let (sender, made) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("glance: search window".into()).spawn(move || run(sender)).ok()?;
        made.recv().ok().flatten()
    });
    if let Some(hwnd) = *made {
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0)) };
    }
}

/// Whether it is in front (the keyboard's): its keys its own, the preview's shortcut among them.
pub fn in_front() -> bool {
    WINDOW.get().copied().flatten().is_some_and(|hwnd| unsafe { GetForegroundWindow() }.0 as isize == hwnd)
}

/// What is asked of the finding thread: what is typed, in which view, the files all or not, in which language, and what
/// a web search of it is made with; its
/// number (an answer to an older one is not shown), and whether what is picked goes back to the first.
struct Asked {
    number: u64,
    typed: String,
    view: View,
    expanded: bool,
    order: crate::search::Order,
    lang: Lang,
    web: WebSearch,
    fresh: bool,
    /// Whether this PC's own are looked for (not where the scope is a paired PC alone).
    here: bool,
}

/// What the finding thread found last: for which asking, and whether it was a fresh one.
static ANSWER: Mutex<Option<(u64, bool, Shown)>> = Mutex::new(None);

/// The asking last made (see `Finder::ask`), and the files and folders found told of since the window last took them:
/// for which asking each, its path, its size and when it changed.
static ASKED: AtomicU64 = AtomicU64::new(0);
static TOLD_OF: Mutex<Vec<Told>> = Mutex::new(Vec::new());

/// The files and folders moved to the Recycle Bin from a row, or put back from it, since the window last looked: each
/// one's path, whether it was put back (else moved there), whether that was done, when it was asked (a file time), and
/// what the Recycle Bin holds it as, moved there (see `disk::act::recycled`).
static RECYCLED: Mutex<Vec<Recycled>> = Mutex::new(Vec::new());
type Recycled = (PathBuf, bool, bool, i64, Option<PathBuf>);
type Told = (u64, PathBuf, (u64, SystemTime));

/// What is `told` of files and folders found (see `tell`) taken into `shown` (found for the asking `shown_for`,
/// `asked` the last): what is told of those found for what was last asked, not shown yet (told before they came),
/// kept till they are; what is told of an asking before let go of. Whether anything was taken in.
fn take_told(told: &mut Vec<Told>, shown: &mut Shown, shown_for: u64, asked: u64) -> bool {
    let mut taken = false;
    told.retain(|(number, path, stat)| {
        if *number == shown_for && *number == asked {
            shown.told(path, *stat);
            taken = true;
            return false;
        }
        *number == asked
    });
    taken
}

/// What the preview's shortcut does (see `Finder::preview`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Previewing {
    /// The look up from it goes.
    Close,
    /// The name picked is looked at larger.
    Open,
    /// What is typed is not found yet (what shows is of what was typed before): what it finds picked is looked at
    /// larger as it comes.
    WhenFound,
    /// Pressed again before it came: not.
    Not,
}

/// What the preview's shortcut does: its look up (`looking`), what shows found for what was last asked or not
/// (`found`), it pressed already as that is found (`waiting`).
fn previewing(looking: bool, found: bool, waiting: bool) -> Previewing {
    match (looking, found, waiting) {
        (true, ..) => Previewing::Close,
        (false, true, _) => Previewing::Open,
        (false, false, false) => Previewing::WhenFound,
        (false, false, true) => Previewing::Not,
    }
}

/// How long what is told of the files found gathers before the window is told (it is drawn again as it is).
const TELL_EVERY: Duration = Duration::from_millis(100);

/// What is asked looked for, the latest only (those asked meanwhile left), and the window told as it is found; the
/// files and folders found then told of (see `tell`).
fn work(asks: Receiver<Asked>, hwnd: isize, tells: Sender<(u64, Vec<(PathBuf, bool)>)>) {
    while let Ok(mut asked) = asks.recv() {
        while let Ok(newer) = asks.try_recv() {
            asked = Asked { fresh: asked.fresh || newer.fresh, ..newer };
        }
        let programs = crate::station::found::all().unwrap_or_default();
        let notes = crate::notes::listed();
        let held = run::shown();
        let lately = crate::station::recent::shown();
        let files = |query: &crate::search::Query, most: usize| crate::search::find(query, most);
        let sources = Sources { programs: &programs, notes: &notes, held: &held.items, tags: &held.tags, lately: &lately, files: &files, lang: asked.lang, web: asked.web };
        let shown = if asked.here { results::gather(&asked.typed, asked.view, asked.expanded, asked.order, &sources) } else { Shown::default() };
        let paths = shown.paths();
        *ANSWER.lock().unwrap() = Some((asked.number, asked.fresh, shown));
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), FOUND, WPARAM(0), LPARAM(0)) };
        if !paths.is_empty() {
            let _ = tells.send((asked.number, paths));
        }
    }
}

/// The files and folders found told of (each one's size and when it changed), on a thread of their own: what is found
/// shows at once, a drive slow to answer (a USB drive busy) holds nothing of it. The latest asking's only, left as
/// another is asked; the window told as they gather.
fn tell(asks: Receiver<(u64, Vec<(PathBuf, bool)>)>, hwnd: isize) {
    while let Ok(mut asked) = asks.recv() {
        while let Ok(newer) = asks.try_recv() {
            asked = newer;
        }
        let (number, paths) = asked;
        let mut since = Instant::now();
        let mut gathered = false;
        for (path, _) in paths {
            if ASKED.load(Ordering::Acquire) != number {
                break;
            }
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let Ok(changed) = meta.modified() else { continue };
            TOLD_OF.lock().unwrap().push((number, path, (meta.len(), changed)));
            gathered = true;
            if since.elapsed() >= TELL_EVERY {
                since = Instant::now();
                gathered = false;
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), TOLD, WPARAM(0), LPARAM(0)) };
            }
        }
        if gathered {
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), TOLD, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// The window's thread: its window made (told to `made`), and its messages run till Glance ends.
fn run(made: Sender<Option<isize>>) {
    // (The shell, which opens what is chosen, expects a single-threaded apartment.)
    let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
    // (Its device taken up as it is first drawn, its own screen's: see `Finder::draw`.)
    let Some(hwnd) = (unsafe { make_window() }) else {
        let _ = made.send(None);
        return;
    };
    let (asks, asked) = std::sync::mpsc::channel();
    let to = hwnd.0 as isize;
    let (tells, told) = std::sync::mpsc::channel();
    let finding = std::thread::Builder::new().name("glance: search finding".into()).spawn(move || work(asked, to, tells));
    let telling = std::thread::Builder::new().name("glance: search files told".into()).spawn(move || tell(told, to));
    if finding.is_err() || telling.is_err() {
        let _ = made.send(None);
        return;
    }
    FINDER.with(|finder| *finder.borrow_mut() = Some(Finder::new(hwnd, asks)));
    // (Told as what paired PCs found, or a fetch from one, changes.)
    seek::watch(move || {
        let _ = unsafe { PostMessageW(Some(HWND(to as *mut _)), PAIRED, WPARAM(0), LPARAM(0)) };
    });
    let _ = made.send(Some(hwnd.0 as isize));
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // A menu up takes its own messages (see `menu::Menu`).
            if with(|finder| finder.menu_message(&msg)).unwrap_or(false) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            with(Finder::menu_left);
        }
    }
}

unsafe fn make_window() -> Option<HWND> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let class = w!("GlanceSearch");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: module.into(), lpszClassName: class, ..Default::default() });
        // Not layered: the compositor gives a layered window nothing of the screen behind to frost.
        let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, class, w!("Glance"), WS_POPUP, 0, 0, 1, 1, None, None, Some(module.into()), None).ok()?;
        // (It shows and goes at once, with no fade of the system's.)
        let disabled = windows::core::BOOL::from(true);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &disabled as *const _ as *const _, size_of::<windows::core::BOOL>() as u32);
        Some(hwnd)
    }
}

thread_local! {
    static FINDER: RefCell<Option<Finder>> = const { RefCell::new(None) };
}

/// `act` with the window's state, where it is not in use already (a message sent to the window while it acts, as
/// showing it sends some).
fn with<R>(act: impl FnOnce(&mut Finder) -> R) -> Option<R> {
    FINDER.with(|finder| finder.try_borrow_mut().ok().and_then(|mut finder| finder.as_mut().map(act)))
}

/// What the window shows: what is drawn, or (glass, Windows 11) that over a pane of the screen behind it frosted by
/// the compositor.
enum Drawn {
    Plain(Surface),
    Frosted(crate::ui::glass::Frosted),
}

/// What a place on the sheet is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Field,
    Clear,
    Chip(View),
    /// The button that offers the orders the files and folders can be put in.
    Sort,
    /// Its arrows, which put them the other way.
    Turn,
    /// A name, by its place among the names shown.
    Row(usize),
    ShowAll,
    /// A paired PC's 显示全部, by its heading's place among theirs.
    ShowPc(usize),
    /// The thumb of the list's bar.
    Thumb,
    /// The button choosing where it looks.
    Scope,
    /// A paired PC's row's fetch button, by the row's place among the names shown.
    Fetch(usize),
    /// A file's or folder's row's button (see `RowButton`), by the row's place among the names shown.
    Button(usize, RowButton),
    /// The foot's buttons stopping the search of what files hold, and going on with it; its button putting back what
    /// was moved to the Recycle Bin.
    Pause,
    GoOn,
    Undo,
    /// The foot's answer to a fetch asked about: fetched, or not.
    Go,
    Stop,
    Sheet,
}

impl Hit {
    /// The row it is of, by its place among the names shown (a row's, or one of its buttons').
    fn row(self) -> Option<usize> {
        match self {
            Hit::Row(row) | Hit::Fetch(row) | Hit::Button(row, _) => Some(row),
            _ => None,
        }
    }
}

/// A button a file's or folder's row shows at its right as it is picked or under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowButton {
    Reveal,
    Terminal,
    Copy,
    CopyPath,
    Delete,
}

impl RowButton {
    /// Those a row shows: a folder's no copy of itself (copied, its path is).
    fn of(folder: bool) -> Vec<RowButton> {
        let mut buttons = vec![RowButton::Reveal, RowButton::Terminal];
        if !folder {
            buttons.push(RowButton::Copy);
        }
        buttons.extend([RowButton::CopyPath, RowButton::Delete]);
        buttons
    }

    fn act(self) -> Act {
        match self {
            RowButton::Reveal => Act::Show,
            RowButton::Terminal => Act::Terminal,
            RowButton::Copy => Act::Copy,
            RowButton::CopyPath => Act::CopyPath,
            RowButton::Delete => Act::Delete,
        }
    }

    fn icon(self) -> Icon {
        match self {
            RowButton::Reveal => Icon::FolderOpen,
            RowButton::Terminal => Icon::SquareTerminal,
            RowButton::Copy => Icon::Copy,
            RowButton::CopyPath => Icon::Clipboard,
            RowButton::Delete => Icon::Trash,
        }
    }

    fn said(self, lang: Lang) -> &'static str {
        match self {
            RowButton::Reveal => lang.pick("打开所在文件夹", "Open containing folder"),
            RowButton::Terminal => lang.pick("在终端中打开", "Open in Terminal"),
            RowButton::Copy => lang.pick("复制", "Copy"),
            RowButton::CopyPath => lang.pick("复制路径", "Copy path"),
            RowButton::Delete => lang.pick("删除", "Delete"),
        }
    }
}

/// What can be done with a name (from its menu, or by its keys).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Open,
    Admin,
    Show,
    Copy,
    CopyPath,
    /// A terminal opened in the folder (a file's: the one it is in).
    Terminal,
    /// Moved to the Recycle Bin, to be put back a moment from the foot.
    Delete,
    /// A folder shown in the disk organizer.
    Organize,
    /// A paired PC's fetched into the station (`Open`: fetched, then opened from there).
    Fetch,
    /// Looked at larger (see `ui::look`).
    Look,
    /// The programs holding the file shown, beside the window (see `ui::held`).
    InUse,
}

/// What a menu up is for: a name's (what can be done with it, and its place among those shown), the order, or the
/// scope (each it offers).
enum MenuOf {
    /// A name's: what each choice does, and the name it is for (by what it opens: rows move as more is found).
    Row(Vec<Act>, What),
    Sort,
    Scope(Vec<Scope>),
}

/// The names moving to their places as the order changed: where each was (sheet DIPs, see `row_places`), kept till what
/// is found in the new order comes (for that asking); then, as it is drawn, how far each is from where it now is, none
/// for one not shown before (it comes up there), and since when.
#[derive(Default)]
struct Slide {
    owed: Option<(u64, HashMap<What, f32>)>,
    moving: Option<(Instant, Vec<Option<f32>>)>,
}

/// Another kind chosen by hand: what was listed (its lines, what it said where it had none, the name picked, how far it
/// was scrolled, how tall it was drawn) goes from as `clear` as it was, from `start`, then what is found comes in from its
/// `side` (1, the right), as pages of a kind give way to each other (see `motion::Swap`), once it is there (`came`), the
/// sheet going to its height meanwhile.
struct Turned {
    lines: Vec<Line>,
    said: Option<String>,
    pick: usize,
    list: crate::ui::scroll::Scroll,
    tall: f32,
    side: f32,
    start: Instant,
    clear: f32,
    came: Option<Instant>,
}

/// How a list turned to shows: what was listed, as clear as that, or what is, `moved` of the way to its height.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Turning {
    Out(f32),
    In { opacity: f32, shift: f32, moved: f32 },
    Done,
}

impl Turned {
    /// On to `now`, what is found there or not (`found`).
    fn on(&mut self, found: bool, now: Instant) -> Turning {
        if self.came.is_none() && found && now.saturating_duration_since(self.start) >= self.out() {
            self.came = Some(now);
        }
        self.at(now)
    }

    fn out(&self) -> Duration {
        crate::ui::motion::SWAP_OUT.mul_f32(self.clear)
    }

    fn at(&self, now: Instant) -> Turning {
        use crate::ui::motion::{reduced, ENTER, LEAVE, MOVE, REDUCED, SWAP_IN, SWAP_SHIFT};
        let Some(came) = self.came else {
            let t = now.saturating_duration_since(self.start).as_secs_f32() / self.out().as_secs_f32().max(f32::EPSILON);
            return Turning::Out(self.clear * (1.0 - LEAVE.at(t.min(1.0))));
        };
        let reduced = reduced();
        let t = now.saturating_duration_since(came).as_secs_f32() / if reduced { REDUCED } else { SWAP_IN }.as_secs_f32();
        if t >= 1.0 {
            return Turning::Done;
        }
        let opacity = ENTER.at(t);
        if reduced { Turning::In { opacity, shift: 0.0, moved: 1.0 } } else { Turning::In { opacity, shift: self.side * SWAP_SHIFT * (1.0 - opacity), moved: MOVE.at(t) } }
    }
}

/// How long it takes to go, closed: two thirds of how long it came in for, a fade's with Windows' animation effects off.
fn going_for() -> Duration {
    crate::ui::motion::leaving(if crate::ui::motion::reduced() { crate::ui::motion::REDUCED } else { crate::ui::motion::QUICK })
}

struct Finder {
    hwnd: HWND,
    /// Whether it is up: from `show` till `close`, shown once it can be (see `appear`). Not up, it draws nothing: what
    /// comes for it meanwhile (what was found, what is told of it, the look gone) is taken in for when it is next drawn.
    up: bool,
    /// Since when it has been coming in, opened (none: in): faded in as a small thing comes, its glass and all.
    came: Option<std::time::Instant>,
    /// Closed, since when it has been going, from as clear as it was then: fading, taking nothing, the front given back
    /// already (see `close`).
    leaving: Option<(std::time::Instant, f32)>,
    /// The device it draws with, its screen's, while it shows (none while it is hidden: see `close`).
    gfx: Option<Rc<Gfx>>,
    drawn: Option<Drawn>,
    /// Where its window takes the pointer: its sheet as tall as it is drawn, and the room for its shadow round it (the
    /// window is as tall as the sheet's tallest).
    footprint: gfx::Footprint,
    showing: Option<crate::ui::life::Showing>,
    skin: Skin,
    /// Dark or light, and how frosted its glass is (0–1), as the panel's would be over what is behind it (see `dress`).
    dark: bool,
    frost: f32,
    lang: Lang,
    scale: f32,
    /// The room round the sheet for its shadow (DIPs), and where the window is on the screen.
    room: f32,
    rect: RECT,
    typing: Typing,
    caret_on: bool,
    /// Words being put together by the input method (shown by it, where the field's hint would be).
    composing: bool,
    /// How far the field's words are scrolled left, to show the caret.
    shifted: f32,
    view: View,
    expanded: bool,
    /// The order its files and folders are put in (see `search::Order`): as last chosen, kept in the settings.
    order: crate::search::Order,
    /// What a web search is made with, as the settings have it.
    web: WebSearch,
    shown: Shown,
    asked: u64,
    /// The asking what is shown was found for.
    shown_for: u64,
    /// The preview's shortcut pressed before what was last asked was found: what it finds picked is looked at larger
    /// as it comes (see `previewing`).
    look_found: bool,
    /// What a key does with the name picked, pressed before what was last asked was found: done as it comes (see
    /// `act_by_key`); and the asking last made as a name was picked by its keys, of those shown.
    act_found: Option<Act>,
    picked_for: u64,
    asks: Sender<Asked>,
    /// The name picked (by its place among those shown), and how far the list is scrolled; whether it is to scroll to
    /// show the one picked when next drawn.
    pick: usize,
    list: crate::ui::scroll::Scroll,
    follow: bool,
    /// Its bar's room as it was last drawn (DIPs from the sheet's top: from where, how tall), whether the list is on its way
    /// still as the wheel or the keys sent it, and what was listed before another kind was chosen, while that gives way.
    bar: (f32, f32),
    scrolling: bool,
    turned: Option<Turned>,
    /// Where each thing drawn is (DIPs on the sheet), and the field's words' box and its caret.
    hits: Vec<(Rect, Hit)>,
    words: Rect,
    caret: Option<Rect>,
    /// What a button went down on, and where (screen px); whether words are being selected by the mouse.
    pressed: Option<(Hit, POINT)>,
    /// What the row pressed on (or a button of it) was as it was pressed: what is shown changing under the pointer
    /// meanwhile (more found, one gone), the release acts on nothing.
    pressed_on: Option<What>,
    /// How lit what the pointer is over, or just left, is, and how large what it holds down is drawn; and what it was
    /// over as the sheet was last drawn (what it is over, by the places drawn before).
    lights: crate::ui::motion::Lights<Hit>,
    over: Option<Hit>,
    selecting: bool,
    /// The presses in the field, to tell a double one.
    clicks: crate::ui::keys::Clicks,
    /// Where the pointer was last moved to (screen px): a name comes under a pointer that stays where it is as the
    /// list scrolls, and is not picked by that. And whether it is on the window, as Windows told it last (moved
    /// onto it, or gone off it: nothing of the sheet is under it then).
    pointer: POINT,
    pointer_on: bool,
    /// The mark of the kind chosen, sliding to it from the one chosen before, as the panel's tabs' do.
    marks: crate::ui::thumb::Dots<View>,
    menu: Option<(Menu, MenuOf)>,
    slide: Slide,
    /// What was in front before it was shown, given the front back as it is closed by its key.
    before: HWND,
    /// How many pictures had been made as it last drew, and whether a row waited for one.
    pictures: u64,
    waiting: bool,
    /// What was last done, said in the foot a moment.
    told: Option<(String, Instant)>,
    /// How tall the sheet is now (DIPs).
    height: f32,
    /// Each name looked at larger may be, by its place among those shown, in the look's order (see `preview`).
    looked: Vec<usize>,
    /// What each of those is known by to the look (see `relook`).
    looked_keys: Vec<u64>,
    /// The first name found that may be looked at larger to be, once one is (see `preview_first`).
    preview_owed: bool,
    /// Where it looks (see `results::Scope`), and the PCs paired as it was shown (each one's fingerprint and name).
    scope: Scope,
    paired: Vec<(String, String)>,
    /// This PC's own found (what `shown` is made of, with what paired PCs found: see `compose`).
    here: Shown,
    /// What was last asked of paired PCs (none, where nothing was), its number, and how each answered so far.
    others_asked: Option<(Vec<String>, serde_json::Value)>,
    others_job: u64,
    answers: Vec<(String, seek::Answer)>,
    /// The paired PCs whose all are shown (their 显示全部 pressed).
    others_all: Vec<String>,
    /// The fetches whose end was told in the foot.
    fetches_told: std::collections::HashSet<u64>,
    /// The fetch the foot asks about, as it was drawn.
    asking: Option<u64>,
    /// A fetch's ring turning as it was drawn (see `paint_fetch`).
    turning: bool,
    /// The hover card under the pointer: what it speaks of (a fetch button) and what it says; and the row last clicked
    /// and when (a paired PC's opens on a double click).
    tipped: Option<(Hit, String)>,
    clicked: Option<(What, Instant)>,
    /// The search of what files hold, and what it was asked for (see `search::content`): one at a time, ended as what is
    /// typed changes, or the window closes.
    scan: Option<(crate::search::Query, std::sync::Arc<crate::search::content::Scan>)>,
    /// How many of that search's finds are shown, where what is shown (`here`) is its finds for what was last asked:
    /// each taken once, as it comes, added to those shown.
    contents: Option<usize>,
    /// The files and folders moved to the Recycle Bin since it was shown (no longer shown), and the last of them, to be
    /// put back from the foot a moment: its path, when it was moved (a file time), and since when it may be put back,
    /// with what the Recycle Bin holds it as (none while it is being moved).
    gone: Vec<PathBuf>,
    undo: Option<(PathBuf, i64, Option<(Instant, PathBuf)>)>,
    /// The order's button and the PCs' as the pointer rests on them and leaves: the list under the one rested on opened
    /// so (what it lists is chosen by a press), gone as the pointer has left it and the list (see outputs::Rest).
    rests: [(Hit, crate::ui::outputs::Rest); 2],
}

impl Finder {
    fn new(hwnd: HWND, asks: Sender<Asked>) -> Self {
        Finder {
            hwnd,
            up: false,
            came: None,
            leaving: None,
            gfx: None,
            drawn: None,
            footprint: gfx::Footprint::of(hwnd),
            showing: None,
            skin: Skin::Fluent,
            dark: false,
            frost: 1.0,
            lang: Lang::Zh,
            scale: 1.0,
            room: SHADOW,
            rect: RECT::default(),
            typing: Typing::most(TYPED_MOST),
            caret_on: true,
            composing: false,
            shifted: 0.0,
            view: View::All,
            expanded: false,
            order: crate::search::Order::default(),
            web: WebSearch::default(),
            shown: Shown::default(),
            asked: 0,
            shown_for: 0,
            look_found: false,
            act_found: None,
            picked_for: 0,
            asks,
            pick: 0,
            list: Default::default(),
            bar: (0.0, 0.0),
            scrolling: false,
            turned: None,
            follow: false,
            hits: Vec::new(),
            words: Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
            caret: None,
            pressed: None,
            pressed_on: None,
            lights: Default::default(),
            over: None,
            selecting: false,
            clicks: Default::default(),
            pointer: POINT::default(),
            pointer_on: false,
            marks: crate::ui::thumb::Dots::new(),
            menu: None,
            slide: Slide::default(),
            before: HWND::default(),
            pictures: 0,
            waiting: false,
            told: None,
            height: 0.0,
            looked: Vec::new(),
            looked_keys: Vec::new(),
            preview_owed: false,
            rests: [(Hit::Sort, Default::default()), (Hit::Scope, Default::default())],
            scope: Scope::All,
            paired: Vec::new(),
            here: Shown::default(),
            others_asked: None,
            others_job: 0,
            answers: Vec::new(),
            others_all: Vec::new(),
            fetches_told: std::collections::HashSet::new(),
            asking: None,
            turning: false,
            tipped: None,
            clicked: None,
            scan: None,
            contents: None,
            gone: Vec::new(),
            undo: None,
        }
    }

    /// Whether it is on the screen, not on its way off it (see `leaving`).
    fn visible(&self) -> bool {
        self.leaving.is_none() && unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    fn toggle(&mut self) {
        if !self.visible() {
            self.show();
        } else if unsafe { GetForegroundWindow() } == self.hwnd {
            self.close(true);
        } else {
            self.come_forward();
        }
    }

    /// The skin, light or dark, and the language, as the panel has them now.
    fn look() -> (Skin, crate::ui::prefs::ThemePref, Lang) {
        let settings = crate::app().settings.lock().unwrap();
        let skin = Skin::named(&settings.skin);
        let pref = serde_json::from_value::<crate::ui::prefs::ThemePref>(settings.view["theme"].clone()).unwrap_or_default();
        (skin, pref, crate::update::language_in(&settings.view))
    }

    /// Dark or light, and how frosted, as the panel is dressed (see `panel::dress`): by the theme chosen, and where it
    /// follows the screen, by how light what is behind the sheet (`sheet`, physical px) is; frosted as much as that is
    /// busy, or clashes with the theme. (Glass always as frosted as it could be, it showed nothing of what was behind
    /// it, a sheet of white.) What is behind not to be read, as frosted as it may be.
    fn dress(&mut self, pref: crate::ui::prefs::ThemePref, sheet: RECT) {
        let behind = crate::ui::backdrop::Capture::take(sheet).and_then(|capture| capture.luminance(sheet, self.scale));
        let dark = theme::is_dark(pref, behind.map(|(mean, _)| mean));
        let frost = behind.map_or(1.0, |(mean, spread)| crate::ui::skins::frost(mean, spread, dark));
        if dark != self.dark {
            self.drawn = None;
        }
        (self.dark, self.frost) = (dark, frost);
    }

    fn show(&mut self) {
        // (Asked for as it goes: gone, and shown afresh, where the pointer is now.)
        if self.leaving.is_some() {
            self.hidden();
        }
        super::super::settings_window::guide::saw(super::super::settings_window::guide::Saw::Searched);
        let (skin, pref, lang) = Finder::look();
        if skin != self.skin {
            self.drawn = None;
        }
        (self.skin, self.lang) = (skin, lang);
        {
            let settings = crate::app().settings.lock().unwrap();
            (self.order, self.web) = (settings.search_order, settings.web_search);
        }
        // The drives indexed (once, from now, the machine settled or not), and the Start menu read again (as programs
        // come and go).
        crate::search::asked();
        let hwnd = self.hwnd.0 as isize;
        crate::station::found::look(move || {
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), LISTED, WPARAM(0), LPARAM(0)) };
        });
        // On the screen the pointer is on, in its middle, its top a little way down.
        let mut cursor = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cursor) };
        let Some(contact) = crate::mouse::monitor_at(cursor) else { return };
        // (A name the sheet comes up under the pointer on is not picked by that: only by the pointer moving. Nor is it
        // under the pointer till Windows tells it moved there.)
        self.pointer = cursor;
        self.pointer_on = false;
        self.scale = contact.scale;
        let scale = self.scale;
        let px = |dips: f32| (dips * scale).round() as i32;
        let work = contact.work;
        // The sheet (at its tallest), and round it the room for its shadow.
        let (sheet_w, sheet_h) = (px(WIDTH), px(Finder::tallest()));
        let sheet_left = (work.left + work.right - sheet_w) / 2;
        let sheet_top = (work.top + ((work.bottom - work.top) as f32 * DOWN) as i32).min(work.bottom - sheet_h).max(work.top);
        self.dress(pref, RECT { left: sheet_left, top: sheet_top, right: sheet_left + sheet_w, bottom: sheet_top + sheet_h });
        self.room = match skin {
            Skin::Glass => theme::room(&Theme::new(Skin::Glass, self.dark).shadows).max(SHADOW),
            _ => SHADOW,
        };
        let (left, top) = (sheet_left - px(self.room), sheet_top - px(self.room));
        self.rect = RECT { left, top, right: sheet_left + sheet_w + px(self.room), bottom: sheet_top + sheet_h + px(self.room) };
        // What was typed kept, all of it selected: typed over, or looked for again.
        self.typing.anchor = 0;
        self.typing.caret = self.typing.text.len();
        self.typing.follow = true;
        self.expanded = false;
        self.told = None;
        // (Where it looks back to every PC, as the PCs paired are now; what they find asked afresh.)
        self.paired = crate::pcs::listed().iter().map(|paired| (paired.fingerprint.clone(), paired.alias.clone())).collect();
        self.scope = Scope::All;
        self.others_asked = None;
        self.ask(true);
        self.before = unsafe { GetForegroundWindow() };
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), left, top, self.rect.right - left, self.rect.bottom - top, SWP_NOACTIVATE);
        }
        // (Shown, and in front, as it is drawn: see `appear`. Coming in as it is.)
        self.up = true;
        self.came = Some(std::time::Instant::now());
        self.draw();
        unsafe {
            let _ = SetTimer(Some(self.hwnd), CARET, GetCaretBlinkTime(), None);
            let _ = SetTimer(Some(self.hwnd), WATCH, WATCH_EVERY, None);
        }
    }

    /// Shown, in front, where it is hidden, once its window takes the pointer only where its sheet is drawn (`held`, see
    /// `gfx::Footprint::holds`). Its window is as tall as its tallest sheet: shown before, its region not given it (the
    /// system out of room for GDI's objects), it took the clicks under a short sheet, showing nothing there. Till then
    /// it is drawn as ever, hidden, its region asked for again each time, with each look it takes at the least (see
    /// `watch`).
    fn appear(&mut self, held: bool) {
        if !held || self.visible() {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
        crate::widget::own_window_changed(self.rect);
        if let Some(app) = crate::running() {
            app.controller.search_front(Some(self.hwnd));
        }
        self.come_forward();
    }

    /// In front, with the keyboard.
    fn come_forward(&mut self) {
        unsafe {
            if !SetForegroundWindow(self.hwnd).as_bool() {
                crate::journal::note("search: not let to the front");
            }
            let _ = SetFocus(Some(self.hwnd));
        }
        self.caret_on = true;
        self.draw();
    }

    /// Closed: the front given back at once to what had it before, where it is closed by its key (`give_back`) or has it
    /// still, the window fading after (see `leave`), hidden once it has.
    fn close(&mut self, give_back: bool) {
        let seen = self.seen();
        self.up = false;
        if let Some((menu, ..)) = self.menu.take() {
            menu.close();
        }
        if self.looking() {
            look::close();
        }
        self.look_found = false;
        self.act_found = None;
        // (A fetch asked about in its foot is not fetched, none answering it now. One to be opened once it came is only
        // kept: nothing opens long after, the window gone.)
        seek::stop_asking();
        seek::keep_only();
        if self.tipped.take().is_some() {
            crate::ui::tip::hide();
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), CARET);
            let _ = KillTimer(Some(self.hwnd), WATCH);
            let _ = KillTimer(Some(self.hwnd), RESTING);
        }
        crate::ui::motion::frames::forget(self.hwnd);
        self.pressed = None;
        self.selecting = false;
        self.list.let_go();
        self.preview_owed = false;
        self.came = None;
        let held = unsafe { GetForegroundWindow() } == self.hwnd;
        // (Shown and drawn: it goes from as clear as it is, clicks through it from now.)
        if self.drawn.is_some() && self.leaving.is_none() && unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            self.leaving = Some((std::time::Instant::now(), seen));
            self.click_through(true);
            crate::ui::motion::frames::every(self.hwnd, COMING);
        } else {
            self.hidden();
        }
        // (Opened something, it may have the front still, till that comes: given to what had it before, as Windows does
        // with a window hidden.)
        if (give_back || self.leaving.is_some()) && held && unsafe { IsWindow(Some(self.before)) }.as_bool() {
            unsafe {
                let _ = SetForegroundWindow(self.before);
            }
        }
    }

    /// Clicks let through its window as it goes, or taken again.
    fn click_through(&self, through: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT};
        let styles = (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if through { style | styles } else { style & !styles });
        }
    }

    /// Going, a frame on: fainter, hidden once it is gone.
    fn leave(&mut self) {
        let Some((since, _)) = self.leaving else { return };
        if since.elapsed() >= going_for() {
            self.hidden();
        } else {
            self.draw_now();
        }
    }

    /// Its window hidden, and what is only held while it shows let go of.
    fn hidden(&mut self) {
        if self.leaving.take().is_some() {
            self.click_through(false);
        }
        crate::ui::motion::frames::forget(self.hwnd);
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        // (Nothing of the files' contents read on with the window gone: searched again as it is next shown.)
        if let Some((_, scan)) = self.scan.take() {
            scan.end();
        }
        self.gone.clear();
        self.undo = None;
        self.turned = None;
        crate::widget::own_window_changed(self.rect);
        if let Some(app) = crate::running() {
            app.controller.search_front(None);
        }
        // (What it draws with let go of while it is hidden, and its device: one that no screen would be drawn for any
        // longer (see `gfx::let_go_of_strays`) is let go of by its thread, which else kept that card awake for as long as
        // it was hidden, and so is one that none would be once the screens change as it is hidden (see `SCREENS`).)
        self.drawn = None;
        self.showing = None;
        self.gfx = None;
        gfx::let_go_of_strays();
    }

    /// The tallest the sheet may be (DIPs).
    fn tallest() -> f32 {
        FIELD + 1.0 + CHIPS + 1.0 + LIST_MOST + 1.0 + FOOT
    }

    /// What is typed looked for (again), in the view chosen: `fresh`, the first name picked once it is found.
    fn ask(&mut self, fresh: bool) {
        self.asked += 1;
        // (Something else asked: what was to be done with what it was before finds is not.)
        if fresh {
            self.act_found = None;
        }
        // (Typed on, or asked otherwise: what is found shows at once.)
        self.turned = None;
        ASKED.store(self.asked, Ordering::Release);
        // (What files hold searched for what is typed now alone: a search for something else ends.)
        let query = crate::search::Query::read(&self.typing.string());
        if self.scan.as_ref().is_some_and(|(asked, _)| *asked != query) {
            if let Some((_, scan)) = self.scan.take() {
                scan.end();
            }
        }
        if self.view == View::Contents {
            if self.scan.is_none() && self.scope.here() {
                let hwnd = self.hwnd.0 as isize;
                let told = move || {
                    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), CONTENTS, WPARAM(0), LPARAM(0)) };
                };
                self.scan = crate::search::content::start(&query, told).map(|scan| (query, scan));
                self.contents = None;
            }
            self.contents_found(fresh);
            return self.ask_others();
        }
        let _ = self.asks.send(Asked { number: self.asked, typed: self.typing.string(), view: self.view, expanded: self.expanded, order: self.order, lang: self.lang, web: self.web, fresh, here: self.scope.here() });
        self.ask_others();
    }

    /// What is typed looked for on the paired PCs the scope asks, in the view chosen, where that changed since they
    /// were last asked (what they found before let go of then).
    fn ask_others(&mut self) {
        let fingerprints: Vec<String> = self.paired.iter().map(|(pc, _)| pc.clone()).collect();
        let pcs = self.scope.asks(&fingerprints);
        let asked = results::asked_of_others(&self.typing.string(), self.view, self.order, results::others_most(&self.scope)).filter(|_| !pcs.is_empty()).map(|body| (pcs, body));
        if asked == self.others_asked {
            return;
        }
        self.others_job = match &asked {
            Some((pcs, body)) => seek::search(pcs, body.clone()),
            None => seek::search(&[], serde_json::Value::Null),
        };
        self.others_asked = asked;
        self.answers.clear();
        self.others_all.clear();
        self.compose();
    }

    /// What is shown made of this PC's own found and what paired PCs found (see `results::with_others`), the name
    /// picked kept by what it is.
    fn compose(&mut self) {
        let picked = self.picked().map(|row| row.what.clone());
        let names: HashMap<String, String> = self.paired.iter().map(|(pc, alias)| (pc.to_uppercase(), alias.clone())).collect();
        self.shown = results::with_others(&self.here, &self.scope, &self.answers, &names, &self.others_all);
        if let Some(at) = picked.and_then(|what| self.shown.rows().position(|row| row.what == what)) {
            self.pick = at;
        }
        self.relook();
    }

    /// The names that may be looked at larger, by their places among those shown, and each as the look shows it.
    fn lookable(&self) -> (Vec<usize>, Vec<look::Item>) {
        let lang = self.lang;
        let on_screen = self.rows_on_screen();
        let mut looked = Vec::new();
        let mut items = Vec::new();
        for (at, row) in self.shown.rows().enumerate() {
            if let Some(mut item) = looked_at(row, lang) {
                item.from = on_screen.iter().find(|(shown, _)| *shown == at).map(|(_, rect)| *rect);
                looked.push(at);
                items.push(item);
            }
        }
        (looked, items)
    }

    /// Looked at larger as what is shown changed: the look given the names it may go to now (where they changed), the
    /// one it shows kept; that one no longer shown, the look goes.
    fn relook(&mut self) {
        if !self.looking() {
            return;
        }
        let (looked, items) = self.lookable();
        let keys: Vec<u64> = items.iter().map(|item| item.key).collect();
        let shown = look::shown_for(self.hwnd);
        if !shown.is_some_and(|shown| keys.contains(&shown)) {
            self.looked.clear();
            self.looked_keys.clear();
            return look::close();
        }
        self.looked = looked;
        if keys != self.looked_keys {
            self.looked_keys = keys;
            look::show_among(items, shown.expect("shown"));
        }
    }

    /// What paired PCs found, or a fetch from one, changed: shown so, and a fetch ended told in the foot.
    fn others_changed(&mut self) {
        let answers = seek::answers(self.others_job);
        let changed = answers != self.answers;
        if changed {
            self.answers = answers;
            self.compose();
        }
        self.fetches_ended();
        if changed && self.visible() {
            return self.owed();
        }
        self.draw();
    }

    /// Each fetch of search's that ended since it was last looked at told in the foot (one that failed then let go of
    /// by search: one the disk organizer asked for is its own to tell).
    fn fetches_ended(&mut self) {
        let lang = self.lang;
        for fetch in seek::all_of(seek::By::Search) {
            let said = match fetch.state {
                seek::State::Came { item: Some(_), skipped, .. } if self.fetches_told.insert(fetch.job) => Some(fetched_said(skipped, lang)),
                seek::State::Failed(why) => {
                    seek::forget(fetch.job, seek::By::Search);
                    (why != seek::Unfetched::Stopped).then(|| unfetched_said(why, &self.alias_of(&fetch.pc), lang))
                }
                _ => None,
            };
            if let Some(said) = said.filter(|_| self.up) {
                self.told = Some((said, Instant::now()));
            }
        }
    }

    /// What the paired PC `pc` is called.
    fn alias_of(&self, pc: &str) -> String {
        self.paired.iter().find(|(paired, _)| paired.eq_ignore_ascii_case(pc)).map(|(_, alias)| alias.clone()).unwrap_or_else(|| pc.chars().take(8).collect())
    }

    /// What was found, if it is for what was last asked.
    fn found(&mut self) {
        let Some((number, fresh, mut shown)) = ANSWER.lock().unwrap().take() else { return };
        if number != self.asked {
            return;
        }
        shown.without(&self.gone);
        let picked = self.picked().map(|row| row.what.clone());
        // (Found in another order: each name moves from where it was. Found again otherwise, none does.)
        let slide_from = match self.slide.owed.take() {
            Some((asked, from)) if asked == number => Some(from),
            _ => None,
        };
        self.slide.moving = None;
        // (A name the user picked since it was asked stays picked, where it is still found, and so does its look.)
        let chosen = self.picked_for == number;
        // (What is looked at larger is of the list as it was: a list found afresh, it goes.)
        if fresh && !chosen && self.looking() {
            look::close();
        }
        // (Found again: its files told of as before, till they are told of again.)
        let was = std::mem::replace(&mut self.here, shown);
        self.contents = None;
        self.shown_for = number;
        self.here.told_as(&was);
        // (Told of before it came: see `told`.)
        self.take_told();
        self.compose();
        // (Found again as it was, the same name stays picked.)
        let again = (!fresh || chosen).then(|| picked.and_then(|what| self.shown.rows().position(|row| row.what == what))).flatten();
        self.pick = again.unwrap_or(0);
        if fresh && again.is_none() {
            self.list.to(0.0);
        }
        self.follow = true;
        if let Some(from) = slide_from {
            let now = self.row_places();
            let moved = self.shown.rows().zip(now).map(|(row, (_, at))| from.get(&row.what).map(|was| was - at)).collect();
            self.slide.moving = Some((Instant::now(), moved));
        }
        self.owed();
    }

    /// What files hold found so far (see `search::content`), shown for what was last asked: the name picked kept where
    /// it is still shown (`fresh`, the first picked).
    fn contents_found(&mut self, fresh: bool) {
        let picked = self.picked().map(|row| row.what.clone());
        // (Those shown kept, where they are of what was last asked: only what was found since is added.)
        let from = self.contents.filter(|_| self.shown_for == self.asked);
        let more = self.scan.as_ref().map_or_else(Vec::new, |(_, scan)| scan.hits_from(from.unwrap_or(0)));
        if from.is_some() && more.is_empty() {
            // (Nothing more found: only how far it is is drawn.)
            return self.owed();
        }
        if from.is_none() {
            self.here = Shown::default();
        }
        self.contents = Some(from.unwrap_or(0) + more.len());
        let mut more = results::contents_shown(&more);
        more.without(&self.gone);
        self.here.total += more.total;
        self.here.lines.extend(more.lines);
        self.shown_for = self.asked;
        self.compose();
        let again = (!fresh || self.picked_for == self.asked).then(|| picked.and_then(|what| self.shown.rows().position(|row| row.what == what))).flatten();
        self.pick = again.unwrap_or(0);
        if fresh && again.is_none() {
            self.list.to(0.0);
            self.follow = true;
        }
        self.owed();
    }

    /// What the search of files' contents found, or how far it is, told: shown where it is.
    fn contents_told(&mut self) {
        if self.view == View::Contents && self.scan.is_some() {
            self.contents_found(false);
        }
    }

    /// What was asked for before it could be done (a look, a key's act, the first name looked at as the window is
    /// called up for a look) done, as what it is done with is there (see `settled`); drawn.
    fn owed(&mut self) {
        if self.settled() {
            // (Asked to be looked at larger before it came: what it found picked is.)
            if std::mem::take(&mut self.look_found) {
                self.preview();
            }
            if let Some(act) = self.act_found.take() {
                return self.act(act);
            }
        }
        self.draw();
        if self.preview_owed {
            self.preview_first();
        }
    }

    /// The files and folders found told of (see `tell`), drawn so.
    fn told(&mut self) {
        if self.take_told() {
            self.draw();
        }
    }

    /// What is told of the files and folders shown (see `tell`) taken in (see `take_told`).
    fn take_told(&mut self) -> bool {
        let taken = take_told(&mut TOLD_OF.lock().unwrap(), &mut self.here, self.shown_for, self.asked);
        if taken {
            self.compose();
        }
        taken
    }

    fn rows(&self) -> usize {
        self.shown.rows().count()
    }

    /// The name at `row` picked by the user (a click, a key, the look moved): kept picked as what was last asked is
    /// found (see `found`), and what a key asks done with it at once (see `act_by_key`).
    fn pick_by_user(&mut self, row: usize) {
        self.pick = row;
        self.picked_for = self.asked;
    }

    /// Whether what is shown is all there is to pick from for what was last asked: this PC's found, and, where none of
    /// it is shown, each paired PC asked answered (a PC searched alone: what it found is all there is).
    fn settled(&self) -> bool {
        let answered = |pc: &String| self.answers.iter().any(|(answered, _)| answered.eq_ignore_ascii_case(pc));
        self.shown_for == self.asked && (self.rows() > 0 || self.others_asked.as_ref().is_none_or(|(pcs, _)| pcs.iter().all(answered)))
    }

    fn picked(&self) -> Option<&Row> {
        self.shown.rows().nth(self.pick)
    }

    /// The files and folders put in `order`, kept for next time, and looked for again in it: each name shown moves from
    /// where it is to where it comes (see `Slide`).
    fn put_in(&mut self, order: Order) {
        if order == self.order {
            return;
        }
        self.order = order;
        crate::app().change(|settings| settings.search_order = order);
        // (From where each is drawn: on its way still, should the order have changed a moment ago.)
        let offsets = self.offsets().map(|(offsets, _)| offsets);
        let from = self.row_places().into_iter().enumerate().map(|(at, (what, y))| (what, y + offsets.as_ref().and_then(|offsets| offsets.get(at).copied().flatten()).unwrap_or(0.0))).collect();
        self.ask(true);
        self.slide.owed = Some((self.asked, from));
    }

    /// Whether what it shows is put in the order chosen: files and folders found for what is typed (not those that came
    /// lately, shown newest first with nothing typed, nor a kind of other things).
    fn ordering(&self) -> bool {
        self.view.sorts() && !self.typing.string().trim().is_empty()
    }

    /// Where each name shown is on the sheet (DIPs, its top), as the list is scrolled now: by what it opens.
    fn row_places(&self) -> Vec<(What, f32)> {
        let mut y = FIELD + 1.0 + CHIPS + 1.0 + LIST_PAD - self.list.at();
        let mut places = Vec::new();
        for line in &self.shown.lines {
            if let Line::Row(row, _) = line {
                places.push((row.what.clone(), y));
            }
            y += Finder::line_height(line);
        }
        places
    }

    /// How far each name still is from its place (DIPs), and how far one not shown before has come up (0 to 1), as
    /// they move (see `Slide`); none, once all are there.
    fn sliding(&mut self) -> Option<(Vec<Option<f32>>, f32)> {
        let offsets = self.offsets();
        if offsets.is_none() {
            self.slide.moving = None;
        }
        offsets
    }

    /// As `sliding` says, now, without letting go of the move once it is over.
    fn offsets(&self) -> Option<(Vec<Option<f32>>, f32)> {
        use crate::ui::motion::{reduced, ENTER, MOVE, REDUCED};
        let (began, moved) = self.slide.moving.as_ref()?;
        let gone = began.elapsed();
        let (slide, come) = if reduced() { (Duration::ZERO, REDUCED) } else { (SLIDE_FOR, COME_UP_FOR) };
        if gone >= slide.max(come) {
            return None;
        }
        let left = if slide.is_zero() { 0.0 } else { 1.0 - MOVE.at(gone.as_secs_f32() / slide.as_secs_f32()) };
        let up = ENTER.at(gone.as_secs_f32() / come.as_secs_f32());
        Some((moved.iter().map(|by| by.map(|by| by * left)).collect(), up))
    }

    /// The list of the orders, under its button: each, the one chosen marked and the way it goes said, the way each
    /// other goes first said under it.
    fn sort_menu(&mut self, looked: bool) {
        let Some(r) = self.hits.iter().find(|(_, hit)| *hit == Hit::Sort).map(|(r, _)| *r) else { return };
        let lang = self.lang;
        let items = SORTS
            .iter()
            .map(|&by| {
                let on = by == self.order.by;
                let mut item = Item::new(sort_said(by, lang), None, on, false);
                item.detail = way_said(by, on && self.order.reversed, lang).map(|way| match on {
                    true => format!("{way}{}", lang.pick("，再选反转", ", select again to reverse")).into(),
                    false => way.into(),
                });
                item
            })
            .collect();
        let (room, scale) = (self.room, self.scale);
        let px = |dips: f32| (dips * scale).round() as i32;
        let button = RECT { left: self.rect.left + px(room + r.x), top: self.rect.top + px(room + r.y), right: self.rect.left + px(room + r.x + r.w), bottom: self.rect.top + px(room + r.y + r.h) };
        if let Some(menu) = self.picker(items, button, looked) {
            self.menu = Some((menu, MenuOf::Sort));
            self.draw();
        }
    }

    /// The list of where it may look, under its button: every PC, this PC, each PC paired (one not reached at its last
    /// hello said so, and chosen all the same).
    fn scope_menu(&mut self, looked: bool) {
        let Some(r) = self.hits.iter().find(|(_, hit)| *hit == Hit::Scope).map(|(r, _)| *r) else { return };
        let lang = self.lang;
        let mut scopes = vec![Scope::All, Scope::Here];
        scopes.extend(self.paired.iter().map(|(pc, _)| Scope::Pc(pc.clone())));
        let items = scopes
            .iter()
            .map(|scope| {
                let mut item = Item::new(self.scope_said(scope), Some(Mark::Icon(Icon::Monitor)), *scope == self.scope, false);
                if let Scope::Pc(pc) = scope {
                    let reached = crate::pcs::machine(pc, |machine| crate::pcs::reached(Some(machine))).unwrap_or(true);
                    item.detail = (!reached).then(|| lang.pick("未连接", "Not connected").into());
                }
                item
            })
            .collect();
        let (room, scale) = (self.room, self.scale);
        let px = |dips: f32| (dips * scale).round() as i32;
        let button = RECT { left: self.rect.left + px(room + r.x), top: self.rect.top + px(room + r.y), right: self.rect.left + px(room + r.x + r.w), bottom: self.rect.top + px(room + r.y + r.h) };
        if let Some(menu) = self.picker(items, button, looked) {
            self.menu = Some((menu, MenuOf::Scope(scopes)));
            self.draw();
        }
    }

    /// A list of items under its button at utton (on the screen): opened by a press, in front with the keyboard;
    /// by the pointer resting there (looked), the keys left to what is typed.
    fn picker(&self, items: Vec<Item<'static>>, button: RECT, looked: bool) -> Option<Menu> {
        let look = Look::of(self.skin, self.dark);
        if looked { Menu::open_picker_looked(items, look, button, false) } else { Menu::open_picker(items, look, button, None, false) }
    }

    /// The pointer as it rests on the order's button or the PCs' and leaves them: the list under the one it rested on
    /// opened, none being up (see outputs::Rest); one opened so gone once the pointer has left it, its button and the
    /// way between (see Menu::pointer_left). Followed every RESTING_EVERY while either is to come.
    fn follow_rests(&mut self) {
        let now = Instant::now();
        if self.menu.as_mut().and_then(|(menu, _)| menu.pointer_left()) == Some(true) {
            self.end_menu(None);
        }
        // (Where the pointer is on the screen, not as this window was last told: a list up takes the pointer from it.)
        let mut cursor = POINT::default();
        let hovered = unsafe { GetCursorPos(&mut cursor) }.ok().and_then(|_| {
            let (x, y) = self.on_sheet(cursor);
            self.hit_at(x, y)
        });
        let visible = self.visible();
        let mut waiting = self.menu.as_ref().is_some_and(|(menu, _)| menu.looked());
        let mut rested = None;
        for (hit, rest) in &mut self.rests {
            // (The pointer on a button is on it while its own list is up: pressed, or chosen from, the list is opened by
            // resting there no more till the pointer has left. Another list up, it is off every button.)
            let up = matches!((&self.menu, *hit), (Some((_, MenuOf::Sort)), Hit::Sort) | (Some((_, MenuOf::Scope(_))), Hit::Scope));
            let other = self.menu.is_some() && !up;
            match rest.follow(visible && !other && hovered == Some(*hit), false, up, now) {
                crate::ui::outputs::Act::Open => rested = Some(*hit),
                crate::ui::outputs::Act::Wait(_) if !up => waiting = true,
                _ => {}
            }
        }
        match rested {
            Some(Hit::Sort) => self.sort_menu(true),
            Some(Hit::Scope) => self.scope_menu(true),
            _ => {}
        }
        waiting |= self.menu.as_ref().is_some_and(|(menu, _)| menu.looked());
        unsafe {
            if waiting {
                let _ = SetTimer(Some(self.hwnd), RESTING, RESTING_EVERY, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), RESTING);
            }
        }
    }

    /// The order's button or the PCs' (hit) pressed: its list opened in front, with the keyboard, or left up where
    /// resting there opened it; not opened by resting there again till the pointer leaves.
    fn press_picker(&mut self, hit: Hit) {
        if let Some((_, rest)) = self.rests.iter_mut().find(|(of, _)| *of == hit) {
            rest.pressed();
        }
        let up = match (&self.menu, hit) {
            (Some((_, MenuOf::Sort)), Hit::Sort) | (Some((_, MenuOf::Scope(_))), Hit::Scope) => true,
            _ => false,
        };
        // (Its list up as the pointer rested on it: pressed, it is in front, its keys its own, as one a press opens.)
        if up {
            if let Some((menu, _)) = self.menu.as_mut() {
                menu.take_front();
            }
            self.draw();
            return;
        }
        match hit {
            Hit::Sort => self.sort_menu(false),
            _ => self.scope_menu(false),
        }
    }

    /// What a scope is called (its button, its list).
    fn scope_said(&self, scope: &Scope) -> String {
        match scope {
            Scope::All => self.lang.pick("所有电脑", "All PCs").into(),
            Scope::Here => self.lang.pick("本机", "This PC").into(),
            Scope::Pc(pc) => self.alias_of(pc),
        }
    }

    /// Where it looks chosen, looked for again there. A paired PC alone has none of the apps, settings and Glance's own:
    /// a view of those goes back to all.
    fn choose_scope(&mut self, scope: Scope) {
        if scope == self.scope {
            return self.draw();
        }
        self.scope = scope;
        if !self.takes(self.view) {
            self.view = View::All;
        }
        self.expanded = false;
        self.ask(true);
        self.draw();
    }

    /// Whether `view` may be chosen where it looks now: all but apps and settings and Glance's own, for a paired PC
    /// alone.
    fn takes(&self, view: View) -> bool {
        !(matches!(self.scope, Scope::Pc(_)) && matches!(view, View::Programs | View::Glance | View::Contents))
    }

    /// What it lists now, giving way to what is chosen next, `side` of it (see `Turned`): on its way in still, from as
    /// clear as it is.
    fn turned_from(&self, side: f32) -> Turned {
        let now = Instant::now();
        let clear = match self.turned.as_ref().map(|turned| turned.at(now)) {
            Some(Turning::Out(opacity) | Turning::In { opacity, .. }) => opacity,
            _ => 1.0,
        };
        let was = self.turned.as_ref().filter(|turned| matches!(turned.at(now), Turning::Out(_)));
        let mut list = crate::ui::scroll::Scroll::default();
        list.within(f32::MAX);
        list.to(was.map_or(self.list.at(), |was| was.list.at()));
        Turned {
            lines: was.map_or_else(|| self.shown.lines.clone(), |was| was.lines.clone()),
            said: was.map_or_else(|| self.empty_said(), |was| was.said.clone()),
            pick: was.map_or(self.pick, |was| was.pick),
            tall: self.list_drawn(),
            list,
            side,
            start: now,
            clear,
            came: None,
        }
    }

    /// The view `view` chosen, looked for again.
    fn choose(&mut self, view: View) {
        if !self.takes(view) {
            return;
        }
        if view != self.view {
            // (To the side its chip is on.)
            let side = View::EVERY.iter().position(|one| *one == view) > View::EVERY.iter().position(|one| *one == self.view);
            let turned = self.turned_from(if side { 1.0 } else { -1.0 });
            self.view = view;
            self.expanded = false;
            self.ask(true);
            self.turned = Some(turned);
        }
        self.draw();
    }

    // ----- Drawing -----

    /// Its menus' colours, its corners as round as the panel's (a sheet as large as a panel, not a menu).
    fn colours(&self, frosted: bool) -> Colours {
        Colours { radius: Theme::new(self.skin, self.dark).radius, ..Colours::new(Look::of(self.skin, self.dark).frosted(self.frost, true), frosted) }
    }

    /// The faces it is written in: the skin's (Windows' own for Windows 11's).
    fn font(&self, size: f32, weight: f32) -> Font {
        let family = match self.skin {
            Skin::Fluent => Family::Segoe,
            skin => Theme::new(skin, self.dark).body.family,
        };
        Font::new(family, size, weight)
    }

    /// How tall the list's lines are, each (DIPs).
    fn line_height(line: &Line) -> f32 {
        match line {
            Line::Head(..) => HEAD,
            Line::Row(_, true) => BEST,
            Line::Row(row, false) if row.line.is_some() => CONTENT_ROW,
            Line::Row(_, false) => ROW,
            Line::Others(_) => OTHERS,
            Line::Pc(_) => HEAD,
        }
    }

    /// What the list says where it holds no names: nothing found for what is typed; for a paired PC alone, that a name
    /// is to be typed, that it is still searched, or that it could not be. None: nothing to say (nothing typed).
    fn empty_said(&self) -> Option<String> {
        let typed = self.typing.string();
        let typed = typed.trim();
        let lang = self.lang;
        if let Scope::Pc(pc) = &self.scope {
            let alias = self.alias_of(pc);
            let answered = self.answers.iter().any(|(answered, _)| answered.eq_ignore_ascii_case(pc));
            let why = self.answers.iter().find(|(answered, _)| answered.eq_ignore_ascii_case(pc)).and_then(|(_, answer)| match answer {
                seek::Answer::Unsearched(why) => Some(*why),
                _ => None,
            });
            let unsearched = why.is_some();
            if !typed.is_empty() && why == Some(seek::Unsearched::IndexOff) {
                return Some(match lang {
                    Lang::Zh => format!("{alias} 的文件索引已关闭"),
                    Lang::En => format!("File index is off on {alias}"),
                });
            }
            return Some(match (typed.is_empty(), answered, unsearched, lang) {
                (true, .., Lang::Zh) => format!("输入名称以搜索 {alias} 上的文件"),
                (true, .., Lang::En) => format!("Type a name to search files on {alias}"),
                (false, false, _, Lang::Zh) => format!("正在搜索 {alias}"),
                (false, false, _, Lang::En) => format!("Searching {alias}"),
                (false, true, true, Lang::Zh) => format!("未能搜索 {alias}"),
                (false, true, true, Lang::En) => format!("Couldn't search {alias}"),
                (false, true, false, Lang::Zh) => format!("{alias} 上未找到与“{typed}”相符的项目"),
                (false, true, false, Lang::En) => format!("Nothing found for \u{201C}{typed}\u{201D} on {alias}"),
            });
        }
        if self.view == View::Contents {
            use crate::search::content::State;
            let state = self.scan.as_ref().map(|(_, scan)| scan.progress().state);
            return Some(match (typed.is_empty(), state, lang) {
                (true, _, Lang::Zh) => "输入文字以搜索文件内容".into(),
                (true, _, Lang::En) => "Type to search file contents".into(),
                (false, None, Lang::Zh) => "输入要在文件中查找的文字".into(),
                (false, None, Lang::En) => "Type words to look for in files".into(),
                (false, Some(State::Listing | State::Reading), Lang::Zh) => "正在搜索文件内容".into(),
                (false, Some(State::Listing | State::Reading), Lang::En) => "Searching file contents".into(),
                (false, Some(State::Stopped), Lang::Zh) => format!("已停止，尚未找到含有“{typed}”的文件"),
                (false, Some(State::Stopped), Lang::En) => format!("Stopped. No file containing \u{201C}{typed}\u{201D} found so far"),
                (false, Some(State::Done), Lang::Zh) => format!("没有文件含有“{typed}”"),
                (false, Some(State::Done), Lang::En) => format!("No file contains \u{201C}{typed}\u{201D}"),
            });
        }
        (!typed.is_empty()).then(|| match lang {
            Lang::Zh => format!("未找到与“{typed}”相符的项目"),
            Lang::En => format!("Nothing found for \u{201C}{typed}\u{201D}"),
        })
    }

    /// How tall all the list's lines are (DIPs), and how tall the list is shown (no taller than `LIST_MOST`: it
    /// scrolls past that). Nothing found for what is typed, a line saying so.
    fn list_height(&self) -> (f32, f32) {
        if self.shown.lines.is_empty() {
            return (0.0, if self.empty_said().is_some() { NONE_FOUND } else { 0.0 });
        }
        let whole = self.shown.lines.iter().map(Finder::line_height).sum::<f32>() + 2.0 * LIST_PAD;
        (whole, whole.min(LIST_MOST))
    }

    fn draw(&mut self) {
        // (Closed, it holds no device, and takes none up for what comes late: what was found for what it last asked,
        // what is told of that, the look gone. Drawn then, it held its screen's for as long as it stayed hidden, which
        // no screen changing could let go of, and kept a card awake whose screen was unplugged meanwhile.)
        if self.up {
            self.draw_now();
        }
    }

    fn draw_now(&mut self) {
        self.height = self.sheet_height();
        // On the device for the screen it is on (see `gfx::on_screen`): what it draws on made anew on it as it opens on
        // a screen another adapter drives, or its device was lost.
        if let Ok(gfx) = gfx::for_area(self.rect) {
            if self.gfx.as_ref().is_none_or(|held| !Rc::ptr_eq(held, &gfx)) {
                self.drawn = None;
                self.showing = None;
                self.gfx = Some(gfx);
            }
        }
        let Some(gfx) = self.gfx.clone() else { return };
        if self.drawn.is_none() {
            use crate::ui::skins::{ACRYLIC_BLUR, ACRYLIC_SATURATION, FROST_BLUR, GLASS_SATURATION};
            let frosting = match self.skin {
                Skin::Glass => Some((FROST_BLUR, GLASS_SATURATION)),
                Skin::Fluent => Some((ACRYLIC_BLUR, ACRYLIC_SATURATION)),
                Skin::Paper => None,
            };
            // (Nothing shows of what it drew before, till it is drawn on that.)
            self.footprint.hidden();
            self.drawn = match frosting.and_then(|frosting| crate::ui::glass::Frosted::new(&gfx, self.hwnd, frosting).ok()) {
                Some(frosted) => Some(Drawn::Frosted(frosted)),
                None => Surface::new(&gfx, self.hwnd).ok().map(Drawn::Plain),
            };
        }
        let Some(mut drawn) = self.drawn.take() else { return };
        if self.showing.is_none() {
            self.showing = Some(crate::ui::life::Showing::of(&gfx));
        }
        let size = ((self.rect.right - self.rect.left) as u32, (self.rect.bottom - self.rect.top) as u32);
        let (scale, room) = (self.scale, self.room);
        let showing = RECT { left: 0, top: 0, right: size.0 as i32, bottom: (((self.height + 2.0 * room) * scale).ceil() as i32).min(size.1 as i32) };
        // (The compositor having taken what was drawn last: the frosted sheet is put together by Windows' own, whose
        // frame is waited for.)
        let frosted = matches!(drawn, Drawn::Frosted(_));
        let taken = self.footprint.take(showing, || if frosted { unsafe { windows::Win32::Graphics::Dwm::DwmFlush() } } else { unsafe { gfx.dcomp.WaitForCommitCompletion() } });
        let held = self.footprint.holds(showing);
        // (Coming in: as clear as it is now, a frame on each of the screen's till it is in.)
        let seen = self.seen();
        let done = taken.and_then(|_| match &mut drawn {
            Drawn::Plain(surface) => surface.draw(&gfx, size, scale, |frame| {
                frame.faded(seen, || self.paint(frame, false, (room, room)));
            }),
            Drawn::Frosted(frosted) => {
                // (Glass as frosted as the panel's would be there, Windows 11's acrylic always: as their menus are.)
                frosted.set_frost(if self.skin == Skin::Glass { self.frost } else { 1.0 });
                let radius = self.colours(true).radius;
                let pane = crate::ui::glass::Pane { size: (WIDTH * scale, self.height * scale), radius: radius * scale, at: windows_numerics::Matrix3x2::translation(room * scale, room * scale), seen };
                frosted.draw_pane(&gfx, size, scale, pane, |frame| frame.faded(seen, || self.paint(frame, true, (room, room))))
            }
        });
        if done.is_ok() {
            self.footprint.shown(showing);
        }
        // (Not drawn, it keeps what it draws on, and draws on it again; the device gone, it makes all anew.)
        match done {
            Err(error) if gfx::failed("search", &gfx, Some(&error)) => {}
            _ => self.drawn = Some(drawn),
        }
        self.place_ime();
        // (Where each name shows now, told to the look at one: it goes back into its row where that is.)
        if self.leaving.is_some() {
            return;
        }
        look::tiles(self.hwnd, self.rows_on_screen().into_iter().filter_map(|(at, rect)| Some((key_of(&self.shown.rows().nth(at)?.what), rect))).collect());
        self.appear(held);
        // (The card under the pointer saying what its button does as it is drawn now: a fetch that came, or stopped.)
        let hovered = self.hovered();
        self.tip_for(hovered);
    }

    /// How clear it is now, coming in as it opens (see `came`): faded in over `motion::QUICK` (with Windows' animation
    /// effects off, `motion::REDUCED`), its frames asked for till it is in.
    fn seen(&mut self) -> f32 {
        if let Some((since, had)) = self.leaving {
            return had * (1.0 - crate::ui::motion::LEAVE.at(since.elapsed().as_secs_f32() / going_for().as_secs_f32()));
        }
        let Some(came) = self.came else { return 1.0 };
        let reduced = crate::ui::motion::reduced();
        let long = if reduced { crate::ui::motion::REDUCED } else { crate::ui::motion::QUICK };
        let t = came.elapsed().as_secs_f32() / long.as_secs_f32();
        if t >= 1.0 {
            self.came = None;
            crate::ui::motion::frames::none(self.hwnd, COMING);
            return 1.0;
        }
        crate::ui::motion::frames::every(self.hwnd, COMING);
        if reduced { crate::ui::motion::LINEAR.at(t) } else { crate::ui::motion::ENTER.at(t) }
    }

    /// How tall the list is drawn now (DIPs): for what it lists, or on its way there from what it listed before another
    /// kind was chosen (see `Turned`).
    fn list_drawn(&self) -> f32 {
        let (_, tall) = self.list_height();
        match self.turned.as_ref().map(|turned| (turned, turned.at(Instant::now()))) {
            Some((turned, Turning::Out(_))) => turned.tall,
            Some((turned, Turning::In { moved, .. })) => turned.tall + (tall - turned.tall) * moved,
            _ => tall,
        }
    }

    /// How tall the sheet is for what it shows (DIPs).
    fn sheet_height(&self) -> f32 {
        let list = self.list_drawn();
        FIELD + 1.0 + CHIPS + if list > 0.0 { 1.0 + list } else { 0.0 } + 1.0 + FOOT
    }

    /// The sheet drawn, its corner at `origin` (over the screen frosted behind it, `frosted`).
    fn paint(&mut self, frame: &Frame, frosted: bool, (x, y): (f32, f32)) {
        frame.origin(x, y);
        frame.crisp_text();
        // (What the pointer is over lit, and what it holds down pressed, by where things were drawn last.)
        self.over = self.hovered();
        let held = self.pressed.map(|(hit, _)| hit).filter(|&hit| self.over == Some(hit));
        let lighting = self.lights.light(std::time::Instant::now(), self.over.as_ref(), held.as_ref());
        self.hits.clear();
        let c = self.colours(frosted);
        let height = self.height;
        // The sheet: glass's a piece of the glass, lit along its edge; the others' as their menus' are.
        if self.skin == Skin::Glass && frosted {
            let theme = Theme::new(Skin::Glass, self.dark);
            if let Err(error) = crate::ui::skins::glass_sheet(frame, &theme, Rect { x: 0.0, y: 0.0, w: WIDTH, h: height }, c.radius, self.frost) {
                gfx::failed("search", frame.gfx, Some(&error));
            }
            frame.origin(x, y);
        } else {
            frame.shadow(c.shadow, 0.0, 0.0, WIDTH, height, c.radius, 16.0, 8.0);
            frame.fill_rounded(c.sheet, 0.0, 0.0, WIDTH, height, c.radius);
            frame.stroke_rounded(crate::ui::canvas::Fill::Solid(c.stroke), 0.0, 0.0, WIDTH, height, c.radius, 1.0);
            if let Some(rim) = c.rim {
                frame.stroke_rounded(crate::ui::canvas::Fill::Down { top: 0.0, from: rim, bottom: height, to: rim.alpha(0.3) }, 1.0, 1.0, WIDTH - 2.0, height - 2.0, c.radius - 1.0, 1.0);
            }
        }
        self.hits.push((Rect { x: 0.0, y: 0.0, w: WIDTH, h: height }, Hit::Sheet));
        let ink = Inks::of(self, &c);
        self.paint_field(frame, &ink);
        frame.fill(c.rule, 0.0, FIELD, WIDTH, 1.0);
        let chips_slide = self.paint_chips(frame, &ink, FIELD + 1.0);
        let mut y = FIELD + 1.0 + CHIPS;
        // (Another kind chosen: what was listed goes, then what is comes in from its side.)
        let turning = self.turned.as_mut().map(|turned| turned.on(self.shown_for == self.asked, Instant::now()));
        if matches!(turning, Some(Turning::Done)) {
            self.turned = None;
        }
        let list = self.list_drawn();
        if list > 0.0 {
            frame.fill(c.rule, 0.0, y, WIDTH, 1.0);
            y += 1.0;
            match turning {
                Some(Turning::Out(opacity)) => {
                    // (Drawn as it was, pressed nowhere.)
                    let hits = self.hits.len();
                    if let Some(mut turned) = (opacity > 0.0).then(|| self.turned.take()).flatten() {
                        let as_was = |finder: &mut Finder, turned: &mut Turned| {
                            std::mem::swap(&mut finder.shown.lines, &mut turned.lines);
                            std::mem::swap(&mut finder.list, &mut turned.list);
                            std::mem::swap(&mut finder.pick, &mut turned.pick);
                        };
                        let follow = std::mem::take(&mut self.follow);
                        as_was(self, &mut turned);
                        let said = turned.said.clone();
                        frame.faded(opacity, || self.paint_list(frame, &ink, y, list, said));
                        as_was(self, &mut turned);
                        self.follow = follow;
                        self.turned = Some(turned);
                    }
                    self.hits.truncate(hits);
                }
                Some(Turning::In { opacity, shift, .. }) => {
                    // (From where the sheet is, past its shadow's room. Pressed where it is drawn on its way.)
                    let said = self.empty_said();
                    let hits = self.hits.len();
                    let moved = frame.moved(windows_numerics::Matrix3x2::translation(shift, 0.0));
                    frame.faded(opacity, || self.paint_list(frame, &ink, y, list, said));
                    drop(moved);
                    for (r, _) in &mut self.hits[hits..] {
                        r.x += shift;
                    }
                }
                Some(Turning::Done) | None => {
                    let said = self.empty_said();
                    self.paint_list(frame, &ink, y, list, said);
                }
            }
            y += list;
        }
        frame.fill(c.rule, 0.0, y, WIDTH, 1.0);
        self.paint_foot(frame, &ink, y + 1.0);
        // (Its frames drawn as the chosen kind's mark slides, or the names move, till they are there.)
        // (Each frame of the screen's: see `motion::frames`.)
        use crate::ui::motion::frames;
        if chips_slide || self.slide.moving.is_some() || self.turned.is_some() || std::mem::take(&mut self.scrolling) {
            frames::every(self.hwnd, SLIDING);
        } else {
            frames::none(self.hwnd, SLIDING);
        }
        if self.turning {
            frames::every(self.hwnd, TURNING);
        } else {
            frames::none(self.hwnd, TURNING);
        }
        if lighting {
            frames::every(self.hwnd, LIGHTING);
        } else {
            frames::none(self.hwnd, LIGHTING);
        }
    }

    /// How lit `hit` is (0 to 1): its hover's ground coming up as the pointer is on it, going as it leaves.
    fn lit(&self, hit: Hit) -> f32 {
        self.lights.lit(&hit, self.over == Some(hit))
    }

    /// `hit`'s button at `r`: its hover's ground (`ground`, rounded `round`) as lit as it is, `face` drawn on it, the
    /// whole as large as it is pressed.
    fn button(&self, frame: &Frame, r: Rect, ground: Color, hit: Hit, face: impl FnOnce(&Frame)) {
        self.button_lit(frame, r, ground, hit, self.over == Some(hit), face);
    }

    /// `hit`'s button at `r`, as `button` draws one, lit toward `under` (the pointer over it).
    /// Its plate's corners are the skin's (`Theme::plate_round`), as every lit plate's.
    fn button_lit(&self, frame: &Frame, r: Rect, ground: Color, hit: Hit, under: bool, face: impl FnOnce(&Frame)) {
        let lit = self.lights.lit(&hit, under);
        let round = Theme::new(self.skin, self.dark).plate_round(r.h);
        frame.scaled(r.x + r.w / 2.0, r.y + r.h / 2.0, self.lights.pressed(&hit), |frame| {
            if lit > 0.0 {
                frame.fill_rounded(ground.alpha(lit), r.x, r.y, r.w, r.h, round);
            }
            face(frame);
        });
    }

    fn paint_field(&mut self, frame: &Frame, ink: &Inks) {
        frame.icon(Icon::Search, Point { x: 26.0, y: FIELD / 2.0 }, 20.0, ink.text2);
        let font = self.font(19.0, 400.0);
        let typed = !self.typing.text.is_empty();
        let clear = 40.0;
        let words = Rect { x: TEXT_LEFT, y: 0.0, w: WIDTH - TEXT_LEFT - if typed { clear + 8.0 } else { 20.0 }, h: FIELD };
        self.words = words;
        let text = self.typing.string();
        // (Its words' ink across its middle, as every line's: see `Canvas::line_top`.)
        let top = super::super::canvas::Canvas::line_in(frame, font, 0.0, FIELD);
        let layout = frame.gfx.layout(&text, font, 100_000.0, Align::Start);
        let (x, line_top, tall) = caret_at(&layout, self.typing.caret);
        // Scrolled to show the caret, never past the words' end.
        if self.typing.follow {
            self.shifted = self.shifted.min(x).max(x + 2.0 - words.w);
            self.typing.follow = false;
        }
        let wide = frame.gfx.measure(&text, font);
        self.shifted = self.shifted.clamp(0.0, (wide + 2.0 - words.w).max(0.0));
        let left = words.x - self.shifted;
        frame.clip(words.x, 0.0, words.w, FIELD);
        let selection = self.typing.selection();
        if !selection.is_empty() {
            let mut count = 0;
            let _ = unsafe { layout.HitTestTextRange(selection.start as u32, selection.len() as u32, 0.0, 0.0, None, &mut count) };
            let mut spans = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
            let _ = unsafe { layout.HitTestTextRange(selection.start as u32, selection.len() as u32, 0.0, 0.0, Some(&mut spans), &mut count) };
            for span in &spans {
                frame.fill(ink.selection, left + span.left, top + span.top, span.width.max(4.0), span.height);
            }
        }
        if typed {
            frame.text(&text, font, ink.text, left, top, 100_000.0, Align::Start);
        } else if !self.composing {
            frame.text(self.lang.pick("搜索应用、设置、文件和便签", "Search apps, settings, files and notes"), font, ink.text3, words.x, top, words.w, Align::Start);
        }
        let focused = unsafe { GetForegroundWindow() } == self.hwnd;
        self.caret = Some(Rect { x: left + x, y: top + line_top, w: 1.0, h: tall });
        if focused && self.caret_on && selection.is_empty() {
            frame.fill(ink.text, left + x, top + line_top, 1.0, tall);
        }
        frame.unclip();
        self.hits.push((words, Hit::Field));
        if typed {
            let r = Rect { x: WIDTH - clear - 8.0, y: (FIELD - 32.0) / 2.0, w: 32.0 + 8.0, h: 32.0 };
            let face = Rect { x: r.x + 4.0, w: 32.0, ..r };
            self.button(frame, face, ink.hover, Hit::Clear, |frame| frame.icon(Icon::Close, Point { x: r.x + 4.0 + 16.0, y: FIELD / 2.0 }, 16.0, ink.text3));
            self.hits.push((r, Hit::Clear));
        }
    }

    /// The kinds to choose, and (for a kind of files and folders) the button offering the orders they can be put in at
    /// the right: whether the chosen kind's mark is still sliding to it.
    fn paint_chips(&mut self, frame: &Frame, ink: &Inks, top: f32) -> bool {
        // Marked as the panel's tabs are in each skin (see `view::paint_tabs`): glass's chosen on a pill of its glass,
        // Windows 11's with a short bar of its accent under it, chart paper's underlined in its ink, its name no further
        // out than its line (no room round it).
        let theme = Theme::new(self.skin, self.dark);
        let font = self.font(12.5, 400.0);
        let paper = self.skin == Skin::Paper;
        let (tall, pad, gap) = if paper { (26.0, 0.0, 20.0) } else { (26.0, 12.0, 4.0) };
        let y = top + (CHIPS - tall) / 2.0;
        let (ascent, descent) = frame.gfx.baseline(font);
        // Room kept at the right for the order's button (in every kind, and whatever the order, that they stay where
        // they are as it shows, goes and changes): see `kept_for_button`.
        let names: Vec<f32> = View::EVERY.iter().map(|view| frame.gfx.measure(view.name(self.lang), font)).collect();
        let buttons: Vec<SortButton> = SORTS.iter().flat_map(|&by| [false, true].map(|reversed| SortButton::of(frame, self, Order { by, reversed }))).collect();
        let scope_font = self.font(12.0, 400.0);
        // (Room for the scope's name as it is now: it changes only as the user chooses another.)
        let scope = (!self.paired.is_empty()).then(|| {
            let name = frame.gfx.measure(&self.scope_said(&self.scope), scope_font).min(SCOPE_NAME_MOST);
            (scope_bare() + SCOPE_SPACE + name, scope_bare())
        });
        let (by, named) = kept_for_button(&names, (pad, gap), &buttons, scope);
        let (pad, gap) = (pad * by, gap * by);
        let button = SortButton::of(frame, self, self.order);
        let (boxes, end) = chip_boxes(&names, (pad, gap));
        // (The scope's button before the order's: the order's as much of it as leaves the scope's its room.)
        let mut right = WIDTH - SORT_RIGHT;
        if self.ordering() {
            let form = button.widest_within(WIDTH - SORT_RIGHT - SORT_GAP - end - scope.map_or(0.0, |(whole, bare)| SORT_GAP + if named { whole } else { bare }));
            let menu_up = matches!(self.menu, Some((_, MenuOf::Sort)));
            let lit = (self.lit(Hit::Turn), if menu_up { 1.0 } else { self.lit(Hit::Sort) });
            let pressed = self.lights.pressed(&Hit::Sort).min(self.lights.pressed(&Hit::Turn));
            let (turn, r) = button.paint(frame, ink, &theme, (WIDTH - SORT_RIGHT, y, tall), form, (lit.0, lit.1, pressed));
            right = turn.map_or(r.x, |turn| turn.x) - SORT_GAP;
            self.hits.push((r, Hit::Sort));
            if let Some(turn) = turn {
                self.hits.push((turn, Hit::Turn));
            }
        }
        if scope.is_some() {
            let lit = if matches!(self.menu, Some((_, MenuOf::Scope(_)))) { 1.0 } else { self.lit(Hit::Scope) };
            let r = self.paint_scope(frame, ink, &theme, (right, y, tall), right - end - SORT_GAP, lit, scope_font);
            self.hits.push((r, Hit::Scope));
        }
        let chosen = View::EVERY.iter().position(|&view| view == self.view).unwrap_or(0);
        let sliding = self.marks.choose(std::time::Instant::now(), &[(0, self.view)]);
        let lit = |at: usize| View::EVERY.get(at).map_or(0.0, |&view| self.lit(Hit::Chip(view)));
        let slid = crate::ui::view::slid_at(self.marks.slid(0, self.view), |from| View::EVERY.iter().position(|&view| view == from));
        if self.skin == Skin::Glass {
            crate::ui::view::glass_choice(frame, &theme, (y, tall), &boxes, chosen, slid, &lit);
        } else {
            for (at, &(x, w)) in boxes.iter().enumerate().filter(|&(at, _)| at != chosen && lit(at) > 0.0) {
                frame.fill_rounded(theme.hover.alpha(lit(at)), x, y, w, tall, theme.plate_round(tall));
            }
            let under = if paper { y + tall - 2.0 } else { y + tall - 3.0 };
            crate::ui::view::choice_mark(frame, &theme, &boxes, chosen, slid, under, 14.0, 4.0);
        }
        let lits: Vec<f32> = (0..boxes.len()).map(lit).collect();
        for (at, (&view, &(x, w))) in View::EVERY.iter().zip(&boxes).enumerate() {
            // (One a paired PC alone has none of: dimmed, not to be chosen.)
            let takes = self.takes(view);
            let colour = if !takes { ink.text3.alpha(0.55) } else if at == chosen { ink.text } else { ink.text2.mix(ink.text, lits[at]) };
            frame.text(view.name(self.lang), font, colour, x + pad, y + (tall - ascent - descent) / 2.0, w, Align::Start);
            if takes {
                self.hits.push((Rect { x, y, w, h: tall }, Hit::Chip(view)));
            }
        }
        sliding
    }

    /// The scope's button, its right edge at `right`, at `y` and `tall`, in `room` at the most (DIPs), lit where it is
    /// under the pointer or its list is up: a screen, where it looks (as much of its name as fits), a chevron. Where it
    /// is.
    #[allow(clippy::too_many_arguments)]
    fn paint_scope(&self, frame: &Frame, ink: &Inks, theme: &Theme, (right, y, tall): (f32, f32, f32), room: f32, lit: f32, font: Font) -> Rect {
        let said = self.scope_said(&self.scope);
        let name_room = (room - scope_bare() - SCOPE_SPACE).min(SCOPE_NAME_MOST);
        let shown = if name_room >= 24.0 { crate::ui::canvas::fitted(frame, &said, font, name_room).into_owned() } else { String::new() };
        let wide = if shown.is_empty() { 0.0 } else { SCOPE_SPACE + frame.gfx.measure(&shown, font) };
        let w = scope_bare() + wide;
        let r = Rect { x: right - w, y, w, h: tall };
        frame.scaled(r.x + r.w / 2.0, r.y + r.h / 2.0, self.lights.pressed(&Hit::Scope), |frame| {
        if lit > 0.0 {
            frame.fill_rounded(theme.hover.alpha(lit), r.x, r.y, r.w, r.h, theme.plate_round(tall));
        }
        let middle = y + tall / 2.0;
        let colour = ink.text2.mix(ink.text, lit);
        frame.icon(Icon::Monitor, Point { x: r.x + SCOPE_PAD + SCOPE_ICON / 2.0, y: middle }, SCOPE_ICON, colour);
        let mut x = r.x + SCOPE_PAD + SCOPE_ICON;
        if !shown.is_empty() {
            let (ascent, descent) = frame.gfx.baseline(font);
            frame.text(&shown, font, colour, x + SCOPE_SPACE, middle - (ascent + descent) / 2.0, wide + 1.0, Align::Start);
            x += wide;
        }
        frame.icon(Icon::ChevronDown, Point { x: x + SCOPE_SPACE + SCOPE_CHEVRON / 2.0, y: middle }, SCOPE_CHEVRON, ink.text3);
        });
        r
    }

    /// The list, `height` tall from `top`: its names, or where it holds none, what is `said`.
    fn paint_list(&mut self, frame: &Frame, ink: &Inks, top: f32, height: f32, said: Option<String>) {
        self.waiting = false;
        self.turning = false;
        if self.shown.lines.is_empty() {
            let said = said.unwrap_or_default();
            let font = self.font(13.0, 400.0);
            let wide = frame.gfx.measure(&said, font).min(WIDTH - 40.0);
            let (ascent, descent) = frame.gfx.baseline(font);
            frame.text(&said, font, ink.text3, (WIDTH - wide) / 2.0, top + (height - ascent - descent) / 2.0, wide + 1.0, Align::Start);
            return;
        }
        let (whole, tall) = self.list_height();
        // (As tall as it comes to: on its way there, it scrolls no further than it will.)
        self.list.within(whole - tall);
        self.bar = (top + 2.0, height - 4.0);
        // Scrolled to show the name picked, where it moved.
        if self.follow {
            let mut y = LIST_PAD;
            let mut at = 0;
            for line in &self.shown.lines {
                let tall = Finder::line_height(line);
                if let Line::Row(..) = line {
                    if at == self.pick {
                        // (The first name shows its heading too.)
                        let from = if at == 0 { 0.0 } else { y };
                        self.list.show(from, y + tall + LIST_PAD, height);
                        break;
                    }
                    at += 1;
                }
                y += tall;
            }
            self.follow = false;
        }
        self.scrolling |= self.list.ease(Instant::now());
        frame.clip(0.0, top, WIDTH, height);
        let mut y = top + LIST_PAD - self.list.at();
        let mut at = 0;
        let lines = std::mem::take(&mut self.shown.lines);
        let mut pc_heads = 0;
        let sliding = self.sliding();
        for line in &lines {
            let tall = Finder::line_height(line);
            // (A name moving to its place drawn where it is on its way, one not shown before coming up where it is.)
            let (drawn_y, shown) = match (&sliding, line) {
                (Some((moved, up)), Line::Row(..)) => match moved.get(at).copied().flatten() {
                    Some(by) => (y + by, 1.0),
                    None => (y, *up),
                },
                _ => (y, 1.0),
            };
            if (drawn_y + tall >= top && drawn_y <= top + height) || (y + tall >= top && y <= top + height) {
                let ink = &ink.faded(shown);
                match line {
                    Line::Head(group, more) => self.paint_head(frame, ink, y, *group, *more),
                    Line::Pc(head) => self.paint_pc_head(frame, ink, y, head, pc_heads),
                    Line::Row(row, best) => self.paint_row(frame, ink, drawn_y, row, *best, at, Rect { x: 0.0, y: top, w: WIDTH, h: height }, shown),
                    Line::Others(count) => {
                        let said = match self.lang {
                            Lang::Zh => format!("另有 {} 项未列出，输入更多文字可缩小范围", count_said(*count)),
                            Lang::En => format!("{} more not shown. Keep typing to narrow them down", count_said(*count)),
                        };
                        let font = self.font(11.5, 400.0);
                        let (ascent, descent) = frame.gfx.baseline(font);
                        frame.text(&said, font, ink.text3, 18.0, y + (tall - ascent - descent) / 2.0, WIDTH - 36.0, Align::Start);
                    }
                }
            }
            if let Line::Row(..) = line {
                at += 1;
            }
            if let Line::Pc(_) = line {
                pc_heads += 1;
            }
            y += tall;
        }
        self.shown.lines = lines;
        frame.unclip();
        // Its scroll bar, where it scrolls.
        let (bar_top, bar_tall) = self.bar;
        if let (Some((at, thumb)), Some(hit)) = (self.list.thumb(bar_top, bar_tall), self.list.thumb_hit(WIDTH - 4.0, bar_top, bar_tall)) {
            let lit = if self.list.held() { 1.0 } else { self.lit(Hit::Thumb) };
            let wide = 3.0 + lit;
            frame.fill_rounded(ink.text3.alpha(0.6 + 0.2 * lit), WIDTH - 3.5 - wide / 2.0, at, wide, thumb, wide / 2.0);
            self.hits.push((Rect { x: hit.0, y: hit.1, w: hit.2, h: hit.3 }, Hit::Thumb));
        }
    }

    fn paint_head(&mut self, frame: &Frame, ink: &Inks, y: f32, group: Group, more: More) {
        let font = self.font(11.5, 600.0);
        let (ascent, descent) = frame.gfx.baseline(font);
        let middle = y + HEAD / 2.0 + 2.0;
        frame.text(group.name(self.lang), font, ink.text3, 18.0, middle - (ascent + descent) / 2.0, 300.0, Align::Start);
        let font = self.font(11.5, 400.0);
        match more {
            More::No => {}
            More::Others(count) => {
                let said = match self.lang {
                    Lang::Zh => format!("另有 {} 项", count_said(count)),
                    Lang::En => format!("{} more", count_said(count)),
                };
                frame.text(&said, font, ink.text3, WIDTH - 318.0, middle - (ascent + descent) / 2.0, 300.0, Align::End);
            }
            More::ShowAll(count) => {
                let said = match self.lang {
                    Lang::Zh => format!("显示全部 {} 项", count_said(count)),
                    Lang::En => format!("Show all {}", count_said(count)),
                };
                let wide = frame.gfx.measure(&said, font);
                let r = Rect { x: WIDTH - 18.0 - wide - 8.0, y: y + 3.0, w: wide + 16.0, h: HEAD - 4.0 };
                self.button(frame, r, ink.hover, Hit::ShowAll, |frame| frame.text(&said, font, ink.link, r.x + 8.0, middle - (ascent + descent) / 2.0, wide + 1.0, Align::Start));
                self.hits.push((r, Hit::ShowAll));
            }
        }
    }

    /// A paired PC's heading: a screen, its name and how many it found; at its right, how many more, or 显示全部 (the
    /// `n`th of theirs).
    fn paint_pc_head(&mut self, frame: &Frame, ink: &Inks, y: f32, head: &PcHead, n: usize) {
        let font = self.font(11.5, 600.0);
        let (ascent, descent) = frame.gfx.baseline(font);
        let middle = y + HEAD / 2.0 + 2.0;
        frame.icon(Icon::Monitor, Point { x: 18.0 + 7.0, y: middle }, 14.0, ink.text3);
        let said = match self.lang {
            Lang::Zh => format!("{} · {} 项", head.alias, count_said(head.total)),
            Lang::En => format!("{} · {} items", head.alias, count_said(head.total)),
        };
        frame.text(&said, font, ink.text3, 18.0 + 14.0 + 6.0, middle - (ascent + descent) / 2.0, WIDTH / 2.0, Align::Start);
        let font = self.font(11.5, 400.0);
        match head.more {
            More::No => {}
            More::Others(count) => {
                let said = match self.lang {
                    Lang::Zh => format!("另有 {} 项", count_said(count)),
                    Lang::En => format!("{} more", count_said(count)),
                };
                frame.text(&said, font, ink.text3, WIDTH - 318.0, middle - (ascent + descent) / 2.0, 300.0, Align::End);
            }
            More::ShowAll(_) => {
                let said = self.lang.pick("显示全部", "Show all");
                let wide = frame.gfx.measure(said, font);
                let r = Rect { x: WIDTH - 18.0 - wide - 8.0, y: y + 3.0, w: wide + 16.0, h: HEAD - 4.0 };
                self.button(frame, r, ink.hover, Hit::ShowPc(n), |frame| frame.text(said, font, ink.link, r.x + 8.0, middle - (ascent + descent) / 2.0, wide + 1.0, Align::Start));
                self.hits.push((r, Hit::ShowPc(n)));
            }
        }
    }

    /// A paired PC's row's fetch button (`r`), for its row `at`, as its fetch goes (`fetch`): fetched, a check; being
    /// listed or asked about, a ring turning; coming, a ring of how much has come; else (under the pointer, or picked)
    /// an arrow into a tray.
    fn paint_fetch(&mut self, frame: &Frame, ink: &Inks, r: Rect, at: usize, fetch: Option<&seek::Fetch>) {
        let centre = Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 };
        let mut turning = false;
        // (Lit under the pointer: found where it is drawn now, not among what was there as it was last drawn.)
        self.button_lit(frame, r, ink.hover, Hit::Fetch(at), self.pointer_within(r), |frame| match fetch.map(|fetch| fetch.state) {
            Some(seek::State::Came { .. }) => frame.icon(Icon::Check, centre, 16.0, ink.accent),
            Some(seek::State::Coming { done, of }) => {
                frame.arc(centre, 7.0, 0.0, std::f32::consts::TAU, ink.text3.alpha(0.35), 2.0);
                let part = if of == 0 { 1.0 } else { (done as f64 / of as f64).clamp(0.0, 1.0) as f32 };
                frame.arc(centre, 7.0, 0.0, std::f32::consts::TAU * part.max(0.02), ink.accent, 2.0);
                turning = of == 0;
            }
            Some(seek::State::Listing | seek::State::Asking { .. }) => {
                // (With Windows' animation effects off, standing still, as the foot's.)
                let phase = if crate::ui::motion::reduced() { 0.0 } else { (crate::station::now_ms() % 1000) as f32 / 1000.0 };
                frame.arc(centre, 7.0, 0.0, std::f32::consts::TAU, ink.text3.alpha(0.35), 2.0);
                frame.arc(centre, 7.0, phase * std::f32::consts::TAU, std::f32::consts::TAU / 4.0, ink.accent, 2.0);
                turning = !crate::ui::motion::reduced();
            }
            Some(seek::State::Failed(_)) | None => frame.icon(Icon::Download, centre, 16.0, ink.text2),
        });
        self.turning |= turning;
        self.hits.push((r, Hit::Fetch(at)));
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(&mut self, frame: &Frame, ink: &Inks, y: f32, row: &Row, best: bool, at: usize, list: Rect, shown: f32) {
        let tall = if best { BEST } else if row.line.is_some() { CONTENT_ROW } else { ROW };
        let r = Rect { x: INSET, y, w: WIDTH - 2.0 * INSET, h: tall };
        let radius = if self.skin == Skin::Paper { Theme::new(Skin::Paper, self.dark).control_radius } else { 6.0 };
        if at == self.pick {
            frame.fill_rounded(ink.pick, r.x, r.y, r.w, r.h, radius);
            frame.fill_rounded(ink.accent, r.x, r.y + (tall - 16.0) / 2.0, 3.0, 16.0, 1.5);
        }
        // (Its place, cut to what of it shows of the list.)
        let top = y.max(list.y);
        let bottom = (y + tall).min(list.y + list.h);
        if bottom > top {
            self.hits.push((Rect { x: r.x, y: top, w: r.w, h: bottom - top }, Hit::Row(at)));
        }
        let side = if best { BEST_ICON } else { ICON };
        let centre = Point { x: INSET + if best { 10.0 } else { 12.0 } + side / 2.0, y: if row.line.is_some() { y + 22.0 } else { y + tall / 2.0 } };
        self.paint_icon(frame, ink, row, centre, side, shown);
        let left = if best { BEST_TEXT_LEFT } else { TEXT_LEFT };
        let key_font = self.font(11.5, 400.0);
        let key = (row.kind == Kind::Web).then(|| (WEB_KEY, frame.gfx.measure(WEB_KEY, key_font)));
        let detail_font = self.font(11.5, 400.0);
        // (A paired PC's: its fetch button at its right as it is picked, under the pointer, or fetched, what is said on
        // its right moved over for it. A file's or folder's: its buttons at its right as it is picked or under the
        // pointer, in place of what is said there.)
        let mut buttons_shown = false;
        let fetch_room = match &row.what {
            What::Remote { pc, path } => {
                let fetch = seek::of(pc, path);
                let under = matches!(self.over, Some(Hit::Row(on) | Hit::Fetch(on)) if on == at);
                if at == self.pick || under || fetch.as_ref().is_some_and(|fetch| !matches!(fetch.state, seek::State::Failed(_))) {
                    let r = Rect { x: WIDTH - INSET - 4.0 - FETCH, y: y + (tall - FETCH) / 2.0, w: FETCH, h: FETCH };
                    if r.y >= list.y && r.y + r.h <= list.y + list.h {
                        self.paint_fetch(frame, ink, r, at, fetch.as_ref());
                    }
                    FETCH_ROOM
                } else {
                    0.0
                }
            }
            What::Path(_) => {
                let under = matches!(self.over, Some(Hit::Row(on) | Hit::Button(on, _)) if on == at);
                if at == self.pick || under {
                    let buttons = RowButton::of(row.kind == Kind::Folder);
                    let n = buttons.len() as f32;
                    let mut x = WIDTH - INSET - 4.0 - n * FETCH - (n - 1.0) * ROW_BUTTON_GAP;
                    let start = x;
                    for button in buttons {
                        let r = Rect { x, y: y + (tall - FETCH) / 2.0, w: FETCH, h: FETCH };
                        if r.y >= list.y && r.y + r.h <= list.y + list.h {
                            let hit = Hit::Button(at, button);
                            self.button_lit(frame, r, ink.hover, hit, self.pointer_within(r), |frame| frame.icon(button.icon(), Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 }, 16.0, ink.text2));
                            self.hits.push((r, hit));
                        }
                        x += FETCH + ROW_BUTTON_GAP;
                    }
                    buttons_shown = true;
                    WIDTH - start - INSET + 2.0
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        // What is said at its right: the line of it found (a file found by what it holds), else its size and when it
        // changed; none while its buttons show.
        let meta = if buttons_shown || row.line.is_some() { None } else { self.meta(row) };
        let line_said = row.line.as_ref().filter(|_| !buttons_shown).and_then(|line| place_said(&line.at, self.lang));
        let line_wide = line_said.as_ref().map_or(0.0, |said| frame.gfx.measure(said, detail_font) + 16.0);
        let room = WIDTH - INSET - 12.0 - left - fetch_room - if meta.is_some() { META + 12.0 } else if line_said.is_some() { line_wide + 12.0 } else { key.map_or(0.0, |(_, wide)| wide + 12.0) };
        let name_font = if best { self.font(15.0, 600.0) } else { self.font(13.5, 400.0) };
        let (name_top, detail_top) = if best { (y + 10.0, y + 33.0) } else if row.line.is_some() { (y + 5.0, y + 23.0) } else { (y + 5.0, y + 24.0) };
        // Where the words typed met the name: marked behind it (chart paper's underlined, as its ink would be).
        // (A file's name and where it is keep their ends, what tells them from others: see `fitted_middle`.)
        let file = matches!(row.what, What::Path(_) | What::Remote { .. });
        self.paint_marked(frame, ink, (&row.name, &row.marks), (name_font, ink.text), (left, name_top), room, file);
        let detail = if file { fitted_middle(frame, &row.detail, detail_font, room) } else { row.detail.as_str().into() };
        frame.text(&detail, detail_font, ink.text3, left, detail_top, room, Align::Start);
        // The line of it holding the words, marked where they met it.
        if let Some(line) = &row.line {
            let line_font = self.font(12.0, 400.0);
            self.paint_marked(frame, ink, (&line.text, &line.marks), (line_font, ink.text2), (left, y + 40.0), room, false);
        }
        if let Some(said) = &line_said {
            let (ascent, descent) = frame.gfx.baseline(detail_font);
            let h = ascent + descent + 6.0;
            let pill = Rect { x: WIDTH - INSET - 12.0 - line_wide, y: y + (tall - h) / 2.0, w: line_wide, h };
            frame.fill_rounded(ink.accent.alpha(0.14), pill.x, pill.y, pill.w, pill.h, h / 2.0);
            frame.text(said, detail_font, ink.text2, pill.x + 8.0, pill.y + 3.0, line_wide, Align::Start);
        }
        // The key that does what it does, whatever is picked.
        if let Some((key, wide)) = key {
            let (ascent, descent) = frame.gfx.baseline(key_font);
            frame.text(key, key_font, ink.text3, WIDTH - INSET - 12.0 - wide, y + (tall - ascent - descent) / 2.0, wide + 1.0, Align::Start);
        }
        // (What they are put in order by, lit: when it changed, or its size.)
        if let Some((size, when)) = meta {
            let right = WIDTH - INSET - 12.0 - META - fetch_room;
            let lit = |by: Sort| if self.ordering() && self.order.by == by { ink.text } else { ink.text3 };
            frame.text(&when, detail_font, lit(Sort::Written), right, name_top + 1.0, META, Align::End);
            if let Some(size) = size {
                frame.text(&size, detail_font, lit(Sort::Size), right, detail_top, META, Align::End);
            }
        }
    }

    /// `text` written at (`x`, `top`) in `font` and `colour`, cut to `room` (at its middle where `ends`, else its end), where `marks` are (its characters, from and
    /// to) marked behind it (chart paper's underlined, as its ink would be).
    fn paint_marked(&self, frame: &Frame, ink: &Inks, (text, marks): (&str, &[(usize, usize)]), (font, colour): (Font, Color), (x, top): (f32, f32), room: f32, ends: bool) {
        let shown_text = if ends { fitted_middle(frame, text, font, room) } else { crate::ui::canvas::fitted(frame, text, font, room) };
        let (ascent, descent) = frame.gfx.baseline(font);
        for (from, to) in shown_marks(text, &shown_text, marks) {
            let at = |n: usize| shown_text.char_indices().nth(n).map_or(shown_text.len(), |(at, _)| at);
            let mark_x = x + frame.gfx.measure(&shown_text[..at(from)], font);
            let w = frame.gfx.measure(&shown_text[at(from)..at(to)], font);
            if self.skin == Skin::Paper {
                frame.fill(ink.text, mark_x, top + frame.ink(&shown_text, font).1 + 2.0, w, 1.0);
            } else {
                frame.fill_rounded(ink.mark, mark_x - 1.0, top + (ascent + descent) * 0.08, w + 2.0, (ascent + descent) * 0.9, 3.0);
            }
        }
        frame.text(&shown_text, font, colour, x, top, room + 2.0, Align::Start);
    }

    /// A row's size and when it changed, as said on its right (a file's, a folder's).
    fn meta(&self, row: &Row) -> Option<(Option<String>, String)> {
        let changed = row.changed?;
        Some((row.bytes.map(|bytes| crate::ui::text::bytes(bytes as f64)), when_said(changed, self.lang)))
    }

    /// A row's picture: the program's icon, the file's (a picture's own likeness), the folder's, as Explorer shows
    /// them; Glance's own drawn; till one is made, its kind's drawn.
    fn paint_icon(&mut self, frame: &Frame, ink: &Inks, row: &Row, centre: Point, side: f32, shown: f32) {
        let pixels = (side * self.scale).round() as u32;
        let picture = match &row.what {
            What::Program(target) => crate::station::thumbs::icon(Path::new(target), pixels),
            What::Path(path) => match row.kind {
                Kind::File(FileKind::Picture | FileKind::Screenshot) => crate::station::thumbs::of(path, pixels),
                // (A video by a frame of it, marked as one to play, where Windows makes one: else by its icon.)
                Kind::File(FileKind::Video) => match crate::station::thumbs::thumbnail(path, pixels) {
                    Some(picture) => {
                        let (x, y, w, h) = picture.fitted_in(centre.x - side / 2.0, centre.y - side / 2.0, side, side);
                        frame.picture(&picture, x, y, w, h, 3.0, shown);
                        crate::ui::view::paint_play_mark(frame, centre, w.min(h), shown);
                        return;
                    }
                    None => crate::station::thumbs::icon(path, pixels),
                },
                _ => crate::station::thumbs::icon(path, pixels),
            },
            _ => None,
        };
        if let Some(picture) = picture {
            frame.picture(&picture, centre.x - side / 2.0, centre.y - side / 2.0, side, side, 0.0, shown);
            return;
        }
        // (A paired PC's: its kind's, drawn.)
        let drawn = matches!(row.what, What::Program(_) | What::Path(_) | What::Remote { .. });
        self.waiting |= matches!(row.what, What::Program(_) | What::Path(_));
        let icon = match row.kind {
            Kind::Program => Icon::AppWindow,
            Kind::Page if matches!(row.what, What::Page(at) if matches!(PAGES[at].opens, Opens::DiskOrganizer)) => Icon::Disk,
            Kind::Page => Icon::Settings,
            Kind::Tool => Icon::Wrench,
            Kind::Folder => Icon::Folder,
            Kind::File(FileKind::Picture | FileKind::Screenshot) => Icon::Image,
            Kind::File(FileKind::Audio) => Icon::Music,
            Kind::File(_) => Icon::File,
            Kind::Note => Icon::StickyNote,
            Kind::Held => Icon::Inbox,
            Kind::Copied => Icon::Clipboard,
            Kind::Todo => Icon::SquareCheck,
            Kind::Sum => Icon::Calculator,
            Kind::Address => Icon::Globe,
            Kind::Web => Icon::Search,
        };
        frame.icon(icon, centre, side * if drawn { 0.9 } else { 0.85 }, ink.text2);
    }

    fn paint_foot(&mut self, frame: &Frame, ink: &Inks, top: f32) {
        let font = self.font(11.5, 400.0);
        let (ascent, descent) = frame.gfx.baseline(font);
        let y = top + (FOOT - ascent - descent) / 2.0;
        let lang = self.lang;
        // A fetch asked about first (the newest): how much it is, and the two answers.
        self.asking = None;
        if let Some(fetch) = seek::all_of(seek::By::Search).into_iter().rev().find(|fetch| matches!(fetch.state, seek::State::Asking { .. })) {
            let seek::State::Asking { total } = fetch.state else { unreachable!() };
            let size = crate::ui::text::bytes(total as f64);
            let said = match (fetch.then, lang) {
                (seek::Then::Open, Lang::Zh) => format!("取回 {size} 后打开？"),
                (seek::Then::Open, Lang::En) => format!("Fetch {size} and open?"),
                (seek::Then::Keep, Lang::Zh) => format!("取回 {size}？"),
                (seek::Then::Keep, Lang::En) => format!("Fetch {size}?"),
            };
            let wide = frame.gfx.measure(&said, font);
            frame.text(&said, font, ink.text, 16.0, y, wide + 1.0, Align::Start);
            let mut x = 16.0 + wide + 12.0;
            for (hit, label) in [(Hit::Go, lang.pick("取回", "Fetch")), (Hit::Stop, lang.pick("取消", "Cancel"))] {
                let wide = frame.gfx.measure(label, font);
                let r = Rect { x, y: top + 3.0, w: wide + 16.0, h: FOOT - 6.0 };
                self.button(frame, r, ink.hover, hit, |frame| frame.text(label, font, if hit == Hit::Go { ink.link } else { ink.text2 }, r.x + 8.0, y, wide + 1.0, Align::Start));
                self.hits.push((r, hit));
                x += r.w + 4.0;
            }
            self.asking = Some(fetch.job);
            return;
        }
        // A file or folder just moved to the Recycle Bin: said so, and a button putting it back, a moment.
        if let Some((path, _, Some((since, _)))) = &self.undo {
            if since.elapsed() < UNDO_FOR {
                let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
                let said = format!("{}{name}", lang.pick("已移至回收站：", "Moved to the Recycle Bin: "));
                let label = lang.pick("撤销", "Undo");
                let label_wide = frame.gfx.measure(label, font);
                let wide = frame.gfx.measure(&said, font).min(WIDTH - 16.0 - 40.0 - label_wide - 16.0);
                frame.text(&said, font, ink.text, 16.0, y, wide + 1.0, Align::Start);
                let r = Rect { x: 16.0 + wide + 12.0, y: top + 3.0, w: label_wide + 16.0, h: FOOT - 6.0 };
                self.button(frame, r, ink.hover, Hit::Undo, |frame| frame.text(label, font, ink.link, r.x + 8.0, y, label_wide + 1.0, Align::Start));
                self.hits.push((r, Hit::Undo));
                return;
            }
        }
        let told = match &self.told {
            Some((said, at)) if at.elapsed() < TOLD_FOR => Some(said.clone()),
            _ => None,
        };
        // Searching what files hold: how far it is, and a button stopping it, or going on with it.
        if self.view == View::Contents {
            if let Some((_, scan)) = &self.scan {
                use crate::search::content::State;
                let progress = scan.progress();
                // (How many of its files are searched: the smallest are read first, so its bytes come mostly at its end.)
                if progress.state != State::Done && progress.files > 0 {
                    frame.fill(ink.accent, 0.0, top - 1.0, WIDTH * (progress.searched as f32 / progress.files as f32).min(1.0), 2.0);
                }
                let centre = Point { x: 16.0 + 7.0, y: top + FOOT / 2.0 };
                match progress.state {
                    State::Listing | State::Reading => {
                        let phase = if crate::ui::motion::reduced() { 0.0 } else { (crate::station::now_ms() % 1000) as f32 / 1000.0 };
                        frame.arc(centre, 6.0, 0.0, std::f32::consts::TAU, ink.text3.alpha(0.35), 1.6);
                        frame.arc(centre, 6.0, phase * std::f32::consts::TAU, std::f32::consts::TAU / 4.0, ink.accent, 1.6);
                        self.turning = !crate::ui::motion::reduced();
                    }
                    State::Stopped => frame.icon(Icon::Pause, centre, 14.0, ink.text3),
                    State::Done => frame.icon(Icon::CircleCheck, centre, 14.0, ink.text3),
                }
                let found = self.shown.total;
                let holding = match (found, lang) {
                    (0, Lang::Zh) => "没有文件含有此内容".to_string(),
                    (0, Lang::En) => "No file contains this".to_string(),
                    (found, Lang::Zh) => format!("{} 个文件含有此内容", count_said(found)),
                    (found, Lang::En) => format!("{} files contain this", count_said(found)),
                };
                let read = crate::ui::text::bytes(progress.read as f64);
                let unread = match (progress.unread, lang) {
                    (0, _) => String::new(),
                    (unread, Lang::Zh) => format!(" · {} 个文件未能读取", count_said(unread)),
                    (unread, Lang::En) => format!(" · {} could not be read", count_said(unread)),
                };
                let said = told.unwrap_or_else(|| match (progress.state, lang) {
                    (State::Listing, _) => lang.pick("正在搜索文件内容", "Searching file contents").to_string(),
                    (State::Reading, Lang::Zh) => format!("正在搜索文件内容 · {} 个文件含有此内容 · 已读取 {read}", count_said(found)),
                    (State::Reading, Lang::En) => format!("Searching file contents · {} files contain this · {read} read", count_said(found)),
                    (State::Stopped, Lang::Zh) => format!("已停止 · {} 个文件含有此内容 · 已读取 {read}", count_said(found)),
                    (State::Stopped, Lang::En) => format!("Stopped · {} files contain this · {read} read", count_said(found)),
                    (State::Done, Lang::Zh) => format!("{holding} · 已搜索 {} 个文件", count_said(progress.searched)),
                    (State::Done, Lang::En) => format!("{holding} · {} files searched", count_said(progress.searched)),
                } + &unread);
                let button = match progress.state {
                    State::Listing | State::Reading => Some((Hit::Pause, lang.pick("停止", "Stop"))),
                    State::Stopped => Some((Hit::GoOn, lang.pick("继续搜索", "Continue"))),
                    State::Done => None,
                };
                let button_wide = button.map_or(0.0, |(_, label)| frame.gfx.measure(label, font) + 16.0);
                frame.text(&said, font, ink.text3, 36.0, y, WIDTH - 36.0 - 16.0 - button_wide - 12.0, Align::Start);
                if let Some((hit, label)) = button {
                    let r = Rect { x: WIDTH - 12.0 - button_wide, y: top + 3.0, w: button_wide, h: FOOT - 6.0 };
                    self.button(frame, r, ink.hover, hit, |frame| frame.text(label, font, ink.link, r.x + 8.0, y, button_wide, Align::Start));
                    self.hits.push((r, hit));
                }
                return;
            }
        }
        let unsearched: Vec<String> = self.answers.iter().filter(|(_, answer)| matches!(answer, seek::Answer::Unsearched(_))).map(|(pc, _)| self.alias_of(pc)).collect();
        let not_searched = |said: String| match (unsearched.is_empty(), lang) {
            (true, _) => said,
            (false, Lang::Zh) => format!("{said} · 未能搜索 {}", unsearched.join("、")),
            (false, Lang::En) => format!("{said} · Couldn't search {}", unsearched.join(", ")),
        };
        let left = match told {
            Some(said) => said,
            _ if self.typing.string().trim().is_empty() => lang.pick("Enter 打开 · Ctrl+Enter 打开所在文件夹 · Tab 切换类别", "Enter to open · Ctrl+Enter to open containing folder · Tab to switch category").into(),
            // (What is shown is what was typed itself: see `results::gather`.)
            _ if self.shown.total == 0 && !self.shown.lines.is_empty() => not_searched(lang.pick("本机未找到相符的项目", "No results on this PC").into()),
            // (A paired PC alone that did not answer says so in the list.)
            _ if self.shown.lines.is_empty() && matches!(self.scope, Scope::Pc(_)) => String::new(),
            _ => not_searched(match lang {
                Lang::Zh => format!("共 {} 项", count_said(self.shown.total)),
                Lang::En => format!("{} found", count_said(self.shown.total)),
            }),
        };
        let left_wide = frame.gfx.measure(&left, font).min(WIDTH / 2.0 - 16.0);
        frame.text(&left, font, ink.text3, 16.0, y, WIDTH / 2.0 - 16.0, Align::Start);
        // (This PC's index says nothing of a paired PC searched alone.)
        if matches!(self.scope, Scope::Pc(_)) {
            return;
        }
        let right = WIDTH - 16.0;
        // How the index stands: being made (a dot breathing before it), or kept current; where there is room for it.
        let (said, building) = standing_said(lang);
        let wide = frame.gfx.measure(&said, font).min(WIDTH / 2.0 - 32.0);
        if right - wide < 16.0 + left_wide + 24.0 {
            return;
        }
        let x = right - wide;
        frame.text(&said, font, ink.text3, x, y, wide + 1.0, Align::Start);
        if building {
            // (Not breathing with Windows' animation effects off: nothing loops then.)
            let phase = if crate::ui::motion::reduced() { 0.5 } else { (crate::station::now_ms() % 1600) as f32 / 1600.0 };
            let alpha = 0.35 + 0.65 * (0.5 - 0.5 * (phase * std::f32::consts::TAU).cos());
            frame.fill_circle(ink.accent.alpha(alpha), Point { x: x - 9.0, y: top + FOOT / 2.0 }, 3.0);
        }
    }

    // ----- Places -----

    /// What is at (`x`, `y`) on the sheet (DIPs), the last drawn first.
    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|(_, hit)| *hit)
    }

    /// What the pointer is on (nothing, off the window).
    /// Whether the pointer is on the window, over `r` on its sheet (a button being drawn there now, with what is
    /// pressed where not yet found again).
    fn pointer_within(&self, r: Rect) -> bool {
        let (x, y) = self.on_sheet(self.pointer);
        self.pointer_on && x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
    }

    fn hovered(&self) -> Option<Hit> {
        if !self.pointer_on {
            return None;
        }
        let (x, y) = self.on_sheet(self.pointer);
        self.hit_at(x, y)
    }

    /// The pointer gone off the window (onto another, the look over it, or the desktop): nothing is under it, its card
    /// gone (see `draw`).
    fn left(&mut self) {
        self.pointer_on = false;
        self.tip_for(None);
        self.draw();
        self.follow_rests();
    }

    /// A point on the screen (px) on the sheet (DIPs).
    fn on_sheet(&self, at: POINT) -> (f32, f32) {
        ((at.x - self.rect.left) as f32 / self.scale - self.room, (at.y - self.rect.top) as f32 / self.scale - self.room)
    }

    /// The input method's words and choices put at the caret, in the field's face.
    fn place_ime(&self) {
        let Some(caret) = self.caret else { return };
        let px = |dips: f32| ((dips + self.room) * self.scale).round() as i32;
        crate::ui::typing::place_ime(self.hwnd, POINT { x: px(caret.x), y: px(caret.y) }, px(caret.y + caret.h) - px(caret.y), "Segoe UI", (19.0 * self.scale).round() as i32);
    }

    /// Where in the field's words a point on the sheet (DIPs) is, as a caret put there would be (with no device to lay
    /// them out on, none having been had as it was drawn, where the caret is).
    fn words_at(&self, x: f32) -> Place {
        let Some(gfx) = &self.gfx else { return Place { caret: self.typing.caret, on: self.typing.caret } };
        let layout = gfx.layout(&self.typing.string(), self.font(19.0, 400.0), 100_000.0, Align::Start);
        place_at(&layout, x - self.words.x + self.shifted, 1.0)
    }

    // ----- The mouse -----

    fn moved(&mut self, at: POINT) {
        let before = self.hovered();
        let moved = at.x != self.pointer.x || at.y != self.pointer.y;
        self.pointer = at;
        let (x, _) = self.on_sheet(at);
        if self.list.held() {
            let (_, y) = self.on_sheet(at);
            let (top, tall) = self.bar;
            self.list.drag(y, top, tall);
            return self.draw();
        }
        if self.selecting {
            let to = self.words_at(x);
            self.typing.drag(to);
            self.draw();
            return;
        }
        // Pressed on a file and moved far enough: dragged out (by the station, which takes the pointer from here).
        if let Some((Hit::Row(row), from)) = self.pressed {
            if run::drag_begins(from, at) {
                self.pressed = None;
                // (Only the file pressed on: what is shown changed under it meanwhile, nothing is dragged.)
                let pressed_on = self.pressed_on.take();
                let path = match self.shown.rows().nth(row).map(|row| &row.what) {
                    Some(What::Path(path)) if pressed_on.as_ref() == Some(&What::Path(path.clone())) => Some(path.clone()),
                    _ => None,
                };
                if let Some(path) = path {
                    crate::ui::window::let_go_of_capture(self.hwnd);
                    crate::station::drag::announce();
                    run::ask(Ask::DragOut(vec![run::Given::Files(vec![path])], unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }));
                }
                return;
            }
        }
        let hovered = self.hovered();
        self.tip_for(hovered);
        // (Looked at larger, the name picked is had by the arrows or a click only: the pointer crosses others on its way.)
        if moved && !self.looking() {
            if let Some(Hit::Row(row)) = hovered {
                if row != self.pick {
                    self.pick = row;
                    self.draw();
                    return;
                }
            }
        }
        if hovered != before {
            self.draw();
        }
        self.follow_rests();
    }

    /// The hover card for what the pointer is on (`hovered`): a fetch button's says what it does as it is now (a
    /// folder's with its size where it is known), or that it came (its check, which does nothing); anything else has
    /// none.
    fn tip_for(&mut self, hovered: Option<Hit>) {
        let said = match hovered {
            Some(Hit::Fetch(at)) => self.shown.rows().nth(at).and_then(|row| fetch_tip(row, self.lang)),
            Some(Hit::Button(_, button)) => Some(button.said(self.lang).to_string()),
            _ => None,
        };
        let (Some(hit), Some(said)) = (hovered, said) else {
            if self.tipped.take().is_some() {
                crate::ui::tip::hide();
            }
            return;
        };
        if self.tipped.as_ref().is_some_and(|(tipped, was)| *tipped == hit && *was == said) {
            return;
        }
        let Some(r) = self.hits.iter().rev().find(|(_, shown)| *shown == hit).map(|(r, _)| *r) else { return };
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (left, top) = (self.rect.left + px(self.room), self.rect.top + px(self.room));
        let about = RECT { left: left + px(r.x), top: top + px(r.y), right: left + px(r.x + r.w), bottom: top + px(r.y + r.h) };
        crate::ui::tip::show(self.hwnd, &said, about, self.dark);
        self.tipped = Some((hit, said));
    }

    /// The paired PC's row `at` fetched into the station, or (`then` open) fetched and opened from there; its fetch
    /// stopped where one goes (`toggle`: its button pressed again).
    fn fetch(&mut self, at: usize, then: seek::Then, toggle: bool) {
        let Some(row) = self.shown.rows().nth(at).cloned() else { return };
        let What::Remote { pc, path } = &row.what else { return };
        match seek::of(pc, path) {
            Some(fetch) if toggle && matches!(fetch.state, seek::State::Listing | seek::State::Asking { .. } | seek::State::Coming { .. }) => seek::stop(fetch.job),
            Some(fetch) if matches!(fetch.state, seek::State::Came { .. }) && then == seek::Then::Keep => {}
            _ => {
                seek::fetch(pc, path, row.kind == Kind::Folder, then, seek::By::Search);
            }
        }
        // (Its hover card says what it does now: see `draw`.)
        self.draw();
    }

    fn press(&mut self, at: POINT, shift: bool) {
        let (x, y) = self.on_sheet(at);
        let hit = self.hit_at(x, y);
        // Looked at larger: a press on a name looks at that one, and does nothing more. One elsewhere ends the look, and
        // is a press as ever.
        if self.looking() {
            if let Some(Hit::Row(row)) = hit {
                self.pressed = None;
                return self.look_to(row);
            }
            look::close();
        }
        self.pressed = hit.map(|hit| (hit, at));
        self.pressed_on = hit.and_then(Hit::row).and_then(|row| self.shown.rows().nth(row)).map(|row| row.what.clone());
        match hit {
            // Outside the sheet: away.
            None => self.close(false),
            Some(Hit::Field) => {
                let to = self.words_at(x);
                let twice = self.clicks.press(at) == windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK;
                self.typing.press(to, shift, twice);
                self.selecting = true;
                self.caret_on = true;
                unsafe { SetCapture(self.hwnd) };
                self.draw();
            }
            Some(Hit::Thumb) => {
                let (top, tall) = self.bar;
                self.list.hold(y, top, tall);
                unsafe { SetCapture(self.hwnd) };
            }
            Some(_) => unsafe {
                SetCapture(self.hwnd);
            },
        }
    }

    fn release(&mut self, at: POINT, ctrl: bool) {
        crate::ui::window::let_go_of_capture(self.hwnd);
        self.selecting = false;
        self.list.let_go();
        let Some((pressed, _)) = self.pressed.take() else { return };
        let (x, y) = self.on_sheet(at);
        if self.hit_at(x, y) != Some(pressed) {
            return;
        }
        let pressed_on = self.pressed_on.take();
        if pressed.row().is_some_and(|row| self.shown.rows().nth(row).map(|row| &row.what) != pressed_on.as_ref()) {
            return;
        }
        match pressed {
            Hit::Clear => {
                self.typing.anchor = 0;
                self.typing.caret = self.typing.text.len();
                self.typing.put(&[]);
                self.ask(true);
                self.draw();
            }
            Hit::Chip(view) => self.choose(view),
            Hit::Sort => self.press_picker(Hit::Sort),
            Hit::Turn => {
                self.put_in(chosen(self.order, self.order.by));
                self.draw();
            }
            Hit::ShowAll => {
                self.expanded = true;
                self.ask(false);
            }
            Hit::ShowPc(n) => {
                if let Some(head) = self.shown.lines.iter().filter_map(|line| if let Line::Pc(head) = line { Some(head) } else { None }).nth(n) {
                    self.others_all.push(head.pc.clone());
                    self.compose();
                    self.draw();
                }
            }
            Hit::Scope => self.press_picker(Hit::Scope),
            Hit::Fetch(row) => {
                self.pick_by_user(row);
                self.fetch(row, seek::Then::Keep, true);
            }
            Hit::Button(row, button) => {
                self.pick_by_user(row);
                self.act(button.act());
            }
            Hit::Pause | Hit::GoOn => {
                if let Some((_, scan)) = &self.scan {
                    if pressed == Hit::Pause {
                        scan.stop();
                    } else {
                        scan.go_on();
                    }
                }
            }
            Hit::Undo => self.put_back(),
            Hit::Go => {
                if let Some(job) = self.asking {
                    seek::go(job);
                }
            }
            Hit::Stop => {
                if let Some(job) = self.asking {
                    seek::stop(job);
                }
            }
            // A paired PC's: picked by a click, fetched and opened by a double click (a click fetches nothing unasked).
            Hit::Row(row) if matches!(self.shown.rows().nth(row).map(|row| &row.what), Some(What::Remote { .. })) => {
                self.pick_by_user(row);
                let what = self.shown.rows().nth(row).map(|row| row.what.clone());
                let twice = match (&self.clicked, &what) {
                    (Some((was, at)), Some(what)) => was == what && at.elapsed() <= Duration::from_millis(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64),
                    _ => false,
                };
                self.clicked = if twice { None } else { what.map(|what| (what, Instant::now())) };
                if twice {
                    return self.act(Act::Open);
                }
                self.draw();
            }
            Hit::Row(row) => {
                self.pick_by_user(row);
                self.act(if ctrl { Act::Show } else { Act::Open });
            }
            Hit::Field | Hit::Sheet | Hit::Thumb => {}
        }
    }

    fn wheel(&mut self, turns: f32) {
        self.list.by(-turns * WHEEL);
        self.draw();
    }

    /// The menu of the name under the pointer, at the pointer.
    fn context(&mut self, at: POINT) {
        let (x, y) = self.on_sheet(at);
        let Some(Hit::Row(row)) = self.hit_at(x, y) else { return };
        self.pick_by_user(row);
        self.draw();
        let Some(picked) = self.picked() else { return };
        let what = picked.what.clone();
        let lang = self.lang;
        // (A paired PC's: fetched, looked at, its path copied. Nothing that acts on this PC's files.)
        if let What::Remote { .. } = picked.what {
            let mut choices = vec![
                (Act::Open, lang.pick("取回并打开", "Fetch and open"), Icon::Maximize),
                (Act::Look, lang.pick("快速查看", "Quick look"), Icon::Eye),
                (Act::Fetch, lang.pick("取回到中转站", "Fetch to Station"), Icon::Download),
            ];
            // (A folder: shown in the organizer, as that PC's.)
            if picked.kind == Kind::Folder {
                choices.push((Act::Organize, lang.pick("在磁盘整理中查看", "Show in Disk Organizer"), Icon::Disk));
            }
            choices.push((Act::CopyPath, lang.pick("复制路径", "Copy path"), Icon::Clipboard));
            let items = choices.iter().map(|(_, label, icon)| Item::new(*label, Some(Mark::Icon(*icon)), false, false)).collect();
            if let Some(menu) = Menu::open_at(items, Look::of(self.skin, self.dark), at, false, false) {
                self.menu = Some((menu, MenuOf::Row(choices.into_iter().map(|(act, ..)| act).collect(), what)));
            }
            return;
        }
        let mut choices: Vec<(Act, &'static str, Icon)> = match picked.what {
            What::Answer(_) => vec![(Act::Copy, lang.pick("复制结果", "Copy the result"), Icon::Copy)],
            _ => vec![(Act::Open, lang.pick("打开", "Open"), Icon::Maximize)],
        };
        if runs_as_admin(picked) {
            choices.push((Act::Admin, lang.pick("以管理员身份运行", "Run as administrator"), Icon::AppWindow));
        }
        match &picked.what {
            What::Path(path) => {
                choices.push((Act::Show, lang.pick("打开所在文件夹", "Open containing folder"), Icon::Folder));
                if picked.kind == Kind::Folder && path.to_str().and_then(|path| path.get(..3)).is_some_and(crate::ui::disk::shows) {
                    choices.push((Act::Organize, lang.pick("在磁盘整理中查看", "Show in Disk Organizer"), Icon::Disk));
                }
                if picked.kind != Kind::Folder {
                    choices.push((Act::Copy, lang.pick("复制", "Copy"), Icon::Copy));
                }
                choices.push((Act::CopyPath, lang.pick("复制路径", "Copy path"), Icon::Clipboard));
                choices.push((Act::Terminal, RowButton::Terminal.said(lang), Icon::SquareTerminal));
                // (Of a file on a drive of this PC: none on the network asked of as the menu opens.)
                if picked.kind != Kind::Folder && crate::search::local(path) {
                    choices.push((Act::InUse, lang.pick("查看占用", "What's using this file"), Icon::Lock));
                }
                choices.push((Act::Delete, RowButton::Delete.said(lang), Icon::Trash));
            }
            What::Item(_) => choices.push((Act::Copy, lang.pick("复制", "Copy"), Icon::Copy)),
            What::Url(_) => choices.push((Act::Copy, lang.pick("复制网址", "Copy the address"), Icon::Copy)),
            _ => {}
        }
        let items = choices.iter().map(|(_, label, icon)| Item::new(*label, Some(Mark::Icon(*icon)), false, false)).collect();
        if let Some(menu) = Menu::open_at(items, Look::of(self.skin, self.dark), at, false, false) {
            self.menu = Some((menu, MenuOf::Row(choices.into_iter().map(|(act, ..)| act).collect(), what)));
        }
    }

    /// A message for the menu up, if it is its own: taken.
    fn menu_message(&mut self, msg: &MSG) -> bool {
        let Some((menu, ..)) = &mut self.menu else { return false };
        if !menu.owns(msg.hwnd) {
            return false;
        }
        match menu.handle(msg) {
            menu::Handled::Not => false,
            menu::Handled::Taken => true,
            menu::Handled::Done(choice) => {
                self.end_menu(choice);
                true
            }
        }
    }

    /// The menu left by something else coming to the front: gone, and the window with it, where it was not the window.
    fn menu_left(&mut self) {
        if self.menu.as_ref().is_some_and(|(menu, ..)| menu.left()) {
            self.end_menu(None);
        }
    }

    fn end_menu(&mut self, choice: Option<usize>) {
        let Some((menu, of)) = self.menu.take() else { return };
        menu.close();
        match (choice, of) {
            (Some(at), MenuOf::Row(acts, what)) => {
                let row = self.shown.rows().position(|row| row.what == what);
                if let Some(row) = row {
                    self.pick_by_user(row);
                    self.act(acts[at]);
                }
            }
            // The order chosen; the one it is in chosen again, the other way (how well they meet goes one way only).
            (Some(at), MenuOf::Sort) => {
                self.put_in(chosen(self.order, SORTS[at]));
                self.draw();
            }
            (Some(at), MenuOf::Scope(mut scopes)) => self.choose_scope(scopes.swap_remove(at)),
            (None, _) if unsafe { GetForegroundWindow() } != self.hwnd => self.close(false),
            (None, MenuOf::Sort | MenuOf::Scope(_)) => self.draw(),
            (None, MenuOf::Row(..)) => {}
        }
    }

    // ----- The keyboard -----

    fn key(&mut self, key: VIRTUAL_KEY, shift: bool, ctrl: bool) {
        // Looked at larger: Esc ends the look (and nothing more), the arrows go through what may be looked at; Enter and
        // Ctrl+C do as ever with the name picked; another key ends it, and is a key as ever. Files together looked at
        // (a folder's): the arrows, Enter, Ctrl+C and Backspace the look's, as on the panel (see `look::among`).
        if self.looking() {
            if look::among() {
                let handed = match key {
                    VK_LEFT => Some(look::Key::Left),
                    VK_RIGHT => Some(look::Key::Right),
                    VK_UP => Some(look::Key::Up),
                    VK_DOWN => Some(look::Key::Down),
                    VK_RETURN => Some(look::Key::Open),
                    VK_C if ctrl && !shift => Some(look::Key::Copy),
                    VK_BACK if look::inside() => Some(look::Key::Back),
                    _ => None,
                };
                if let Some(handed) = handed {
                    return look::key(handed);
                }
            }
            match key {
                VK_ESCAPE => return look::close(),
                VK_UP | VK_LEFT => return self.look_step(false),
                VK_DOWN | VK_RIGHT => return self.look_step(true),
                VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_RETURN => {}
                VK_C if ctrl => {}
                _ => look::close(),
            }
        }
        let rows = self.rows();
        let page = ((LIST_MOST / ROW) as usize).max(1);
        match key {
            VK_ESCAPE => return self.close(true),
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT if rows > 0 => {
                self.pick = match key {
                    VK_UP => self.pick.saturating_sub(1),
                    VK_DOWN => (self.pick + 1).min(rows - 1),
                    VK_PRIOR => self.pick.saturating_sub(page),
                    _ => (self.pick + page).min(rows - 1),
                };
                self.picked_for = self.asked;
                self.follow = true;
            }
            VK_TAB => {
                // (The next that may be chosen where it looks now.)
                let views: Vec<View> = View::EVERY.into_iter().filter(|view| self.takes(*view)).collect();
                let at = views.iter().position(|view| *view == self.view).unwrap_or(0);
                let n = views.len();
                return self.choose(views[if shift { (at + n - 1) % n } else { (at + 1) % n }]);
            }
            VK_RETURN => {
                return self.act_by_key(match (ctrl, shift) {
                    (true, true) => Act::Admin,
                    (true, false) => Act::Show,
                    _ => Act::Open,
                });
            }
            VK_C if ctrl && shift => return self.act_by_key(Act::CopyPath),
            // (Copied with nothing of the field selected: the name picked.)
            VK_C if ctrl && self.typing.selection().is_empty() => return self.act_by_key(Act::Copy),
            _ => return self.type_key(key, shift, ctrl),
        }
        self.draw();
    }

    /// A key for the field's words: the caret moved, words taken away, copied or pasted.
    fn type_key(&mut self, key: VIRTUAL_KEY, shift: bool, ctrl: bool) {
        let before = self.typing.text.clone();
        if !crate::ui::typing::key(self.hwnd, key, Held { shift, ctrl }, &mut |change| change(&mut self.typing)) {
            return;
        }
        self.caret_on = true;
        if self.typing.text != before {
            self.expanded = false;
            self.ask(true);
        }
        self.draw();
    }

    /// A character typed (or given by the input method).
    fn char(&mut self, unit: u16) {
        if unit < 0x20 || unit == 0x7F {
            return;
        }
        if self.looking() {
            look::close();
        }
        self.typing.put(&[unit]);
        self.caret_on = true;
        self.expanded = false;
        self.ask(true);
        self.draw();
    }

    // ----- Looked at larger -----

    /// Whether the name picked is looked at larger (see `ui::look`).
    fn looking(&self) -> bool {
        look::up_for(self.hwnd)
    }

    /// Shown, in front, and the first name in it that may be looked at larger picked and looked at; none found yet, the
    /// first that is, as it is.
    fn preview_first(&mut self) {
        if !self.visible() {
            // (Showing, it looks again afresh, and what is found afresh puts away what was looked at: the first of
            // what it finds looked at, once found.)
            self.show();
            self.preview_owed = true;
            return;
        }
        self.come_forward();
        let lang = self.lang;
        let Some(first) = self.shown.rows().position(|row| looked_at(row, lang).is_some()) else {
            self.preview_owed = true;
            return;
        };
        self.preview_owed = false;
        self.pick = first;
        self.follow = true;
        if !self.looking() {
            self.preview();
        }
        self.draw();
    }

    /// The name picked looked at larger beside the sheet, the others that may be had by the arrows; looked at, gone back
    /// into its row. (A program, a page of Settings: nothing more to show, nothing done.)
    fn preview(&mut self) {
        match previewing(self.looking(), self.settled() || self.picked_for == self.asked, self.look_found) {
            Previewing::Close => look::close(),
            Previewing::WhenFound => self.look_found = true,
            Previewing::Not => self.look_found = false,
            Previewing::Open => self.look_at_picked(),
        }
    }

    /// The name picked looked at larger (see `preview`).
    fn look_at_picked(&mut self) {
        let (looked, items) = self.lookable();
        let Some(at) = looked.iter().position(|row| *row == self.pick) else { return };
        self.looked = looked;
        self.looked_keys = items.iter().map(|item| item.key).collect();
        look::open(look::Opening { items, at, owner: self.hwnd.0 as isize, beside: Some(self.sheet_on_screen()), skin: self.skin, dark: self.dark, frost: self.frost, tell: Some(LOOKED) });
    }

    /// The name at `row` among those shown picked, and looked at larger where it may be (else the look goes).
    fn look_to(&mut self, row: usize) {
        self.pick_by_user(row);
        self.follow = true;
        match self.looked.contains(&row).then(|| self.shown.rows().nth(row)).flatten() {
            Some(picked) => look::show(key_of(&picked.what)),
            None => look::close(),
        }
        self.draw();
    }

    /// The next name that may be looked at larger (`forward`), or the one before, looked at.
    fn look_step(&mut self, forward: bool) {
        let Some(at) = self.looked.iter().position(|row| *row == self.pick) else { return };
        let to = if forward { at + 1 } else { at.wrapping_sub(1) };
        if let Some(&row) = self.looked.get(to) {
            self.look_to(row);
        }
    }

    /// The look told which name it shows now (`at`, in its order), or that it went (`usize::MAX`).
    fn looked_told(&mut self, at: usize) {
        if let Some(&row) = self.looked.get(at) {
            if row != self.pick {
                self.pick_by_user(row);
                self.follow = true;
            }
        }
        self.draw();
    }

    /// Each name as much as it shows of the list, by its place among those shown, and where that is on the screen (px).
    fn rows_on_screen(&self) -> Vec<(usize, RECT)> {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (left, top) = (self.rect.left + px(self.room), self.rect.top + px(self.room));
        self.hits
            .iter()
            .filter_map(|(r, hit)| match hit {
                Hit::Row(at) => Some((*at, RECT { left: left + px(r.x), top: top + px(r.y), right: left + px(r.x + r.w), bottom: top + px(r.y + r.h) })),
                _ => None,
            })
            .collect()
    }

    // ----- What is done -----

    /// `act` done with the name picked, asked for by a key: with what is typed now, once it is found, not with what is
    /// still shown of what was typed before (a sum's last figure typed and Enter at once copied what it came to without
    /// it); with the one picked of those still shown, where it was picked among them since.
    fn act_by_key(&mut self, act: Act) {
        if acts_now(self.settled(), self.picked_for == self.asked) {
            self.act(act);
        } else {
            self.act_found = Some(act);
        }
    }

    /// What is typed looked for on the web, whatever is picked.
    fn search_web(&mut self) {
        let Some(Row { what: What::Url(url), .. }) = results::web_row(&self.typing.string(), self.web, self.lang) else { return };
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        shell("open", &url, "");
        self.close(false);
    }

    /// `act` done with the name picked; the window gone after it opened something, or showed it.
    fn act(&mut self, act: Act) {
        // (One asked for before, not done yet, is not done after it.)
        self.act_found = None;
        let Some(row) = self.picked().cloned() else { return };
        let lang = self.lang;
        // (A paired PC's opens nothing at once: it is fetched first, the window left up to show how that goes.)
        let opens = (matches!(act, Act::Open | Act::Admin | Act::Show | Act::Terminal) && !matches!(row.what, What::Remote { .. })) || act == Act::Organize;
        // (What opens it comes to the front, the window gone meanwhile.)
        if opens {
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        }
        match (&row.what, act) {
            (What::Program(target), Act::Open) => run::ask(Ask::Launch(target.clone())),
            (What::Program(target), Act::Admin) => shell("runas", target, ""),
            (What::Page(at), Act::Open | Act::Admin) => match PAGES[*at].opens {
                Opens::Settings(uri) => shell("open", uri, ""),
                Opens::Tool(program, given) => shell(if act == Act::Admin { "runas" } else { "open" }, program, given),
                Opens::DiskOrganizer => {
                    let by = self.sheet_on_screen();
                    self.close(false);
                    crate::ui::disk::open_last(Some(by));
                    return;
                }
            },
            (What::Path(path), Act::Organize) => {
                let by = self.sheet_on_screen();
                let path = path.clone();
                self.close(false);
                crate::ui::disk::open_folder(&path, Some(by));
                return;
            }
            (What::Path(path), Act::Open) => run::ask(Ask::Files(vec![path.clone()], FilesAct::Open)),
            (What::Path(path), Act::Admin) if runs_as_admin(&row) => shell("runas", &path.display().to_string(), ""),
            (What::Path(path), Act::Show) => run::ask(Ask::Files(vec![path.clone()], FilesAct::Show)),
            (What::Path(path), Act::Terminal) => {
                let folder = if row.kind == Kind::Folder { path.clone() } else { path.parent().map_or_else(|| path.clone(), Path::to_path_buf) };
                terminal_in(&folder);
            }
            (What::Path(path), Act::Delete) => return self.recycle(path.clone()),
            (What::Path(path), Act::InUse) => crate::ui::held::show(path.clone(), crate::ui::held::Beside::Rect(self.sheet_on_screen())),
            (What::Path(path), Act::Copy) if row.kind != Kind::Folder => {
                run::ask(Ask::Files(vec![path.clone()], FilesAct::Copy(None)));
                self.tell(lang.pick("已复制文件", "File copied"));
            }
            (What::Path(path), Act::CopyPath | Act::Copy) => {
                run::ask(Ask::CopyText(path.display().to_string(), None));
                self.tell(lang.pick("已复制路径", "Path copied"));
            }
            (What::Note(name), Act::Open) => {
                let by = self.sheet_on_screen();
                let (skin, dark) = (self.skin, self.dark);
                self.close(false);
                crate::ui::beside::open(crate::ui::beside::Opening { page: crate::ui::beside::Page::Note(Some(name.clone())), by, side: crate::ui::beside::Side::Below, skin, dark, folder: None, owner: 0, zoom: 1.0 });
                return;
            }
            (What::Todo(text), Act::Open) => {
                crate::todo::add(text, None);
                self.close(false);
                return;
            }
            // (Copied: the front is given back to what it is pasted into.)
            (What::Answer(figures), Act::Open) => {
                run::ask(Ask::CopyText(figures.clone(), None));
                self.close(true);
                return;
            }
            (What::Answer(figures), Act::Copy) => {
                run::ask(Ask::CopyText(figures.clone(), None));
                self.tell(&format!("{}{figures}", lang.pick("已复制 ", "Copied ")));
            }
            (What::Url(url), Act::Open) => shell("open", url, ""),
            (What::Url(url), Act::Copy) => {
                run::ask(Ask::CopyText(url.clone(), None));
                self.tell(lang.pick("已复制网址", "Address copied"));
            }
            (What::Item(id), Act::Open) => run::ask(Ask::Open(*id)),
            (What::Item(id), Act::Show) => run::ask(Ask::Show(*id)),
            (What::Item(id), Act::Copy) => {
                run::ask(Ask::Copy(*id));
                self.tell(lang.pick("已复制", "Copied"));
            }
            (What::Remote { pc, path }, Act::Organize) => {
                let by = self.sheet_on_screen();
                let (pc, path) = (pc.clone(), std::path::PathBuf::from(path));
                self.close(false);
                crate::ui::disk::open_pc_folder(&pc, &path, Some(by));
                return;
            }
            (What::Remote { .. }, Act::Open) => return self.fetch(self.pick, seek::Then::Open, false),
            (What::Remote { .. }, Act::Fetch) => return self.fetch(self.pick, seek::Then::Keep, false),
            (What::Remote { path, .. }, Act::CopyPath) => {
                run::ask(Ask::CopyText(path.clone(), None));
                self.tell(lang.pick("已复制路径", "Path copied"));
            }
            (_, Act::Look) => {
                if !self.looking() {
                    self.preview();
                }
                return;
            }
            _ => return,
        }
        if opens {
            self.close(false);
        }
    }

    /// The file or folder at `path` moved to the Recycle Bin (on a thread of its own: a large folder takes a while),
    /// no longer shown meanwhile; then said so in the foot a moment, with a button putting it back (see `recycled`).
    fn recycle(&mut self, path: PathBuf) {
        let asked = crate::disk::now();
        self.gone.push(path.clone());
        self.undo = Some((path.clone(), asked, None));
        self.reshown();
        let hwnd = self.hwnd.0 as isize;
        crate::disk::act::by_the_shell(move || {
            let done = crate::disk::act::recycled(&path);
            RECYCLED.lock().unwrap().push((path, false, done.is_some(), asked, done.flatten()));
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), RECYCLED_TOLD, WPARAM(0), LPARAM(0)) };
        });
    }

    /// What was last moved to the Recycle Bin put back where it was (see `disk::act::put_back`).
    fn put_back(&mut self) {
        let Some((path, asked, Some((_, held)))) = self.undo.take() else { return };
        let hwnd = self.hwnd.0 as isize;
        crate::disk::act::by_the_shell(move || {
            let done = crate::disk::act::put_back(&held, &path);
            RECYCLED.lock().unwrap().push((path, true, done, asked, None));
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), RECYCLED_TOLD, WPARAM(0), LPARAM(0)) };
        });
        self.draw();
    }

    /// What was moved to the Recycle Bin, or put back, told: moved, it may be put back a moment; not moved, or put back,
    /// it is shown again (not put back, it is said so).
    fn recycled(&mut self) {
        let lang = self.lang;
        let told: Vec<Recycled> = std::mem::take(&mut *RECYCLED.lock().unwrap());
        for (path, back, done, asked, held) in told {
            match (back, done) {
                (false, true) => {
                    // (Deleted for good, asked first, its drive having no Recycle Bin: nothing to put back.)
                    if self.undo.as_ref().is_some_and(|(was, at, _)| *was == path && *at == asked) {
                        self.undo = held.map(|held| (path, asked, Some((Instant::now(), held))));
                    }
                }
                (false, false) => {
                    self.gone.retain(|gone| *gone != path);
                    if self.undo.as_ref().is_some_and(|(was, ..)| *was == path) {
                        self.undo = None;
                    }
                    self.told = Some((lang.pick("未能移至回收站，可能没有权限或正在使用", "Couldn't move it to the Recycle Bin (no permission, or in use)").into(), Instant::now()));
                }
                (true, true) => self.gone.retain(|gone| *gone != path),
                (true, false) => self.told = Some((lang.pick("未能从回收站还原", "Couldn't restore it from the Recycle Bin").into(), Instant::now())),
            }
        }
        if self.up {
            self.reshown();
        }
    }

    /// What is shown made again as it is to be (what was moved to the Recycle Bin left out): files' contents found
    /// shown again, names looked for again.
    fn reshown(&mut self) {
        if self.view == View::Contents {
            // (Shown again from its first find: what was moved to the Recycle Bin, or put back, as it is now.)
            self.contents = None;
            self.contents_found(false);
        } else {
            self.ask(false);
        }
    }

    /// `said` in the foot a moment.
    fn tell(&mut self, said: &str) {
        self.told = Some((said.into(), Instant::now()));
        self.draw();
    }

    /// Where the sheet is on the screen (px).
    fn sheet_on_screen(&self) -> RECT {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let (left, top) = (self.rect.left + px(self.room), self.rect.top + px(self.room));
        RECT { left, top, right: left + px(WIDTH), bottom: top + px(self.height) }
    }

    /// A look at what may have changed while it is up: a picture made for a row, the index grown or done, a word in
    /// the foot gone, and, while it is not yet shown, the region it is to be shown with (see `appear`), asked for again
    /// each time: its caret's timer, which drew it, never comes where the caret is set not to blink, and a search
    /// hidden as it opened, its region not given it, stayed so once the system could give it one.
    fn watch(&mut self) {
        let pictures = crate::station::thumbs::changes();
        let changed = self.waiting && pictures != self.pictures;
        self.pictures = pictures;
        let building = crate::search::standing().iter().any(|standing| !standing.ready);
        let told = self.told.as_ref().is_some_and(|(_, at)| at.elapsed() >= TOLD_FOR && at.elapsed() < TOLD_FOR + std::time::Duration::from_millis(WATCH_EVERY as u64 * 2))
            || self.undo.as_ref().is_some_and(|(.., since)| since.as_ref().is_some_and(|(since, _)| since.elapsed() >= UNDO_FOR && since.elapsed() < UNDO_FOR + std::time::Duration::from_millis(WATCH_EVERY as u64 * 2)));
        // (A fetch's check goes once it has shown its while.)
        let fetched = !seek::all_of(seek::By::Search).is_empty();
        if changed || building || told || fetched || !self.visible() {
            self.draw();
        }
    }
}

/// That a fetch came, `skipped` of its files not read there, said in the foot (the organizer's too).
pub(crate) fn fetched_said(skipped: u64, lang: Lang) -> String {
    match (skipped, lang) {
        (0, _) => lang.pick("已取回到中转站", "Fetched to Station").to_string(),
        (skipped, Lang::Zh) => format!("已取回到中转站，{} 个文件未能读取", count_said(skipped as usize)),
        (skipped, Lang::En) => format!("Fetched to Station. {} files couldn't be read", count_said(skipped as usize)),
    }
}

/// Why a fetch from the paired PC called `alias` did not come, said in the foot (the organizer's too).
pub(crate) fn unfetched_said(why: seek::Unfetched, alias: &str, lang: Lang) -> String {
    use seek::Unfetched;
    let reason = match (why, lang) {
        (Unfetched::NotReached, Lang::Zh) => format!("{alias} 未响应"),
        (Unfetched::NotReached, Lang::En) => format!("{alias} isn't responding"),
        (Unfetched::Refused, Lang::Zh) => format!("{alias} 未允许本机查看"),
        (Unfetched::Refused, Lang::En) => format!("{alias} doesn't let this PC view it"),
        (Unfetched::NotThere, _) => lang.pick("文件已不存在", "The file no longer exists").into(),
        (Unfetched::CannotBeRead, _) => lang.pick("无法读取此文件", "Can't read this file").into(),
        (Unfetched::InTheCloud, _) => lang.pick("文件仅存储在云端", "The file is only in the cloud").into(),
        (Unfetched::Changed, _) => lang.pick("文件在取回时发生了更改", "The file changed while it was fetched").into(),
        (Unfetched::NoRoom, _) => lang.pick("磁盘空间不足", "Not enough disk space").into(),
        (Unfetched::TooLarge, _) => lang.pick("文件超过中转站的大小上限", "The file is larger than Station takes").into(),
        (Unfetched::TooMany, _) => lang.pick("文件太多", "Too many files").into(),
        (Unfetched::Stopped, _) => lang.pick("已停止", "Stopped").into(),
        (Unfetched::Nothing, _) => lang.pick("文件夹中没有可读取的文件", "The folder has no files that can be read").into(),
    };
    match lang {
        Lang::Zh => format!("未能取回：{reason}"),
        Lang::En => format!("Couldn't fetch: {reason}"),
    }
}

/// How wide the scope's button is with no name in it (DIPs).
fn scope_bare() -> f32 {
    SCOPE_PAD + SCOPE_ICON + SCOPE_SPACE + SCOPE_CHEVRON + SCOPE_PAD
}

/// Whether what a key does is done at once: what shows is found for what was last asked (`asked`, what shows found for
/// `settled`), or a name was picked since it was asked (`picked`).
fn acts_now(settled: bool, picked: bool) -> bool {
    settled || picked
}

/// The colours what is on the sheet is drawn in, besides the sheet's own.
struct Inks {
    text: Color,
    text2: Color,
    text3: Color,
    hover: Color,
    pick: Color,
    mark: Color,
    accent: Color,
    link: Color,
    selection: Color,
}

impl Inks {
    /// The same, `shown` as clear (0 to 1): what comes up drawn in them.
    fn faded(&self, shown: f32) -> Inks {
        let by = |c: Color| c.alpha(shown);
        Inks {
            text: by(self.text),
            text2: by(self.text2),
            text3: by(self.text3),
            hover: by(self.hover),
            pick: by(self.pick),
            mark: by(self.mark),
            accent: by(self.accent),
            link: by(self.link),
            selection: by(self.selection),
        }
    }

    fn of(finder: &Finder, c: &Colours) -> Inks {
        let theme = Theme::new(finder.skin, finder.dark);
        let dark = finder.dark;
        let accent = theme::accent(dark);
        match finder.skin {
            // Chart paper's in its own ink: what was met underlined.
            Skin::Paper => Inks {
                text: c.text,
                text2: theme.text2,
                text3: theme.text3,
                hover: theme.hover,
                pick: theme.hover,
                mark: c.text,
                accent: c.text,
                link: c.text,
                selection: c.text.alpha(0.2),
            },
            _ => Inks {
                text: c.text,
                text2: theme.text2,
                text3: theme.text3,
                hover: c.highlight,
                pick: if dark { Color::hex(0xFFFFFF, 0.08) } else { Color::hex(0x000000, 0.055) },
                mark: accent.alpha(if dark { 0.3 } else { 0.22 }),
                accent,
                link: accent,
                selection: accent.alpha(0.35),
            },
        }
    }
}

/// Whether what `row` names can be run as an administrator: a program, a tool, a file that runs.
fn runs_as_admin(row: &Row) -> bool {
    match &row.what {
        What::Program(_) => true,
        What::Page(at) => PAGES[*at].tool(),
        What::Path(path) if row.kind != Kind::Folder => {
            let extension = path.extension().map(|extension| extension.to_string_lossy().to_lowercase()).unwrap_or_default();
            matches!(extension.as_str(), "exe" | "bat" | "cmd" | "msi" | "lnk")
        }
        _ => false,
    }
}

/// `file` (with `given`) opened by the shell as `verb` has it.
fn shell(verb: &str, file: &str, given: &str) {
    let given = (!given.is_empty()).then(|| HSTRING::from(given));
    unsafe {
        ShellExecuteW(None, &HSTRING::from(verb), &HSTRING::from(file), given.as_ref().map_or(PCWSTR::null(), |given| PCWSTR(given.as_ptr())), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Where `marks` (characters of `text`, from and to) are in `shown`, `text` as it was shortened to fit: at its end or in
/// its middle, by one ellipsis put in place of what is left out. One wholly or partly left out marks the ellipsis with
/// what is left of it.
fn shown_marks(text: &str, shown: &str, marks: &[(usize, usize)]) -> Vec<(usize, usize)> {
    if shown == text {
        return marks.iter().copied().filter(|(from, to)| from < to).collect();
    }
    let (whole, cut): (Vec<char>, Vec<char>) = (text.chars().collect(), shown.chars().collect());
    let put = |at: usize| cut[at] == '…' && whole.starts_with(&cut[..at]) && whole.ends_with(&cut[at + 1..]);
    let Some(start) = (0..cut.len()).find(|&at| put(at)) else { return Vec::new() };
    let end = whole.len() - (cut.len() - start - 1);
    // (Where each character is now: those left out at the ellipsis.)
    let now = |at: usize| if at < start { at } else if at < end { start } else { at - end + start + 1 };
    marks.iter().filter(|(from, to)| from < to).map(|&(from, to)| (now(from), now(to - 1) + 1)).collect()
}

/// Where in its file a line found is, as its row says it (none for a document's paragraph: it says no more than the
/// line does): its line, its slide, its sheet (as much of its name as fits) and row.
fn place_said(at: &crate::search::content::Place, lang: Lang) -> Option<String> {
    use crate::search::content::Place;
    Some(match (at, lang) {
        (Place::Line(number), Lang::Zh) => format!("第 {} 行", count_said(*number as usize)),
        (Place::Line(number), Lang::En) => format!("Line {}", count_said(*number as usize)),
        (Place::Slide(number), Lang::Zh) => format!("第 {} 张幻灯片", count_said(*number as usize)),
        (Place::Slide(number), Lang::En) => format!("Slide {}", count_said(*number as usize)),
        (Place::Row { sheet, row }, _) => {
            let sheet: String = if sheet.chars().count() > 12 { sheet.chars().take(11).chain(['…']).collect() } else { sheet.clone() };
            match lang {
                Lang::Zh => format!("{sheet} · 第 {} 行", count_said(*row as usize)),
                Lang::En => format!("{sheet} · Row {}", count_said(*row as usize)),
            }
        }
        (Place::Paragraph, _) => return None,
    })
}

/// A terminal opened in `folder`: Windows Terminal where it is installed (its default profile), else PowerShell.
fn terminal_in(folder: &Path) {
    let folder = HSTRING::from(folder.as_os_str());
    unsafe {
        // (Started in the folder, told to open there: the folder's path is never one of what it is given, as a path
        // ending in a backslash would end its quotes.)
        // (Each by where it is installed, not looked for first in the folder, which may hold a program of its name:
        // Windows Terminal's alias among this user's apps, else Windows PowerShell's in the system's folder.)
        let terminal = crate::pcs::served::known(&windows::Win32::UI::Shell::FOLDERID_LocalAppData).map(|local| local.join(r"Microsoft\WindowsApps\wt.exe")).filter(|wt| std::fs::symlink_metadata(wt).is_ok());
        let started = terminal.is_some_and(|wt| ShellExecuteW(None, w!("open"), &HSTRING::from(wt.as_os_str()), w!("-d ."), &folder, SW_SHOWNORMAL).0 as isize > 32);
        if !started {
            let system = crate::pcs::served::known(&windows::Win32::UI::Shell::FOLDERID_System).unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32"));
            let powershell = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
            ShellExecuteW(None, w!("open"), &HSTRING::from(powershell.as_os_str()), PCWSTR::null(), &folder, SW_SHOWNORMAL);
        }
    }
}

/// How the drives' index stands, said: being made (and how far), or kept current; and whether it is being made.
fn standing_said(lang: Lang) -> (String, bool) {
    if !crate::search::on() {
        return (lang.pick("文件索引已关闭", "File index is off").into(), false);
    }
    let standing = crate::search::standing();
    let names: usize = standing.iter().map(|standing| standing.names).sum();
    let building = standing.is_empty() || standing.iter().any(|standing| !standing.ready);
    if building {
        let said = match lang {
            Lang::Zh => format!("正在建立索引，已收录 {} 项，现在即可搜索", count_said(names)),
            Lang::En => format!("Indexing: {} so far, you can search now", count_said(names)),
        };
        return (said, true);
    }
    let roots = standing.iter().map(|standing| standing.root.as_str()).collect::<Vec<_>>();
    (ready_said(lang, &roots, names), false)
}

/// What the foot says of the drives indexed once all are ready: their names as Windows writes them (C: D:, each root
/// without its backslash, its colon its own), and how many entries they hold.
fn ready_said(lang: Lang, roots: &[&str], names: usize) -> String {
    let drives = roots.iter().map(|root| root.trim_end_matches('\\')).collect::<Vec<_>>().join(" ");
    match lang {
        Lang::Zh => format!("{drives} 已索引 {} 项 · 实时更新", count_said(names)),
        Lang::En => format!("{} indexed on {drives}, kept up to date", count_said(names)),
    }
}

/// The button offering the orders (see `Finder::sort_menu`): an arrow up and one down, what they are put in order by,
/// which way, and a chevron, as much of it as there is room for (see `Form`). Where they go one way or the other, its
/// arrows are a button of their own, which puts them the other way: the arrow of the way they go is shown, the other
/// faintly.
struct SortButton {
    label: &'static str,
    way: Option<&'static str>,
    /// They go down as it goes: the newest, the largest, the last of their names first.
    down: bool,
    widths: (f32, f32),
    fonts: (Font, Font),
}

/// How much of the order's button shows: all of it; what they are put in order by, not which way; the arrows alone.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Form {
    Whole,
    Named,
    Bare,
}

/// The order's button's measures (DIPs): the room before its arrows and after its chevron, between what it shows, and
/// how large its icons are.
const SORT_PAD: (f32, f32) = (10.0, 8.0);
/// The room on either side of its arrows where they are a button of their own (DIPs).
const TURN_PAD: f32 = 7.0;
const SORT_SPACE: f32 = 6.0;
const SORT_ICON: f32 = 15.0;
const SORT_CHEVRON: f32 = 14.0;

impl SortButton {
    fn of(frame: &Frame, finder: &Finder, order: Order) -> SortButton {
        let fonts = (finder.font(12.0, 400.0), finder.font(11.5, 400.0));
        let label = sort_said(order.by, finder.lang);
        let way = way_said(order.by, order.reversed, finder.lang);
        let widths = (frame.gfx.measure(label, fonts.0), way.map_or(0.0, |way| frame.gfx.measure(way, fonts.1)));
        SortButton { label, way, down: goes_down(order), widths, fonts }
    }

    /// How far in its arrows end: with the room past them, where they are a button of their own (they go either way).
    fn arrows_end(&self) -> f32 {
        if self.way.is_some() {
            TURN_PAD + SORT_ICON + TURN_PAD
        } else {
            SORT_PAD.0 + SORT_ICON
        }
    }

    /// How wide it is, as much of it shown as `form` says.
    fn width(&self, form: Form) -> f32 {
        let named = if form == Form::Bare { 0.0 } else { SORT_SPACE + self.widths.0 };
        let way = if form == Form::Whole && self.way.is_some() { SORT_SPACE + self.widths.1 } else { 0.0 };
        self.arrows_end() + named + way + SORT_SPACE + SORT_CHEVRON + SORT_PAD.1
    }

    /// The most of it that fits in `room` (DIPs): the arrows alone where nothing more does. (Within a thousandth of a
    /// DIP: room kept for it exactly, the kinds' widths added up one by one ended a rounding past it, and it was shown
    /// with less than there was room for.)
    fn widest_within(&self, room: f32) -> Form {
        [Form::Whole, Form::Named].into_iter().find(|&form| self.width(form) <= room + 0.001).unwrap_or(Form::Bare)
    }

    /// Drawn as `form` says, its right edge at `right`, at `y` and `tall` (DIPs), its arrows and the rest of it as lit as
    /// they are (under the pointer, or its menu up), the whole as large as it is `pressed`: where its arrows are, where
    /// they are a button of their own, and where the rest of it is.
    fn paint(&self, frame: &Frame, ink: &Inks, theme: &Theme, (right, y, tall): (f32, f32, f32), form: Form, (turn_lit, lit, pressed): (f32, f32, f32)) -> (Option<Rect>, Rect) {
        let w = self.width(form);
        let whole = Rect { x: right - w, y, w, h: tall };
        let turn = self.way.map(|_| Rect { w: self.arrows_end(), ..whole });
        let rest = turn.map_or(whole, |turn| Rect { x: whole.x + turn.w, w: w - turn.w, ..whole });
        frame.scaled(whole.x + w / 2.0, y + tall / 2.0, pressed, |frame| {
        for (r, lit) in turn.map(|turn| (turn, turn_lit)).into_iter().chain([(rest, lit)]) {
            if lit > 0.0 {
                frame.fill_rounded(theme.hover.alpha(lit), r.x, r.y, r.w, r.h, theme.plate_round(tall));
            }
        }
        let (text, quiet) = (ink.text2.mix(ink.text, lit), ink.text3.mix(ink.text2, lit));
        let middle = y + tall / 2.0;
        let mut x = whole.x + self.arrows_end();
        if turn.is_some() {
            let arrows = Point { x: whole.x + TURN_PAD + SORT_ICON / 2.0, y: middle };
            let (on, off) = if self.down { (Icon::ArrowDownOfTwo, Icon::ArrowUpOfTwo) } else { (Icon::ArrowUpOfTwo, Icon::ArrowDownOfTwo) };
            frame.icon(off, arrows, SORT_ICON, ink.text3.alpha(0.6));
            frame.icon(on, arrows, SORT_ICON, ink.text2.mix(ink.text, turn_lit));
        } else {
            frame.icon(Icon::ArrowUpDown, Point { x: x - SORT_ICON / 2.0, y: middle }, SORT_ICON, text);
        }
        let mut words = |said: &str, font: Font, w: f32, colour: Color| {
            let (ascent, descent) = frame.gfx.baseline(font);
            frame.text(said, font, colour, x + SORT_SPACE, middle - (ascent + descent) / 2.0, w + 1.0, Align::Start);
            x += SORT_SPACE + w;
        };
        if form != Form::Bare {
            words(self.label, self.fonts.0, self.widths.0, text);
        }
        if let (Form::Whole, Some(way)) = (form, self.way) {
            words(way, self.fonts.1, self.widths.1, quiet);
        }
        frame.icon(Icon::ChevronDown, Point { x: x + SORT_SPACE + SORT_CHEVRON / 2.0, y: middle }, SORT_CHEVRON, quiet);
        });
        (turn, rest)
    }
}

/// Whether they go down as `order` goes (the newest, the largest, the last of their names first), as its arrow shows.
fn goes_down(order: Order) -> bool {
    (order.by == Sort::Name) == order.reversed
}

/// The order `by` chosen in its menu, the files and folders in `now`: the one they are in chosen again (or its arrows
/// pressed), the other way (how well they meet goes one way only); another, its first way.
fn chosen(now: Order, by: Sort) -> Order {
    Order { by, reversed: by == now.by && by != Sort::Match && !now.reversed }
}

/// Where the kinds' names (each so wide) are chosen, `pad` round each and `gap` between them, the first's words 26 DIPs
/// in: each one's (x, width), and where the last ends.
fn chip_boxes(names: &[f32], (pad, gap): (f32, f32)) -> (Vec<(f32, f32)>, f32) {
    let mut boxes = Vec::with_capacity(names.len());
    let mut x = 26.0 - pad;
    for &w in names {
        boxes.push((x, w + 2.0 * pad));
        x += w + 2.0 * pad + gap;
    }
    (boxes, x - gap)
}

/// What a paired PC's `row`'s fetch button does, as its hover card says it: stops its fetch where one goes; nothing,
/// where it came (its check shows); else fetches it (a folder with its size where it is known). None for another row.
fn fetch_tip(row: &Row, lang: Lang) -> Option<String> {
    let What::Remote { pc, path } = &row.what else { return None };
    let fetch = seek::of(pc, path).map(|fetch| fetch.state);
    Some(match (fetch, row.kind == Kind::Folder, row.bytes) {
        (Some(seek::State::Listing | seek::State::Asking { .. } | seek::State::Coming { .. }), ..) => lang.pick("停止取回", "Stop fetching").to_string(),
        (Some(seek::State::Came { .. }), ..) => lang.pick("已取回到中转站", "Fetched to Station").to_string(),
        (_, true, Some(bytes)) => format!("{} · {}", lang.pick("取回到中转站", "Fetch to Station"), crate::ui::text::bytes(bytes as f64)),
        _ => lang.pick("取回到中转站", "Fetch to Station").to_string(),
    })
}

/// How little of the room round the kinds' names (see `chips_spaced`) is kept to give the order's button more room.
const CHIPS_LEAST: f32 = 0.5;

/// How much of the room round the kinds' names (`pad` round each, `gap` between them) is kept (see `chips_spaced`), for
/// the order's `buttons` (each order's, each way) and the scope's button where there is one (`scope`: as wide as with
/// its name, and with none), and whether room is kept for the scope's name: room for the most of them that the kinds
/// can give it keeping at least `CHIPS_LEAST` of theirs (the order's all it says, else what it is in order by, else
/// its arrows, each with the scope's name, which says where it looks; then the order's by name and the scope's
/// without, then neither name), the widest of each.
fn kept_for_button(names: &[f32], spacing: (f32, f32), buttons: &[SortButton], scope: Option<(f32, f32)>) -> (f32, bool) {
    let room_for = |form: Form, named: bool| {
        let scope = scope.map_or(0.0, |(whole, bare)| SORT_GAP + if named { whole } else { bare });
        WIDTH - SORT_RIGHT - SORT_GAP - buttons.iter().map(|button| button.width(form)).fold(0.0, f32::max) - scope
    };
    [(Form::Whole, true), (Form::Named, true), (Form::Bare, true), (Form::Named, false)]
        .into_iter()
        .map(|(form, named)| (chips_spaced(names, spacing, room_for(form, named)), named))
        .find(|&(by, _)| by >= CHIPS_LEAST)
        .unwrap_or_else(|| (chips_spaced(names, spacing, room_for(Form::Bare, false)), false))
}

/// How much of the room round the kinds' names (`pad` round each, `gap` between them) is kept (0 to 1): all of it where
/// they end (from 26 DIPs in) by `ends` at the most, else as much as lets them.
fn chips_spaced(names: &[f32], (pad, gap): (f32, f32), ends: f32) -> f32 {
    let room = pad * (2 * names.len() - 1) as f32 + gap * (names.len() - 1) as f32;
    let bare = 26.0 + names.iter().sum::<f32>();
    if bare + room <= ends {
        1.0
    } else {
        ((ends - bare) / room).max(0.0)
    }
}

/// What the files and folders are put in order by, as the button and its menu say it.
fn sort_said(by: Sort, lang: Lang) -> &'static str {
    match by {
        Sort::Match => lang.pick("匹配度", "Best match"),
        Sort::Written => lang.pick("修改时间", "Date modified"),
        Sort::Name => lang.pick("名称", "Name"),
        Sort::Size => lang.pick("大小", "Size"),
    }
}

/// Which way they go in it (`reversed`, the other): none, by how well they meet (it goes one way).
fn way_said(by: Sort, reversed: bool, lang: Lang) -> Option<&'static str> {
    let (first, other) = match by {
        Sort::Match => return None,
        Sort::Written => (lang.pick("新的在前", "Newest first"), lang.pick("旧的在前", "Oldest first")),
        Sort::Name => (lang.pick("A 到 Z", "A to Z"), lang.pick("Z 到 A", "Z to A")),
        Sort::Size => (lang.pick("大的在前", "Largest first"), lang.pick("小的在前", "Smallest first")),
    };
    Some(if reversed { other } else { first })
}

/// A count with its thousands set apart: 2,914,305.
fn count_said(count: usize) -> String {
    let digits = count.to_string();
    let mut said = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

/// When something changed, said as Explorer would: today's and yesterday's by their time, this year's by their day,
/// others with their year.
fn when_said(time: SystemTime, lang: Lang) -> String {
    let (Some(then), Some(now)) = (local(time), local(SystemTime::now())) else { return String::new() };
    let day = |t: &windows::Win32::Foundation::SYSTEMTIME| days(t.wYear as i64, t.wMonth as i64, t.wDay as i64);
    let clock = format!("{:02}:{:02}", then.wHour, then.wMinute);
    match (day(&now) - day(&then), lang) {
        (0, Lang::Zh) => format!("今天 {clock}"),
        (0, Lang::En) => format!("Today {clock}"),
        (1, Lang::Zh) => format!("昨天 {clock}"),
        (1, Lang::En) => format!("Yesterday {clock}"),
        (_, Lang::Zh) if then.wYear == now.wYear => format!("{}月{}日", then.wMonth, then.wDay),
        (_, Lang::Zh) => format!("{}年{}月{}日", then.wYear, then.wMonth, then.wDay),
        (_, Lang::En) => {
            let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(then.wMonth as usize).clamp(1, 12) - 1];
            if then.wYear == now.wYear { format!("{month} {}", then.wDay) } else { format!("{month} {}, {}", then.wDay, then.wYear) }
        }
    }
}

/// `time` as the clock here reads it.
fn local(time: SystemTime) -> Option<windows::Win32::Foundation::SYSTEMTIME> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // (A file time counts hundreds of nanoseconds from 1601.)
    let since = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let ticks = (since.as_nanos() / 100) as u64 + 116_444_736_000_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

/// The day `year`-`month`-`day` counted from 1970-01-01.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let of_era_days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_era_days - 719_468
}

/// Whether `key`, with the modifiers held as `held` tells, is the preview's shortcut (see `settings::Shortcut::preview`).
fn preview_key(key: VIRTUAL_KEY, held: impl Fn(VIRTUAL_KEY) -> bool) -> bool {
    let Some(shortcut) = crate::app().settings.lock().unwrap().preview_shortcut else { return false };
    shortcut.key == key.0 && shortcut.ctrl == held(VK_CONTROL) && shortcut.alt == held(VK_MENU) && shortcut.shift == held(VK_SHIFT) && shortcut.win == (held(VK_LWIN) || held(VK_RWIN))
}

/// What a name found is known by to the look at it (see `ui::look::Item::key`).
fn key_of(what: &What) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    what.hash(&mut hasher);
    hasher.finish()
}

/// What `row` is looked at larger as (see `ui::look`): a file or folder, a thing on the station or copied lately, a note.
/// None: a program, a page of Settings, what was typed itself (nothing more to show of them).
fn looked_at(row: &Row, lang: Lang) -> Option<look::Item> {
    let key = key_of(&row.what);
    match &row.what {
        What::Path(path) => Some(look::Item {
            key,
            title: row.name.clone(),
            about: row.detail.clone(),
            shows: look::Shows::File(path.clone()),
            from: None,
            open: Some(Ask::Files(vec![path.clone()], FilesAct::Open)),
            copy: Some(if row.kind == Kind::Folder { Ask::CopyText(path.display().to_string(), None) } else { Ask::Files(vec![path.clone()], FilesAct::Copy(None)) }),
            pastes: false,
            given: None,
        }),
        What::Item(id) => {
            let hit = if row.kind == Kind::Copied { crate::ui::view::Hit::Copied(*id) } else { crate::ui::view::Hit::Shelf(*id) };
            crate::ui::view::looked_at(hit, None, lang).map(|item| look::Item { key, ..item })
        }
        What::Note(name) => {
            let notes = crate::notes::shown();
            let note = notes.iter().find(|note| note.name == *name)?;
            Some(look::Item {
                key,
                title: row.name.clone(),
                about: row.detail.clone(),
                shows: look::Shows::Words(note.text.clone()),
                from: None,
                open: None,
                copy: Some(Ask::CopyText(note.text.clone(), None)),
                pastes: false,
                given: None,
            })
        }
        // (A paired PC's: what that PC makes of it, fetched by its buttons.)
        What::Remote { pc, path } => {
            let alias = crate::pcs::listed().iter().find(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)).map(|paired| paired.alias.clone()).unwrap_or_default();
            let remote = look::Remote { pc: pc.clone(), alias, path: path.clone(), folder: row.kind == Kind::Folder };
            let written = row.changed.and_then(|changed| changed.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|since| since.as_millis() as u64);
            let fetch = |then| Ask::Fetch { pc: pc.clone(), path: path.clone(), folder: row.kind == Kind::Folder, then };
            Some(look::Item {
                key,
                title: row.name.clone(),
                about: look::remote_about(&remote, row.bytes, written, lang),
                shows: look::Shows::Remote(remote),
                from: None,
                open: Some(fetch(seek::Then::Open)),
                copy: Some(fetch(seek::Then::Keep)),
                pastes: false,
                given: None,
            })
        }
        What::Program(_) | What::Page(_) | What::Todo(_) | What::Answer(_) | What::Url(_) => None,
    }
}

fn point(lparam: LPARAM) -> (i32, i32) {
    ((lparam.0 & 0xFFFF) as u16 as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32)
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
    // A point in the window (px) on the screen.
    let on_screen = |lparam: LPARAM| {
        let (x, y) = point(lparam);
        let mut at = POINT { x, y };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut at);
        }
        at
    };
    match message {
        TOGGLE => {
            with(Finder::toggle);
            LRESULT(0)
        }
        PREVIEW => {
            with(Finder::preview_first);
            LRESULT(0)
        }
        FOUND => {
            with(Finder::found);
            LRESULT(0)
        }
        TOLD => {
            with(Finder::told);
            LRESULT(0)
        }
        PAIRED => {
            with(Finder::others_changed);
            LRESULT(0)
        }
        CONTENTS => {
            with(Finder::contents_told);
            LRESULT(0)
        }
        RECYCLED_TOLD => {
            with(Finder::recycled);
            LRESULT(0)
        }
        // (Seen to once the system has told every window: which adapter drives which screen seen again as a device is
        // next asked for, see `gfx::on_screen`.)
        WM_DISPLAYCHANGE => {
            gfx::screens_changed();
            let _ = unsafe { PostMessageW(Some(hwnd), SCREENS, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        // A device of its thread's that no screen would be drawn for any longer (a laptop's discrete card, its screen
        // unplugged as it was hidden) let go of (see `gfx::let_go_of_strays`). Shown, it holds the one it draws with,
        // and takes up its screen's as it is next drawn.
        SCREENS => {
            gfx::let_go_of_strays();
            LRESULT(0)
        }
        LOOKED => {
            with(|finder| finder.looked_told(wparam.0));
            LRESULT(0)
        }
        // The preview's shortcut (see `ui::look`): the name picked looked at larger, or the look gone. (What it would
        // type taken with it: its Ctrl's character, its Alt's beep.)
        WM_KEYDOWN | WM_SYSKEYDOWN if preview_key(VIRTUAL_KEY(wparam.0 as u16), held) => {
            let mut typed = MSG::default();
            let _ = unsafe { PeekMessageW(&mut typed, Some(hwnd), WM_CHAR, WM_SYSCHAR, PM_REMOVE) };
            with(Finder::preview);
            LRESULT(0)
        }
        // Alt+Enter: what is typed looked for on the web (once as it goes down; the beep of what it would type taken
        // with it).
        WM_SYSKEYDOWN if VIRTUAL_KEY(wparam.0 as u16) == VK_RETURN && !held(VK_CONTROL) => {
            let mut typed = MSG::default();
            let _ = unsafe { PeekMessageW(&mut typed, Some(hwnd), WM_SYSCHAR, WM_SYSCHAR, PM_REMOVE) };
            if lparam.0 & (1 << 30) == 0 {
                with(Finder::search_web);
            }
            LRESULT(0)
        }
        // Space while its look shows what plays: played or paused (the space it would type taken with it).
        WM_KEYDOWN if VIRTUAL_KEY(wparam.0 as u16) == VK_SPACE && look::plays() && with(|finder| finder.looking()).unwrap_or(false) => {
            let mut typed = MSG::default();
            let _ = unsafe { PeekMessageW(&mut typed, Some(hwnd), WM_CHAR, WM_CHAR, PM_REMOVE) };
            // (Once as it goes down, not again as it is held.)
            if lparam.0 & (1 << 30) == 0 {
                look::key(look::Key::Toggle);
            }
            LRESULT(0)
        }
        LISTED => {
            with(|finder| {
                if finder.up {
                    finder.ask(false);
                }
            });
            LRESULT(0)
        }
        // Left: gone, unless it was its own menu that came to the front (or it came back meanwhile).
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = unsafe { PostMessageW(Some(hwnd), LEFT, WPARAM(0), LPARAM(0)) };
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        LEFT => {
            with(|finder| {
                // (A list opened by the pointer resting on its button never comes to the front: something else coming
                // there takes it and the window down, as it would with no list up.)
                let front = unsafe { GetForegroundWindow() };
                let held = finder.menu.as_ref().is_some_and(|(menu, _)| !menu.looked() || menu.owns(front));
                if !held && finder.visible() && front != hwnd {
                    finder.end_menu(None);
                    finder.close(false);
                }
            });
            LRESULT(0)
        }
        // (Going, it takes nothing: a key come before the front was given back does nothing.)
        WM_KEYDOWN | WM_CHAR | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL if with(|finder| finder.leaving.is_some()).unwrap_or(false) => LRESULT(0),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            with(Finder::draw);
            LRESULT(0)
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            let over_words = with(|finder| finder.hovered() == Some(Hit::Field)).unwrap_or(false);
            unsafe { SetCursor(LoadCursorW(None, if over_words { IDC_IBEAM } else { IDC_ARROW }).ok()) };
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let at = on_screen(lparam);
            with(|finder| {
                // (Told as it goes off again: see `left`.)
                if !finder.pointer_on {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = unsafe { TrackMouseEvent(&mut track) };
                    finder.pointer_on = true;
                }
                finder.moved(at)
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|finder| finder.left());
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let at = on_screen(lparam);
            // (Drawn after: what it went down on pressed, as it springs back after it is let go.)
            with(|finder| {
                finder.press(at, held(VK_SHIFT));
                finder.draw();
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let at = on_screen(lparam);
            with(|finder| {
                finder.release(at, held(VK_CONTROL));
                finder.draw();
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let at = on_screen(lparam);
            with(|finder| finder.context(at));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let turns = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            with(|finder| finder.wheel(turns));
            LRESULT(0)
        }
        WM_KEYDOWN => {
            with(|finder| finder.key(VIRTUAL_KEY(wparam.0 as u16), held(VK_SHIFT), held(VK_CONTROL)));
            LRESULT(0)
        }
        WM_CHAR => {
            with(|finder| finder.char(wparam.0 as u16));
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                CARET => with(|finder| {
                    finder.caret_on = !finder.caret_on;
                    finder.draw();
                }),
                SLIDING | TURNING | LIGHTING | COMING => {
                    crate::ui::motion::frames::took(hwnd);
                    with(|finder| if finder.leaving.is_some() { finder.leave() } else { finder.draw() })
                }
                RESTING => with(Finder::follow_rests),
                _ => with(Finder::watch),
            };
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            with(|finder| {
                finder.composing = true;
                finder.place_ime();
                finder.draw();
            });
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_IME_ENDCOMPOSITION => {
            with(|finder| {
                finder.composing = false;
                finder.draw();
            });
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        // (Placed at its screen's scale as it is shown: nothing more to do as it is put there.)
        WM_DPICHANGED => LRESULT(0),
        // Alt+F4: hidden, as Esc does.
        WM_CLOSE => {
            with(|finder| finder.close(true));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    /// The words met are marked where they are in a name shortened: in its start, in its end, over the ellipsis where
    /// they are left out. A line cut at its end the same.
    #[test]
    fn words_met_are_marked_where_a_shortened_name_shows_them() {
        let name = "abcdefghij";
        assert_eq!(shown_marks(name, name, &[(2, 4), (5, 5)]), [(2, 4)]);
        assert_eq!(shown_marks(name, "abc…ij", &[(0, 2), (4, 6), (8, 10)]), [(0, 2), (3, 4), (4, 6)]);
        assert_eq!(shown_marks(name, "abc…ij", &[(2, 9)]), [(2, 5)]);
        assert_eq!(shown_marks(name, "abcd…", &[(1, 3), (6, 8)]), [(1, 3), (4, 5)]);
        assert_eq!(shown_marks("a…bcdef", "a…b…f", &[(6, 7)]), [(4, 5)]);
    }

    /// The order chosen in its menu: another, its first way; the one they are in, the other way, and back; how well
    /// they meet, one way however often it is chosen.
    #[test]
    fn the_order_they_are_in_chosen_again_goes_the_other_way() {
        let order = |by: Sort, reversed: bool| Order { by, reversed };
        assert_eq!(chosen(Order::default(), Sort::Written), order(Sort::Written, false));
        assert_eq!(chosen(order(Sort::Written, false), Sort::Written), order(Sort::Written, true));
        assert_eq!(chosen(order(Sort::Written, true), Sort::Written), order(Sort::Written, false));
        assert_eq!(chosen(order(Sort::Written, true), Sort::Name), order(Sort::Name, false));
        assert_eq!(chosen(order(Sort::Size, true), Sort::Match), Order::default());
        assert_eq!(chosen(Order::default(), Sort::Match), Order::default());
        // The arrow lit: down, the newest and the largest first, Z to A; up, the other way.
        for (by, first) in [(Sort::Written, true), (Sort::Name, false), (Sort::Size, true)] {
            assert_eq!([goes_down(order(by, false)), goes_down(order(by, true))], [first, !first], "{by:?}");
        }
    }

    /// The order's arrows are a button of their own beside the rest of it where they go either way, as much of it as is
    /// shown: the two side by side, all of it theirs. By how well they meet (one way only), all of it opens its menu.
    #[test]
    fn the_order_s_arrows_are_a_button_of_their_own() {
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        let font = Font::new(Family::Segoe, 12.0, 400.0);
        let theme = Theme::new(Skin::Glass, true);
        let (asks, _asked) = std::sync::mpsc::channel();
        let finder = Finder::new(HWND::default(), asks);
        let ink = Inks::of(&finder, &finder.colours(false));
        for form in [Form::Whole, Form::Named, Form::Bare] {
            for way in [Some("新的在前"), None] {
                let button = SortButton { label: "修改时间", way, down: true, widths: (50.0, if way.is_some() { 46.0 } else { 0.0 }), fonts: (font, font) };
                let mut painted = None;
                gfx.draw_offscreen((300, 40), 1.0, |frame| painted = Some(button.paint(frame, &ink, &theme, (290.0, 6.0, 26.0), form, (0.0, 0.0, 1.0)))).unwrap();
                let (turn, rest) = painted.unwrap();
                assert_eq!(turn.is_some(), way.is_some(), "{form:?}");
                let left = turn.map_or(rest.x, |turn| turn.x);
                assert_eq!((left, rest.x + rest.w), (290.0 - button.width(form), 290.0), "{form:?}");
                if let Some(turn) = turn {
                    assert_eq!((turn.x + turn.w, turn.w), (rest.x, SORT_ICON + 2.0 * TURN_PAD), "{form:?}");
                }
            }
        }
    }

    /// The order's button shows as much as there is room for: what they are in order by and which way, else what
    /// alone, else its arrows; the kinds before it are drawn together only where its arrows alone do not fit.
    /// What was under the pointer is not once it went off the window (onto the look, another window, the desktop),
    /// though Windows told no move off the sheet: its fetch button and card go with it.
    #[test]
    fn nothing_is_under_a_pointer_gone_off_the_window() {
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(HWND::default(), asks);
        (finder.scale, finder.room) = (1.0, 20.0);
        finder.rect = RECT { left: 100, top: 100, right: 100 + (WIDTH + 40.0) as i32, bottom: 800 };
        finder.hits.push((Rect { x: 0.0, y: 100.0, w: WIDTH, h: 40.0 }, Hit::Row(0)));
        finder.pointer_on = true;
        finder.moved(POINT { x: 100 + 20 + 50, y: 100 + 20 + 120 });
        assert_eq!(finder.hovered(), Some(Hit::Row(0)));
        finder.left();
        assert_eq!(finder.hovered(), None);
        assert!(finder.tipped.is_none());
    }

    /// A paired PC's fetch button's hover card says what pressing it does as its fetch goes: fetches it (a folder with
    /// its size), stops it while it comes, nothing once it came (its check shows then); another row has none.
    #[test]
    fn a_fetch_button_s_card_follows_its_fetch() {
        let row = |kind: Kind, path: &str| Row { kind, name: "tip".into(), marks: Vec::new(), detail: String::new(), what: What::Remote { pc: "TIP".into(), path: path.into() }, rank: 0.0, bytes: Some(2048), changed: None, line: None };
        let file = row(Kind::File(FileKind::Other), r"D:\tip.bin");
        let tip = |row: &Row| fetch_tip(row, Lang::Zh);
        assert_eq!(tip(&file).as_deref(), Some("取回到中转站"));
        assert_eq!(tip(&row(Kind::Folder, r"D:\tip")), Some(format!("取回到中转站 · {}", crate::ui::text::bytes(2048.0))));
        let job = seek::fetch("TIP", r"D:\tip.bin", false, seek::Then::Keep, seek::By::Search);
        seek::pretend(job, seek::State::Coming { done: 1, of: 2048 });
        assert_eq!(tip(&file).as_deref(), Some("停止取回"));
        seek::pretend(job, seek::State::Came { at: Instant::now(), item: Some(1), skipped: 0 });
        assert_eq!(tip(&file).as_deref(), Some("已取回到中转站"));
        seek::forget(job, seek::By::Search);
        assert_eq!(tip(&file).as_deref(), Some("取回到中转站"));
        assert_eq!(tip(&Row { what: What::Path(r"D:\tip.bin".into()), ..file.clone() }), None);
    }

    #[test]
    fn the_order_s_button_shows_as_much_as_there_is_room_for() {
        let font = Font::new(Family::Segoe, 12.0, 400.0);
        let button = SortButton { label: "修改时间", way: Some("新的在前"), down: true, widths: (50.0, 46.0), fonts: (font, font) };
        let bare = 2.0 * TURN_PAD + SORT_ICON + SORT_SPACE + SORT_CHEVRON + SORT_PAD.1;
        assert_eq!(button.width(Form::Bare), bare);
        assert_eq!(button.width(Form::Whole), bare + 2.0 * SORT_SPACE + 96.0);
        assert_eq!(button.widest_within(bare + 200.0), Form::Whole);
        assert_eq!(button.widest_within(bare + 60.0), Form::Named);
        assert_eq!(button.widest_within(bare + 10.0), Form::Bare);
        assert_eq!(button.widest_within(0.0), Form::Bare);
        // (By how well they meet: no way to say.)
        let matched = SortButton { label: "匹配度", way: None, down: true, widths: (38.0, 0.0), fonts: (font, font) };
        assert_eq!(matched.width(Form::Whole), matched.width(Form::Named));

        // Two names 100 wide, 12 round each and 4 between, the first one's room before it within the 26: 26 + 200 + 40 = 266
        // at the most.
        assert_eq!(chips_spaced(&[100.0, 100.0], (12.0, 4.0), 300.0), 1.0);
        assert_eq!(chips_spaced(&[100.0, 100.0], (12.0, 4.0), 266.0), 1.0);
        assert_eq!(chips_spaced(&[100.0, 100.0], (12.0, 4.0), 246.0), 0.5);
        assert_eq!(chips_spaced(&[100.0, 100.0], (12.0, 4.0), 200.0), 0.0);

        // Room for the widest button of all orders where the kinds keep half their room at least, else for less of it.
        let way = |w: f32| SortButton { label: "", way: Some(""), down: true, widths: (40.0, w), fonts: (font, font) };
        let names = [100.0, 100.0, 100.0, 100.0];
        let spacing = (12.0, 4.0);
        let whole = |w: f32| WIDTH - SORT_RIGHT - SORT_GAP - way(w).width(Form::Whole);
        let narrow = [way(20.0), way(60.0)];
        assert_eq!(kept_for_button(&names, spacing, &narrow, None).0, chips_spaced(&names, spacing, whole(60.0)));
        assert!(chips_spaced(&names, spacing, whole(60.0)) < 1.0);
        assert!(kept_for_button(&names, spacing, &narrow, None).0 >= CHIPS_LEAST);
        // (A way too wide for that: room for the names alone.)
        // (Room kept for the widest exactly: it shows whole there, as the kinds end where they are laid out, a rounding
        // off what was kept for it.)
        // Over names and ways of many widths, each where room is kept for its whole button.
        let mut kept_whole = 0;
        for n in 0..4000u32 {
            let width = |salt: u32| 20.0 + ((n.wrapping_mul(2_654_435_761).wrapping_add(salt.wrapping_mul(40_503)) >> 8) % 6000) as f32 / 100.0;
            let names: Vec<f32> = (0..8).map(width).collect();
            let ways = [way(width(8) - 10.0), way(width(9) - 10.0)];
            let (by, _) = kept_for_button(&names, spacing, &ways, None);
            let widest = if ways[0].width(Form::Whole) >= ways[1].width(Form::Whole) { &ways[0] } else { &ways[1] };
            if by >= CHIPS_LEAST && chips_spaced(&names, spacing, WIDTH - SORT_RIGHT - SORT_GAP - widest.width(Form::Whole)) == by {
                let (_, end) = chip_boxes(&names, (spacing.0 * by, spacing.1 * by));
                assert_eq!(widest.widest_within(WIDTH - SORT_RIGHT - SORT_GAP - end), Form::Whole, "{names:?}");
                kept_whole += 1;
            }
        }
        assert!(kept_whole > 100, "{kept_whole}");
        let names = [100.0, 100.0, 100.0, 100.0];
        let wide = [way(20.0), way(140.0)];
        assert!(chips_spaced(&names, spacing, whole(140.0)) < CHIPS_LEAST);
        assert_eq!(kept_for_button(&names, spacing, &wide, None).0, chips_spaced(&names, spacing, WIDTH - SORT_RIGHT - SORT_GAP - way(140.0).width(Form::Named)).min(1.0));

        // With the scope's button: its name is kept before the order's (where it looks says more than how the names go),
        // then the order's by name without it, then neither.
        let ends = |form: Form, ways: &[SortButton], scope: f32| WIDTH - SORT_RIGHT - SORT_GAP - ways.iter().map(|way| way.width(form)).fold(0.0, f32::max) - SORT_GAP - scope;
        let (bare, ways) = (30.0, [way(20.0), way(60.0)]);
        // (The kinds as wide as leave room for the order by name and a short scope, not a long one; the arrows and the
        // long one fit.)
        let room = ends(Form::Named, &ways, bare + 70.0);
        let names = [(room - 26.0 - 0.6 * 92.0) / 4.0; 4];
        assert!(chips_spaced(&names, spacing, ends(Form::Named, &ways, bare + 70.0)) >= CHIPS_LEAST);
        assert_eq!(kept_for_button(&names, spacing, &ways, Some((bare + 70.0, bare))), (chips_spaced(&names, spacing, ends(Form::Named, &ways, bare + 70.0)), true));
        assert!(chips_spaced(&names, spacing, ends(Form::Named, &ways, bare + 110.0)) < CHIPS_LEAST);
        assert!(chips_spaced(&names, spacing, ends(Form::Bare, &ways, bare + 110.0)) >= CHIPS_LEAST);
        assert_eq!(kept_for_button(&names, spacing, &ways, Some((bare + 110.0, bare))), (chips_spaced(&names, spacing, ends(Form::Bare, &ways, bare + 110.0)), true));
        // (A scope's name too long for even the arrows: the order's by name, the scope's bare.)
        assert!(chips_spaced(&names, spacing, ends(Form::Bare, &ways, bare + 400.0)) < CHIPS_LEAST);
        assert_eq!(kept_for_button(&names, spacing, &ways, Some((bare + 400.0, bare))), (chips_spaced(&names, spacing, ends(Form::Named, &ways, bare)), false));
    }

    use super::*;

    /// `finder` up as `show` puts it up, its window shown by hand off every screen: `show` brings it to the front, which
    /// would take the front from whatever has it as the tests run.
    fn up_off_screen(finder: &mut Finder) {
        (finder.skin, finder.scale, finder.room) = (Skin::Paper, 1.0, 20.0);
        finder.rect = RECT { left: -20000, top: -20000, right: -20000 + (WIDTH + 40.0) as i32, bottom: -19300 };
        unsafe {
            let _ = SetWindowPos(finder.hwnd, Some(HWND_TOPMOST), finder.rect.left, finder.rect.top, finder.rect.right - finder.rect.left, finder.rect.bottom - finder.rect.top, SWP_NOACTIVATE);
            let _ = ShowWindow(finder.hwnd, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE);
        }
        finder.up = true;
    }

    /// The search closed gone from the screen: faded, as its frames take it.
    fn gone(finder: &mut Finder) {
        while finder.leaving.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            finder.leave();
        }
    }

    /// The search closed holds no device, and its thread lets go of one no screen would be drawn for any longer (a
    /// laptop's discrete card, its screen unplugged): it held the one it last drew with for as long as it was hidden,
    /// which no screen changing could let go of, and kept that card awake.
    #[test]
    fn the_search_closed_holds_no_device() {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let _device = crate::ui::gfx::held().unwrap();
        let hwnd = unsafe { make_window() }.expect("a window");
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(hwnd, asks);
        up_off_screen(&mut finder);
        finder.draw();
        let drew = Rc::downgrade(finder.gfx.as_ref().expect("drawn"));
        let stray = Rc::downgrade(&gfx::in_software());
        finder.close(false);
        gone(&mut finder);
        assert!(finder.gfx.is_none(), "the search closed holds a device");
        assert_eq!(drew.strong_count(), 2, "the device it drew with held by more than its thread and this test");
        assert!(stray.upgrade().is_none(), "a device no screen needs kept as it closed");
        drop(finder);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    /// The search closed takes up no device again for what comes for it late (what was found for what it asked last,
    /// what is told of that, the look gone, each drawn as it comes): drawn hidden, it held its screen's for as long as
    /// it stayed hidden, which no screen changing could let go of, and kept a card awake whose screen was unplugged.
    #[test]
    fn the_search_closed_draws_nothing_for_what_comes_late() {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        /// The window gone as the test ends, failed or not.
        struct Made(HWND);
        impl Drop for Made {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        let _device = crate::ui::gfx::held().unwrap();
        let made = Made(unsafe { make_window() }.expect("a window"));
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(made.0, asks);
        up_off_screen(&mut finder);
        finder.draw();
        assert!(finder.gfx.is_some(), "not drawn as it shows");
        finder.close(false);
        // (As it fades, too: nothing that comes shows on it.)
        finder.draw();
        gone(&mut finder);
        finder.draw();
        finder.looked_told(usize::MAX);
        let held = (finder.gfx.is_some(), finder.drawn.is_some(), finder.showing.is_some());
        drop(finder);
        drop(made);
        assert_eq!(held, (false, false, false), "the search closed took up its device, what it draws on and its showing again");
    }

    /// The search up and not yet shown, its region not given it (here, as a window gone takes none), is drawn again as
    /// it next watches, asking for its region again: drawn only as its caret blinked, it stayed hidden where the caret
    /// is set not to blink, open all the while, once the system could give it one. (Never shown here: shown, it would
    /// come to the front, taking it from whatever has it as the tests run.)
    #[test]
    fn the_search_not_yet_shown_asks_for_its_region_again() {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        /// The window gone as the test ends, failed or not.
        struct Made(HWND);
        impl Drop for Made {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        let _device = crate::ui::gfx::held().unwrap();
        let made = Made(unsafe { make_window() }.expect("a window"));
        let gone = Made(unsafe { make_window() }.expect("a window"));
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(made.0, asks);
        (finder.skin, finder.scale, finder.room) = (Skin::Paper, 1.0, 20.0);
        finder.rect = RECT { left: -20000, top: -20000, right: -20000 + (WIDTH + 40.0) as i32, bottom: -19300 };
        finder.footprint = gfx::Footprint::of(gone.0);
        drop(gone);
        finder.up = true;
        finder.watch();
        let (drawn, shown) = (finder.drawn.is_some(), finder.visible());
        drop(finder);
        drop(made);
        assert!(drawn, "the search not yet shown not drawn again as it watched");
        assert!(!shown, "the search shown while its region was not given it");
    }

    /// The drives are named as Windows writes them, each with its one colon, in both languages: the English foot put a
    /// colon after them all, and the last drive's doubled ("C: D:: 1,284,503 indexed").
    #[test]
    fn the_drives_indexed_are_named_with_one_colon_each() {
        assert_eq!(ready_said(Lang::En, &["C:\\", "D:\\"], 1_284_503), "1,284,503 indexed on C: D:, kept up to date");
        assert_eq!(ready_said(Lang::Zh, &["C:\\", "D:\\"], 1_284_503), "C: D: 已索引 1,284,503 项 · 实时更新");
        assert!(!ready_said(Lang::En, &["C:\\"], 7).contains("::"));
    }

    /// What is told of the files found for the last asking, before what was found for it is shown (an older telling
    /// taking it in first), is kept till it is, and taken in then; what is told of an asking before is let go of.
    #[test]
    fn what_is_told_before_its_files_show_waits_for_them() {
        let row = |path: &str| Line::Row(Row { kind: Kind::File(FileKind::Document), name: path.into(), marks: Vec::new(), detail: String::new(), what: What::Path(path.into()), rank: 0.0, bytes: None, changed: None, line: None }, false);
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut shown = Shown { lines: vec![row("D:\\old.txt")], total: 1 };
        let mut told = vec![(1, PathBuf::from("D:\\old.txt"), (1, when)), (2, PathBuf::from("D:\\new.txt"), (2, when))];
        // Asked again (2), its files not shown yet: what is told of them waits, the asking before's let go of.
        assert!(!take_told(&mut told, &mut shown, 1, 2));
        assert_eq!(told.len(), 1);
        shown = Shown { lines: vec![row("D:\\new.txt")], total: 1 };
        assert!(take_told(&mut told, &mut shown, 2, 2));
        assert!(told.is_empty());
        assert_eq!(shown.rows().next().map(|row| (row.bytes, row.changed)), Some((Some(2), Some(when))));
    }

    /// The preview's shortcut pressed as what is typed is still looked for looks at what it finds, not at what is shown
    /// of what was typed before; pressed again meanwhile, at nothing.
    #[test]
    fn what_is_looked_at_waits_for_what_is_typed_to_be_found() {
        assert_eq!(previewing(false, false, false), Previewing::WhenFound);
        assert_eq!(previewing(false, false, true), Previewing::Not);
        assert_eq!(previewing(false, true, false), Previewing::Open);
        assert_eq!(previewing(false, true, true), Previewing::Open);
        assert_eq!(previewing(true, false, false), Previewing::Close);
        assert_eq!(previewing(true, true, false), Previewing::Close);
    }

    /// What Enter does is done with what is typed now: not found yet (what shows is of what was typed before), once it
    /// is; at once, where a name shown was picked since by the arrows.
    #[test]
    fn what_a_key_does_waits_for_what_is_typed_to_be_found() {
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(HWND::default(), asks);
        finder.ask(true);
        finder.act_by_key(Act::Open);
        assert_eq!(finder.act_found, Some(Act::Open));
        // Asked again for what is typed all the same (the programs listed): still to be done. Something else typed: not.
        finder.ask(false);
        assert_eq!(finder.act_found, Some(Act::Open));
        finder.ask(true);
        assert_eq!(finder.act_found, None);
        // One done at once (a name shown picked by the arrows) takes the place of one waiting.
        finder.act_by_key(Act::Copy);
        finder.picked_for = finder.asked;
        finder.act_by_key(Act::Copy);
        assert_eq!(finder.act_found, None);
        assert!(!acts_now(false, false) && acts_now(true, false) && acts_now(false, true));
    }

    /// A paired PC searched alone: Enter pressed before it answers is done as it does, with the first it found (this
    /// PC's own found, nothing, coming first); and as soon, where it did not answer.
    #[test]
    fn a_key_waits_for_a_paired_pc_searched_alone() {
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(HWND::default(), asks);
        let pc = "AB".repeat(32);
        finder.paired = vec![(pc.clone(), "Lab".into())];
        finder.scope = Scope::Pc(pc.clone());
        finder.typing.put(&"report".encode_utf16().collect::<Vec<_>>());
        finder.ask(true);
        assert!(finder.others_asked.is_some());
        finder.shown_for = finder.asked;
        finder.act_by_key(Act::CopyPath);
        assert!(!finder.settled());
        assert_eq!(finder.act_found, Some(Act::CopyPath));
        finder.answers = vec![(pc.clone(), seek::Answer::Unsearched(seek::Unsearched::Late))];
        finder.compose();
        assert!(finder.settled());
    }

    #[test]
    fn counts_are_said_with_their_thousands_apart() {
        assert_eq!(count_said(0), "0");
        assert_eq!(count_said(999), "999");
        assert_eq!(count_said(1000), "1,000");
        assert_eq!(count_said(2_914_305), "2,914,305");
    }

    #[test]
    fn days_are_counted_from_1970() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(1970, 3, 1), 59);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(days(2026, 10, 27) - days(2026, 10, 26), 1);
        assert_eq!(days(2026, 1, 1) - days(2025, 12, 31), 1);
    }

    /// The sheet in each skin, light and dark, something typed and found (`cargo test --profile fast --features studio
    /// --lib -- --ignored search_looks` writes `target/looks/search.png`).
    #[cfg(feature = "studio")]
    #[test]
    #[ignore = "writes a picture to look at"]
    fn search_looks() {
        use crate::station::recent::Kind as FileKind;
        let _device = crate::ui::gfx::held().unwrap();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let gfx = gfx::for_main_screen().unwrap();
        let (asks, _asked) = std::sync::mpsc::channel();
        let now = SystemTime::now();
        let row = |kind: Kind, name: &str, marks: Vec<(usize, usize)>, detail: &str, what: What, bytes: Option<u64>, ago: Option<u64>| Row {
            kind,
            name: name.into(),
            marks,
            detail: detail.into(),
            what,
            rank: 0.0,
            bytes,
            changed: ago.map(|ago| now - std::time::Duration::from_secs(ago)),
            line: None,
        };
        let path = |p: &str| What::Path(std::path::PathBuf::from(p));
        let lines = vec![
            Line::Row(row(Kind::Program, "微信", vec![(0, 1)], "应用", What::Program("Tencent.WeChat".into()), None, None), true),
            Line::Head(Group::Programs, More::No),
            Line::Row(row(Kind::Program, "微云", vec![(0, 1)], "应用", What::Program("Tencent.Weiyun".into()), None, None), false),
            Line::Head(Group::Folders, More::Others(12)),
            Line::Row(row(Kind::Folder, "Lin", vec![(0, 3)], r"C:\Users", path(r"C:\Users\Lin"), None, Some(86_400 * 3)), false),
            Line::Row(row(Kind::Folder, "WeChat Files", vec![(0, 2)], r"D:\Documents", path(r"D:\Documents\WeChat Files"), None, Some(600)), false),
            Line::Head(Group::Files, More::ShowAll(248)),
            Line::Row(row(Kind::File(FileKind::Document), "weixin_export.csv", vec![(0, 3)], r"D:\Documents\Exports", path(r"D:\Documents\Exports\weixin_export.csv"), Some(48_213), Some(3_600)), false),
            Line::Row(row(Kind::File(FileKind::Screenshot), "微信截图_20261027141205.png", vec![(0, 1)], r"D:\Pictures\Screenshots", path(r"D:\Pictures\Screenshots\a.png"), Some(1_873_221), Some(86_400 + 30)), false),
            Line::Head(Group::Glance, More::No),
            Line::Row(row(Kind::Note, "周会纪要 微调方案", vec![(5, 6)], "便签", What::Note("a.md".into()), None, None), false),
        ];
        // What is typed itself: a sum's answer, what else is found, and the web search.
        let sum = vec![
            Line::Row(row(Kind::Sum, "= 2,026.11", vec![], "2000 + 26.11 · 按 Enter 复制结果", What::Answer("2026.11".into()), None, None), true),
            Line::Head(Group::Files, More::No),
            Line::Row(row(Kind::File(FileKind::Document), "2000+26.11.csv", vec![(0, 10)], r"D:\Documents\Exports", path(r"D:\Documents\Exports\2000+26.11.csv"), Some(48_213), Some(3_600)), false),
            Line::Head(Group::Web, More::No),
            Line::Row(row(Kind::Address, "打开 main.rs", vec![], "在默认浏览器中打开", What::Url("https://main.rs".into()), None, None), false),
            Line::Row(row(Kind::Web, "在必应中搜索“2000+26.11”", vec![], "在默认浏览器中打开", What::Url("https://www.bing.com/search?q=".into()), None, None), false),
        ];
        let looks = [(Skin::Fluent, false), (Skin::Glass, false), (Skin::Paper, false), (Skin::Fluent, true), (Skin::Glass, true), (Skin::Paper, true)];
        let room = theme::room(&Theme::new(Skin::Glass, false).shadows).max(SHADOW);
        let mut finders: Vec<Finder> = looks
            .iter()
            .chain(&looks)
            .enumerate()
            .map(|(at, &(skin, dark))| {
                let typed_itself = at >= looks.len();
                let mut finder = Finder::new(HWND::default(), asks.clone());
                (finder.skin, finder.dark, finder.lang, finder.room) = (skin, dark, Lang::Zh, room);
                finder.typing.put(&if typed_itself { "2000+26.11" } else { "wei" }.encode_utf16().collect::<Vec<_>>());
                finder.shown = if typed_itself { Shown { lines: sum.clone(), total: 1 } } else { Shown { lines: lines.clone(), total: 312 } };
                // (A file's row picked, with its button opening its folder.)
                finder.pick = if typed_itself { 0 } else { 4 };
                finder.height = finder.sheet_height();
                finder
            })
            .collect();
        let (cell_w, cell_h, px) = (WIDTH + 2.0 * room, finders[0].height + 2.0 * room, 1.5f32);
        let (w, h) = ((3.0 * cell_w * px) as u32, (4.0 * cell_h * px) as u32);
        let pixels = gfx
            .draw_offscreen((w, h), px, |frame| {
                frame.fill(Color::hex(0x7C93B4, 1.0), 0.0, 0.0, 3.0 * cell_w, cell_h);
                frame.fill(Color::hex(0x1B2433, 1.0), 0.0, cell_h, 3.0 * cell_w, cell_h);
                frame.fill(Color::hex(0x7C93B4, 1.0), 0.0, 2.0 * cell_h, 3.0 * cell_w, cell_h);
                frame.fill(Color::hex(0x1B2433, 1.0), 0.0, 3.0 * cell_h, 3.0 * cell_w, cell_h);
                for (at, finder) in finders.iter_mut().enumerate() {
                    let frosted = finder.skin != Skin::Paper;
                    finder.paint(frame, frosted, ((at % 3) as f32 * cell_w + room, (at / 3) as f32 * cell_h + room));
                }
            })
            .expect("drawn");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        crate::studio::save_png(&out.join("search.png"), w, h, &pixels).unwrap();
    }

    /// Searching what files hold, in each skin, light and dark: the view of all, a name found picked with its buttons
    /// and the foot's button searching files' contents; the files found holding the words as they are read, one
    /// picked with its buttons; and the foot putting back what was moved to the Recycle Bin, under the files found
    /// once all are read (`cargo test --profile fast --features studio --lib -- --ignored contents_looks` writes
    /// `target/looks/contents.png`).
    #[cfg(feature = "studio")]
    #[test]
    #[ignore = "writes a picture to look at"]
    fn contents_looks() {
        use crate::search::content::{self, Hit as Met, Place, Progress, State};
        use crate::search::index::Stat;
        let _device = crate::ui::gfx::held().unwrap();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let gfx = gfx::for_main_screen().unwrap();
        let (asks, _asked) = std::sync::mpsc::channel();
        let named = |name: &str, marks: Vec<(usize, usize)>, folder: &str, kind: Kind| Row {
            kind,
            name: name.into(),
            marks,
            detail: folder.into(),
            what: What::Path(std::path::PathBuf::from(format!("{folder}\\{name}"))),
            rank: 0.0,
            bytes: (kind != Kind::Folder).then_some(18_204),
            changed: Some(SystemTime::now() - Duration::from_secs(7_200)),
            line: None,
        };
        let names = vec![
            Line::Row(named("年度预算", vec![(0, 4)], r"D:\Documents\工作\财务", Kind::Folder), true),
            Line::Head(Group::Files, More::No),
            Line::Row(named("2027 年度预算.md", vec![(5, 9)], r"D:\Documents\工作\财务", Kind::File(FileKind::Document)), false),
            Line::Row(named("年度预算模板.csv", vec![(0, 4)], r"D:\Documents\模板", Kind::File(FileKind::Document)), false),
        ];
        let met = |path: &str, at: Place, text: &str| {
            let (text, marks) = (text.to_string(), text.match_indices("年度预算").map(|(at, word)| (text[..at].chars().count(), text[..at].chars().count() + word.chars().count())).collect());
            Met { path: std::path::PathBuf::from(path), at, text, marks, stat: Stat { written: 133_800_000_000_000_000, size: 4_096 } }
        };
        let hits = vec![
            met(r"D:\Documents\工作\财务\2027 年度预算.md", Place::Line(1), "# 2027 年度预算（草案）"),
            met(r"D:\Documents\工作\会议\会议纪要 12-03.docx", Place::Paragraph, "讨论下一年度预算的分配，市场部提出增加 15%，研发部维持去年水平，行政部门的开支按季度复核后再定"),
            met(r"D:\Documents\工作\财务\部门开支.xlsx", Place::Row { sheet: "汇总".into(), row: 14 }, "研发 · 年度预算 · 1200000 · 已批准"),
            met(r"D:\Documents\工作\汇报\年终汇报.pptx", Place::Slide(6), "明年的年度预算按项目拆分"),
            met(r"E:\Projects\finance-tool\src\budget.py", Place::Line(1_288), "# 读取年度预算表并按月拆分"),
        ];
        let looks = [(Skin::Fluent, false), (Skin::Glass, false), (Skin::Paper, false), (Skin::Fluent, true), (Skin::Glass, true), (Skin::Paper, true)];
        let room = theme::room(&Theme::new(Skin::Glass, false).shadows).max(SHADOW);
        let mut finders: Vec<Finder> = (0..3)
            .flat_map(|stage| looks.iter().map(move |&look| (stage, look)))
            .map(|(stage, (skin, dark))| {
                let mut finder = Finder::new(HWND::default(), asks.clone());
                (finder.skin, finder.dark, finder.lang, finder.room) = (skin, dark, Lang::Zh, room);
                finder.typing.put(&"年度预算".encode_utf16().collect::<Vec<_>>());
                match stage {
                    0 => {
                        finder.shown = Shown { lines: names.clone(), total: 3 };
                        finder.pick = 1;
                    }
                    _ => {
                        finder.view = View::Contents;
                        let (state, read, searched) = if stage == 1 { (State::Reading, 695_000_000, 4_210) } else { (State::Done, 3_400_000_000, 12_480) };
                        let progress = Progress { found: hits.len(), read, whole: 3_400_000_000, searched, files: 12_480, unread: 3, state };
                        finder.scan = Some((crate::search::Query::read("年度预算"), content::pretend(&["年度预算"], hits.clone(), progress)));
                        finder.shown = results::contents_shown(&hits);
                        finder.pick = 1;
                        if stage == 2 {
                            finder.undo = Some((std::path::PathBuf::from(r"D:\Documents\个人\邮件草稿.txt"), 0, Some((Instant::now(), std::path::PathBuf::from(r"D:\$Recycle.Bin\S-1-5-21\$R0A1B2C.txt")))));
                        }
                    }
                }
                finder.height = finder.sheet_height();
                finder
            })
            .collect();
        let cell_w = WIDTH + 2.0 * room;
        let cell_h = finders.iter().map(|finder| finder.height).fold(0.0, f32::max) + 2.0 * room;
        let px = 1.5f32;
        let (w, h) = ((3.0 * cell_w * px) as u32, (6.0 * cell_h * px) as u32);
        let pixels = gfx
            .draw_offscreen((w, h), px, |frame| {
                for band in 0..6 {
                    frame.fill(Color::hex(if band % 2 == 0 { 0x7C93B4 } else { 0x1B2433 }, 1.0), 0.0, band as f32 * cell_h, 3.0 * cell_w, cell_h);
                }
                for (at, finder) in finders.iter_mut().enumerate() {
                    let frosted = finder.skin != Skin::Paper;
                    finder.paint(frame, frosted, ((at % 3) as f32 * cell_w + room, (at / 3) as f32 * cell_h + room));
                }
            })
            .expect("drawn");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        crate::studio::save_png(&out.join("contents.png"), w, h, &pixels).unwrap();
    }

    /// The sheet searching paired PCs too, in each skin, light and dark: this PC's found, then each PC's under its
    /// heading, a row of theirs picked with its fetch button, the foot naming one not answered; and a PC searched alone
    /// (`cargo test --profile fast --features studio --lib -- --ignored search_others_looks` writes
    /// `target/looks/search-others.png`).
    #[cfg(feature = "studio")]
    #[test]
    #[ignore = "writes a picture to look at"]
    fn search_others_looks() {
        let _device = crate::ui::gfx::held().unwrap();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let gfx = gfx::for_main_screen().unwrap();
        let (asks, _asked) = std::sync::mpsc::channel();
        let now = SystemTime::now();
        let written = |ago: u64| Some((now - Duration::from_secs(ago)).duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64);
        let hit = |path: &str, folder: bool, size: Option<u64>, ago: u64| seek::Hit { path: path.into(), name: path.rsplit('\\').next().unwrap().into(), folder, marks: vec![(0, 2)], rank: 1.0, size, written: written(ago) };
        let here = Shown {
            lines: vec![
                Line::Head(Group::Files, More::No),
                Line::Row(Row { kind: Kind::File(FileKind::Document), name: "报告 11 月.docx".into(), marks: vec![(0, 2)], detail: r"D:\Documents\Work".into(), what: What::Path(r"D:\Documents\Work\报告 11 月.docx".into()), rank: 1.0, bytes: Some(48_213), changed: Some(now - Duration::from_secs(3_600)), line: None }, false),
                Line::Row(Row { kind: Kind::Folder, name: "报告".into(), marks: vec![(0, 2)], detail: r"D:\Documents".into(), what: What::Path(r"D:\Documents\报告".into()), rank: 1.0, bytes: None, changed: Some(now - Duration::from_secs(86_400 * 2)), line: None }, false),
            ],
            total: 2,
        };
        let lab = "AA".repeat(32);
        let study = "BB".repeat(32);
        let rog = "CC".repeat(32);
        let answers = vec![
            (lab.clone(), seek::Answer::Found { hits: vec![hit(r"E:\Projects\报告 终稿.pdf", false, Some(2_381_004), 600), hit(r"E:\Projects\报告素材", true, Some(1_288_490_188), 86_400), hit(r"E:\Share\报告模板.dotx", false, Some(30_211), 86_400 * 40), hit(r"E:\Share\报告 2025.xlsx", false, Some(91_002), 86_400 * 300)], total: 9, folders: 1 }),
            (rog.clone(), seek::Answer::Unsearched(seek::Unsearched::NotReached)),
            (study.clone(), seek::Answer::Found { hits: vec![hit(r"C:\Users\Lin\Desktop\报告.txt", false, Some(1_024), 120)], total: 1, folders: 0 }),
        ];
        let paired = vec![(lab.clone(), "WORKSTATION".to_string()), (study.clone(), "书房电脑".to_string()), (rog.clone(), "Lin's ROG".to_string())];
        let looks = [(Skin::Fluent, false), (Skin::Glass, false), (Skin::Paper, false), (Skin::Fluent, true), (Skin::Glass, true), (Skin::Paper, true)];
        let room = theme::room(&Theme::new(Skin::Glass, false).shadows).max(SHADOW);
        let mut finders: Vec<Finder> = looks
            .iter()
            .chain(&looks)
            .enumerate()
            .map(|(at, &(skin, dark))| {
                let alone = at >= looks.len();
                let mut finder = Finder::new(HWND::default(), asks.clone());
                (finder.skin, finder.dark, finder.lang, finder.room) = (skin, dark, Lang::Zh, room);
                finder.typing.put(&"报告".encode_utf16().collect::<Vec<_>>());
                finder.paired = paired.clone();
                finder.answers = answers.clone();
                if alone {
                    finder.scope = Scope::Pc(lab.clone());
                    finder.view = View::Documents;
                } else {
                    finder.here = here.clone();
                }
                finder.compose();
                finder.pick = 2;
                finder.height = finder.sheet_height();
                finder
            })
            .collect();
        let tallest = finders.iter().map(|finder| finder.height).fold(0.0, f32::max);
        let (cell_w, cell_h, px) = (WIDTH + 2.0 * room, tallest + 2.0 * room, 1.5f32);
        let (w, h) = ((3.0 * cell_w * px) as u32, (4.0 * cell_h * px) as u32);
        let pixels = gfx
            .draw_offscreen((w, h), px, |frame| {
                for band in 0..4 {
                    frame.fill(Color::hex(if band % 2 == 0 { 0x7C93B4 } else { 0x1B2433 }, 1.0), 0.0, band as f32 * cell_h, 3.0 * cell_w, cell_h);
                }
                for (at, finder) in finders.iter_mut().enumerate() {
                    let frosted = finder.skin != Skin::Paper;
                    finder.paint(frame, frosted, ((at % 3) as f32 * cell_w + room, (at / 3) as f32 * cell_h + room));
                }
            })
            .expect("drawn");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        crate::studio::save_png(&out.join("search-others.png"), w, h, &pixels).unwrap();
    }

    /// A file's or folder's row picked has a button opening the folder it is in, at its right: its own row's alone, and
    /// none on a row that is no file nor folder (a program's).
    #[test]
    fn a_picked_files_row_has_a_button_opening_its_folder() {
        use crate::station::recent::Kind as FileKind;
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = gfx::for_main_screen().unwrap();
        let (asks, _asked) = std::sync::mpsc::channel();
        let row = |kind: Kind, name: &str, what: What| Row { kind, name: name.into(), marks: vec![], detail: String::new(), what, rank: 0.0, bytes: None, changed: None, line: None };
        let lines = vec![
            Line::Row(row(Kind::Program, "微信", What::Program("Tencent.WeChat".into())), true),
            Line::Head(Group::Folders, More::No),
            Line::Row(row(Kind::Folder, "Exports", What::Path(r"D:\Documents\Exports".into())), false),
            Line::Head(Group::Files, More::No),
            Line::Row(row(Kind::File(FileKind::Video), "clip.mp4", What::Path(r"D:\Videos\clip.mp4".into())), false),
        ];
        let reveals = |pick: usize| {
            let mut finder = Finder::new(HWND::default(), asks.clone());
            (finder.skin, finder.lang, finder.room) = (Skin::Fluent, Lang::Zh, 0.0);
            finder.typing.put(&"c".encode_utf16().collect::<Vec<_>>());
            finder.shown = Shown { lines: lines.clone(), total: 3 };
            finder.pick = pick;
            finder.height = finder.sheet_height();
            let height = finder.height;
            gfx.draw_offscreen((WIDTH as u32, height as u32), 1.0, |frame| finder.paint(frame, false, (0.0, 0.0))).expect("drawn");
            finder.hits.iter().filter_map(|(_, hit)| match hit { Hit::Button(at, RowButton::Reveal) => Some(*at), _ => None }).collect::<Vec<_>>()
        };
        assert_eq!(reveals(2), [2]);
        assert_eq!(reveals(1), [1]);
        assert!(reveals(0).is_empty());
    }

    /// The search's window is as tall as its tallest sheet, above all: it takes the pointer only where its sheet (and
    /// the room for its shadow round it) is drawn, not over the screen under a short sheet, nor anywhere before it is
    /// first drawn (see `gfx::Footprint`).
    #[test]
    fn the_search_takes_the_pointer_only_where_its_sheet_is() {
        let _pointed = crate::ui::window::pointed_still();
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetAncestor, WindowFromPoint, GA_ROOT};
        let _device = crate::ui::gfx::held().unwrap();
        let hwnd = unsafe { make_window() }.expect("a window");
        let (asks, _asked) = std::sync::mpsc::channel();
        let mut finder = Finder::new(hwnd, asks);
        (finder.skin, finder.scale, finder.room) = (Skin::Paper, 1.0, 20.0);
        finder.rect = RECT { left: 100, top: 100, right: 100 + (WIDTH + 40.0) as i32, bottom: 800 };
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), finder.rect.left, finder.rect.top, finder.rect.right - finder.rect.left, finder.rect.bottom - finder.rect.top, SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE);
        }
        finder.up = true;
        let over = |x: i32, y: i32| unsafe { GetAncestor(WindowFromPoint(POINT { x: 100 + x, y: 100 + y }), GA_ROOT) } == hwnd;
        assert!(!over(200, 60), "it takes the pointer before its sheet is drawn");
        finder.draw();
        let tall = (finder.height + 2.0 * finder.room) as i32;
        assert!(tall < 600, "the sheet with nothing found is short ({tall} px)");
        assert!(over(200, 60), "it takes no pointer over its sheet");
        assert!(!over(200, tall + 40), "it takes the pointer under its sheet");
        drop(finder);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
