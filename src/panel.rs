//! Shows and hides the panels, and draws them while they are up.
//!
//! Each edge that holds something (of each screen) has a panel of its own:
//! pushed into, or rested on where screens meet, it opens there whatever
//! the others do, and is pinned there or not on its own; several may be up
//! at once. A panel made is kept, hidden, for the next edge opened (made
//! anew, what it captures of the desktop keeps some of the card's memory).
//!
//! One thread does all of it: it reads the pointer, owns the panels' windows
//! and draws every frame while a panel is on screen. Whether the pointer is
//! "on the panel" is decided from the global cursor position against where
//! the panel rests, so nothing that moves on screen feeds back into it.


use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, SetForegroundWindow, SC_RESTORE, WM_SYSCOMMAND};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, RegisterClassW, WNDCLASSW};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, D2D1_LAYER_PARAMETERS1};
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_ESCAPE};
use windows::Win32::UI::Input::{RegisterRawInputDevices, HRAWINPUT, RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, KillTimer, WaitMessage, MsgWaitForMultipleObjects,
    PeekMessageW, PostMessageW, SetTimer, HWND_MESSAGE, MSG, PM_REMOVE,
    QS_ALLINPUT, WM_HOTKEY,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_INPUT, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONUP, WM_MOUSEMOVE, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_QUIT,
    WM_TIMER,
};

use crate::mouse::{cursor_position, cursor_showing, monitor_at, read_mouse, Contact, CORNER_EXCLUSION};
use crate::reading::{Sample, StaticInfo};
use crate::overlay::{Choice as OverlayChoice, Overlay};
use crate::settings::{Anchor, Edge, OverFullscreen, OverlaySettings, PanelAt, PanelSizes, Part, Settings, EDGES};
use crate::ui::backdrop::Capture;
use crate::ui::gfx::{self, Gfx, Surface};
use crate::ui::arrange::{self, Form, GAP};
use crate::ui::seen::Seen;
use crate::ui::life::Lives;
use crate::ui::render::{self, PanelLayers};
use crate::ui::motion::{Easing, Transition};
use crate::ui::prefs::Prefs;
use crate::ui::skins;
use crate::ui::text::Lang;
use crate::ui::theme::{self, Entrance, Skin, Theme};
use crate::ui::view::{self, Detail, Hit, HitBox, Layout, Scene};
use crate::ui::settings_window;
use crate::ui::window::Window;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows_numerics::{Matrix3x2, Vector2};

/// The pointer may stray this far outside the panel and still count as on it (DIPs).
const LEAVE_TOLERANCE: f32 = 10.0;
/// The seam between two screens (see `seam_contact`): how far either side
/// of the line the pointer may be (DIPs; there is no wall to stop it on the
/// line); how far past it, on the other screen, a pointer that has just
/// come across from the edge's screen (it overshot) may be, and for how
/// long after; how still it has to rest there (DIPs), and how long. Longer
/// than on an edge: a scroll bar may be beside the seam.
const SEAM_ZONE: f32 = 8.0;
const SEAM_OVERSHOOT: f32 = 64.0;
const SEAM_CROSSED: Duration = Duration::from_millis(1500);
const SEAM_STILL: f32 = 8.0;
const SEAM_DWELL: Duration = Duration::from_millis(500);
/// History is kept for the longest chart span the settings offer.
pub(crate) const LONGEST_SPAN: Duration = Duration::from_secs(300);
/// A panel frame taking longer than this is noted: as long as two refreshes of a 60 Hz screen, a stall that is seen.
const SLOW_FRAME: Duration = Duration::from_millis(33);
/// The chart's pen runs this far behind the newest sample beyond one
/// interval, so the next sample has arrived by the time it is drawn to.
pub(crate) const PEN_LAG_MS: f64 = 100.0;
const TICK_MS: u32 = 16;
/// Timers on the input loop while the panel is down: one that follows the
/// pointer resting on the edge, and the slow watch for blocked input.
const TRACK_TIMER: usize = 1;
const WATCH_TIMER: usize = 2;
const WATCH_MS: u32 = 100;
/// How soon to try again when drawing failed for want of a device.
const DEVICE_RETRY: Duration = Duration::from_millis(250);
/// How often a live backdrop is taken again as it changes (see `widget::LIVE_INTERVAL`).
const LIVE_INTERVAL: Duration = crate::ui::scene::LIVE;
/// Rows a wheel notch scrolls the process list by.
pub(crate) const WHEEL_ROWS: f32 = 3.0;
/// How quickly the process list catches up with the wheel.
pub(crate) const SCROLL_EASE: f32 = 0.06;

/// The panel slides in from past the edge, fading up over the first half of its way, and slides back out as it fades
/// away, quicker as it goes. Not on the window tiers of `motion`: it comes and goes many times a day, at a push on an
/// edge, and the owner found these, as 0.5.2 had them, easier on the eye than the tiers' (2026-12-06).
pub(crate) const OPEN: (Duration, Easing) = (Duration::from_millis(260), Easing(0.16, 1.0, 0.3, 1.0));
pub(crate) const OPEN_FADE: Duration = Duration::from_millis(140);
pub(crate) const CLOSE: (Duration, Easing) = (Duration::from_millis(180), Easing(0.4, 0.0, 1.0, 1.0));
/// The sizes the panel and the overlay may be drawn at, as designed's share. How small is the user's to say, as far as
/// what is drawn can still be used: its buttons, at half, are as large as a small icon, and its edges are taken as
/// widely at any size (see `EDGE`).
pub(crate) const SIZES: (f32, f32) = (0.5, 2.0);
/// The sides of a panel `size` large (its own DIPs), drawn `zoom` times as large as designed, a point `(x, y)` from
/// its corner is near enough to size it by: as near on the screen however large it is drawn (its own DIPs shrink with
/// it), and on an edge near a corner, the corner's other side too. None of them by the side `against` its edge (what
/// plays, sized from its sides out on the screen while it stays against that one).
fn sides_at(size: (f32, f32), zoom: f32, against: Option<Edge>, x: f32, y: f32) -> Edges {
    let (width, height) = size;
    let (edge, corner) = (EDGE / zoom, CORNER / zoom);
    let mut edges = Edges { left: x < edge, right: x >= width - edge, top: y < edge, bottom: y >= height - edge };
    if let Some(against) = against {
        match against {
            Edge::Left => edges.left = false,
            Edge::Right => edges.right = false,
            Edge::Top => edges.top = false,
        }
        if !edges.any() {
            return edges;
        }
    }
    let across = edges.left || edges.right;
    let down = edges.top || edges.bottom;
    Edges {
        left: edges.left || (down && x < corner),
        right: edges.right || (down && x >= width - corner),
        top: edges.top || (across && y < corner),
        bottom: edges.bottom || (across && y >= height - corner),
    }
}

/// A panel's own size, where it fits as large as `largest` on its screen: as large as designed, as far as it fits, and
/// never smaller than it may be made.
fn own_size(largest: f32) -> f32 {
    1.0f32.clamp(SIZES.0, largest.max(SIZES.0))
}

/// How large a panel going back from `from` to its own size `to` is `t` along the way (0 to 1): eased, and there at the
/// end. (Not in hundredths, as a hand sizes it: the curve's slow end then stood still for frames at a time and stepped.)
pub(crate) fn restored(from: f32, to: f32, t: f32) -> f32 {
    if t >= 1.0 {
        to
    } else {
        from + (to - from) * crate::ui::motion::MOVE.at(t.max(0.0))
    }
}

/// How long a panel takes back to its own size, its edge double-clicked (see `restoring`): as a layout changes.
pub(crate) const RESTORE: Duration = crate::ui::motion::LARGE;
/// How long it glides from where it is let go to its place (against an edge, or wholly on its screen), as a widget let
/// go glides to its own (see `widget::HOMING`).
const HOMING: Duration = crate::ui::motion::STANDARD;
/// While the pinned panel is dragged, the pointer is followed this often (ms).
pub(crate) const FOLLOW_MS: u32 = 8;

/// Requests to the input thread from elsewhere.
const OPEN_FROM_TRAY: u32 = WM_APP + 1;
const DISMISS: u32 = WM_APP + 2;
const RESTYLE: u32 = WM_APP + 3;
const OPEN_SETTINGS: u32 = WM_APP + 4;
/// The to-dos asked to be opened, from a notification of one (see `Controller::open_todo`).
const OPEN_TODO: u32 = WM_APP + 31;
/// Notes asked to be stuck on the desktop (see `Controller::stick_note`).
const STICK_NOTES: u32 = WM_APP + 30;
/// Posted as Glance goes, for what is written in notes where they are to be kept (see `Controller::keep_writing`).
const KEEP_WRITING: u32 = WM_APP + 18;
const TOGGLE: u32 = WM_APP + 5;
/// A new sample: the overlay is drawn again.
const OVERLAY: u32 = WM_APP + 7;
/// The settings window came to the front, or left it.
const SETTINGS_FRONT: u32 = WM_APP + 9;
/// Brings back the desktop widget put away last.
const RECALL_WIDGET: u32 = WM_APP + 10;
/// The tray icon's menu, opening up from the point in LPARAM (x low, y
/// high, physical px).
const TRAY_MENU: u32 = WM_APP + 11;
/// The line of the lyrics sung has changed: what shows them is drawn at once (it glides to the next).
const LYRIC: u32 = WM_APP + 13;
/// The sensors' process saw a push into an edge (WPARAM the edge, LPARAM where: x low, y high, physical px).
const PUSHED: u32 = WM_APP + 14;
/// The sensors' process went: the mouse is heard here, and the edges watched, from now on.
const HEARING_CHANGED: u32 = WM_APP + 15;
/// Something this thread looks at changed elsewhere (it takes it up as it wakes: see `Controller::wake`).
const WAKE: u32 = WM_APP + 16;
/// What Glance shows came to be seen by no one, or seen again (see `unseen`).
const SEEN_CHANGED: u32 = WM_APP + 32;

/// The panel thread's own hotkey: Escape, while the panel is open.
const ESCAPE_HOTKEY: i32 = 1;
/// Ctrl+V, while the pointer is over a station: what is on the clipboard put on it.
const PASTE_HOTKEY: i32 = 2;
/// The preview's shortcut, while the pointer is over what may be looked at larger, or a look is up from here (see
/// `ui::look`).
const PREVIEW_HOTKEY: i32 = 3;
/// The look's own keys, while it is up from here: the arrows, Enter, Ctrl+C (Esc is the panel's own, as ever). Each with
/// whether it is held with Ctrl, and its virtual key.
const LOOK_KEYS: [(i32, crate::ui::look::Key, bool, u16); 6] = [
    (4, crate::ui::look::Key::Left, false, 0x25),
    (5, crate::ui::look::Key::Up, false, 0x26),
    (6, crate::ui::look::Key::Right, false, 0x27),
    (7, crate::ui::look::Key::Down, false, 0x28),
    (8, crate::ui::look::Key::Open, false, 0x0D),
    (9, crate::ui::look::Key::Copy, true, 0x43),
];
/// Backspace, while a look up from here shows a file of a group by itself: back to the group (see `ui::look::inside`).
const LOOK_BACK_HOTKEY: i32 = 10;
/// Ctrl+A, while the pointer is over a list of things that may be chosen together and nothing of Glance's that is
/// written in has the keys: all of that list chosen (see `station::select`).
const CHOOSE_ALL_HOTKEY: i32 = 12;
/// Space, while a look up from here shows what plays: played or paused (see `ui::look::plays`).
const LOOK_PLAY_HOTKEY: i32 = 11;

struct Config {
    /// Which edges of which screens open the panel, to a push (and how hard)
    /// or to a rest on a seam.
    edges: crate::push::Edges,
    skin: String,
    live: bool,
    tear_off: bool,
    anchor: Anchor,
    /// The readings' panel's columns, the workbench's and the AI component's.
    columns: Option<usize>,
    workbench_columns: Option<usize>,
    ai_columns: Option<usize>,
    /// What an edge holding the AI component opens.
    ai_form: crate::settings::AiForm,
    /// How large a panel is drawn where it was not sized, and each component's on each screen it was (see
    /// `Settings::part_sizes`).
    size: f32,
    sizes: PanelSizes,
    overlay: OverlaySettings,
    panel_at: Option<PanelAt>,
    /// The panels pinned open at their edges (see `Settings::panels_pinned`).
    panels_pinned: Vec<((i32, i32), Option<Edge>)>,
    music_rooms: crate::settings::MusicRooms,
    /// Whether an edge that opens what plays opens it only while music plays (see `edge_opens`).
    music_when_playing: bool,
    /// (Shared: taken at every frame of the widgets, as they are, not copied.)
    widgets: Arc<[crate::settings::WidgetAt]>,
    over_fullscreen: OverFullscreen,
    close_delay: Duration,
    interval: Duration,
    history: usize,
    view: serde_json::Value,
}

impl Config {
    /// How large `part`'s panel is drawn on the screen named `screen` (see `Settings::panel_size_on`): as far as the
    /// settings offer (the file may say anything).
    fn size_on(&self, part: Part, screen: Option<&str>) -> f32 {
        self.sizes.on(part, screen, self.size).clamp(SIZES.0, SIZES.1)
    }
}

fn config_from(settings: &Settings) -> Config {
    Config {
        edges: crate::push::Edges { places: settings.places().clone(), pressure: settings.sensitivity.pressure() },
        skin: settings.skin.clone(),
        live: settings.live_backdrop,
        tear_off: settings.tear_off,
        anchor: settings.anchor,
        columns: settings.columns_of(Part::Monitor),
        workbench_columns: settings.columns_of(Part::Workbench),
        ai_columns: settings.columns_of(Part::Ai),
        ai_form: settings.ai_form,
        size: settings.panel_size,
        sizes: settings.part_sizes.clone(),
        overlay: settings.overlay.clone(),
        panel_at: settings.panel_at,
        panels_pinned: settings.panels_pinned.clone(),
        music_rooms: settings.music_rooms,
        music_when_playing: settings.music_when_playing,
        widgets: settings.widgets.as_slice().into(),
        over_fullscreen: settings.over_fullscreen,
        close_delay: settings.close_delay(),
        interval: settings.interval(),
        history: (LONGEST_SPAN.as_millis() / settings.interval().as_millis()) as usize + 16,
        view: settings.view.clone(),
    }
}

/// Whether a game is being played: one presented frames, and has not been
/// without them for `GAME_GAP` since.
#[derive(Default)]
struct Playing {
    now: bool,
    /// When a game last presented frames.
    last: Option<Instant>,
}

/// How long a game can go without frames (a loading screen, a stall, a
/// look at another window) and still be played.
const GAME_GAP: Duration = Duration::from_secs(3);

pub struct Controller {
    /// What the machine is, as Glance started, its drives as what the readings come from last listed them (see
    /// `drives_listed`).
    info: RwLock<Arc<StaticInfo>>,
    config: Mutex<Config>,
    playing: Mutex<Playing>,
    /// The samples of the longest chart span, oldest first (see `History`).
    pub history: History,
    /// What the machine has shown it can read since Glance started.
    pub seen: Mutex<Seen>,
    /// The overlay, opened by a game, closed by hand for the rest of it.
    overlay_closed: AtomicBool,
    /// The input thread's message window, once it has one.
    sink: AtomicIsize,
    shown: AtomicBool,
    /// A desktop widget was put away this session (the tray offers it back).
    widget_put_away: AtomicBool,
    /// Whether a widget on the screen shows the process list (read afresh each sample then, as while the panel is).
    widget_processes: AtomicBool,
    /// Whether a widget is on the screen, or the music full screen is up.
    widgets_seen: AtomicBool,
    /// The workbench asked for from a notification, not yet opened, and the to-do to light in it (see `open_todo`).
    todo_asked: Mutex<Option<Option<String>>>,
    /// The day the workbench is asked to show in the calendar, as `todo_asked` is asked (see `open_calendar`).
    calendar_asked: Mutex<Option<crate::todo::Day>>,
    /// The workbench asked for from the settings, to show its station, not yet opened (see `open_station`).
    station_asked: AtomicBool,
    /// The menu of a file the look shows asked for by a right click on it, not yet up: what it is, where the pointer
    /// was, and how the look is drawn (see `look_menu`).
    look_menu_asked: Mutex<Option<(crate::station::run::Given, POINT, crate::ui::menu::Look)>>,
    look_lifted: Mutex<Option<crate::ui::look::Lift>>,
}

impl Controller {
    pub fn new(info: StaticInfo, settings: &Settings) -> Self {
        crate::media::choose_music(settings.music_source.as_ref().map(|source| source.id.clone()));
        crate::ui::view::ai::follow(&settings.ai_folded);
        Controller {
            info: RwLock::new(Arc::new(info)),
            config: Mutex::new(config_from(settings)),
            playing: Mutex::new(Playing::default()),
            history: History::default(),
            seen: Mutex::new(Seen::default()),
            overlay_closed: AtomicBool::new(false),
            sink: AtomicIsize::new(0),
            shown: AtomicBool::new(false),
            widget_put_away: AtomicBool::new(false),
            widget_processes: AtomicBool::new(false),
            widgets_seen: AtomicBool::new(false),
            todo_asked: Mutex::new(None),
            calendar_asked: Mutex::new(None),
            station_asked: AtomicBool::new(false),
            look_menu_asked: Mutex::new(None),
            look_lifted: Mutex::new(None),
        }
    }

    /// What the machine is (see `info`).
    pub fn info(&self) -> Arc<StaticInfo> {
        self.info.read().unwrap().clone()
    }

    /// The drives as `listed` lists them, from now: what the readings come from has looked at the hardware. (Glance
    /// may have started with a sampler of the meanwhile, which lists none: see `Sampler::meanwhile`.)
    pub fn drives_listed(&self, listed: &StaticInfo) {
        let mut info = self.info.write().unwrap();
        *info = Arc::new(info.with_drives_of(listed));
    }

    /// Each GPU by the number `settings` have for it, those taken up after Glance started (see `take_settings_up`).
    pub fn number_gpus(&self, settings: &mut Settings) {
        let mut info = self.info.write().unwrap();
        let mut numbered = (**info).clone();
        crate::settings::slot_gpus(&mut numbered.gpus, &mut settings.gpu_slots);
        *info = Arc::new(numbered);
    }

    pub fn apply(&self, settings: &Settings) {
        crate::media::choose_music(settings.music_source.as_ref().map(|source| source.id.clone()));
        crate::ui::view::ai::follow(&settings.ai_folded);
        *self.config.lock().unwrap() = config_from(settings);
        self.post(RESTYLE);
    }

    /// Shows the tray icon's menu from `(x, y)`: on this thread, which draws
    /// Glance's menus.
    pub fn tray_menu(&self, x: i32, y: i32) {
        let sink = self.sink.load(Ordering::Acquire);
        if sink != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(sink as *mut _)), TRAY_MENU, WPARAM(0), LPARAM(point_param(x, y))) };
        }
    }

    /// The sensors' process saw a push into `edge` with the pointer at `at` (from any thread).
    pub fn pushed(&self, edge: Edge, at: (i32, i32)) {
        let sink = self.sink.load(Ordering::Acquire);
        if sink != 0 {
            let edge = EDGES.iter().position(|e| *e == edge).unwrap_or(0);
            let _ = unsafe { PostMessageW(Some(HWND(sink as *mut _)), PUSHED, WPARAM(edge), LPARAM(point_param(at.0, at.1))) };
        }
    }

    /// The sensors' process went, or came: the edges are watched on the panel's thread while there is none, by it while
    /// there is one (from any thread).
    pub fn hearing_changed(&self) {
        self.post(HEARING_CHANGED);
    }

    /// Which edges open the panel, as the settings have them now.
    pub fn edges(&self) -> crate::push::Edges {
        self.config.lock().unwrap().edges.clone()
    }

    /// Wakes the panel's thread, for what it looks at as it wakes (from any thread).
    pub fn wake(&self) {
        self.post(WAKE);
    }

    /// The line of the lyrics sung has changed (from any thread).
    pub fn lyric_changed(&self) {
        self.post(LYRIC);
    }

    /// What the folders told of hold has changed (from any thread): drawn again soon where it shows, as a line of the
    /// lyrics is.
    pub fn folders_changed(&self) {
        self.post(LYRIC);
    }

    /// What AI tools have spent has changed (from any thread): drawn again soon where it shows, as a line of the
    /// lyrics is.
    pub fn ai_changed(&self) {
        self.post(LYRIC);
    }

    /// The calendars shown have changed (from any thread): drawn again soon where they show, as a line of the lyrics
    /// is.
    pub fn calendar_changed(&self) {
        self.post(LYRIC);
    }

    fn post(&self, message: u32) {
        self.post_with(message, 0);
    }

    fn post_with(&self, message: u32, lparam: isize) {
        let sink = self.sink.load(Ordering::Acquire);
        if sink != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(sink as *mut _)), message, WPARAM(0), LPARAM(lparam)) };
        }
    }

    /// What the charts go on from as Glance starts, older than any sample to come (see `history::restored`).
    pub fn restore(&self, samples: Vec<Sample>) {
        let keep = self.config.lock().unwrap().history;
        for sample in samples {
            self.history.push(sample, keep);
        }
    }

    pub fn record(&self, sample: Sample) {
        {
            let mut seen = self.seen.lock().unwrap();
            seen.note(&sample);
            seen.note_playing(crate::ui::view::playing_rows());
        }
        // A game that has gone a short while without frames has not ended.
        let now = Instant::now();
        let (started, ended) = {
            let mut playing = self.playing.lock().unwrap();
            // A game taken by hand is the asking widget's alone.
            if sample.game.as_ref().is_some_and(|game| !game.by_hand) {
                playing.last = Some(now);
            }
            let was = playing.now;
            playing.now = playing.last.is_some_and(|last| now.duration_since(last) < GAME_GAP);
            // An overlay closed by hand stays closed for the rest of the
            // game (cleared under the lock `set_overlay` closes it under).
            if was && !playing.now {
                self.overlay_closed.store(false, Ordering::Relaxed);
            }
            (playing.now && !was, was && !playing.now)
        };
        if started {
            // The first game ever, with the overlay off: it is offered.
            let (on, in_game, offered) = {
                let config = self.config.lock().unwrap();
                (config.overlay.on, config.overlay.in_game, config.overlay.offered)
            };
            if !on && !in_game && !offered {
                let name = sample.game.as_ref().map(|game| game.name.clone()).unwrap_or_default();
                std::thread::spawn(move || crate::app().offer_overlay(&name));
            }
        }
        let keep = self.config.lock().unwrap().history;
        // (Counted into its minute too, where a day of them is kept for AI tools: see `agent::history`. This PC's
        // alone: another's viewed is kept apart, see `pcs`.)
        crate::agent::history::heard(&sample);
        self.history.push(sample, keep);
        // Told once the sample is there to be drawn.
        if started || ended {
            // The bar's overlay button is lit while the overlay is up.
            self.post(RESTYLE);
        }
        self.post(OVERLAY);
    }

    pub fn is_shown(&self) -> bool {
        self.shown.load(Ordering::Relaxed)
    }

    /// Whether a game is being played.
    pub fn playing(&self) -> bool {
        self.playing.lock().unwrap().now
    }

    /// Whether the overlay is wanted on screen: on all the time, or opened by
    /// a game (and not closed for the rest of it).
    pub fn overlay_wanted(&self) -> bool {
        let (on, in_game) = {
            let config = self.config.lock().unwrap();
            (config.overlay.on, config.overlay.in_game)
        };
        on || in_game && self.playing() && !self.overlay_closed.load(Ordering::Relaxed)
    }

    /// The overlay opened or closed by hand (its button, its menu): closed,
    /// it is off, and if a game opened it, closed for the rest of that game;
    /// opened, it is on, or during a game that opens it, only open again
    /// for the rest of it.
    pub fn set_overlay(&self, open: bool) {
        let (on, in_game) = {
            let config = self.config.lock().unwrap();
            (config.overlay.on, config.overlay.in_game)
        };
        let by_game = {
            let playing = self.playing.lock().unwrap();
            self.overlay_closed.store(!open && playing.now, Ordering::Relaxed);
            in_game && playing.now
        };
        if on != open && !(open && by_game) {
            std::thread::spawn(move || crate::app().set_overlay(open));
        } else {
            self.post(RESTYLE);
        }
    }

    /// Opens the panel from the tray icon, on the monitor the pointer is on.
    pub fn open_from_tray(&self) {
        self.post(OPEN_FROM_TRAY);
    }

    /// Opens the workbench, where the to-dos are, as a notice opens it (see `open_workbench`), the to-do `key` lit (see
    /// `ui::todo::light`), from any thread. Asked as Windows starts Glance for it, before the panel's thread is there or
    /// has anything to show, it is opened once it has (its first reading told: see `record`).
    pub fn open_todo(&self, key: Option<String>) {
        *self.todo_asked.lock().unwrap() = Some(key);
        self.post(OPEN_TODO);
    }

    /// Opens the workbench, where the calendar is, as a notice opens it (see `open_workbench`), the calendar on `day`, from
    /// any thread, as `open_todo` opens it.
    pub fn open_calendar(&self, day: crate::todo::Day) {
        *self.calendar_asked.lock().unwrap() = Some(day);
        self.post(OPEN_TODO);
    }

    /// Opens the workbench, where the station is, as a notice opens it (see `open_workbench`), over the settings that
    /// ask it, from any thread.
    pub fn open_station(&self) {
        self.station_asked.store(true, Ordering::Release);
        self.post(OPEN_TODO);
    }

    /// Whether the workbench is somewhere to be opened as a notice opens it (see `open_workbench`): kept moved away
    /// from the edges, or held by an edge of a screen.
    pub fn opens_workbench(&self) -> bool {
        let kept = self.config.lock().unwrap().panel_at;
        let floating = kept.is_some_and(|PanelAt { screen: (x, y), .. }| {
            let point = POINT { x, y };
            monitor_at(point).is_some_and(|contact| self.by_hand_at(point, contact).1 == Part::Workbench)
        });
        floating || crate::ui::peek::workbench_now().is_some()
    }

    /// The menu of `given`, a file the look shows, up at `at` on the screen as `look` (from the look's thread, on a right
    /// click on it): up on this thread, which runs the menus (see `station::given_menu`).
    pub fn look_menu(&self, given: crate::station::run::Given, at: POINT, look: crate::ui::menu::Look) {
        *self.look_menu_asked.lock().unwrap() = Some((given, at, look));
        self.post(WAKE);
    }

    /// A file dragged off the look (from the look's thread), carried from this thread, as what is dragged off a station
    /// is (see `carry`).
    pub fn carry_from_look(&self, lift: crate::ui::look::Lift) {
        *self.look_lifted.lock().unwrap() = Some(lift);
        self.post(WAKE);
    }

    /// Whether a desktop widget was put away that can be brought back.
    pub fn widget_processes(&self) -> bool {
        self.widget_processes.load(Ordering::Relaxed)
    }

    /// Whether anything of the panel's thread that can show what plays is on the screen: the panel, a widget, the
    /// music full screen.
    pub fn plays_seen(&self) -> bool {
        self.is_shown() || self.widgets_seen.load(Ordering::Relaxed)
    }

    /// Whether `seen`, as `plays_seen` is now: what plays looked at again at once, as it comes on the screen.
    fn set_seen(&self, flag: &AtomicBool, seen: bool) {
        let was = flag.swap(seen, Ordering::Relaxed);
        if !was && seen {
            crate::playing::look_now();
        }
        if was != seen && std::ptr::eq(flag, &self.widgets_seen) {
            crate::journal::note(if seen { "widgets: one shown (what plays looked at)" } else { "widgets: none shown" });
        }
    }

    pub fn widget_put_away(&self) -> bool {
        self.widget_put_away.load(Ordering::Relaxed)
    }

    /// Brings back the desktop widget put away last.
    pub fn recall_widget(&self) {
        self.post(RECALL_WIDGET);
    }

    /// Opens the panel at the pointer as the tray does, or closes it if it
    /// is open (pinned or not): the keyboard shortcut.
    pub fn toggle(&self) {
        self.post(TOGGLE);
    }

    /// Takes the panel off the screen at once, without its animation.
    pub fn dismiss(&self) {
        self.post(DISMISS);
    }

    /// The settings window is in front (`Some`: it), or no longer (gone to another window, or closed): the panel and
    /// the widgets give way to it meanwhile, so that they never cover it (see `Window::yield_to`). Told by the
    /// settings' own thread as it happens, in the message: found out here as the message is taken, the window in
    /// front may not yet be the one that comes, nor the settings gone.
    pub fn settings_front(&self, front: Option<HWND>) {
        self.in_front(front, 0);
    }

    /// The page beside the panel or a widget is up (`Some`: it), or no longer: the widgets give way to it meanwhile
    /// (one under it, a note stuck on the desktop written in over its card, never comes over it as it is drawn
    /// again). Told by the page's thread.
    pub fn page_front(&self, front: Option<HWND>) {
        self.in_front(front, 1);
    }

    /// The search is up (`Some`: its window), or no longer: the panels and the widgets give way to it meanwhile, so that
    /// none comes over it as it is drawn again or comes to the top (a workbench stuck to the screen's edge it was
    /// called up from came over it). Told by the search's thread.
    pub fn search_front(&self, front: Option<HWND>) {
        self.in_front(front, 2);
    }

    /// The window `front` in front, or none (`which`: 0 the settings, 1 the page beside, 2 the search), told to the
    /// panel's thread.
    fn in_front(&self, front: Option<HWND>, which: isize) {
        let sink = self.sink.load(Ordering::Acquire);
        if sink != 0 {
            let front = front.map_or(0, |hwnd| hwnd.0 as usize);
            let _ = unsafe { PostMessageW(Some(HWND(sink as *mut _)), SETTINGS_FRONT, WPARAM(front), LPARAM(which)) };
        }
    }

    /// Opens the settings window (on a thread of its own: see `settings_window::open`), poured out of `place`, asked of
    /// this thread, which takes the tray's and the overlay's asking.
    pub fn open_settings(&self, place: Option<RECT>) {
        self.post_with(OPEN_SETTINGS, crate::ui::genie::told(place));
    }

    /// The note `name` stuck on the desktop with its corner at `at`, `size` large (DIPs: the page's it is stuck from;
    /// none, as large as a note is stuck) (asked from any thread: done on the panel's).
    pub fn stick_note(&self, name: String, at: POINT, size: Option<(f32, f32)>) {
        STUCK.lock().unwrap().push((name, OnDesk::Stick(at, size)));
        self.post(STICK_NOTES);
    }

    /// The note `name`'s card on the desktop taken away, where it is stuck (it was deleted).
    pub fn unstick_note(&self, name: String) {
        STUCK.lock().unwrap().push((name, OnDesk::Unstick));
        self.post(STICK_NOTES);
    }

    /// Glance going: what is written in notes stuck on the desktop, where they are (see `widget::InPlace`), kept on the
    /// panel's thread (or put aside), waited for a while.
    pub fn keep_writing(&self) {
        let sink = self.sink.load(Ordering::Acquire);
        if sink == 0 {
            return;
        }
        let (told, kept) = std::sync::mpsc::channel();
        *KEPT.lock().unwrap() = Some(told);
        self.post(KEEP_WRITING);
        let _ = kept.recv_timeout(Duration::from_secs(5));
    }

    /// The modules this machine has, in their default order.
    pub fn known_modules(&self) -> Vec<String> {
        // The game in front first, while there is one.
        let mut known = vec!["game".to_string(), "cpu".to_string()];
        known.extend(self.info().gpu_modules());
        known.extend(["memory", "network", "disk", "processes", "storage", "board", "battery", "devices", "system", "time", "lyrics", "wsl", "docker", "ports"].map(String::from));
        known.retain(|id| !crate::ui::prefs::HELD_BACK.contains(&id.as_str()));
        known
    }

    /// Runs the input loop, which also carries the panel. Raw input is
    /// read-only: unlike a mouse hook it cannot delay the pointer, and Windows
    /// never silently disconnects it.
    pub fn run<'s>(&'s self) {
        let sink = unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(sink_procedure),
                hInstance: GetModuleHandleW(None).expect("own module").into(),
                lpszClassName: w!("GlanceSink"),
                ..Default::default()
            };
            RegisterClassW(&class);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("GlanceSink"),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .expect("message window");
        // Told here as nothing shown can be seen, and as it can again (see `unseen`).
        crate::unseen::listen(sink);
        // The mouse heard here only while there is no sensors' process to watch the edges (see `push`).
        let mut own_input = !crate::source::linked() && hear_mouse(sink);
        // In the process's multithreaded apartment (see lib.rs).
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // Ahead of the work at normal priority on the machine (a training, a video turned over on every core): the
        // panel and the widgets are drawn here, and behind such work drew a frame in tens of milliseconds what they
        // draw in a few, as they move. (Its windows never take the focus, which would have raised it so.)
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
            if let Err(error) = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) {
                crate::journal::note(format!("the panel's thread kept its priority ({error})"));
            }
        }
        // The panels, each up at an edge or hidden to serve the next (see the top): the first made at once.
        let mut panels: Vec<Panel<'s>> = vec![Panel::new(self).expect("panel window")];
        // The edge a panel was last opened at, by where along it (on its screen): what the shortcut and the tray open
        // again (see `hand_target`).
        let mut last_place: Option<(POINT, Edge)> = None;
        // The panel a menu up was opened on, where it was opened on one.
        let mut menu_of: Option<MenuOn> = None;
        // Made when first wanted; with no graphics device just then, tried
        // again at the next sample.
        let mut overlay: Option<Overlay> = None;
        let mut widgets = crate::widget::Widgets::default();
        // The notice at the edge for nearby transfer (see `ui::peek`).
        let mut peek = crate::ui::peek::Peek::default();
        let draw_overlay = |overlay: &mut Option<Overlay>, panels: &[Panel]| {
            // (Seen by no one: drawn as it is seen again, see `SEEN_CHANGED`.)
            if crate::unseen::unseen() {
                return;
            }
            let playing = self.playing();
            let wanted = self.overlay_wanted();
            if overlay.is_none() && wanted {
                *overlay = Overlay::new().ok();
            }
            let Some(overlay) = overlay else { return };
            let settings = self.config.lock().unwrap().overlay.clone();
            let history = self.history.samples();
            let beneath = panels.iter().find(|panel| panel.is_shown()).map(|panel| panel.window.hwnd);
            overlay.show(&history, &settings, panels[0].lang, panels[0].prefs.theme, playing, wanted, beneath);
        };
        self.sink.store(sink.0 as isize, Ordering::Release);
        // (A link made or lost as this thread began had no one to tell yet.)
        own_input = hear_as_linked(sink, own_input);

        // Once the panel has been up, the pointer has to leave the edge before
        // it can open the panel again: pushing on after it closed is the same
        // gesture, not a new one.
        let mut pusher = crate::push::Pusher::default();
        let mut ticking = false;
        // Escape closes the open panel: taken from every program while the
        // panel is open and not pinned (it has no keyboard focus of its own),
        // and given back as it closes or is pinned.
        let mut escape = false;
        // Ctrl+V taken (see `PASTE_HOTKEY`).
        let mut paste = false;
        // Ctrl+A taken (see `CHOOSE_ALL_HOTKEY`).
        let mut choose_all = false;
        // The preview's shortcut taken, as it was (see `PREVIEW_HOTKEY`), and the look's keys (see `LOOK_KEYS`); what a
        // look up from here shows, and from what, as that was last drawn.
        let mut preview: Option<crate::settings::Shortcut> = None;
        let mut look_keys = false;
        let mut look_back = false;
        let mut look_play = false;
        let mut look_shown: Option<(isize, u64)> = None;
        let mut sound_shown: Option<isize> = None;
        // A rest on the seam between two screens: since when, and where;
        // and, as on the edge, armed once the pointer has left it.
        let mut seam_rest: Option<(Instant, POINT)> = None;
        let mut seam_armed = true;
        // The screen the pointer was last on, and the one it last came
        // across from (see `Approach`).
        let mut approach = Approach::default();
        unsafe { SetTimer(Some(sink), WATCH_TIMER, WATCH_MS, None) };
        // What a frame in motion waits on: the screen's next refresh, or a
        // message, whichever comes first.
        // High resolution from Windows 10 1803 on; before, an ordinary one.
        let refresh = unsafe {
            CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
                .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))
        }
        .expect("frame timer");
        let left_out = self.config.lock().unwrap().panel_at;
        if let Some(at) = left_out {
            // A widget among the others as they are restored (and saved with
            // them); the panel's place forgotten.
            let layout = arrange::Choice { form: Form::Lanes { detail: Detail::Full, columns: 2 }, scale: 1.0, extra: (0.0, 0.0) }.kept();
            // Its corner, as near as can be told from its middle.
            let corner = (at.screen.0 - 356, at.screen.1 - 270);
            widgets.adopt(crate::settings::WidgetAt { at: corner, layout, pinned: at.locked, click_through: false, game_only: false, on_desktop: false, stuck: None, corner: None, size: None, parts: None, beside: false, before: None, pc: None });
            std::thread::spawn(|| crate::app().change(|settings| settings.panel_at = None));
        }
        let mut restore = false;
        // How many times a widget had come to the top, as last seen (see `window::on_top`).
        let mut widgets_on_top = crate::ui::window::on_top();
        // How a thing on a station's lane was held, as the panels and widgets were last told to draw it.
        let mut tiles_drawn = crate::ui::view::tile_changes();
        // Pinned open at their edges as Glance last ran: opened so again once
        // there are readings to show.
        let mut pinned_at = self.config.lock().unwrap().panels_pinned.clone();
        // A menu up, and what it is for: run by this loop, as every other window of this thread is (see `menu::Menu`).
        let mut menu: Option<(crate::ui::menu::Menu, MenuFor)> = None;
        let mut closing_press = ClosingPress::default();
        // The windows in front the panel and the widgets give way to: the settings, the page beside, the search.
        let mut in_front: (Option<HWND>, Option<HWND>, Option<HWND>) = (None, None, None);
        let mut msg = MSG::default();
        // In motion: when the next frame is due, with the screen's. Messages
        // that come before are taken as they come, not each followed by a
        // frame of its own.
        let mut frame_at: Option<Instant> = None;
        loop {
            // The panel, while it is up, and the settings window, while it is
            // open, are drawn whenever they are due, between the messages
            // that arrived since; with neither, the loop sleeps until a
            // message comes.
            let got = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool();
            // What notes written in where they are took (the messages sent to their windows as this looked, or handed
            // on before it), seen to.
            for hwnd in crate::ui::keys::took() {
                crate::ui::rename::written(hwnd);
                crate::ui::calendar::edit::written(hwnd);
                widgets.written(hwnd);
                for panel in panels.iter_mut().filter(|panel| panel.window.hwnd == hwnd) {
                    panel.next_frame = Instant::now();
                }
            }
            // A note's writing menu asked for on its words (see `Widgets::take_writing_menu_asked`).
            if widgets.writing_menu_was_asked() {
                self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                menu = widgets.take_writing_menu_asked(panels[0].lang, panels.iter().any(Panel::is_shown)).map(|(open, name, choices)| (open, MenuFor::Note(name, choices)));
                keep_menu_above(&menu, &mut overlay);
            }
            // The menu of a file the look shows, asked for on it (see `look_menu`): over the look, the panel it is up from
            // staying.
            let look_menu = self.look_menu_asked.lock().unwrap().take();
            if let Some((given, at, look)) = look_menu {
                self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                menu = crate::station::given_menu(&given, at, true, look).map(|(open, choices)| (open, MenuFor::Given(given, choices)));
                keep_menu_above(&menu, &mut overlay);
            }
            // A file dragged off the look (see `carry_from_look`): carried on the device of the screen it is lifted on.
            let look_lifted = self.look_lifted.lock().unwrap().take();
            if let Some(lift) = look_lifted {
                if let Ok(gfx) = crate::ui::gfx::for_area(lift.over()) {
                    crate::carry::begin(&gfx, lift.lifted());
                }
            }
            if !got {
                let now = Instant::now();
                // The workbench asked for from a notification, once there is something to show in it: lit from now.
                let asked = if self.history.latest().is_some() { self.todo_asked.lock().unwrap().take() } else { None };
                if let Some(key) = asked {
                    crate::ui::todo::light(key);
                    self.open_workbench(&mut panels, &mut last_place, None, now);
                }
                // The same of the calendar, on the day asked.
                let asked = if self.history.latest().is_some() { self.calendar_asked.lock().unwrap().take() } else { None };
                if let Some(day) = asked {
                    view::calendar::choose(day);
                    self.open_workbench(&mut panels, &mut last_place, None, now);
                }
                // The station asked for from the settings: the workbench over them, as one pressed is (in use), on the
                // station's page.
                if self.history.latest().is_some() && self.station_asked.swap(false, Ordering::AcqRel) {
                    if let Some(at) = self.open_workbench(&mut panels, &mut last_place, None, now) {
                        let panel = &mut panels[at];
                        panel.forward = true;
                        panel.tab = view::Tab::Shelf(Default::default()).again(panel.tab);
                        crate::station::select::turned(panel.window.hwnd.0 as isize, panel.tab);
                        panel.next_frame = now;
                    }
                }
                if frame_at.is_some_and(|at| now < at) {
                    // The refresh timer is set for it.
                    unsafe { MsgWaitForMultipleObjects(Some(&[refresh]), false, INFINITE, QS_ALLINPUT) };
                    continue;
                }
                frame_at = None;
                // A menu left for another window come to the front, or for the panel come since it opened (by its
                // shortcut, an edge).
                if menu.as_ref().is_some_and(|(open, _)| open.left() || (panels.iter().any(Panel::is_shown) && !open.over_the_panel())) {
                    self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                }
                // The picker of a to-do's time left as well.
                if crate::ui::pick::left() {
                    end_pick(false, &mut panels, &mut widgets);
                }
                // The card held beside a panel or a widget as well (see `hover_card::hold`).
                if crate::ui::hover_card::left() {
                    crate::ui::hover_card::let_go(false);
                }
                // An event's card as well.
                if crate::ui::calendar::edit::left() {
                    crate::ui::calendar::edit::close(false);
                    rename_closed(&mut panels, &mut widgets);
                }
                // The panels under what is in front of them: the search (a menu of theirs up meanwhile over it, as it is
                // over everything); a menu up; the settings, but for one pressed
                // since they came in front (in use). Not under the page beside: over it, always (its window's room for
                // its shadow lay over the panel's edge, taking presses meant for the panel's buttons there; placed again
                // above all as they are drawn, a panel came over it and went under it by turns).
                let menu_up = menu.as_ref().map(|(open, _)| open.hwnd()).or_else(crate::ui::menu::going_window).or_else(crate::ui::plate::going_window).or_else(crate::ui::rename::going_window);
                for panel in panels.iter_mut() {
                    let give_way = in_front.2.or(menu_up).or(in_front.0.filter(|_| !panel.forward));
                    if panel.window.gives_way_to() != give_way {
                        panel.window.yield_to(give_way);
                    }
                }
                // The PC lit in a list of the PCs up reached already, as it may be chosen (see `pcs::warm`).
                crate::pcs::warm(
                    menu.as_ref()
                        .and_then(|(open, of)| match of {
                            MenuFor::Pcs(choices) | MenuFor::WidgetPcs(_, choices) => choices.get(open.lit()?).cloned().flatten(),
                            _ => None,
                        })
                        .as_deref(),
                );
                let mut wait: Option<Duration> = None;
                // Nothing shown seen by anyone (the session locked, the displays off): no panel nor widget drawn, till
                // they are seen again (see `SEEN_CHANGED`).
                let unseen = crate::unseen::unseen();
                for (at, panel) in panels.iter_mut().enumerate() {
                    // A capture of the desktop behind the panel come back, up or
                    // not (see `collect_behind`).
                    if !unseen {
                        panel.collect_behind(now);
                    }
                    panel.menu_up = menu.is_some() && menu_of == Some(MenuOn::Panel(at));
                    panel.pcs_up = menu.as_ref().filter(|(_, of)| matches!(of, MenuFor::Pcs(_)) && menu_of == Some(MenuOn::Panel(at))).map(|(open, _)| open.sheet_on_screen());
                    if panel.is_shown() && !unseen {
                        panel.tick(now);
                        if panel.is_shown() {
                            // The pointer is followed at least this often.
                            let due = panel.next_frame.saturating_duration_since(now).min(Duration::from_millis(TICK_MS as u64));
                            wait = Some(wait.map_or(due, |wait| wait.min(due)));
                        }
                    }
                }
                if !panels.iter().any(Panel::is_shown) {
                    self.shown.store(false, Ordering::Relaxed);
                }
                {
                    let kept = self.config.lock().unwrap().widgets.clone();
                    let seen = self.seen.lock().unwrap().clone();
                    let samples = self.history.samples();
                    let samples = &samples[..];
                    if !samples.is_empty() && !unseen {
                        let look = crate::widget::Look { prefs: &panels[0].prefs, skin: panels[0].skin, lang: panels[0].lang, live: panels[0].live };
                        if let Some(due) = widgets.tick(now, &look, &kept, samples, &seen, self) {
                            wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                        }
                    }
                    // The list of the PCs asked for by the pointer resting on the name of the one shown, on a panel or a
                    // widget, or to go as it left (see `follow_pc_name`).
                    for at in 0..panels.len() {
                        match panels[at].pcs_hover.take() {
                            Some(true) => {
                                self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                                menu = panels[at].pcs_menu(true);
                                menu_of = menu.is_some().then_some(MenuOn::Panel(at));
                                keep_menu_above(&menu, &mut overlay);
                            }
                            Some(false) if menu_of == Some(MenuOn::Panel(at)) && matches!(menu, Some((_, MenuFor::Pcs(_)))) => {
                                self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                            }
                            _ => {}
                        }
                    }
                    match widgets.take_pcs_hover() {
                        Some((_, true)) => {
                            if let Some((open, hwnd, choices)) = widgets.take_pcs_menu(panels[0].lang, panels.iter().any(Panel::is_shown), true) {
                                self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                                menu = Some((open, MenuFor::WidgetPcs(hwnd, choices)));
                                menu_of = Some(MenuOn::Widget(hwnd));
                                keep_menu_above(&menu, &mut overlay);
                            }
                        }
                        Some((hwnd, false)) if matches!(&menu, Some((_, MenuFor::WidgetPcs(of, _))) if *of == hwnd) => {
                            self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                        }
                        _ => {}
                    }
                    widgets.set_pcs_up(match &menu {
                        Some((open, MenuFor::WidgetPcs(hwnd, _))) => Some((*hwnd, open.sheet_on_screen())),
                        _ => None,
                    });
                    // A note pressed on a panel to be pulled off it, notes carried off: drawn so on the panels at once.
                    let pressed = panels.iter().find_map(|panel| panel.note_press.as_ref()).map(|(name, ..)| crate::notes::number_of(name));
                    if crate::ui::view::press_note(pressed) | crate::ui::view::carry_notes(widgets.carried()) {
                        for panel in panels.iter_mut().filter(|panel| panel.is_shown()) {
                            panel.next_frame = now;
                        }
                        wait = Some(Duration::ZERO);
                    }
                    // A thing dragged off a station's lane, carried (see `carry`); a thing on one pressed, carried off
                    // it, put back: drawn so on the panels and widgets at once, and as it springs back to its size.
                    if let Some(due) = crate::carry::tick(now) {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                    // (The box a name is written in beside a picture: its caret blinking.)
                    if let Some(due) = crate::ui::rename::tick(now) {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                    // (The picker of a time: what moves on it.)
                    let (due, picked) = crate::ui::pick::tick(now);
                    if let Some(due) = due {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                    if picked {
                        for panel in panels.iter_mut().filter(|panel| panel.is_shown()) {
                            panel.next_frame = now;
                        }
                        widgets.draw_soon();
                    }
                    // (An event's card: the caret of the field written in blinking.)
                    if let Some(due) = crate::ui::calendar::edit::tick(now) {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                    let pressed = panels.iter().find_map(|panel| panel.shelf_press.map(|press| press.hit)).or_else(|| widgets.shelf_pressed());
                    crate::ui::view::press_tile(pressed);
                    // The devices nearby at a station's foot as something is dragged off it, and as what was let go on
                    // one is sent (see `station::send`).
                    let (strip_moved, strip_due) = crate::station::send::tick(now);
                    // The devices a menu's "发送到" lists, again as they are found (see `station::send::menu_row`).
                    if let Some((open, of)) = menu.as_mut() {
                        of.devices_again(open);
                    }
                    // (A list opened by the pointer resting on its button gone as the pointer has left it and its button,
                    // followed till then: see `Menu::pointer_left`.)
                    match menu.as_mut().and_then(|(open, _)| open.pointer_left()) {
                        Some(true) => self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay),
                        Some(false) => wait = Some(wait.map_or(Duration::from_millis(30), |wait: Duration| wait.min(Duration::from_millis(30)))),
                        None => {}
                    }
                    // (Such a list left, and a card of what the pointer rested on, going back as they came: see
                    // `menu::going_on`, `hover_card::going_on`.)
                    for due in [crate::ui::menu::going_on(), crate::ui::hover_card::going_on()].into_iter().flatten() {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                    if let Some(due) = strip_due {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                    let tiles = crate::ui::view::tile_changes();
                    if std::mem::replace(&mut tiles_drawn, tiles) != tiles || crate::ui::view::tile_landing() || strip_moved {
                        for panel in panels.iter_mut().filter(|panel| panel.is_shown()) {
                            panel.next_frame = now;
                        }
                        widgets.draw_soon();
                        wait = Some(Duration::ZERO);
                    }
                    // A widget come to the top over the open panel (giving way to the settings and back, shown, torn
                    // off): the panel over it again.
                    let on_top = crate::ui::window::on_top();
                    if on_top != widgets_on_top {
                        widgets_on_top = on_top;
                        for panel in panels.iter().filter(|panel| panel.is_shown()) {
                            panel.window.stand_again();
                        }
                    }
                    self.widget_put_away.store(widgets.any_put_away(), Ordering::Relaxed);
                    self.widget_processes.store(widgets.any_showing_processes(), Ordering::Relaxed);
                    self.set_seen(&self.widgets_seen, widgets.any_seen());
                }
                // The notice at the edge: what a device nearby asks, sends, sent, told; carried onto the station's face where a
                // panel draws it.
                {
                    let panel_up = panels.iter().any(Panel::is_shown);
                    let face = |id: u64| panels.iter().filter(|panel| panel.is_shown()).find_map(|panel| panel.face_on_screen(Hit::Shelf(id)));
                    let at_edges: Vec<(RECT, Edge, RECT)> = panels.iter().filter_map(Panel::at_edge).collect();
                    let seen = crate::ui::peek::Seen { panel_up, game: &fullscreen_game, face: &face, panels: &at_edges };
                    if let Some(due) = peek.tick(now, &seen) {
                        wait = Some(wait.map_or(due, |wait: Duration| wait.min(due)));
                    }
                }
                if !pinned_at.is_empty() && self.history.latest().is_some() {
                    for (point, edge) in std::mem::take(&mut pinned_at) {
                        let point = POINT { x: point.0, y: point.1 };
                        // On its screen, or the nearest, if it is gone; at its edge, each its own panel (one up there
                        // already, as two were kept for one edge, left as it is).
                        if let Some(contact) = monitor_at(point) {
                            let edge = panels[0].pinned_edge(point, contact, edge);
                            if panels.iter().any(|panel| panel.at(contact.monitor, edge)) {
                                continue;
                            }
                            let at = panel_for(&mut panels, self, contact.monitor, edge);
                            panels[at].open(point, contact, edge, None, false, now);
                            panels[at].pinned = panels[at].is_open();
                            last_place = Some((point, edge));
                        }
                    }
                }
                for panel in panels.iter_mut() {
                    // Torn off, the widget now on the screen in its place (it may
                    // wait on the desktop behind it first): the panel goes.
                    if panel.torn && widgets.torn_shown() {
                        panel.torn = false;
                        panel.dismiss();
                    } else if panel.torn && !widgets.torn_waiting() {
                        // The widget gone before it showed: the panel is itself again.
                        panel.torn = false;
                        panel.exclude();
                    }
                }
                match wait {
                    // In motion: the next frame comes with the screen's, and
                    // the wait for it never outlasts one (DwmFlush, which
                    // waits for the desktop to be composed again, waits as
                    // long as nothing on screen changes), nor holds back a
                    // message.
                    Some(wait) if wait.is_zero() => unsafe {
                        // From now, the frame drawn: the deadline and the
                        // timer for the same moment.
                        let until = crate::ui::motion::until_refresh();
                        frame_at = Some(Instant::now() + until);
                        let due = -((until.as_nanos() / 100) as i64).max(1);
                        let _ = SetWaitableTimer(refresh, &due, 0, None, None, false);
                        MsgWaitForMultipleObjects(Some(&[refresh]), false, INFINITE, QS_ALLINPUT);
                    },
                    // (On the same timer, which ends when it says: a wait of so many milliseconds ends at the system
                    // clock's next step, up to 15 ms late, and what moves on a plate or a menu, waited for so a frame
                    // at a time, missed every other one.)
                    Some(wait) => unsafe {
                        let due = -((wait.as_nanos() / 100) as i64).max(1);
                        let _ = SetWaitableTimer(refresh, &due, 0, None, None, false);
                        MsgWaitForMultipleObjects(Some(&[refresh]), false, INFINITE, QS_ALLINPUT);
                    },
                    None => unsafe {
                        let _ = WaitMessage();
                    },
                }
                continue;
            }
            if msg.message == WM_QUIT {
                if let Some((open, _)) = menu.take() {
                    open.close();
                }
                return;
            }
            // A note written in where it is: its keys, the characters they make, the input method's, its timers, its
            // (see `ui::keys`).
            if crate::ui::keys::queued(&msg) {
                for hwnd in crate::ui::keys::took() {
                    crate::ui::rename::written(hwnd);
                    crate::ui::calendar::edit::written(hwnd);
                    widgets.written(hwnd);
                    for panel in panels.iter_mut().filter(|panel| panel.window.hwnd == hwnd) {
                        panel.next_frame = Instant::now();
                    }
                }
                continue;
            }
            // A press on the panel, or while its menu is up (which takes every press: one away from it only closes
            // it): one of its own, not one elsewhere (see `Panel::track`).
            // The panel whose window the message is for, where it is one's.
            let owner = panels.iter().position(|panel| panel.window.hwnd == msg.hwnd);
            // A card held beside a panel or a widget (see `hover_card::hold`): let go by a press on any other window of
            // this thread, which takes no front as it is pressed.
            if matches!(msg.message, windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN | windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONDOWN | windows::Win32::UI::WindowsAndMessaging::WM_MBUTTONDOWN) {
                crate::ui::hover_card::pressed(msg.hwnd);
            }
            if matches!(msg.message, windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN | windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONDOWN | windows::Win32::UI::WindowsAndMessaging::WM_MBUTTONDOWN)
                && (owner.is_some() || menu.as_ref().is_some_and(|(open, _)| open.owns(msg.hwnd)) || crate::ui::pick::owns(msg.hwnd) || crate::ui::rename::owns(msg.hwnd) || crate::ui::calendar::edit::owns(msg.hwnd))
            {
                OURS.fetch_add(1, Ordering::Relaxed);
            }
            if closing_press.takes(msg.message) {
                continue;
            }
            // The picker of a to-do's time, as a menu: its own messages, a shortcut leaving it (Esc only that, putting it
            // away as its own Esc would).
            if crate::ui::pick::is_up() {
                use crate::ui::pick::{self, Handled as Picked};
                let esc = msg.hwnd.is_invalid() && msg.message == WM_HOTKEY && msg.wParam.0 == ESCAPE_HOTKEY as usize;
                let handled = if pick::owns(msg.hwnd) {
                    pick::handle(&msg)
                } else if matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) {
                    // (Esc: what it was first put back, as its own Esc puts it back.)
                    if esc {
                        pick::revert();
                    }
                    Picked::Done { asked: esc }
                } else {
                    Picked::Not
                };
                match handled {
                    Picked::Done { asked } => {
                        // A press on another of the form's chips, or its other kind, where the plate up was opened from
                        // the form: that one's, as it would be with none up, the press given to it. Else the press is
                        // the plate's alone (on the chip it was opened from, it only closes).
                        let other = (msg.message == WM_LBUTTONDOWN).then(pick::form_of).flatten().filter(|(owner, repeating)| {
                            use view::calendar::CalendarHit as Chip;
                            let hit = if widgets.owns(*owner) { widgets.hit_at_screen(*owner, msg.pt) } else { panels.iter().find(|panel| panel.window.hwnd == *owner).and_then(|panel| panel.hit_at_screen(msg.pt)) };
                            match hit {
                                Some(Hit::Calendar(Chip::When)) => *repeating,
                                Some(Hit::Calendar(Chip::Repeat)) => !*repeating,
                                Some(Hit::Calendar(Chip::Kind(_) | Chip::Calendars)) => true,
                                _ => false,
                            }
                        });
                        if other.is_none() {
                            closing_press.closed_by(msg.message);
                        }
                        end_pick(asked, &mut panels, &mut widgets);
                        if let Some((owner, _)) = other {
                            let mut client = msg.pt;
                            let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(owner, &mut client) };
                            // (Counted as the panel's own once, as it came to the plate: not again as it comes there.)
                            OURS.fetch_sub(1, Ordering::Relaxed);
                            let _ = unsafe { PostMessageW(Some(owner), WM_LBUTTONDOWN, msg.wParam, LPARAM(point_param(client.x, client.y))) };
                        }
                        if !matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) || esc {
                            continue;
                        }
                    }
                    Picked::Chosen => {
                        for panel in panels.iter_mut().filter(|panel| panel.is_shown()) {
                            panel.next_frame = Instant::now();
                        }
                        widgets.draw_soon();
                        continue;
                    }
                    Picked::Taken => continue,
                    Picked::Not => {}
                }
            }
            // The card held (see `hover_card::hold`): Esc lets it go, giving the front back.
            if crate::ui::hover_card::owns(msg.hwnd) && msg.message == windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN && msg.wParam.0 == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 as usize {
                crate::ui::hover_card::let_go(true);
                continue;
            }
            // An event's card, as the picker: its own messages (its field's keys given back told as `keys::LEFT`), a
            // shortcut leaving it.
            if crate::ui::calendar::edit::is_up() {
                use crate::ui::calendar::edit::{self, Handled as Edited};
                let esc = msg.hwnd.is_invalid() && msg.message == WM_HOTKEY && msg.wParam.0 == ESCAPE_HOTKEY as usize;
                let card = edit::shown();
                let handled = if edit::owns(msg.hwnd) && msg.message == crate::ui::keys::LEFT {
                    if edit::keys_left(msg.wParam) { Edited::Changed } else { Edited::Taken }
                } else if edit::owns(msg.hwnd) {
                    edit::handle(&msg)
                } else if matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) {
                    edit::close(esc);
                    Edited::Done { asked: esc }
                } else {
                    Edited::Not
                };
                match handled {
                    Edited::Done { .. } => {
                        // A press on another event where it was opened from (or on another's join button, or the one that puts
                        // back what was just done, there for five seconds): that one's,
                        // as it would be with no card up (its card opened in this one's place), the press given to it.
                        // Else the press is the card's alone (on its own event's row, pressed again, it only closes).
                        // (Whether on a button.)
                        let other = (msg.message == WM_LBUTTONDOWN).then_some(card).flatten().and_then(|(owner, key)| {
                            let hit = if widgets.owns(owner) { widgets.hit_at_screen(owner, msg.pt) } else { panels.iter().find(|panel| panel.window.hwnd == owner).and_then(|panel| panel.hit_at_screen(msg.pt)) };
                            match hit {
                                Some(Hit::Calendar(view::calendar::CalendarHit::Event(other))) if other != key => Some((owner, false)),
                                Some(Hit::Calendar(view::calendar::CalendarHit::Join(_) | view::calendar::CalendarHit::Undo)) => Some((owner, true)),
                                _ => None,
                            }
                        });
                        match other {
                            Some((owner, join)) => {
                                let mut client = msg.pt;
                                let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(owner, &mut client) };
                                // (Counted as the panel's own once, as it came to the card: not again as it comes there.)
                                OURS.fetch_sub(1, Ordering::Relaxed);
                                let at = LPARAM(point_param(client.x, client.y));
                                let _ = unsafe { PostMessageW(Some(owner), WM_LBUTTONDOWN, msg.wParam, at) };
                                // (An event's row: its button's coming up too, given there now, let go quickly, that came
                                // to the card as it closed. That which comes after goes to the card it opens, which takes
                                // the mouse. A join button: its button comes up there itself, the meeting joined as it
                                // does, once.)
                                if !join {
                                    let _ = unsafe { PostMessageW(Some(owner), WM_LBUTTONUP, WPARAM(0), at) };
                                }
                            }
                            None => closing_press.closed_by(msg.message),
                        }
                        rename_closed(&mut panels, &mut widgets);
                        if !matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) || esc {
                            continue;
                        }
                    }
                    Edited::Changed => {
                        for panel in panels.iter_mut().filter(|panel| panel.is_shown()) {
                            panel.next_frame = Instant::now();
                        }
                        widgets.draw_soon();
                        continue;
                    }
                    Edited::Taken => continue,
                    Edited::Not => {}
                }
            }
            // The box a thing kept at hand is renamed in, as the picker: the pointer's messages its own, its keys' end
            // (Enter keeps what is written, Esc or another window in front leaves it), a shortcut leaving it.
            if crate::ui::rename::is_up() {
                use crate::ui::rename::{self, Handled as Renamed};
                // (What was written in it, tried, answered: put away where it was done.)
                if rename::owns(msg.hwnd) && msg.message == crate::ui::naming::ANSWERED {
                    if rename::answered() {
                        rename_closed(&mut panels, &mut widgets);
                    }
                    continue;
                }
                let left = if rename::owns(msg.hwnd) && msg.message == crate::ui::keys::LEFT {
                    Some(rename::escaped(msg.wParam))
                } else if rename::owns(msg.hwnd) {
                    match rename::handle(&msg) {
                        Renamed::Left => Some(false),
                        Renamed::Taken => continue,
                        Renamed::Not => None,
                    }
                } else if matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) {
                    Some(false)
                } else {
                    None
                };
                if let Some(escaped) = left {
                    closing_press.closed_by(msg.message);
                    if rename::left(escaped) {
                        rename_closed(&mut panels, &mut widgets);
                    }
                    if !matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) || (msg.hwnd.is_invalid() && msg.wParam.0 == ESCAPE_HOTKEY as usize) {
                        continue;
                    }
                }
            }
            // A menu's own messages; a shortcut leaves it (Esc, the panel's while it is open, is the menu's own: the
            // panel stays), the rest are taken up as ever. (The panel's own shortcut comes as `TOGGLE`.)
            if let Some((open, _)) = menu.as_mut() {
                use crate::ui::menu::Handled;
                let handled = if open.owns(msg.hwnd) {
                    open.handle(&msg)
                } else if matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY) {
                    Handled::Done(None)
                } else {
                    Handled::Not
                };
                match handled {
                    Handled::Done(choice) => {
                        closing_press.closed_by(msg.message);
                        self.end_menu(&mut menu, choice, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                        // (A shortcut, the panel's too, does what it is for as well; Esc only leaves the menu.)
                        let shortcut = matches!(msg.message, WM_HOTKEY | TOGGLE | OPEN_FROM_TRAY);
                        if !shortcut || (msg.hwnd.is_invalid() && msg.wParam.0 == ESCAPE_HOTKEY as usize) {
                            continue;
                        }
                    }
                    Handled::Taken => continue,
                    Handled::Not => {}
                }
            }
            let now = Instant::now();
            let over_fullscreen = self.config.lock().unwrap().over_fullscreen;
            // How the edges of a screen open the panel.
            let lit = |monitor: RECT| {
                let config = self.config.lock().unwrap();
                crate::screens::lit(&config.edges.places, monitor)
            };
            let (fullscreen_hotkey, fullscreen_edge) = match over_fullscreen {
                OverFullscreen::Never => (false, false),
                OverFullscreen::Shortcut => (true, false),
                OverFullscreen::Both => (true, true),
            };
            // Over a fullscreen game (one in exclusive fullscreen the panel
            // sends to the background; a push into the edge may be an
            // accident in either) it opens only as the settings allow: by
            // the edge of a screen, as the game holds that one (see
            // `edge_held`).
            let may_open = |allowed: bool| allowed || !fullscreen_game();
            // A push into the edge, seen here or by the sensors' process: the
            // panel opens, unless over a game the settings keep it from (and
            // then not again till the pointer has left the edge).
            // (That edge's panel: the one up there already, which stays as it is, else one opened there.)
            let open_pushed = |(cursor, contact, edge): crate::push::Pushed, panels: &mut Vec<Panel<'s>>, last_place: &mut Option<(POINT, Edge)>| {
                if (fullscreen_edge || !edge_held(contact.monitor)) && self.opens_at(contact.monitor, edge) {
                    let at = panel_for(panels, self, contact.monitor, edge);
                    if !panels[at].is_open() {
                        panels[at].open(cursor, contact, edge, None, true, now);
                        *last_place = Some((cursor, edge));
                    }
                }
            };
            // The pointer resting on the seam, where that edge's panel opens.
            let mut on_seam = |cursor: POINT, panels: &mut Vec<Panel<'s>>, last_place: &mut Option<(POINT, Edge)>| {
                let here = monitor_at(cursor);
                approach.moved(cursor, here.map(|contact| (contact.monitor, contact.scale)), now);
                let here = here.map(|contact| contact.monitor);
                let came_from = approach.came_from(now);
                // On a seam that is an edge that opens the panel, of the
                // screen it came from before the one it is on (it was
                // making for that screen's edge and went past it), before
                // the others.
                // (No seam is looked for along an edge that opens the panel
                // on no screen: this is asked at every move of the mouse.)
                let sought = {
                    let config = self.config.lock().unwrap();
                    EDGES.map(|edge| config.edges.places.anywhere(edge))
                };
                let found = EDGES
                    .into_iter()
                    .zip(sought)
                    .filter_map(|(edge, sought)| sought.then_some(edge))
                    .filter_map(|edge| seam_contact(cursor, edge, came_from).filter(|contact| lit(contact.monitor).has(edge)).map(|contact| (contact, edge)))
                    .min_by_key(|(contact, _)| (Some(contact.monitor) != came_from, Some(contact.monitor) != here));
                let Some((contact, edge)) = found else {
                    seam_rest = None;
                    seam_armed = true;
                    return;
                };
                // (Its panel up already: it stays as it is.)
                if !seam_armed || panels.iter().any(|panel| panel.at(contact.monitor, edge)) {
                    return;
                }
                let still = (SEAM_STILL * contact.scale).round() as i32;
                let since = match seam_rest {
                    Some((since, at)) if (at.x - cursor.x).abs() <= still && (at.y - cursor.y).abs() <= still => since,
                    _ => seam_rest.insert((now, cursor)).0,
                };
                if now.duration_since(since) >= SEAM_DWELL {
                    seam_rest = None;
                    if (fullscreen_edge || !edge_held(contact.monitor)) && self.opens_at(contact.monitor, edge) {
                        let at = panel_for(panels, self, contact.monitor, edge);
                        panels[at].open(cursor, contact, edge, None, true, now);
                        *last_place = Some((cursor, edge));
                    }
                    seam_armed = false;
                }
            };
            // The notice at the edge: the pointer over it, a press on it, the keys (a PIN written in it); pressed where
            // it tells what comes or came, the panel opened where it stands (where the panel is kept moved away from its
            // edge, there).
            if peek.owns(msg.hwnd) {
                match msg.message {
                    WM_KEYDOWN | windows::Win32::UI::WindowsAndMessaging::WM_CHAR => {
                        // (Its characters, as the keyboard's layout makes them of the keys.)
                        if msg.message == WM_KEYDOWN {
                            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg) };
                        }
                        peek.handle(&msg, now);
                        continue;
                    }
                    WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                        if let Some(crate::ui::peek::Act::Open { edge, at }) = peek.handle(&msg, now) {
                            self.open_workbench(&mut panels, &mut last_place, Some((at, edge)), now);
                        }
                        continue;
                    }
                    crate::ui::window::SCREENS_CHANGED => {
                        peek.screens_changed();
                        continue;
                    }
                    _ => {}
                }
            }
            // Words written on a panel or a widget: the pointer's in them as in every box.
            if matches!(msg.message, WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST) {
                let theirs = match owner {
                    Some(at) => panels[at].hand_on_words(msg.message, lparam_point(msg.lParam)),
                    None => widgets.hand_on_words(msg.hwnd, msg.message, lparam_point(msg.lParam)),
                };
                if theirs {
                    continue;
                }
            }
            // A button of a panel pressed, as the pointer holds it (drawn smaller), or let go (springing back): whatever
            // the press or the letting go then does.
            if let Some(at) = owner {
                match msg.message {
                    WM_LBUTTONDOWN => panels[at].hold_down(lparam_point(msg.lParam), now),
                    WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST => panels[at].let_up(now),
                    _ => {}
                }
            } else if widgets.owns(msg.hwnd) {
                match msg.message {
                    WM_LBUTTONDOWN => widgets.hold_down(msg.hwnd, lparam_point(msg.lParam)),
                    WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST => widgets.let_up(msg.hwnd),
                    _ => {}
                }
            }
            match msg.message {
                // The shortcut and the tray: the panel of the edge last opened (see `hand_target`), opened, or (the
                // shortcut) closed where it is up.
                OPEN_FROM_TRAY | TOGGLE => {
                    crate::perf::mark(|| "panel asked".into());
                    let at = self.hand_target(&mut panels, last_place);
                    if panels[at].is_open() {
                        if msg.message == TOGGLE {
                            panels[at].begin_close(now);
                        }
                    } else if msg.message == OPEN_FROM_TRAY || may_open(fullscreen_hotkey) {
                        self.open_by_hand(&mut panels[at], last_place, now);
                        last_place = panels[at].place().or(last_place);
                    }
                }
                // The to-dos, from a notification of one, or the station, from the settings: opened as the messages
                // are taken (see `open_todo`, `open_station`).
                OPEN_TODO => {}
                // A panel that stays (pinned, or moved away from the edge)
                // stays, the settings window coming up or not.
                DISMISS => {
                    for panel in panels.iter_mut().filter(|panel| !panel.stays()) {
                        panel.dismiss();
                    }
                }
                WM_HOTKEY if msg.hwnd.is_invalid() && msg.wParam.0 == PASTE_HOTKEY as usize => crate::station::run::ask(crate::station::run::Ask::Paste),
                // The preview's shortcut: the look up from here gone back into its tile, else what is under the pointer
                // looked at larger.
                WM_HOTKEY if msg.hwnd.is_invalid() && msg.wParam.0 == PREVIEW_HOTKEY as usize => {
                    if looking_here(&panels, &widgets) {
                        crate::ui::look::key(crate::ui::look::Key::Close);
                    } else if let Some((window, hit)) = looked_under(&panels, &widgets) {
                        look_at(&panels, &widgets, window, hit, true);
                    }
                }
                WM_HOTKEY if msg.hwnd.is_invalid() && LOOK_KEYS.iter().any(|(id, ..)| msg.wParam.0 == *id as usize) => {
                    if let Some((_, key, ..)) = LOOK_KEYS.iter().find(|(id, ..)| msg.wParam.0 == *id as usize) {
                        crate::ui::look::key(*key);
                    }
                }
                WM_HOTKEY if msg.hwnd.is_invalid() && msg.wParam.0 == LOOK_BACK_HOTKEY as usize => crate::ui::look::key(crate::ui::look::Key::Back),
                // Ctrl+A: all of the list under the pointer chosen.
                WM_HOTKEY if msg.hwnd.is_invalid() && msg.wParam.0 == CHOOSE_ALL_HOTKEY as usize => {
                    if let Some((window, hit, shown, whole)) = list_under(&panels, &widgets) {
                        crate::station::select::all(window.0 as isize, hit, shown, whole);
                    }
                }
                WM_HOTKEY if msg.hwnd.is_invalid() && msg.wParam.0 == LOOK_PLAY_HOTKEY as usize => crate::ui::look::key(crate::ui::look::Key::Toggle),
                // Esc: the music full screen left, over all else (and nothing more); a thing kept at hand dragged put
                // back where it was (and nothing more); else the panels that go, gone.
                // (A look up from here: back into its tile, and nothing more.)
                WM_HOTKEY if msg.hwnd.is_invalid() && msg.wParam.0 == ESCAPE_HOTKEY as usize => {
                    // (A card held: let go, the front given back, and nothing more.)
                    if crate::ui::hover_card::held().is_some() {
                        crate::ui::hover_card::let_go(true);
                    } else if looking_here(&panels, &widgets) {
                        crate::ui::look::key(crate::ui::look::Key::Close);
                    } else if panels.iter().any(|panel| crate::ui::todo::writing(panel.window.hwnd) || crate::ui::naming::holds(panel.window.hwnd)) {
                        // A to-do or a name being written on it: the keys given back, and nothing more.
                        for panel in panels.iter_mut() {
                            panel.stop_todo(true);
                            panel.stop_naming(true);
                        }
                    } else if widgets.full().is_some() {
                        widgets.leave_full();
                    } else if panels.iter().any(Panel::dragging_app) {
                        for panel in panels.iter_mut().filter(|panel| panel.dragging_app()) {
                            panel.apps.cancel();
                            panel.next_frame = now;
                            crate::ui::window::let_go_of_capture(panel.window.hwnd);
                        }
                    } else if widgets.dragging_app() {
                        widgets.cancel_apps();
                    } else if crate::station::select::window().is_some() {
                        // Things chosen together: nothing chosen, and nothing more.
                        crate::station::select::change(crate::station::select::Chosen::clear);
                    } else {
                        for panel in panels.iter_mut().filter(|panel| panel.is_open() && !panel.stays()) {
                            panel.begin_close(now);
                        }
                    }
                }
                // Placed, zoomed and backed for screens that are no longer
                // so: taken down, and opened afresh.
                // The panels' own (the overlay's follows its game's screen); what is shared seen to once, as the first
                // panel's window is told.
                crate::ui::window::SCREENS_CHANGED if owner.is_some() => {
                    let at = owner.unwrap();
                    if at == 0 {
                        crate::screens::changed();
                        // (What is hidden on a card no screen needs any longer let go of, so that none keeps it awake:
                        // the overlay and the tip made again as they are next shown, the widgets' and the panels' on
                        // their screens' devices, the beside page's thread told.)
                        if msg.wParam.0 == 0 {
                            if overlay.as_ref().is_some_and(Overlay::hidden_on_a_card_not_needed) {
                                overlay = None;
                            }
                            crate::ui::tip::screens_changed();
                            crate::ui::hover_card::screens_changed();
                            crate::ui::beside::screens_changed();
                        }
                        widgets.screens_changed();
                    }
                    if let Some(again) = panels[at].screens_changed(msg.wParam.0 as u32, now) {
                        again.open(&mut panels, at, now);
                    }
                }
                crate::ui::window::SCREENS_CHANGED if widgets.owns(msg.hwnd) || widgets.full_owns(msg.hwnd) => widgets.screens_changed(),
                crate::widget::CAPTURED if widgets.owns(msg.hwnd) => widgets.captured(msg.hwnd),
                // Something dragged over where a page of the workbench is chosen: that page shown. Something let go on
                // one: all of it, where it is shown.
                crate::station::run::SHOW_PAGE if owner.is_some() => {
                    let panel = &mut panels[owner.unwrap()];
                    if let Some(page) = view::Tab::numbered(msg.wParam.0).filter(|page| (*page == panel.tab.page()) == (msg.lParam.0 != 0)) {
                        panel.tab = page;
                        crate::station::select::turned(panel.window.hwnd.0 as isize, page);
                        panel.next_frame = now;
                    }
                }
                crate::station::run::SHOW_PAGE if widgets.owns(msg.hwnd) => match view::Tab::numbered(msg.wParam.0) {
                    Some(page) if msg.lParam.0 != 0 => widgets.show_all(msg.hwnd, page),
                    Some(page) => widgets.show_page(msg.hwnd, page),
                    None => {}
                }
                OPEN_SETTINGS => settings_window::open(crate::ui::genie::of_told(msg.lParam.0)),
                STICK_NOTES => {
                    for (name, asked) in std::mem::take(&mut *STUCK.lock().unwrap()) {
                        match asked {
                            OnDesk::Stick(at, size) => widgets.stick_note(&name, at, size),
                            OnDesk::Unstick => widgets.unstick_note(&name),
                        }
                    }
                }
                // A note written in where it is giving back the keys (Esc, another window in front).
                crate::ui::keys::LEFT if widgets.owns(msg.hwnd) => widgets.keys_left(msg.hwnd, msg.wParam.0 == 1),
                // A to-do written on the panel giving back the keys (Esc, another window in front: the picker of its
                // time, which writes it in again as it goes).
                crate::ui::keys::LEFT if owner.is_some() => {
                    panels[owner.unwrap()].stop_todo(msg.wParam.0 == 1);
                    panels[owner.unwrap()].stop_naming(msg.wParam.0 == 1);
                }
                // What a name written in where it shows was tried as, answered (see `ui::naming`).
                crate::ui::naming::ANSWERED if owner.is_some() => panels[owner.unwrap()].naming_answered(),
                crate::ui::naming::ANSWERED if widgets.owns(msg.hwnd) => widgets.naming_answered(msg.hwnd),
                crate::ui::todo::RESUME if owner.is_some() => panels[owner.unwrap()].write_todo(crate::ui::todo::Into::Again),
                crate::ui::todo::RESUME if widgets.owns(msg.hwnd) => widgets.write_todo(msg.hwnd, crate::ui::todo::Into::Again),
                // (Alt+F4 on a note written in where it is: as Esc. Other windows of Glance's are not closed so.)
                crate::ui::window::CLOSE_ASKED if widgets.owns(msg.hwnd) => widgets.keys_left(msg.hwnd, true),
                KEEP_WRITING => {
                    widgets.keep_as_glance_goes();
                    if let Some(told) = KEPT.lock().unwrap().take() {
                        let _ = told.send(());
                    }
                }
                TRAY_MENU => {
                    let (x, y) = ((msg.lParam.0 & 0xFFFF) as u16 as i16 as i32, ((msg.lParam.0 >> 16) & 0xFFFF) as u16 as i16 as i32);
                    self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                    menu = crate::tray::open_menu(x, y, panels.iter().any(Panel::is_shown)).map(|(open, choices)| (open, MenuFor::Tray(choices)));
                    keep_menu_above(&menu, &mut overlay);
                }
                RECALL_WIDGET => {
                    widgets.recall();
                }
                LYRIC => {
                    for panel in panels.iter_mut() {
                        panel.next_frame = now;
                    }
                    widgets.draw_soon();
                }
                // The settings, or the page beside, in front or no longer: the panel gives way to the settings, the
                // widgets to the page while it is up, else to the settings.
                SETTINGS_FRONT => {
                    let front = (msg.wParam.0 != 0).then(|| HWND(msg.wParam.0 as *mut _));
                    if msg.lParam.0 == 0 {
                        in_front.0 = front;
                        for panel in panels.iter_mut() {
                            // (Come in front again: given way to again, as it was pressed before.)
                            if front.is_some() {
                                panel.forward = false;
                            }
                            panel.settings_front(front);
                        }
                    } else if msg.lParam.0 == 1 {
                        in_front.1 = front;
                        // (A page come up: the panels over it, as they stay.)
                        if front.is_some() {
                            for panel in panels.iter().filter(|panel| panel.is_shown()) {
                                panel.window.stand_again();
                            }
                        }
                    } else {
                        // (The search up: the panels under it as they are next looked at, see `give_way`.)
                        in_front.2 = front;
                    }
                    // (The search over all of them while it is up: it is gone as anything else comes in front.)
                    widgets.settings_front(in_front.2.or(in_front.1).or(in_front.0));
                }
                RESTYLE => {
                    for panel in panels.iter_mut() {
                        panel.restyle();
                    }
                    if let Some(panel) = panels.first() {
                        crate::ui::beside::follow_skin(panel.skin);
                    }
                    draw_overlay(&mut overlay, &panels);
                    // An open settings window takes what was changed elsewhere.
                    settings_window::follow_settings();
                }
                OVERLAY => {
                    // A panel pinned away from the edge when Glance last
                    // closed comes back with the first sample.
                    if restore {
                        restore = false;
                        let at = self.hand_target(&mut panels, last_place);
                        if !panels[at].is_shown() && may_open(fullscreen_hotkey) {
                            self.open_by_hand(&mut panels[at], last_place, now);
                        }
                    }
                    draw_overlay(&mut overlay, &panels);
                }
                // The pinned panel dragged by its bar.
                // (Pressed with the settings in front, it comes over them: in use, it was under them till a page it opened
                // took the front.)
                // (A look up from it, or a widget: a press on a thing on it that may be looked at shows that one, and does
                // nothing more, its button's coming up too. One elsewhere on it closes the look up from it, and is a press
                // as ever.)
                WM_LBUTTONDOWN if owner.is_some() => {
                    let panel = &panels[owner.unwrap()];
                    let window = panel.window.hwnd;
                    if looking_here(&panels, &widgets) {
                        match panel.hit_at(lparam_point(msg.lParam)).filter(|hit| hit.looks()) {
                            Some(hit) => {
                                look_at(&panels, &widgets, window, hit, false);
                                closing_press.closed_by(msg.message);
                                continue;
                            }
                            None if crate::ui::look::up_for(window) => crate::ui::look::close(),
                            None => {}
                        }
                    }
                    let panel = &mut panels[owner.unwrap()];
                    panel.forward = true;
                    panel.press(lparam_point(msg.lParam), crate::station::select::Keys::of(msg.wParam.0));
                }
                // A thing on its station, or a note, pressed: followed as the pointer moves over the panel, and wherever it
                // goes as it is followed (see `Panel::follow_press`).
                WM_MOUSEMOVE if owner.is_some_and(|at| panels[at].pressed_to_pull()) => {
                    let panel = &mut panels[owner.unwrap()];
                    if let Some(pulled) = panel.follow_press() {
                        widgets.stick_note_held(pulled);
                    }
                    panel.hover_at(lparam_point(msg.lParam));
                }
                // (After a press ended otherwise, let go over the panel: no longer followed.)
                WM_TIMER if msg.wParam.0 == crate::overlay::FOLLOW_TIMER && owner.is_some_and(|at| !panels[at].held()) => {
                    if let Some(pulled) = panels[owner.unwrap()].follow_press() {
                        widgets.stick_note_held(pulled);
                    }
                }
                crate::ui::window::CAPTURE_LOST if owner.is_some_and(|at| panels[at].note_press.is_some()) => panels[owner.unwrap()].note_press = None,
                // A thing kept at hand pressed and moved: put elsewhere among them as it is let go, over another.
                WM_MOUSEMOVE if owner.is_some_and(|at| panels[at].apps.pressed()) => {
                    let panel = &mut panels[owner.unwrap()];
                    panel.held_at(lparam_point(msg.lParam));
                    panel.hover_at(lparam_point(msg.lParam));
                }
                WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST if owner.is_some_and(|at| panels[at].apps.pressed()) => {
                    let panel = &mut panels[owner.unwrap()];
                    crate::ui::window::let_go_of_capture(panel.window.hwnd);
                    panel.held_at(lparam_point(msg.lParam));
                    let over = panel.hit_at(lparam_point(msg.lParam));
                    panel.apps.let_go(msg.message == WM_LBUTTONUP, over).act();
                    panel.next_frame = now;
                }
                // (The pointer taken from it as a thing on its station was pressed: nothing pressed.)
                crate::ui::window::CAPTURE_LOST if owner.is_some_and(|at| panels[at].shelf_press.is_some()) => panels[owner.unwrap()].shelf_press = None,
                WM_TIMER if owner.is_some_and(|at| panels[at].held()) => {
                    let panel = &mut panels[owner.unwrap()];
                    panel.dragged(now);
                    if let Some((form, scale, at, grab, size, only, pc)) = panel.tear.take() {
                        // The widget takes the desktop behind it before the
                        // panel goes: without the panel in it (it is put back
                        // in captures as it goes).
                        panel.exclude();
                        // The panel's desktop and its look, lent to the widget
                        // till it has taken its own.
                        // (Given, not shared: the panel writes no later capture into it.)
                        let lent = panel.behind.as_mut().and_then(|behind| {
                            Some(crate::widget::Lent { capture: behind.capture.without_pixels(), bitmap: behind.bitmap.take()?, tone: behind.tone })
                        });
                        // The edge it was at, unless it had been moved away.
                        let from = panel.placement.as_ref().filter(|placement| placement.floating.is_none()).map(|_| panel.edge);
                        if widgets.tear(form, scale, at, grab, size, lent, from, panel.part, only, pc) {
                            crate::ui::settings_window::guide::saw(crate::ui::settings_window::guide::Saw::Torn);
                        } else {
                            panel.torn = false;
                            panel.exclude();
                        }
                    }
                    if let Some((size, at, grab)) = panel.tear_music.take() {
                        widgets.tear_music(size, at, grab);
                        crate::ui::settings_window::guide::saw(crate::ui::settings_window::guide::Saw::Torn);
                    }
                }
                // The music full screen: its keys (Esc leaves it), presses (a double click leaves it), the pointer
                // (bringing its controls) and the wheel (the volume).
                WM_KEYDOWN if widgets.full_owns(msg.hwnd) => {
                    if widgets.full().is_some_and(|full| full.key(msg.wParam.0 as u16) == crate::fullscreen::Asked::Leave) {
                        widgets.leave_full();
                    }
                }
                WM_LBUTTONDOWN if widgets.full_owns(msg.hwnd) => {
                    let at = lparam_point(msg.lParam);
                    if widgets.full().is_some_and(|full| full.press((at.x, at.y)) == crate::fullscreen::Asked::Leave) {
                        widgets.leave_full();
                    }
                }
                WM_LBUTTONUP if widgets.full_owns(msg.hwnd) => {
                    if let Some(full) = widgets.full() {
                        full.release();
                    }
                }
                crate::ui::window::CAPTURE_LOST if widgets.full_owns(msg.hwnd) => {
                    if let Some(full) = widgets.full() {
                        full.lost();
                    }
                }
                WM_MOUSEMOVE if widgets.full_owns(msg.hwnd) => {
                    let at = lparam_point(msg.lParam);
                    if let Some(full) = widgets.full() {
                        full.moved((at.x, at.y));
                    }
                }
                WM_MOUSEWHEEL if widgets.full_owns(msg.hwnd) => {
                    if let Some(full) = widgets.full() {
                        full.wheel((msg.wParam.0 >> 16) as u16 as i16);
                    }
                }
                // A look up from a widget, or the panel: a press on a thing on a widget that may be looked at shows that
                // one, and does nothing more, its button's coming up too. One elsewhere on it goes on as a press (below),
                // the look up from it closed.
                WM_LBUTTONDOWN if widgets.owns(msg.hwnd) && looking_here(&panels, &widgets) && widgets.hit_at(msg.hwnd, lparam_point(msg.lParam)).is_some_and(|hit| hit.looks()) => {
                    if let Some(hit) = widgets.hit_at(msg.hwnd, lparam_point(msg.lParam)) {
                        look_at(&panels, &widgets, msg.hwnd, hit, false);
                        closing_press.closed_by(msg.message);
                    }
                }
                // A note stuck on the desktop written in where it is, or to be: the pointer's on its words, and on its
                // menu's button (see `Widgets::write`).
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL | windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONDOWN | WM_RBUTTONUP if widgets.owns(msg.hwnd) && widgets.write(&msg) => {
                    if let Some(number) = widgets.take_note_menu_asked() {
                        self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                        menu = widgets.note_menu(msg.hwnd, number, panels[0].lang, panels.iter().any(Panel::is_shown)).map(|(open, name, choices)| (open, MenuFor::Note(name, choices)));
                        menu_of = Some(MenuOn::Widget(msg.hwnd));
                        keep_menu_above(&menu, &mut overlay);
                    }
                }
                // The desktop widgets: pressed, let go (or found let go as the pointer moves: the button up unheard,
                // let go before it was torn off), their menu.
                WM_LBUTTONDOWN if widgets.owns(msg.hwnd) => widgets.press(msg.hwnd, lparam_point(msg.lParam), crate::station::select::Keys::of(msg.wParam.0)),
                WM_LBUTTONUP if widgets.owns(msg.hwnd) => {
                    widgets.release(msg.hwnd, now, false);
                    // A button of its station's head: its menu.
                    if let Some((hit, tab)) = widgets.take_menu_asked() {
                        self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                        menu = lane_menu(hit, tab, panels.iter().any(Panel::is_shown), widgets.look_of(msg.hwnd), Some(msg.hwnd));
                        menu_of = Some(MenuOn::Widget(msg.hwnd));
                        keep_menu_above(&menu, &mut overlay);
                    }
                    // The name of the PC it shows, or its pill's: the list of the PCs it may show.
                    if let Some((open, hwnd, choices)) = widgets.take_pcs_menu(panels[0].lang, panels.iter().any(Panel::is_shown), false) {
                        self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                        menu = Some((open, MenuFor::WidgetPcs(hwnd, choices)));
                        menu_of = Some(MenuOn::Widget(hwnd));
                        keep_menu_above(&menu, &mut overlay);
                    }
                }
                // Its capture taken (a UAC prompt, the lock screen, another program): no press completed, nothing
                // pressed is done.
                crate::ui::window::CAPTURE_LOST if widgets.owns(msg.hwnd) => widgets.release(msg.hwnd, now, true),
                WM_MOUSEMOVE if widgets.owns(msg.hwnd) && widgets.held(msg.hwnd) && let_go(&msg) => widgets.release(msg.hwnd, now, false),
                // A thing on its station, a note or a thing kept at hand pressed on one: followed wherever the pointer
                // goes (see `Widgets::follow_press`).
                WM_TIMER if msg.wParam.0 == crate::overlay::FOLLOW_TIMER && widgets.owns(msg.hwnd) => {
                    if !widgets.follow_press(msg.hwnd) {
                        unsafe {
                            let _ = KillTimer(Some(msg.hwnd), crate::overlay::FOLLOW_TIMER);
                        }
                    }
                }
                WM_MOUSEMOVE if widgets.owns(msg.hwnd) => widgets.hover(msg.hwnd, lparam_point(msg.lParam), panels[0].lang),
                WM_RBUTTONUP if widgets.owns(msg.hwnd) => {
                    self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                    // On a thing on the station, its menu; else the widget's.
                    let panel_shown = panels.iter().any(Panel::is_shown);
                    let hit = widgets.hit_at(msg.hwnd, lparam_point(msg.lParam)).map(of_thing);
                    // (On one of several chosen together: their menu.)
                    let together = hit.filter(|hit| hit.drags()).map_or_else(Vec::new, |hit| crate::station::select::menu_on(msg.hwnd.0 as isize, hit, widgets.page_of(msg.hwnd), widgets.lane_whole(msg.hwnd)));
                    menu = match hit {
                        Some(_) if !together.is_empty() => cursor_position().and_then(|at| crate::station::many_menu(&together, at, panel_shown, widgets.look_of(msg.hwnd))).map(|(open, choices)| (open, MenuFor::Many(together, choices))),
                        Some(Hit::Shelf(id) | Hit::Copied(id)) => cursor_position().and_then(|at| crate::station::menu(id, at, panel_shown, widgets.look_of(msg.hwnd))).map(|(open, choices)| (open, MenuFor::Station(id, choices, Some(msg.hwnd)))),
                        Some(Hit::Part(id, part)) => cursor_position().and_then(|at| crate::station::part_menu(id, part, at, panel_shown, widgets.look_of(msg.hwnd))).map(|(open, choices)| (open, MenuFor::Part(id, part, choices, Some(msg.hwnd)))),
                        Some(Hit::Recent(file)) => cursor_position().and_then(|at| crate::station::recent_menu(file, at, panel_shown, widgets.look_of(msg.hwnd))).map(|(open, choices)| (open, MenuFor::Recent(file, choices))),
                        Some(hit) if hit.tag().is_some() => hit.tag().zip(cursor_position()).and_then(|(tag, at)| crate::station::tag_menu(tag, at, panel_shown, widgets.look_of(msg.hwnd)).map(|(open, choices, name)| (open, MenuFor::Tag(tag, name, choices)))),
                        Some(Hit::App(at)) => cursor_position().and_then(|point| crate::station::app_menu(at, point, panel_shown, widgets.look_of(msg.hwnd))).map(|(open, choices, app)| (open, MenuFor::App(app, choices))),
                        // A note stuck on the desktop, its card: the note's menu (its colours, taken off, taken away).
                        Some(Hit::Note(number) | Hit::Words(number)) => widgets.note_menu(msg.hwnd, number, panels[0].lang, panel_shown).map(|(open, name, choices)| (open, MenuFor::Note(name, choices))).or_else(|| widgets.menu(msg.hwnd, panels[0].lang, panel_shown).map(|open| (open, MenuFor::Widget(msg.hwnd)))),
                        _ => widgets.menu(msg.hwnd, panels[0].lang, panel_shown).map(|open| (open, MenuFor::Widget(msg.hwnd))),
                    };
                    menu_of = Some(MenuOn::Widget(msg.hwnd));
                    keep_menu_above(&menu, &mut overlay);
                }
                // On a thing on the station in the panel, its menu.
                WM_RBUTTONUP if owner.is_some() => {
                    let hit = panels[owner.unwrap()].hit_at(lparam_point(msg.lParam)).map(of_thing);
                    let look = panels[owner.unwrap()].menu_look();
                    if hit.is_some_and(|hit| matches!(hit, Hit::Shelf(_) | Hit::Copied(_) | Hit::Part(..) | Hit::App(_) | Hit::Recent(_) | Hit::Note(_)) || hit.tag().is_some()) {
                        // (Before `end_menu`, which forgets whose the menu up was.)
                        self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                        menu_of = owner.map(MenuOn::Panel);
                    }
                    let panel = &panels[owner.unwrap()];
                    let together = hit.filter(|hit| hit.drags()).map_or_else(Vec::new, |hit| crate::station::select::menu_on(panel.window.hwnd.0 as isize, hit, panel.tab, view::lane_whole(&panel.hits)));
                    match hit {
                        // On one of several chosen together: their menu.
                        Some(_) if !together.is_empty() => {
                            menu = cursor_position().and_then(|at| crate::station::many_menu(&together, at, true, look)).map(|(open, choices)| (open, MenuFor::Many(together, choices)));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        Some(Hit::Shelf(id) | Hit::Copied(id)) => {
                            menu = cursor_position().and_then(|at| crate::station::menu(id, at, true, look)).map(|(open, choices)| (open, MenuFor::Station(id, choices, None)));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        Some(Hit::Part(id, part)) => {
                            menu = cursor_position().and_then(|at| crate::station::part_menu(id, part, at, true, look)).map(|(open, choices)| (open, MenuFor::Part(id, part, choices, None)));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        Some(hit) if hit.tag().is_some() => {
                            menu = hit.tag().zip(cursor_position()).and_then(|(tag, at)| crate::station::tag_menu(tag, at, true, look).map(|(open, choices, name)| (open, MenuFor::Tag(tag, name, choices))));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        Some(Hit::App(at)) => {
                            menu = cursor_position().and_then(|point| crate::station::app_menu(at, point, true, look)).map(|(open, choices, app)| (open, MenuFor::App(app, choices)));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        Some(Hit::Recent(file)) => {
                            menu = cursor_position().and_then(|at| crate::station::recent_menu(file, at, true, look)).map(|(open, choices)| (open, MenuFor::Recent(file, choices)));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        // A note's card: the note's menu, as its card on the desktop has it.
                        Some(Hit::Note(number)) => {
                            menu = widgets.menu_of_note(number, None, panels[0].lang, look, true).map(|(open, name, choices)| (open, MenuFor::Note(name, choices)));
                            keep_menu_above(&menu, &mut overlay);
                        }
                        _ => {}
                    }
                }
                // Let go: the button up, the capture lost, or the pointer moved with the button up (its going up
                // told to another window).
                WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST | WM_MOUSEMOVE
                    if owner.is_some_and(|at| panels[at].drag.is_some()) && (msg.message != WM_MOUSEMOVE || let_go(&msg)) =>
                {
                    let panel = &mut panels[owner.unwrap()];
                    // Kept here, in the order things happened (an unpin just
                    // after stands).
                    let tapped = msg.message == WM_LBUTTONUP && panel.tapped();
                    let held_drag = panel.drag;
                    let kept = panel.let_go(now);
                    // Sized by its edges (what plays, given room by them): what the guide asks.
                    if kept.as_ref().is_some_and(|(_, size)| size.is_some()) || panel.sized_room.is_some() {
                        crate::ui::settings_window::guide::saw(crate::ui::settings_window::guide::Saw::Sized);
                    }
                    // Let go where it was pressed: a tap on what was pressed (a line of what plays).
                    if tapped {
                        panel.click(lparam_point(msg.lParam));
                    }
                    // What plays, sized: kept as large as it comes to rest, for the edge it is at (a side or the top),
                    // settling there from as large as the hand made it (see `music_settle`).
                    if let Some(room) = panel.sized_room {
                        let shows = crate::ui::music::Shows::from(&panel.controller.config.lock().unwrap().view);
                        let top = panel.edge == Edge::Top;
                        let to = crate::ui::music::rests_at(room, &shows);
                        crate::app().change(|settings| settings.music_rooms.set(top, to));
                        match held_drag {
                            Some(drag) if to != room => {
                                panel.music_settle = Some((now, drag, room, to));
                                panel.next_frame = now;
                            }
                            _ => {
                                panel.sized_room = None;
                                panel.arrange();
                            }
                        }
                    }
                    if std::mem::take(&mut panel.screens_missed) {
                        panel.screens_changed(0, now);
                    }
                    if let Some((at, size)) = kept.filter(|(at, size)| !matches!(at, Kept::Unchanged) || size.is_some()) {
                        // (Sized: for what it shows, on the screen it is on.)
                        let (part, screen) = (panel.part, panel.screen.clone());
                        crate::app().change(|settings| {
                            match at {
                                Kept::At(at) => settings.panel_at = Some(at),
                                Kept::Docked => settings.panel_at = None,
                                Kept::Unchanged => {}
                            }
                            if let Some(size) = size {
                                settings.size_panel(part, screen.as_deref(), size);
                            }
                        });
                    }
                }
                // The sound's track let go (or the button found up as the pointer moves, or the capture lost).
                WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST | WM_MOUSEMOVE
                    if owner.is_some_and(|at| panels[at].sliding.is_some()) && (msg.message != WM_MOUSEMOVE || let_go(&msg)) =>
                {
                    // (The pointer taken from it mid-drag: given up, nowhere sought.)
                    panels[owner.unwrap()].slid(msg.message != crate::ui::window::CAPTURE_LOST)
                }
                // A list's bar's thumb let go, as the sound's track is.
                WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST | WM_MOUSEMOVE
                    if owner.is_some_and(|at| panels[at].scrolling.is_some()) && (msg.message != WM_MOUSEMOVE || let_go(&msg)) =>
                {
                    panels[owner.unwrap()].let_go_of_thumb()
                }
                // Let go of the panel after a widget was torn off it (the button went up before the widget took
                // the pointer): the widget is let go.
                WM_LBUTTONUP if owner.is_some() && widgets.torn_in_hand().is_some() => {
                    let torn = widgets.torn_in_hand().unwrap();
                    widgets.release(torn, now, false)
                }
                // A note stuck on the desktop pressed in the panel: the one stuck shown, not opened a second time.
                WM_LBUTTONUP
                    if owner.is_some_and(|at| panels[at].hit_at(lparam_point(msg.lParam)).and_then(|hit| if let Hit::Note(number) = hit { crate::notes::named(number) } else { None }).is_some_and(|name| widgets.raise_note(&name))) =>
                {
                    panels[owner.unwrap()].dismiss();
                }
                // The station's head's buttons, and those of a thing's tags and of a tag: their menus.
                WM_LBUTTONUP if owner.is_some_and(|at| panels[at].hit_at(lparam_point(msg.lParam)).is_some_and(Hit::opens_menu)) => {
                    let at = owner.unwrap();
                    let hit = panels[at].hit_at(lparam_point(msg.lParam)).unwrap();
                    panels[at].click(lparam_point(msg.lParam));
                    self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                    if hit == Hit::PcName {
                        panels[at].pcs_rest.pressed();
                    }
                    menu = if hit == Hit::PcName { panels[at].pcs_menu(false) } else { lane_menu(hit, panels[at].tab, true, panels[at].menu_look(), None) };
                    menu_of = Some(MenuOn::Panel(at));
                    keep_menu_above(&menu, &mut overlay);
                }
                WM_LBUTTONUP if owner.is_some() => {
                    let panel = &mut panels[owner.unwrap()];
                    // (A note pressed and let go on the panel: opened, as a press on it is.)
                    if panel.note_press.take().is_some() {
                        crate::ui::window::let_go_of_capture(panel.window.hwnd);
                    }
                    panel.click(lparam_point(msg.lParam));
                    // Its music asked to be shown over the whole of its screen.
                    if let Some(contact) = panel.full_asked.take() {
                        widgets.open_full(contact.monitor, contact.scale);
                    }
                }
                // The overlay dragged into place.
                WM_LBUTTONDOWN if overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd) => overlay.as_mut().unwrap().press(),
                // Let go: the button up, the capture lost, or the pointer moved with the button up.
                WM_LBUTTONUP | crate::ui::window::CAPTURE_LOST | WM_MOUSEMOVE
                    if overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd && o.held()) && (msg.message != WM_MOUSEMOVE || let_go(&msg)) =>
                {
                    if let Some(placed) = overlay.as_mut().unwrap().release() {
                        std::thread::spawn(move || crate::app().place_overlay(placed));
                    }
                }
                WM_MOUSEMOVE if overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd) => overlay.as_mut().unwrap().moved(),
                WM_TIMER if msg.wParam.0 == crate::overlay::SAID_TIMER && overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd) => overlay.as_mut().unwrap().hush(),
                // Followed while dragged, wherever the pointer is.
                WM_TIMER if msg.wParam.0 == crate::overlay::FOLLOW_TIMER && overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd && o.held()) => {
                    overlay.as_mut().unwrap().moved()
                }
                WM_MOUSEMOVE if overlay.as_ref().is_some_and(|o| o.owns_bar(msg.hwnd)) => overlay.as_mut().unwrap().bar_hover(),
                // Its menu, or one of its buttons: the same is done (see `overlay_chosen`).
                WM_RBUTTONUP if overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd) => {
                    self.end_menu(&mut menu, None, &mut panels, &mut menu_of, &mut widgets, &mut overlay);
                    menu = overlay.as_ref().unwrap().menu(panels.iter().any(Panel::is_shown)).map(|open| (open, MenuFor::Overlay));
                    keep_menu_above(&menu, &mut overlay);
                }
                WM_LBUTTONUP if overlay.as_ref().is_some_and(|o| o.owns_bar(msg.hwnd)) => {
                    if let Some((choice, place)) = overlay.as_mut().unwrap().bar_press() {
                        self.overlay_chosen(choice, Some(place), &mut panels);
                    }
                }
                WM_MOUSEMOVE if owner.is_some() => panels[owner.unwrap()].hover_at(lparam_point(msg.lParam)),
                // The wheel over the overlay: its glass clearer (up) or
                // less clear, a step of the settings' slider a notch.
                WM_MOUSEWHEEL if overlay.as_ref().is_some_and(|o| msg.hwnd == o.window.hwnd) => {
                    let notches = (msg.wParam.0 >> 16) as u16 as i16 as f32 / 120.0;
                    std::thread::spawn(move || crate::app().clear_overlay(notches * 0.05));
                }
                // The wheel, or the wheel turned across (a touchpad's, a tilted wheel's, the wheel with Shift held: see
                // `wheel_turned`).
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL if widgets.owns(msg.hwnd) => {
                    let (delta, across) = wheel_turned(msg.message, msg.wParam.0);
                    widgets.wheel(msg.hwnd, lparam_point(msg.lParam), delta, across);
                }
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL if owner.is_some() => {
                    let (delta, across) = wheel_turned(msg.message, msg.wParam.0);
                    panels[owner.unwrap()].wheel(lparam_point(msg.lParam), delta, across);
                }
                // A push the sensors' process saw (it watches the edges while
                // there is one).
                PUSHED => {
                    let (edge, cursor) = pushed_from(msg.wParam, msg.lParam);
                    if let Some(contact) = monitor_at(cursor) {
                        open_pushed((cursor, contact, edge), &mut panels, &mut last_place);
                    }
                }
                // Seen again (the session unlocked, the displays on): all drawn at once, as they are now, what is behind
                // the widgets taken again (windows may have changed there meanwhile, unwatched). Seen by no one: the loop
                // goes round, drawing nothing.
                SEEN_CHANGED => {
                    if crate::unseen::unseen() {
                        for panel in panels.iter_mut() {
                            panel.rest_unseen();
                        }
                        widgets.rest_unseen();
                    } else {
                        for panel in panels.iter_mut() {
                            panel.next_frame = now;
                        }
                        crate::widget::behind_may_have_changed();
                        widgets.draw_soon();
                        draw_overlay(&mut overlay, &panels);
                    }
                }
                // Their process gone, or come: the edges are watched here while there is none.
                HEARING_CHANGED => {
                    own_input = hear_as_linked(sink, own_input);
                }
                // The mouse's own motion, heard here while there is no sensors' process to watch the edges (and
                // passed on: what touches the PC is listened for here meanwhile too).
                WM_INPUT => {
                    crate::touches::mouse_input(msg.lParam);
                    if let Some(cursor) = cursor_position() {
                        on_seam(cursor, &mut panels, &mut last_place);
                    }
                    if let (Some((moved, _)), Some(cursor)) = (read_mouse(HRAWINPUT(msg.lParam.0 as *mut _)), cursor_position()) {
                        let pushed = pusher.heard(&self.config.lock().unwrap().edges, moved, cursor, now);
                        if let Some(pushed) = pushed {
                            open_pushed(pushed, &mut panels, &mut last_place);
                        }
                    }
                }
                // While another desktop has the input (a UAC prompt, the lock
                // screen) the pointer cannot be read, and is left alone.
                WM_TIMER if msg.wParam.0 == WATCH_TIMER => {
                    if let Some(overlay) = &mut overlay {
                        overlay.watch();
                    }
                    let Some(cursor) = cursor_position() else { continue };
                    on_seam(cursor, &mut panels, &mut last_place);
                    if own_input {
                        pusher.looked(&self.config.lock().unwrap().edges, cursor, now);
                    }
                }
                WM_TIMER if msg.wParam.0 == TRACK_TIMER => {
                    let Some(cursor) = cursor_position() else { continue };
                    on_seam(cursor, &mut panels, &mut last_place);
                    if own_input {
                        let pushed = pusher.rested(&self.config.lock().unwrap().edges, cursor, now);
                        if let Some(pushed) = pushed {
                            open_pushed(pushed, &mut panels, &mut last_place);
                        }
                    }
                }
                _ => {}
            }

            // (A look up from here takes Esc too: see `ui::look`. None while another program drags something: Esc is
            // its, to call the drag off, over the panel too.)
            let looking = looking_here(&panels, &widgets);
            // Things chosen together in a window gone from sight (the panel closed, a widget hidden): nothing chosen.
            if let Some(window) = crate::station::select::window() {
                let seen = match panels.iter().find(|panel| panel.window.hwnd.0 as isize == window) {
                    Some(panel) => panel.is_shown(),
                    None => unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(HWND(window as *mut _)) }.as_bool(),
                };
                if !seen {
                    crate::station::select::leave(window);
                }
            }
            // (Things chosen together: Esc taken while the pointer is over the window they are in, to leave them.)
            let chosen_under = crate::station::select::window().is_some_and(|window| {
                cursor_position().is_some_and(|at| unsafe { windows::Win32::UI::WindowsAndMessaging::GetAncestor(windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(at), windows::Win32::UI::WindowsAndMessaging::GA_ROOT) }.0 as isize == window)
            });
            let wanted = !crate::station::catch::dragging() && (looking || chosen_under || panels.iter().any(|panel| (panel.is_open() && !panel.stays()) || panel.dragging_app()) || widgets.dragging_app());
            if wanted != escape {
                escape = wanted;
                unsafe {
                    if wanted {
                        let _ = RegisterHotKey(None, ESCAPE_HOTKEY, MOD_NOREPEAT, u32::from(VK_ESCAPE.0));
                    } else {
                        let _ = UnregisterHotKey(None, ESCAPE_HOTKEY);
                    }
                }
            }
            // Ctrl+V taken while the pointer is over a station (the panel's or a widget's) where it shows, and only
            // then: else it is every program's (the one over a widget covered by it among them).
            let over_station = cursor_position().is_some_and(|at| {
                let under = unsafe { windows::Win32::UI::WindowsAndMessaging::GetAncestor(windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(at), windows::Win32::UI::WindowsAndMessaging::GA_ROOT) };
                crate::station::run::areas().iter().filter(|(window, _, lands)| *lands == crate::station::run::Lands::Station && *window == under).any(|(_, area, _)| at.x >= area.left && at.x < area.right && at.y >= area.top && at.y < area.bottom)
            });
            // (Not while a note is written in where it is: Ctrl+V is its own.)
            let over_station = over_station && !widgets.writing();
            if over_station != paste {
                paste = over_station;
                unsafe {
                    if over_station {
                        let _ = RegisterHotKey(None, PASTE_HOTKEY, windows::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL | MOD_NOREPEAT, u32::from(b'V'));
                    } else {
                        let _ = UnregisterHotKey(None, PASTE_HOTKEY);
                    }
                }
            }
            // Ctrl+A taken while the pointer is over a list of things that may be chosen together, and only then, nothing
            // of Glance's that is written in having the keys (a note written in where it is, a to-do, a window of its
            // own in front): else it is every program's, and that one's own select-all.
            let writing = widgets.writing() || panels.iter().any(|panel| crate::ui::todo::writing(panel.window.hwnd) || crate::ui::naming::writing(panel.window.hwnd)) || own_window_in_front(&panels, &widgets);
            let all_wanted = !writing && !crate::station::catch::dragging() && list_under(&panels, &widgets).is_some();
            if all_wanted != choose_all {
                choose_all = all_wanted;
                unsafe {
                    if all_wanted {
                        let _ = RegisterHotKey(None, CHOOSE_ALL_HOTKEY, windows::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL | MOD_NOREPEAT, u32::from(b'A'));
                    } else {
                        let _ = UnregisterHotKey(None, CHOOSE_ALL_HOTKEY);
                    }
                }
            }
            // The preview's shortcut taken while the pointer is over what may be looked at larger (not while a note is
            // written in where it is: its keys are its own), or a look is up from here: else it is every program's. The
            // look's own keys taken while it is up.
            let shortcut = crate::app().settings.lock().unwrap().preview_shortcut;
            // (Nor while search is in front: the shortcut there is its own, for what is picked in it.)
            let wanted = shortcut.filter(|_| looking || (!widgets.writing() && !crate::ui::find::in_front() && looked_under(&panels, &widgets).is_some()));
            if wanted != preview {
                preview = wanted;
                unsafe {
                    let _ = UnregisterHotKey(None, PREVIEW_HOTKEY);
                    if let Some(shortcut) = wanted {
                        crate::ui::look::key_was_taken(RegisterHotKey(None, PREVIEW_HOTKEY, crate::tray::modifiers_of(shortcut), u32::from(shortcut.key)).is_err());
                    }
                }
            }
            if looking != look_keys {
                look_keys = looking;
                for (id, _, ctrl, key) in LOOK_KEYS {
                    unsafe {
                        if looking {
                            let ctrl = if ctrl { windows::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL } else { Default::default() };
                            let _ = RegisterHotKey(None, id, ctrl | MOD_NOREPEAT, u32::from(key));
                        } else {
                            let _ = UnregisterHotKey(None, id);
                        }
                    }
                }
            }
            let back = looking && crate::ui::look::inside();
            if back != look_back {
                look_back = back;
                unsafe {
                    if back {
                        let _ = RegisterHotKey(None, LOOK_BACK_HOTKEY, MOD_NOREPEAT, 0x08);
                    } else {
                        let _ = UnregisterHotKey(None, LOOK_BACK_HOTKEY);
                    }
                }
            }
            let play = looking && crate::ui::look::plays();
            if play != look_play {
                look_play = play;
                unsafe {
                    if play {
                        let _ = RegisterHotKey(None, LOOK_PLAY_HOTKEY, MOD_NOREPEAT, 0x20);
                    } else {
                        let _ = UnregisterHotKey(None, LOOK_PLAY_HOTKEY);
                    }
                }
            }
            // What the look shows lit on what it was called up from, and no longer on what it showed before: drawn at once.
            let shown = crate::ui::look::owner().and_then(|owner| Some((owner.0 as isize, crate::ui::look::shown_for(owner)?)));
            if shown != look_shown {
                for (owner, _) in [look_shown, shown].into_iter().flatten() {
                    match panels.iter_mut().find(|panel| panel.window.hwnd.0 as isize == owner) {
                        Some(panel) => panel.next_frame = now,
                        None => widgets.draw_soon(),
                    }
                }
                look_shown = shown;
            }
            // The sound's page come up or gone: what it opened from drawn at once, its output's name showing so.
            let shown = crate::ui::beside::sound_owner();
            if shown != sound_shown {
                for owner in [sound_shown, shown].into_iter().flatten() {
                    match panels.iter_mut().find(|panel| panel.window.hwnd.0 as isize == owner) {
                        Some(panel) => panel.next_frame = now,
                        None => widgets.draw_soon(),
                    }
                }
                sound_shown = shown;
            }
            let needed = pusher.resting() || seam_rest.is_some();
            if needed != ticking {
                ticking = needed;
                unsafe {
                    if needed {
                        SetTimer(Some(sink), TRACK_TIMER, TICK_MS, None);
                    } else {
                        let _ = KillTimer(Some(sink), TRACK_TIMER);
                    }
                }
            }
            unsafe { DispatchMessageW(&msg) };
        }
    }
}

/// Notes asked to be stuck on the desktop, and where (see `Controller::stick_note`), or taken off it (none).
static STUCK: std::sync::Mutex<Vec<(String, OnDesk)>> = std::sync::Mutex::new(Vec::new());

/// What is asked of a note on the desktop: stuck there with its corner at a point (as large as the page it is stuck
/// from, DIPs), or taken away.
enum OnDesk {
    Stick(POINT, Option<(f32, f32)>),
    Unstick,
}

/// Told as what is written in notes where they are has been kept, Glance going (see `Controller::keep_writing`).
static KEPT: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>> = std::sync::Mutex::new(None);

/// The picker of a to-do's time put away (`asked`: by its own buttons or Esc), what it set drawn so, the pointer taken
/// to have not yet come onto the panel (as a menu's going leaves it: see `Controller::end_menu`).
fn end_pick(asked: bool, panels: &mut [Panel], widgets: &mut crate::widget::Widgets) {
    crate::ui::pick::close(asked);
    for panel in panels.iter_mut() {
        panel.not_yet_on();
        if panel.is_shown() {
            panel.next_frame = Instant::now();
        }
    }
    widgets.draw_soon();
}

/// The box a thing drawn by its picture alone is renamed in put away (see `ui::rename`): the panels and widgets drawn
/// again, the pointer not yet come onto a panel (as a menu's going leaves it).
fn rename_closed(panels: &mut [Panel], widgets: &mut crate::widget::Widgets) {
    for panel in panels.iter_mut() {
        panel.not_yet_on();
        if panel.is_shown() {
            panel.next_frame = Instant::now();
        }
    }
    widgets.draw_soon();
}

/// The overlay kept under `menu`, while one is up (see `Overlay::under_menu`).
fn keep_menu_above(menu: &Option<(crate::ui::menu::Menu, MenuFor)>, overlay: &mut Option<Overlay>) {
    if let (Some((open, _)), Some(overlay)) = (menu.as_ref(), overlay.as_mut()) {
        overlay.under_menu(Some(open.hwnd()));
    }
}

/// What a menu up is for: the tray icon's (with what each of its choices is), the widget's at a window, or the
/// overlay's.
/// Where the menu up was opened: on a panel (by its place among them), or on a widget.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuOn {
    Panel(usize),
    Widget(HWND),
}

enum MenuFor {
    Tray(Vec<usize>),
    Widget(HWND),
    Overlay,
    /// A thing on the station, by its number, what each row does, and the widget it was opened on (none: the panel).
    Station(u64, Vec<crate::station::Choice>, Option<HWND>),
    /// Part of what a thing on the station holds together (by the thing's number and its place), what each row does,
    /// and the widget it was opened on (none: the panel).
    Part(u64, usize, Vec<crate::station::PartChoice>, Option<HWND>),
    /// A file the look shows, as it gives it, and what each row does (see `station::given_menu`).
    Given(crate::station::run::Given, Vec<crate::station::GivenChoice>),
    /// The station's head's (see `station::head_menu`).
    /// (And the widget it was opened on: none, the panel.)
    StationHead(Vec<crate::station::HeadChoice>, Option<HWND>),
    /// A file come lately (or files come together), as its row names it, and what each row does (see
    /// `station::recent_menu`).
    Recent(crate::station::recent::Entry, Vec<crate::station::RecentChoice>),
    /// A thing kept at hand, as its menu was opened on it, and what each row does (see `station::app_menu`).
    App(crate::station::apps::App, Vec<crate::station::AppChoice>),
    /// A note stuck on the desktop, by its name, and what each row does (see `Widgets::note_menu`).
    Note(String, Vec<crate::ui::note::Choice>),
    /// Things on a station's lane chosen together, and what each row does (see `station::many_menu`).
    Many(Vec<Hit>, Vec<crate::station::ManyChoice>),
    /// A tag, by its number, its name, and what each row does (see `station::tag_menu`).
    Tag(u32, String, Vec<crate::station::TagChoice>),
    /// The tags of a thing on the station's lane, and what each row does (see `station::tags_menu`).
    Tags(crate::station::Thing, Vec<crate::station::TagsChoice>),
    /// The PCs a panel's bar shows (see `Panel::pcs_menu`): the one each row shows (none: this PC), the devices' page
    /// after them.
    Pcs(Vec<Option<String>>),
    /// The PCs a widget may show (see `Widgets::take_pcs_menu`), and the one each row shows (none: this PC).
    WidgetPcs(HWND, Vec<Option<String>>),
    /// The calendars an event added in the calendar's form may go to (see `calendar::add::calendars`), by their keys.
    Calendars(Vec<String>),
}

/// The menu a button of the station's lane opens where the pointer is (`hit`, the page `tab` shown, see
/// `Hit::opens_menu`; `over_the_panel`: as `Menu::open_at` says), on the widget `on` (none: the panel), and what it is for.
fn lane_menu(hit: Hit, tab: view::Tab, over_the_panel: bool, look: crate::ui::menu::Look, on: Option<HWND>) -> Option<(crate::ui::menu::Menu, MenuFor)> {
    let at = cursor_position()?;
    match hit {
        Hit::TagThing(thing) => crate::station::tags_menu(thing, at, over_the_panel, look).map(|(open, choices)| (open, MenuFor::Tags(thing, choices))),
        Hit::TagMore(tag) => crate::station::tag_menu(tag, at, over_the_panel, look).map(|(open, choices, name)| (open, MenuFor::Tag(tag, name, choices))),
        Hit::Calendar(view::calendar::CalendarHit::Calendars) => {
            let chosen = crate::ui::todo::form().and_then(|adding| adding.calendar);
            let (items, keys) = crate::ui::calendar::add::calendars(chosen.as_deref(), crate::update::language());
            crate::ui::menu::Menu::open_at(items, look, at, false, over_the_panel).map(|open| (open, MenuFor::Calendars(keys)))
        }
        _ => crate::station::head_menu(hit, tab, at, over_the_panel, look).map(|(open, choices)| (open, MenuFor::StationHead(choices, on))),
    }
}

/// What a right click, or the preview's shortcut, on `hit` is for: the thing a button of the station's lane is on, else
/// what it is itself.
fn of_thing(hit: Hit) -> Hit {
    hit.button_of(&crate::station::run::shown().items).unwrap_or(hit)
}

impl MenuFor {
    /// The devices its "发送到" lists (where it has one), listed again in `open` where they changed: what each of them
    /// is chosen as with them (after all its own rows: see `Menu::sub_choice`).
    fn devices_again(&mut self, open: &mut crate::ui::menu::Menu) {
        use crate::station::{Choice, GivenChoice, ManyChoice, PartChoice, RecentChoice};
        fn again<C: PartialEq>(open: &mut crate::ui::menu::Menu, choices: &mut Vec<C>, row: C, to: fn(u64) -> C, is: fn(&C) -> bool) {
            let Some(at) = choices.iter().position(|choice| *choice == row) else { return };
            let Some((more, keys)) = crate::station::send::menu_row_again() else { return };
            // (Its tags, which are chosen before them, left as they are.)
            choices.retain(|choice| !is(choice));
            choices.extend(keys.into_iter().map(to));
            open.set_more(at, more);
        }
        match self {
            MenuFor::Station(_, choices, _) => again(open, choices, Choice::Send, Choice::SendTo, |choice| matches!(choice, Choice::SendTo(_))),
            MenuFor::Part(_, _, choices, _) => again(open, choices, PartChoice::Send, PartChoice::SendTo, |choice| matches!(choice, PartChoice::SendTo(_))),
            MenuFor::Given(_, choices) => again(open, choices, GivenChoice::Send, GivenChoice::SendTo, |choice| matches!(choice, GivenChoice::SendTo(_))),
            MenuFor::Many(_, choices) => again(open, choices, ManyChoice::Send, ManyChoice::SendTo, |choice| matches!(choice, ManyChoice::SendTo(_))),
            MenuFor::Recent(_, choices) => again(open, choices, RecentChoice::Send, RecentChoice::SendTo, |choice| matches!(choice, RecentChoice::SendTo(_))),
            _ => {}
        }
    }
}

impl Controller {
    /// The panel the shortcut and the tray are for: the one moved away from its edge, where the panel is kept so (see
    /// `PanelAt`); else that of the edge a panel was last opened at (`last`), on its screen. Up already, or (none up
    /// there) one to open: hidden, or made.
    fn hand_target<'a>(&'a self, panels: &mut Vec<Panel<'a>>, last: Option<(POINT, Edge)>) -> usize {
        let floating = self.config.lock().unwrap().panel_at.is_some();
        let found = if floating {
            panels.iter().position(|panel| panel.is_shown() && panel.floating())
        } else {
            last.and_then(|(point, edge)| {
                let monitor = monitor_at(point)?.monitor;
                panels.iter().position(|panel| panel.at(monitor, edge))
            })
        };
        found.unwrap_or_else(|| match panels.iter().position(|panel| !panel.is_shown()) {
            Some(at) => at,
            None => {
                panels.push(Panel::new(self).expect("panel window"));
                panels.len() - 1
            }
        })
    }

    /// The workbench opened from a notice (pressed at `near`, on its edge) or a notification: the panel moved away from
    /// its edge, where that is the workbench; else at the edge that holds it (see `peek::workbench_now`), at `near`
    /// where that is the edge, else along its middle. Where no edge holds it, nothing (its widgets show what is asked).
    /// The panel it is opened in, where it is.
    fn open_workbench<'a>(&'a self, panels: &mut Vec<Panel<'a>>, last_place: &mut Option<(POINT, Edge)>, near: Option<(POINT, Edge)>, now: Instant) -> Option<usize> {
        if self.config.lock().unwrap().panel_at.is_some() && self.by_hand_part(panels) == Some(Part::Workbench) {
            let target = self.hand_target(panels, *last_place);
            if !panels[target].is_open() {
                self.open_by_hand(&mut panels[target], *last_place, now);
            }
            *last_place = panels[target].place().or(*last_place);
            return Some(target);
        }
        let (contact, edge) = crate::ui::peek::workbench_now()?;
        let monitor = contact.monitor;
        let middle = match edge {
            Edge::Left => POINT { x: monitor.left, y: (monitor.top + monitor.bottom) / 2 },
            Edge::Right => POINT { x: monitor.right - 1, y: (monitor.top + monitor.bottom) / 2 },
            Edge::Top => POINT { x: (monitor.left + monitor.right) / 2, y: monitor.top },
        };
        let at = near.filter(|&(at, on)| on == edge && monitor_at(at).is_some_and(|there| there.monitor == monitor)).map_or(middle, |(at, _)| at);
        let target = panel_for(panels, self, monitor, edge);
        if !panels[target].is_open() {
            panels[target].open(at, contact, edge, None, false, now);
        }
        *last_place = Some((at, edge));
        Some(target)
    }

    /// What the panel opened by hand shows, where it is kept moved away from its edge: the one up there, what it shows;
    /// else what the edge it opens at holds (see `Panel::open_by_hand`). None, where it is not kept so.
    fn by_hand_part(&self, panels: &[Panel]) -> Option<Part> {
        if let Some(panel) = panels.iter().find(|panel| panel.is_shown() && panel.floating()) {
            return Some(panel.part);
        }
        let PanelAt { screen: (x, y), .. } = self.config.lock().unwrap().panel_at?;
        let point = POINT { x, y };
        Some(self.by_hand_at(point, monitor_at(point)?).1)
    }

    /// The edge a panel opened by hand at `point` on `contact`'s screen opens from, and what it shows: of the edges that
    /// open one there, the nearest to `point`; where none does, the one a panel opened so shows (see `Places::by_hand`).
    fn by_hand_at(&self, point: POINT, contact: Contact) -> (Edge, Part) {
        let config = self.config.lock().unwrap();
        let places = &config.edges.places;
        let m = contact.monitor;
        let edge = crate::screens::lit(places, m).nearest((m.left, m.top, m.right, m.bottom), (point.x, point.y)).unwrap_or(places.by_hand().0);
        let part = crate::screens::id_of(m).and_then(|id| places.part(&id, edge)).unwrap_or(places.by_hand().1);
        (edge, part)
    }

    /// Whether `edge` of the screen at `monitor` opens its panel now, as the pointer comes to it (see `edge_opens`).
    /// Whether music plays is asked of its player then: what plays is looked at only while something shows it, so
    /// what was seen last may be long past.
    fn opens_at(&self, monitor: RECT, edge: Edge) -> bool {
        let (part, when_playing) = {
            let config = self.config.lock().unwrap();
            (crate::screens::id_of(monitor).and_then(|id| config.edges.places.part(&id, edge)), config.music_when_playing)
        };
        let waits = part == Some(Part::Music) && when_playing;
        edge_opens(part, when_playing, waits && crate::media::playing_of(crate::playing::Follow::Music).is_some_and(|now| now.playing))
    }

    /// `panel` opened by hand (the shortcut, the tray): where the panel is kept moved away from its edge, or at the
    /// edge a panel was last opened at (`last`), where it was and that edge holds a component still; else as by hand
    /// ever (see `Panel::open_by_hand`). (The music taken off the top edge, the panel last opened there came back at the
    /// top, showing the workbench, which no edge there holds.)
    fn open_by_hand(&self, panel: &mut Panel, last: Option<(POINT, Edge)>, now: Instant) {
        let floating = self.config.lock().unwrap().panel_at.is_some();
        let holds = |contact: &Contact, edge: Edge| {
            let config = self.config.lock().unwrap();
            crate::screens::id_of(contact.monitor).and_then(|id| config.edges.places.part(&id, edge)).is_some()
        };
        match last.filter(|_| !floating).and_then(|(point, edge)| Some((point, edge, monitor_at(point)?))).filter(|(_, edge, contact)| holds(contact, *edge)) {
            Some((point, edge, contact)) => panel.open(point, contact, edge, None, false, now),
            None => panel.open_by_hand(now),
        }
    }

    /// The menu up, if one is, gone, `choice` chosen in it (the index of one, or none, left): done.
    fn end_menu(&self, menu: &mut Option<(crate::ui::menu::Menu, MenuFor)>, choice: Option<usize>, panels: &mut [Panel], menu_of: &mut Option<MenuOn>, widgets: &mut crate::widget::Widgets, overlay: &mut Option<Overlay>) {
        let Some((open, of)) = menu.take() else { return };
        let menu_on = menu_of.take();
        let menu_panel = match menu_on {
            Some(MenuOn::Panel(at)) => Some(at),
            _ => None,
        };
        // (Where the choice was on the screen: what it opens comes out of there, but for the tray icon's menu.)
        let place = choice.and_then(|row| open.row_on_screen(row));
        let look = open.look();
        open.close();
        if let Some(overlay) = overlay.as_mut() {
            overlay.under_menu(None);
        }
        // The pointer, where the menu left it (past the panel's edge, as a menu longer than it reaches), taken to
        // have not yet come onto the panel: it stays till the pointer comes and goes again, or a press elsewhere, as
        // opened by its shortcut. (Else gone from under it a moment after its choice, before what was chosen showed.)
        for panel in panels.iter_mut() {
            panel.not_yet_on();
        }
        // A name written in where it shows, as what was chosen asks (see `ui::naming`): on the window the menu was
        // opened on; where that draws what it names by its picture alone, in a box beside its picture (see
        // `ui::rename`).
        let name = |naming: crate::ui::naming::Naming, panels: &mut [Panel], widgets: &mut crate::widget::Widgets| {
            let (on, on_screen) = match menu_on {
                Some(MenuOn::Panel(at)) => panels.get(at).map_or((HWND::default(), Vec::new()), |panel| (panel.window.hwnd, panel.hits_on_screen())),
                Some(MenuOn::Widget(hwnd)) => (hwnd, widgets.hits_on_screen_of(hwnd)),
                None => (HWND::default(), Vec::new()),
            };
            if let Some((picture, true)) = naming.named().and_then(|of| view::named_on_screen(&on_screen, of)) {
                crate::ui::rename::open(on, naming, picture, look);
                return;
            }
            match menu_on {
                Some(MenuOn::Panel(at)) => {
                    if let Some(panel) = panels.get_mut(at) {
                        panel.name(naming);
                    }
                }
                Some(MenuOn::Widget(hwnd)) => widgets.name(hwnd, naming),
                None => {}
            }
        };
        match of {
            MenuFor::Tray(choices) => crate::tray::chosen(choice, &choices),
            MenuFor::Widget(hwnd) => {
                if let Some(crate::widget::WidgetChoice::Settings) = choice.and_then(|row| widgets.chose(hwnd, row)) {
                    crate::show_settings(place);
                }
            }
            MenuFor::Overlay => {
                if let (Some(row), Some(overlay)) = (choice, overlay.as_ref()) {
                    self.overlay_chosen(overlay.chose(row), place, panels);
                }
            }
            // The calendar chosen for the form's event, the form written in again as it was.
            MenuFor::Calendars(keys) => {
                if let Some(key) = choice.and_then(|row| keys.get(row)) {
                    crate::ui::todo::change_form(|adding| adding.set_calendar(key.clone()));
                }
                match menu_on {
                    Some(MenuOn::Panel(at)) => {
                        if let Some(panel) = panels.get_mut(at) {
                            panel.write_todo(crate::ui::todo::Into::Again);
                        }
                    }
                    Some(MenuOn::Widget(hwnd)) => widgets.write_todo(hwnd, crate::ui::todo::Into::Again),
                    None => {}
                }
            }
            MenuFor::WidgetPcs(hwnd, shows) => match choice {
                Some(row) if row < shows.len() => widgets.show_pc_of(hwnd, shows[row].clone()),
                Some(_) => crate::show_devices(place),
                None => {}
            },
            MenuFor::Pcs(shows) => match choice {
                Some(row) if row < shows.len() => {
                    if let Some(panel) = menu_panel.and_then(|at| panels.get_mut(at)) {
                        let shown = panel.pcs_shown.as_ref().map_or(0, |pcs| pcs.shown);
                        panel.turn_to(shows[row].clone(), row > shown);
                    }
                }
                Some(_) => crate::show_devices(place),
                None => {}
            },
            MenuFor::Station(id, choices, on) => match (choice.and_then(|row| choices.get(row)), on) {
                (Some(crate::station::Choice::InUse), on) => {
                    if let Some(file) = crate::station::in_use_file(id, None) {
                        crate::ui::held::show(file, crate::ui::held::Beside::window(on.or_else(|| menu_panel.and_then(|at| panels.get(at)).map(|panel| panel.window.hwnd)), place.map(|row| row.top)));
                    }
                }
                // Looked at larger where it was chosen: on the widget, or on the panel.
                (Some(crate::station::Choice::Preview), on) => {
                    let window = on.or_else(|| menu_panel.and_then(|at| panels.get(at)).map(|panel| panel.window.hwnd));
                    if let Some(window) = window {
                        let looks = match panels.iter().find(|panel| panel.window.hwnd == window) {
                            Some(panel) => panel.looks(),
                            None => widgets.looks(window),
                        };
                        if let Some(&(hit, _)) = looks.iter().find(|(hit, _)| matches!(hit, Hit::Shelf(of) | Hit::Copied(of) if *of == id)) {
                            look_at(panels, widgets, window, hit, false);
                        }
                    }
                }
                (Some(crate::station::Choice::NewTag), _) => name(crate::station::new_tag(&[crate::station::Thing::Item(id)]), panels, widgets),
                (Some(crate::station::Choice::Rename), _) => {
                    if let Some(naming) = crate::station::renaming(crate::station::Thing::Item(id)) {
                        name(naming, panels, widgets);
                    }
                }
                (Some(choice), _) => crate::station::chose(id, *choice),
                (None, _) => {}
            },
            MenuFor::Part(id, part, choices, on) => match choice.and_then(|row| choices.get(row)) {
                Some(crate::station::PartChoice::InUse) => {
                    if let Some(file) = crate::station::in_use_file(id, Some(part)) {
                        crate::ui::held::show(file, crate::ui::held::Beside::window(on.or_else(|| menu_panel.and_then(|at| panels.get(at)).map(|panel| panel.window.hwnd)), place.map(|row| row.top)));
                    }
                }
                // Looked at larger where it was chosen: on the widget, or on the panel.
                Some(crate::station::PartChoice::Preview) => {
                    if let Some(window) = on.or_else(|| menu_panel.and_then(|at| panels.get(at)).map(|panel| panel.window.hwnd)) {
                        look_at(panels, widgets, window, Hit::Part(id, part), false);
                    }
                }
                Some(crate::station::PartChoice::Rename) => {
                    if let Some(naming) = crate::station::renamed(crate::station::Renaming::Part(id, part)) {
                        name(naming, panels, widgets);
                    }
                }
                Some(choice) => crate::station::part_chose(id, part, *choice),
                None => {}
            },
            MenuFor::Given(given, choices) => {
                if let Some(choice) = choice.and_then(|row| choices.get(row)) {
                    crate::station::given_chose(given, *choice);
                }
            }
            MenuFor::Tag(tag, tag_name, choices) => match choice.and_then(|row| choices.get(row)) {
                Some(crate::station::TagChoice::Rename) => name(crate::ui::naming::Naming::tag(tag, tag_name), panels, widgets),
                Some(crate::station::TagChoice::Remove) => crate::station::run::ask(crate::station::run::Ask::RemoveTag(tag)),
                None => {}
            },
            MenuFor::Tags(thing, choices) => match choice.and_then(|row| choices.get(row)) {
                Some(crate::station::TagsChoice::Tag(tag)) => crate::station::turn_tag(&[thing], *tag),
                Some(crate::station::TagsChoice::New) => name(crate::station::new_tag(&[thing]), panels, widgets),
                None => {}
            },
            MenuFor::App(app, choices) => match choice.and_then(|row| choices.get(row)) {
                // Its name written where it shows (in a box beside its picture, where that alone shows).
                Some(crate::station::AppChoice::Rename) => {
                    let shown = crate::station::apps::told_apart(&crate::station::apps::shown()).into_iter().find(|(_, target)| *target == app.target).map_or_else(|| app.name.clone(), |(name, _)| name);
                    name(crate::ui::naming::Naming::app(app, shown), panels, widgets);
                }
                Some(choice) => crate::station::app_chose(app, *choice),
                None => {}
            },
            MenuFor::Note(name, choices) => match choice.and_then(|row| choices.get(row)) {
                // (Offered where it is not stuck yet: its corner where its row was chosen.)
                Some(crate::ui::note::Choice::Stick) => {
                    if let Some(at) = place.map(|row| POINT { x: row.left, y: row.top }).or_else(cursor_position) {
                        widgets.stick_note(&name, at, None);
                    }
                }
                Some(choice) => widgets.note_chose(&name, *choice),
                None => {}
            },
            MenuFor::Recent(file, choices) => match choice.and_then(|row| choices.get(row)) {
                Some(crate::station::RecentChoice::InUse) => {
                    if let Some(path) = crate::station::recent_in_use_file(file) {
                        let on = match menu_on {
                            Some(MenuOn::Widget(hwnd)) => Some(hwnd),
                            _ => menu_panel.and_then(|at| panels.get(at)).map(|panel| panel.window.hwnd),
                        };
                        crate::ui::held::show(path, crate::ui::held::Beside::window(on, place.map(|row| row.top)));
                    }
                }
                Some(crate::station::RecentChoice::NewTag) => name(crate::station::new_tag(&[crate::station::Thing::Recent(file)]), panels, widgets),
                Some(crate::station::RecentChoice::Rename) => {
                    if let Some(naming) = crate::station::renaming(crate::station::Thing::Recent(file)) {
                        name(naming, panels, widgets);
                    }
                }
                Some(choice) => crate::station::recent_chose(file, *choice),
                None => {}
            },
            MenuFor::Many(hits, choices) => {
                match choice.and_then(|row| choices.get(row)) {
                    Some(crate::station::ManyChoice::NewTag) => {
                        let things: Vec<_> = hits.iter().filter_map(|hit| crate::station::Thing::of(*hit)).collect();
                        name(crate::station::new_tag(&things), panels, widgets);
                    }
                    Some(choice) => crate::station::many_chose(&hits, *choice),
                    None => {}
                }
            }
            MenuFor::StationHead(choices, widget) => match choice.and_then(|row| choices.get(row)) {
                // A page chosen: shown on what the menu was opened on.
                Some(crate::station::HeadChoice::Page(page)) => match (widget, menu_panel) {
                    (Some(hwnd), _) => widgets.show_page(hwnd, *page),
                    (None, Some(at)) => {
                        if let Some(panel) = panels.get_mut(at) {
                            panel.tab = *page;
                            crate::station::select::turned(panel.window.hwnd.0 as isize, *page);
                            panel.next_frame = Instant::now();
                        }
                    }
                    (None, None) => {}
                },
                Some(choice) => crate::station::head_chose(*choice, place),
                None => {}
            },
        }
    }

    /// What was chosen of the overlay, in its menu or by one of its buttons (at `place` on the screen): done.
    fn overlay_chosen(&self, choice: OverlayChoice, place: Option<RECT>, panels: &mut [Panel]) {
        match choice {
            OverlayChoice::Settings => {
                for panel in panels.iter_mut().filter(|panel| !panel.stays()) {
                    panel.dismiss();
                }
                settings_window::open_at_overlay(place);
            }
            OverlayChoice::Centre => {
                std::thread::spawn(|| crate::app().centre_overlay());
            }
            OverlayChoice::Lock(locked) => {
                std::thread::spawn(move || crate::app().lock_overlay(locked));
            }
            OverlayChoice::Through(through) => {
                std::thread::spawn(move || crate::app().overlay_through(through));
            }
            OverlayChoice::Close => self.set_overlay(false),
        }
    }
}

/// The panel to open at `edge` of the screen `monitor`: the one up there already, else one hidden (kept from before),
/// else one made (see the top).
/// Whether an edge that holds `part` opens it as the pointer comes to it: what plays, where it is to open only while
/// music plays (`when_playing`), not while none does. The shortcut opens it all the same.
fn edge_opens(part: Option<Part>, when_playing: bool, playing: bool) -> bool {
    !(part == Some(Part::Music) && when_playing && !playing)
}

fn panel_for<'a>(panels: &mut Vec<Panel<'a>>, controller: &'a Controller, monitor: RECT, edge: Edge) -> usize {
    if let Some(at) = panels.iter().position(|panel| panel.at(monitor, edge)) {
        return at;
    }
    if let Some(at) = panels.iter().position(|panel| !panel.is_shown()) {
        return at;
    }
    panels.push(Panel::new(controller).expect("panel window"));
    panels.len() - 1
}

/// A panel open at an edge as the screens changed, to open again where it was: along its edge where it centred, pinned
/// if it was, with the game to bring back.
struct Reopen {
    anchor: POINT,
    edge: Edge,
    pinned: bool,
    game: Option<HWND>,
}

impl Reopen {
    /// The panel `at` open again: at its edge of its screen (the nearest, that one gone; another edge, that one holding
    /// nothing now), as a panel pinned opens as Glance starts; not where the pointer is, which put every panel at one
    /// edge. Another up at that edge of that screen already (two screens become one): that one stays, this one not.
    fn open(self, panels: &mut [Panel], at: usize, now: Instant) {
        let Some(contact) = monitor_at(self.anchor) else { return };
        let edge = panels[at].pinned_edge(self.anchor, contact, Some(self.edge));
        if panels.iter().any(|panel| panel.at(contact.monitor, edge)) {
            return;
        }
        panels[at].open(self.anchor, contact, edge, None, false, now);
        panels[at].pinned = self.pinned && panels[at].is_open();
        panels[at].game = self.game;
    }
}

/// A point as a message carries it (x low, y high: physical px, each within what 16 bits hold).
fn point_param(x: i32, y: i32) -> isize {
    ((y as u16 as u32) << 16 | x as u16 as u32) as isize
}

/// A push as `Controller::pushed` sent it: the edge, and where the pointer was.
fn pushed_from(wparam: WPARAM, lparam: LPARAM) -> (Edge, POINT) {
    (EDGES.get(wparam.0).copied().unwrap_or_default(), lparam_point(lparam))
}

/// Registers this thread's message window `sink` for the mouse's raw input (heard whatever window has the focus):
/// whether it is.
fn hear_mouse(sink: HWND) -> bool {
    let mouse = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: sink };
    unsafe { RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32) }.is_ok()
}

/// Has this thread's message window `sink` hear the mouse while there is no sensors' process to, and no longer once
/// there is (`heard`: whether it does now): whether it does then.
fn hear_as_linked(sink: HWND, heard: bool) -> bool {
    let wanted = !crate::source::linked();
    if wanted == heard {
        return heard;
    }
    if wanted {
        return hear_mouse(sink);
    }
    let mouse = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_REMOVE, hwndTarget: HWND::default() };
    // (Not let go of, it is still heard, and pushes it sees are seen twice.)
    unsafe { RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32) }.is_err()
}

/// Whether a look is up from the panel or a widget (see `ui::look`), not one from search.
fn looking_here(panels: &[Panel], widgets: &crate::widget::Widgets) -> bool {
    crate::ui::look::owner().is_some_and(|owner| panels.iter().any(|panel| panel.window.hwnd == owner) || widgets.owns(owner))
}

/// What may be looked at larger under the pointer, where it is that (see `ui::look`): the window it is on (the panel's,
/// a widget's), and what it is there.
fn looked_under(panels: &[Panel], widgets: &crate::widget::Widgets) -> Option<(HWND, Hit)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
    let at = cursor_position()?;
    let under = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    let mut client = at;
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(under, &mut client) };
    let hit = match panels.iter().find(|panel| panel.window.hwnd == under) {
        Some(panel) => panel.is_shown().then(|| panel.hit_at(client)).flatten(),
        None if widgets.owns(under) => widgets.hit_at(under, client),
        None => None,
    }
    .map(of_thing)?;
    hit.looks().then_some((under, hit))
}

/// The list of things that may be chosen together under the pointer (see `station::select`), where the pointer is
/// over one: the window it is on (the panel's, a widget's), one of its things, the page that window shows, and whether
/// it shows it whole (see `view::lane_whole`).
fn list_under(panels: &[Panel], widgets: &crate::widget::Widgets) -> Option<(HWND, Hit, view::Tab, bool)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
    let at = cursor_position()?;
    let under = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    let mut client = at;
    let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(under, &mut client) };
    match panels.iter().find(|panel| panel.window.hwnd == under) {
        Some(panel) => panel.is_shown().then(|| panel.choosing_at(client)).flatten().map(|hit| (under, hit, panel.tab, view::lane_whole(&panel.hits))),
        None if widgets.owns(under) => widgets.list_at(under, client).map(|hit| (under, hit, widgets.page_of(under), widgets.lane_whole(under))),
        None => None,
    }
}

/// Whether a window of Glance's own other than the panels and widgets is in front (the settings, search, a note open
/// beside the panel): what is typed is its own.
fn own_window_in_front(panels: &[Panel], widgets: &crate::widget::Widgets) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let front = unsafe { GetForegroundWindow() };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(front, Some(&mut process)) };
    process == std::process::id() && !panels.iter().any(|panel| panel.window.hwnd == front) && !widgets.owns(front)
}

/// `hit` on the window `window` (the panel's, a widget's) looked at larger (see `ui::look`), beside it and in its skin,
/// with the others there that may be, had by the arrows: a look up from it shows it, those others had by the arrows as
/// they show now (scrolled to, of another list). `among_chosen`, with things chosen together there (see
/// `station::select`): those alone had by the arrows, in their list's order, from it where it is among them, else from
/// the first of them.
fn look_at(panels: &[Panel], widgets: &crate::widget::Widgets, window: HWND, hit: Hit, among_chosen: bool) {
    let (looks, beside, look) = match panels.iter().find(|panel| panel.window.hwnd == window) {
        Some(panel) => (panel.looks(), panel.placement.as_ref().map(|placement| placement.panel), panel.menu_look()),
        None => (widgets.looks(window), widgets.rect_of(window), widgets.look_of(window)),
    };
    let lang = panels[0].lang;
    let chosen = if among_chosen { crate::station::select::in_window(window.0 as isize) } else { Vec::new() };
    let (items, hit): (Vec<crate::ui::look::Item>, Hit) = match chosen.first() {
        Some(&first) => {
            let rect = |one: Hit| looks.iter().find(|(shown, _)| *shown == one).map(|(_, rect)| *rect);
            (chosen.iter().filter_map(|&one| view::looked_at(one, rect(one), lang)).collect(), if chosen.contains(&hit) { hit } else { first })
        }
        None => (looks.iter().filter_map(|&(hit, rect)| view::looked_at(hit, Some(rect), lang)).collect(), hit),
    };
    let Some(at) = items.iter().position(|item| item.key == hit.key()) else { return };
    if crate::ui::look::up_for(window) {
        return crate::ui::look::show_among(items, hit.key());
    }
    let skin = look.skin.unwrap_or(crate::ui::theme::Skin::Fluent);
    crate::ui::look::open(crate::ui::look::Opening { items, at, owner: window.0 as isize, beside, skin, dark: look.dark, frost: look.frost, tell: None });
}

fn lparam_point(lparam: LPARAM) -> POINT {
    POINT { x: (lparam.0 & 0xFFFF) as u16 as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32 }
}

enum Phase {
    Hidden,
    Open {
        /// The pointer has been on the panel since it opened. Until then
        /// moving elsewhere does not close it (it may have been opened from
        /// the tray, far from it).
        entered: bool,
        outside_since: Option<Instant>,
        dragging: bool,
    },
    Closing,
}


struct Placement {
    contact: Contact,
    /// Where along the edge the panel centres: the pointer where it was
    /// opened, or the middle of the work area.
    anchor: POINT,
    /// Its window: the screen it opens on (the whole desktop, away from the edge), all the while it is up. The panel
    /// is drawn in it where it is, laid out, sized and let go, and the window is not moved or sized: made smaller or
    /// larger where it shows, its corner moved, and what is drawn moved within it, the two come to the screen a frame
    /// of the compositor's apart, whichever is done first (the panel flashed out where it was, or showed where it was
    /// not, as it was sized and let go). Only the panel takes the pointer (see `track`).
    window: RECT,
    /// What is drawn in the window: the panel and its shadow's room.
    painted: RECT,
    /// The panel at rest, and the pointer's leeway around it (physical px).
    panel: RECT,
    reach: RECT,
    /// Its buttons' row outside it, where it has one (what plays as a strip, as low as its keys: see `Rack`), on the
    /// screen (physical px), and whether under it.
    rack: Option<(RECT, bool)>,
    /// Physical px per DIP: the monitor's scale, times the zoom of a panel
    /// too large for its screen.
    px: f32,
    /// Moved away from the edge: how far across and down the room on its
    /// screen's work area it is (see `PanelAt`).
    floating: Option<(f32, f32)>,
    /// The corner held while it is dragged, wherever that is.
    held: Option<Held>,
    /// Where the pointer opened it (a push into the edge, a rest on the seam): within its reach till it is moved
    /// away from the edge (see `place`); none, opened by hand (the shortcut, the tray), from anywhere.
    came_from: Option<POINT>,
    /// Let go off where it is to be (against an edge, or partly off its screen): where its corner was let go (physical
    /// px), and when, as it glides from there to its place (see `HOMING`, `place`).
    homing: Option<(POINT, Instant)>,
}

/// A corner of the panel held where it is (physical px): its left or
/// right, its top or bottom.
#[derive(Clone, Copy, PartialEq)]
struct Held {
    at: POINT,
    right: bool,
    bottom: bool,
}

/// A drag of the pinned panel: where the pointer was and the panel was as
/// it began (physical px), and its size then; which edges it holds (none:
/// the bar, to move it); and whether it has been sized since.
#[derive(Clone, Copy)]
struct PanelDrag {
    from: POINT,
    rect: RECT,
    size: f32,
    /// What plays: the room it was given as the drag began (DIPs, at the panel's size 1).
    room: (f32, f32),
    edges: Edges,
    sized: bool,
    /// The lane whose head it was taken by (its place among the opening's lanes): pulled off, that lane alone is torn
    /// off (see `head_at`).
    lane: Option<usize>,
}

/// A limit a panel sized by its edges stops at.
#[derive(Clone, Copy, PartialEq)]
enum Limit {
    /// The smallest size there is.
    Smallest,
    /// The largest size there is.
    Largest,
    /// As large as its screen holds.
    Screen,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Edges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl Edges {
    fn any(self) -> bool {
        self.left || self.right || self.top || self.bottom
    }
}

/// How near its edge the pointer sizes the pinned panel rather than
/// pressing what is there (DIPs on the screen, however large the panel is drawn).
const EDGE: f32 = 6.0;
/// How far along an edge from a corner the pointer sizes the panel by both
/// of the corner's edges at once (DIPs on the screen): a corner is easier to take than a
/// square of `EDGE` each way.
const CORNER: f32 = 20.0;

/// How far the pointer moves a pressed panel before the panel moves with it
/// (DIPs): a press that wanders less is a press.
const MOVE_FROM: f32 = 8.0;

/// How near its screen's edge a panel let go is taken back to the edge, to
/// open from it again (DIPs).
const DOCK: f32 = 24.0;

/// What a drag let go leaves to keep of where the panel is.
enum Kept {
    /// Where it was: pressed and let go, or sized against the edge.
    Unchanged,
    /// Moved away from the edge, to stay there.
    At(PanelAt),
    /// Moved back against the edge: it opens from there again.
    Docked,
}

/// The pointer's shape over edges `edges` of what is dragged by them (none: the plain arrow, as over a window,
/// which is moved by its body all the same: the shape says what a press does where it is, and over the readings,
/// a list among them, a press does what it does over any window).
pub(crate) fn sizing(left: bool, right: bool, top: bool, bottom: bool) -> windows::core::PCWSTR {
    use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE};
    match (left || right, top || bottom) {
        (true, true) if left == top => IDC_SIZENWSE,
        (true, true) => IDC_SIZENESW,
        (true, false) => IDC_SIZEWE,
        (false, true) => IDC_SIZENS,
        (false, false) => IDC_ARROW,
    }
}

fn point_at(window: &Window, edges: Edges) {
    window.point(sizing(edges.left, edges.right, edges.top, edges.bottom));
}

/// The desktop behind the window, captured as the panel opened (or again
/// and again, with live refraction), and what it means for the glass.
struct Behind {
    digest: u64,
    /// The luminance behind the panel: its mean and spread.
    tone: (f32, f32),
    /// The capture, kept: where it was taken on screen places it under the
    /// panel wherever the panel has since grown or moved to.
    capture: Capture,
    /// The capture as drawn, and the physical pixels per DIP it was made
    /// for: made again when the zoom changes, or the device was lost.
    bitmap: Option<(ID2D1Bitmap1, f32)>,
    taken: Instant,
}

impl Behind {
    fn new(capture: Capture, tone: (f32, f32), now: Instant) -> Self {
        Behind { digest: capture.digest, tone, capture, bitmap: None, taken: now }
    }

    /// The capture as drawn at `px` physical pixels a DIP (made again at another zoom, from the same pixels), placed
    /// so that the panel's corner, `corner` from the corner of what it is
    /// painted in (`window`), is where the panel rests on screen (the window may have moved or grown since the capture
    /// was taken); as `render::Picture::backdrop` takes it.
    fn backdrop(&mut self, dc: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext, px: f32, window: RECT, corner: (f32, f32)) -> Option<(&ID2D1Bitmap1, Vector2, u64, f32)> {
        if self.bitmap.as_ref().is_none_or(|(_, made_for)| *made_for != px) {
            self.bitmap = match self.bitmap.take() {
                Some((made, _)) => self.capture.at_scale(dc, &made, px),
                None => self.capture.bitmap(dc, px),
            }
            .ok()
            .map(|bitmap| (bitmap, px));
        }
        let from = self.capture.rect;
        let at = Vector2 { X: (window.left - from.left) as f32 / px + corner.0, Y: (window.top - from.top) as f32 / px + corner.1 };
        Some((&self.bitmap.as_ref()?.0, at, self.digest, px))
    }
}

/// A capture of the desktop behind the panel, asked for: for which
/// `Panel::generation`, and whether it is taken again where the panel now is
/// (the panel kept out of it; its theme following), else refreshed in place.
struct PanelRequest {
    generation: u64,
    /// Menus shown and gone as it was asked for (see `menu::SHOWN`).
    menus: u64,
    afresh: bool,
}

impl crate::ui::life::Lives for Panel<'_> {
    fn device(&self) -> &Rc<Gfx> {
        &self.gfx
    }

    fn showing(&mut self) -> &mut Option<crate::ui::life::Showing> {
        &mut self.showing
    }

    /// Its surface, its layers (and the turn from one layout into another: opened again, it is laid out afresh), the
    /// desktop behind it; its scene rests.
    fn let_go_of_shown(&mut self) {
        if let Some(surface) = &mut self.surface {
            surface.release(&self.gfx);
        }
        self.layers.release();
        self.music.release();
        self.music_layer.release();
        self.music_ground.release();
        self.turn.release();
        self.behind = None;
        if let Some(scene) = &mut self.backdrop {
            scene.rest();
        }
    }

    /// Its scene of what is behind it, and its surface.
    fn let_go_of_kept(&mut self) {
        self.backdrop = None;
        self.surface = None;
    }
}

/// The panel and its window, owned by the input thread.
struct Panel<'a> {
    controller: &'a Controller,
    gfx: Rc<Gfx>,
    /// Counted as shown on its device while it is (see `life`).
    showing: Option<crate::ui::life::Showing>,
    window: Window,
    /// None after the device was lost, until it is made again on the new one.
    surface: Option<Surface>,
    layers: PanelLayers,
    /// What plays, drawn whole where the edge it opened from holds it.
    music: crate::ui::music::Music,
    /// The layer what plays is drawn in, anew at each frame, and how many frames it has drawn. (Not straight onto the
    /// surface: text drawn straight onto it comes out a little differently in each place of the compositor's atlas
    /// the frames go to, and shook by a pixel frame by frame; a layer is drawn in its own place and put on whole
    /// pixels, as a widget's is.)
    music_layer: crate::ui::gfx::Layer,
    music_frames: u64,
    /// The skin's ground under what plays, where it is drawn on the skin (see `prefs::MusicGround`).
    music_ground: render::GroundLayers,
    phase: Phase,
    /// 0 at rest on screen, 1 slid out.
    shift: Transition,
    opacity: Transition,
    placement: Option<Placement>,
    /// What is shown and how, as the settings have it (the widgets draw by it too); and as the panel draws what it
    /// shows (see `Prefs::holding`).
    prefs: Prefs,
    drawn: Prefs,
    skin: Skin,
    theme: Theme,
    lang: Lang,
    edge: Edge,
    /// What it shows: the component the edge it opened from holds.
    part: Part,
    /// The columns chosen in the settings; none, as few as fit.
    columns: Option<usize>,
    /// It opens as the AI component's dock (see `AiForm`), where there are sources to dock.
    docked: bool,
    /// The size chosen for its screen, 1 as designed.
    size: f32,
    /// The screen it is on, by the name that stays its own (see `screens`): its size is that screen's.
    screen: Option<String>,
    /// Refresh the desktop behind the glass while the panel is open.
    live: bool,
    behind: Option<Behind>,
    /// When live refraction last tried to take the desktop.
    tried_behind: Instant,
    frost: f32,
    /// How far its lists are scrolled (see `view::Scrolls`).
    scrolls: view::Scrolls,
    /// The choices over its station's page, as they were last drawn (see `view::show_choice`).
    choice_shown: view::ChoiceShown,
    /// Its station's page shown (see `view::Tab`).
    tab: view::Tab,
    hover: Option<Hit>,
    /// What the pointer pressed on it and holds down (drawn smaller while the pointer is on it: see `hold_down`).
    held_down: Option<Hit>,
    /// The preview's shortcut said on what the pointer rests on (see `view::Hint`).
    hint: view::Hint,
    /// What is under the pointer said under it (see `hover_at`): taken away as the pointer leaves it, the panel goes,
    /// or what is under the pointer changes without it moving (see `hover_again`).
    saying: bool,
    /// The card beside it shown, of what the pointer rests on (see `follow_card`), and what that is.
    carding: bool,
    resting: crate::ui::hover_card::Resting,
    /// What the card to be held as it shows is of (see `hover_card::hold`): the weather's, its spot pressed.
    holding: Option<Hit>,
    /// The event whose card was last up from it as the pointer rested on its row (see `follow_event`): put away while
    /// the pointer stays there, not shown again till it has left.
    eventing: Option<u64>,
    /// The pointer on the output's name, resting there and leaving: the sound's page opened and closed so (see
    /// `outputs::Rest`).
    sound_rest: crate::ui::outputs::Rest,
    /// The pointer on the button by this PC's time, resting there and leaving: the hidden icons opened and closed so
    /// (see `hidden_icons`).
    tray_rest: crate::ui::outputs::Rest,
    /// The pointer on the name of the PC shown, resting there and leaving: the list of the PCs opened and closed so
    /// (asked of the input loop, which holds the menu: `pcs_hover`). Where that list is up from it, on the screen
    /// (`pcs_up`, told by the loop).
    pcs_rest: crate::ui::outputs::Rest,
    pcs_up: Option<RECT>,
    /// The pointer on its way from the name to the list of the PCs, while that is up (see `outputs::Way`).
    pcs_way: crate::ui::outputs::Way,
    /// What it lights looked at again as the pointer's way to a page runs out (see `outputs::WayLook`).
    way_look: crate::ui::outputs::WayLook,
    pcs_hover: Option<bool>,
    /// Pinned open: the pointer leaving, or a press elsewhere, does not
    /// close it; unpinning, the shortcut or the tray's settings do.
    pinned: bool,
    /// Its music asked to be shown over the whole of its screen (see `Widgets::open_full`): on which screen.
    full_asked: Option<Contact>,
    /// A game holding the screen in exclusive fullscreen when the panel
    /// opened over it, which sent it to the background: brought back when
    /// the panel has closed, unless a press elsewhere closed it.
    game: Option<HWND>,
    /// The panel as it opened, held while it is up (laid out afresh at the
    /// next frame when `None`), and the settings it was made for.
    opening: Option<arrange::Opening>,
    /// Whether the game was asked for, and turned off, by hand, as `opening` was laid out: its lane comes or goes
    /// with them (see `arrange`).
    game_at: (bool, bool),
    /// The AI component's lanes' heights as `opening` was laid out for them (see `arrange_lanes`).
    ai_heights: Vec<(String, arrange::Heights)>,
    /// What a panel laid out afresh while up (the settings changed) still
    /// holds from before: a volume unplugged stays until it closes.
    held: Option<Seen>,
    style: String,
    /// Where clicks and wheel turns land, from the panel's corner, and
    /// where that corner is in the window (DIPs).
    hits: Vec<HitBox>,
    /// Those of `hits` that move with the charts' paper, as they were last drawn (see `render::Drawn::moving`).
    moving: Vec<HitBox>,
    /// Where each thing on its station has its face, as `hits` are (see `view::faces`).
    faces: Vec<(Hit, view::Rect)>,
    /// Where its settings' button was as the settings were asked from it, while they are (see `settings_here`).
    settings_from: Option<RECT>,
    corner: (f32, f32),
    /// Sized by hand in a frame since it was last drawn at rest (see `Gfx::settle`).
    was_sized: bool,
    /// Laid out anew in other columns, it turns into the new layout (see `render::Turn`).
    turn: render::Turn,
    /// The PC paired with this one it shows (see `pcs`), by its fingerprint: none, this PC. Since when, and how tall its
    /// page is (DIPs: the readings', as it came).
    pc: Option<String>,
    pc_since: Instant,
    pc_tall: u32,
    pc_wide: u32,
    /// How lit the PC shown's readings are drawn, as they fade (none: as they are, the PC just turned to).
    pc_lit: Option<LitFade>,
    /// The PCs its bar showed as it was last drawn (none paired: none).
    pcs_shown: Option<view::Pcs>,
    /// What it showed as it was turned to another PC, to slide from as it is next drawn; and the slide under way.
    slide_from: Option<SlideFrom>,
    slide: Option<render::Slide>,
    /// What its opening was laid out for: the PC it shows, and whether that PC's page (see `arrange_lanes`).
    laid_for: Option<(Option<String>, bool)>,
    /// A touchpad's swipe turning it to another PC (see `wheel_pcs`).
    swipe: Swipe,
    /// What it drew as a thing was carried off its station (see `render::Away`).
    away: render::Away,
    /// What its station showed as it was last drawn, and the lanes it was drawn with, laid out how: changed since
    /// (something came from a device nearby, or begins to, or was put on it or taken off, pinned or not), it turns from
    /// how that was drawn (none: not drawn since it opened).
    station_was: Option<(crate::station::Drawn, Vec<view::Lane>, Layout)>,
    /// The bar, from the panel's corner (DIPs): a pinned panel is dragged by it.
    bar: view::Rect,
    /// Torn off as it was dragged: the widget to make (its form, scale and
    /// corner on the screen, where the hand holds it from that corner, its size, the one lane it shows, where it
    /// was taken by that lane's head, and the PC it shows, where it showed another).
    #[allow(clippy::type_complexity)]
    tear: Option<(Form, f32, POINT, POINT, (f32, f32), Option<String>, Option<String>)>,
    /// What plays torn off its lane as it was dragged: the music widget to make (its size, DIPs, its corner on the
    /// screen, and where the hand holds it from that corner). The panel stays.
    tear_music: Option<((f32, f32), POINT, POINT)>,
    /// Torn off: to go once the widget is drawn.
    torn: bool,
    /// The presses the sensors' process had told when the panel last looked (one told since is a press, however
    /// short, as the panel is open).
    presses_seen: u64,
    /// The presses on it (or its menu) seen when it last looked, those of them not yet matched by one the sensors'
    /// process told, and whether a button was down then (where that process is not there to tell presses).
    ours_seen: u64,
    ours_owed: u64,
    was_down: bool,
    /// Whether a menu of its own is up (see `stays`).
    menu_up: bool,
    /// A drag of the pinned panel under way.
    drag: Option<PanelDrag>,
    /// The largest size the panel still grows to on its screen (see
    /// `arrange::largest`), as it was last laid out.
    largest: f32,
    /// While it is sized by its edges: the size it is at, and the limit
    /// the pointer is past, if it is (shown on it as it is dragged).
    sizing: Option<(f32, Option<Limit>)>,
    /// How much its buttons' row outside it shows, and its size said as it is sized (with what it said last, to say it
    /// as it goes): each coming and going as a hover's ground does.
    rack_seen: crate::ui::motion::Transition,
    badge_seen: crate::ui::motion::Transition,
    badge_last: Option<(f32, Option<Limit>)>,
    /// The presses on its edges, to tell a double click on them: the panel back to its own size (see `restore`).
    edge_clicks: crate::ui::keys::Clicks,
    /// The pointer on the words written on it (see `hand_on_words`).
    on_words: crate::ui::hand::OnWords,
    /// Going back to its own size, an edge double-clicked: since when, from what size to what, the edges pressed (the
    /// corner across from them stays where the panel was moved away from its edge), and where it was then.
    restoring: Option<(Instant, f32, f32, Edges, RECT)>,
    /// What plays, sized by its edges: the room the hand gives it (DIPs, at the panel's size 1), till it is kept.
    sized_room: Option<(f32, f32)>,
    /// What plays let go after it was sized: settling from the room the hand gave it to the room its layout is right
    /// in, its edges held as the drag held them (see `music_sized_to`): since when, the drag, from, to.
    music_settle: Option<(Instant, PanelDrag, (f32, f32), (f32, f32))>,
    /// A thing on its station pressed (see `station::select::Press`): dragged off it once moved far enough (see
    /// `shelf_moved`), else pressed as it is let go.
    shelf_press: Option<crate::station::select::Press>,
    /// A thing on its station dragged off it, to be lifted off its room as the panel is next drawn (see `carry`): it,
    /// all that goes with it (it first: what is chosen with it), the drag's number, and where it was pressed.
    lifting: Option<(Hit, Vec<Hit>, u64, POINT)>,
    /// A thing kept at hand pressed: moved among them, or opened as it is let go (see `station::apps::Moving`).
    apps: crate::station::apps::Moving,
    /// Where the pointer last was over it (physical px in its window): what is under it found again as what is drawn
    /// moves under a pointer that stays.
    pointer: Option<POINT>,
    /// Pressed since the settings last came in front: over them, in use (see the frame loop).
    forward: bool,
    /// A note pressed (by its file's name), where the pointer was, and where its card is (physical px on the screen):
    /// pulled, it is stuck on the desktop under the hand, lifted off its card; let go on it, it is opened beside.
    note_press: Option<(String, POINT, RECT)>,
    /// The sound's track is being slid along.
    sliding: Option<crate::playing::Slider>,
    /// A list's bar's thumb is being dragged along it (see `view::Thumb`).
    scrolling: Option<view::Thumb>,
    /// Its sliders' knobs' dots, easing (see `thumb::Dots`).
    thumbs: crate::ui::thumb::Dots<Hit>,
    /// The desktop behind the glass is to be taken again (the panel moved
    /// or grew past what was taken).
    recapture: bool,
    /// A capture of the desktop behind under way on another thread (see
    /// `take_behind`).
    capturing: Option<PanelRequest>,
    /// Without live refraction, a frame taken: till when another is looked for before the scene rests (see
    /// `collect_behind`).
    look_again: Option<Instant>,
    /// Counts what makes a capture under way of no use: the panel closing,
    /// the settings coming in front of it.
    generation: u64,
    /// The last capture asked for came back with nothing: when.
    failed_behind: Option<Instant>,
    /// What is behind it, put together live where no one sees it (see
    /// `scene`), once it has been taken again while the panel is up.
    backdrop: Option<crate::ui::scene::Scene>,
    /// The screens changed while the panel was dragged: seen to as it is
    /// let go.
    screens_missed: bool,
    /// A drag ended with the button already up (seen by the timer): the
    /// button's release, still to come, is the drag's, not a click.
    /// The time its lists' scrolling is stepped by each frame (see `motion::Paced`).
    paced: crate::ui::motion::Paced,
    /// When the panel is next drawn: at once while anything on it is in
    /// motion beyond the charts' creep.
    next_frame: Instant,
}

impl<'a> Panel<'a> {
    fn new(controller: &'a Controller) -> windows::core::Result<Self> {
        // (Drawn first on the main screen's device: it takes up its own screen's as it opens, see `follow_device`.)
        let gfx = gfx::for_main_screen()?;
        let window = Window::new()?;
        // Its window holds its screen (see `Placement::window`): not a program in full screen there, which the shell
        // would make way for (the taskbar hidden).
        unsafe { windows::Win32::UI::WindowsAndMessaging::SetPropW(window.hwnd, windows::core::w!("NonRudeHWND"), Some(windows::Win32::Foundation::HANDLE(1 as _)))? };
        let surface = Some(Surface::new(&gfx, window.hwnd)?.clipped());
        let mut panel = Panel {
            controller,
            gfx,
            window,
            surface,
            layers: PanelLayers::default(),
            music: crate::ui::music::Music::default(),
            music_layer: crate::ui::gfx::Layer::default(),
            music_ground: render::GroundLayers::default(),
            music_frames: 0,
            showing: None,
            phase: Phase::Hidden,
            shift: Transition::settled(1.0),
            opacity: Transition::settled(0.0),
            placement: None,
            prefs: Prefs::default(),
            drawn: Prefs::default(),
            skin: Skin::Paper,
            theme: Theme::new(Skin::Paper, false),
            lang: Lang::En,
            edge: Edge::Right,
            part: Part::Monitor,
            columns: None,
            docked: false,
            size: 1.0,
            screen: None,
            live: false,
            behind: None,
            tried_behind: Instant::now(),
            frost: 0.0,
            scrolls: view::Scrolls::default(),
            choice_shown: view::ChoiceShown::default(),
            tab: view::Tab::default(),
            hover: None,
            held_down: None,
            hint: view::Hint::default(),
            saying: false,
            carding: false,
            holding: None,
            eventing: None,
            resting: Default::default(),
            sound_rest: Default::default(),
            tray_rest: Default::default(),
            pcs_rest: Default::default(),
            pcs_up: None,
            pcs_way: Default::default(),
            way_look: Default::default(),
            pcs_hover: None,
            pinned: false,
            full_asked: None,
            game: None,
            opening: None,
            game_at: (false, false),
            ai_heights: Vec::new(),
            held: None,
            style: String::new(),
            hits: Vec::new(),
            moving: Vec::new(),
            faces: Vec::new(),
            settings_from: None,
            corner: (0.0, 0.0),
            was_sized: false,
            turn: render::Turn::default(),
            pc: None,
            pc_since: Instant::now(),
            pc_tall: 0,
            pc_wide: 0,
            pc_lit: None,
            pcs_shown: None,
            slide_from: None,
            slide: None,
            laid_for: None,
            swipe: Swipe::default(),
            away: render::Away::default(),
            station_was: None,
            bar: view::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
            tear: None,
            tear_music: None,
            torn: false,
            presses_seen: 0,
            ours_seen: 0,
            ours_owed: 0,
            was_down: false,
            menu_up: false,
            drag: None,
            largest: SIZES.1,
            sizing: None,
            edge_clicks: crate::ui::keys::Clicks::default(),
            on_words: Default::default(),
            restoring: None,
            rack_seen: crate::ui::motion::Transition::settled(0.0),
            badge_seen: crate::ui::motion::Transition::settled(0.0),
            badge_last: None,
            sized_room: None,
            music_settle: None,
            shelf_press: None,
            lifting: None,
            apps: Default::default(),
            pointer: None,
            forward: false,
            note_press: None,
            sliding: None,
            scrolling: None,
            thumbs: crate::ui::thumb::Dots::new(),
            recapture: false,
            capturing: None,
            look_again: None,
            generation: 0,
            failed_behind: None,
            backdrop: None,
            screens_missed: false,
            paced: Default::default(),
            next_frame: Instant::now(),
        };
        panel.restyle();
        Ok(panel)
    }

    fn is_shown(&self) -> bool {
        !matches!(self.phase, Phase::Hidden)
    }

    /// Whether it is up at `edge` of the screen `monitor` (not moved away from it): the panel of that edge.
    fn at(&self, monitor: RECT, edge: Edge) -> bool {
        self.is_shown() && self.edge == edge && !self.floating() && self.placement.as_ref().is_some_and(|placement| placement.contact.monitor == monitor)
    }

    fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Open { .. })
    }

    /// Where it is up at its edge: along it where it centres, and the edge (none, moved away from it, or hidden).
    fn place(&self) -> Option<(POINT, Edge)> {
        self.placement.as_ref().filter(|_| self.is_shown() && !self.floating()).map(|placement| (placement.anchor, self.edge))
    }

    /// Where it is up at its edge: its screen, its edge, and the panel at rest (physical px) (none, moved away from it,
    /// or hidden).
    fn at_edge(&self) -> Option<(RECT, Edge, RECT)> {
        self.placement.as_ref().filter(|_| self.is_shown() && !self.floating()).map(|placement| (placement.contact.monitor, self.edge, placement.panel))
    }

    /// The settings changed: what is shown, and how.
    fn restyle(&mut self) {
        self.next_frame = Instant::now();
        let config = self.controller.config.lock().unwrap();
        self.prefs = Prefs::resolve(&config.view, &self.controller.known_modules());
        self.drawn = self.prefs.clone().holding(self.part).laid_across(self.lays_across());
        self.columns = match self.part {
            Part::Workbench => config.workbench_columns,
            Part::Ai => config.ai_columns,
            Part::Monitor | Part::Music => config.columns,
        };
        self.docked = self.part == Part::Ai && config.ai_form == crate::settings::AiForm::Dock;
        // Mid-drag, the size is the drag's; going back to its own size, the way there's.
        if self.drag.is_none() && self.restoring.is_none() {
            self.size = config.size_on(self.part, self.screen.as_deref());
        }
        let skin = Skin::named(&config.skin);
        // Up, and now a skin that sees the desktop: it is taken behind the
        // panel as it is now (one taken for another skin, or none, would not
        // fit it).
        if skin != self.skin && skin.sees_backdrop() && self.is_shown() {
            self.recapture = true;
        }
        // A skin that does not see the desktop: its scene, what was taken with it, and a taking awaited let go of (made
        // again as one that does is chosen, as a panel that never saw it has none).
        if !skin.sees_backdrop() {
            self.backdrop = None;
            self.behind = None;
            self.capturing = None;
        }
        self.skin = skin;
        let live = config.live && self.skin.sees_backdrop();
        // No longer live: its scene let go of, and the desktop's capture with it where no other holds it (kept, it held
        // the desktop's whole size of the card's memory with nothing shown live; opened, the panel takes what is behind
        // it once, as one never live does).
        if self.live && !live {
            self.backdrop = None;
            self.capturing = None;
        }
        self.live = live;
        drop(config);
        // What is shown, and how, changed: it is laid out anew. The
        // process list's order (sorted from the panel itself) changes no
        // lane's size, and leaves it be.
        let mut sized = self.drawn.clone();
        sized.processes.sort = Default::default();
        let style = format!("{} {:?} {} {} {:?} {}", serde_json::to_string(&self.edge).unwrap_or_default(), self.columns, self.docked, self.size, self.skin, serde_json::to_string(&sized).unwrap_or_default());
        if style != self.style {
            self.style = style;
            // A second change before a frame laid it out keeps what the
            // first took from the opening.
            if let Some(opening) = self.opening.take().filter(|_| self.is_shown()) {
                self.held = Some(opening.seen);
            }
        }
        self.lang = Lang::resolve(self.prefs.language);
        self.exclude();
        self.dress();
    }

    /// Left out of what widgets see behind them while a widget torn off it
    /// takes its place (it is going, and the widget is above it meanwhile).
    fn exclude(&mut self) {
        crate::ui::scene::leave_out(self.window.hwnd, self.is_shown() && self.torn);
    }

    /// Picks the theme, and how frosted the glass is, for the skin and the
    /// desktop behind the panel.
    fn dress(&mut self) {
        let behind = self.behind.as_ref().map(|behind| behind.tone);
        let dark = theme::is_dark(self.prefs.theme, behind.map(|(mean, _)| mean));
        self.theme = Theme::new(self.skin, dark);
        self.frost = behind.map_or(0.0, |(mean, spread)| skins::frost(mean, spread, dark));
        // (The page beside it, where one is up, follows as the panel is next placed in its skin: see `follow_beside`.)
    }

    /// Opens the panel as the shortcut and the tray do: where it was moved
    /// away from the edge, if it was (pinned again if it was), or at the
    /// pointer.
    fn open_by_hand(&mut self, now: Instant) {
        let panel_at = self.controller.config.lock().unwrap().panel_at;
        if let Some(PanelAt { at, screen: (x, y), locked }) = panel_at {
            let point = POINT { x, y };
            if let Some(contact) = monitor_at(point) {
                let was_shown = self.is_shown();
                self.open(point, contact, self.edge_for(point, contact), Some(at), false, now);
                // Opened there, pinned there if it was; one picked up on its
                // way out (opened from the edge) stays as it was.
                if !was_shown && self.is_open() {
                    self.pinned = locked;
                }
            }
        } else if let Some((cursor, contact)) = cursor_position().and_then(|cursor| Some((cursor, monitor_at(cursor)?))) {
            self.open(cursor, contact, self.edge_for(cursor, contact), None, false, now);
        }
    }

    /// The edge the panel opens from on `contact`'s screen when nothing
    /// pushed into one (the shortcut, the tray): of those that open one
    /// there, the nearest to `point`; where none does, the one a panel
    /// opened so shows (see `Places::by_hand`).
    /// The edge a panel pinned at `point` opens at again: the one it was pinned at (`kept`), where that one still
    /// opens a panel on its screen; else the nearest that does. (By the point alone, a panel opened in the middle of
    /// its edge, the screen's middle, came back at whichever edge was nearest it: the top, on a wide screen.)
    fn pinned_edge(&self, point: POINT, contact: Contact, kept: Option<Edge>) -> Edge {
        let lit = {
            let config = self.controller.config.lock().unwrap();
            crate::screens::lit(&config.edges.places, contact.monitor)
        };
        kept.filter(|edge| lit.has(*edge)).unwrap_or_else(|| self.edge_for(point, contact))
    }

    fn edge_for(&self, point: POINT, contact: Contact) -> Edge {
        self.controller.by_hand_at(point, contact).0
    }

    /// Opens the panel on `contact`'s screen: along its `edge` at `cursor`,
    /// or `floating` where it was moved to (see `Placement::floating`).
    /// (`pushed`: opened by the pointer at the edge, a push into it or a rest on its seam; else by hand, the pointer
    /// anywhere.)
    fn open(&mut self, cursor: POINT, contact: Contact, edge: Edge, floating: Option<(f32, f32)>, pushed: bool, now: Instant) {
        if self.controller.history.latest().is_none() {
            return;
        }
        // (Up already: it stays as it is. Each edge has a panel of its own: another edge's opens beside it.)
        if self.is_open() {
            return;
        }
        if pushed {
            crate::ui::settings_window::guide::saw(crate::ui::settings_window::guide::Saw::Pushed);
        }
        // (The wireless devices' batteries read afresh for it, each asked now: shown as they come.)
        crate::wireless::ask();
        let began = Instant::now();
        let mut taking = Duration::ZERO;
        // A reopening during the way out picks the panel up where it is.
        if !self.is_shown() {
            self.edge = edge;
            self.screen = crate::screens::id_of(contact.monitor);
            // What that edge holds (where it holds nothing, opened by hand: what a panel opened so shows).
            self.part = {
                let places = &self.controller.config.lock().unwrap().edges.places;
                self.screen.as_deref().and_then(|id| places.part(id, edge)).unwrap_or(places.by_hand().1)
            };
            self.restyle();
            // A new opening is laid out for what the machine shows now.
            self.opening = None;
            self.held = None;
            // (On this PC: see `dismiss`. The PCs paired asked how they are, for its list of them.)
            self.slide = None;
            self.slide_from = None;
            if self.part == Part::Monitor && !crate::pcs::listed().is_empty() {
                crate::pcs::hello();
            }
            let work = contact.work;
            let anchor = match self.controller.config.lock().unwrap().anchor {
                Anchor::Pointer => cursor,
                Anchor::Center => POINT { x: (work.left + work.right) / 2, y: (work.top + work.bottom) / 2 },
            };
            // (Away from the edge, it may be sized past its screen, and let go on another: see `Placement::window`.)
            let window = if floating.is_some() { crate::mouse::desktop() } else { contact.monitor };
            self.placement = Some(Placement {
                contact,
                anchor,
                window,
                painted: RECT::default(),
                panel: RECT::default(),
                reach: RECT::default(),
                rack: None,
                px: contact.scale,
                floating,
                held: None,
                came_from: pushed.then_some(cursor),
                homing: None,
            });
            self.window.place(window);
            self.scrolls.reset();
            self.hover = None;
            self.game = exclusive_fullscreen().then(|| unsafe { GetForegroundWindow() }).filter(|game| !game.is_invalid());
            self.shift.jump(1.0);
            self.opacity.jump(0.0);
            self.arrange();
            // The desktop where the panel will be, taken while the window is
            // still hidden.
            if self.skin.sees_backdrop() {
                let placement = self.placement.as_ref().unwrap();
                // Unreadable (the lock screen): the glass goes without. All
                // the screen the panel may grow into while it is up: the
                // strip along its edge (it grows along it, never across).
                let (monitor, painted) = (placement.contact.monitor, placement.painted);
                let area = match (placement.floating, self.edge) {
                    (Some(_), _) => painted,
                    (None, Edge::Left | Edge::Right) => RECT { top: monitor.top, bottom: monitor.bottom, ..painted },
                    (None, Edge::Top) => RECT { left: monitor.left, right: monitor.right, ..painted },
                };
                let taken = Instant::now();
                self.behind = Capture::take(area).and_then(|capture| {
                    let tone = capture.luminance(placement.panel, placement.px)?;
                    Some(Behind::new(capture, tone, now))
                });
                taking = taken.elapsed();
                // None readable (the lock screen): taken again once a second
                // has passed.
                if self.behind.is_none() {
                    self.failed_behind = Some(now);
                    self.recapture = true;
                }
                self.dress();
            }
        }
        self.phase = Phase::Open { entered: false, outside_since: None, dragging: false };
        // Presses from before it opened are no press elsewhere (what was seen of them is otherwise as old as the
        // last look while it was away, which may be long ago: opened by the shortcut, it closed at once).
        self.forget_presses();
        self.controller.set_seen(&self.controller.shown, true);
        self.exclude();
        // Away from the edge it has nowhere to slide from: it fades in. (With motion reduced, quickly.)
        if crate::ui::motion::reduced() {
            self.shift.jump(0.0);
            self.opacity.retarget(1.0, crate::ui::motion::REDUCED, crate::ui::motion::LINEAR, now);
        } else if self.floating() {
            self.shift.jump(0.0);
            self.opacity.retarget(1.0, OPEN_FADE, crate::ui::motion::LINEAR, now);
        } else {
            self.shift.retarget(0.0, OPEN.0, OPEN.1, now);
            self.opacity.retarget(1.0, OPEN_FADE, crate::ui::motion::LINEAR, now);
        }
        // (Its window holds its screen: a click off the panel, as it shows, is for what is under it.)
        let off = self.placement.as_ref().zip(cursor_position()).is_none_or(|(placement, cursor)| !contains(&placement.panel, cursor));
        self.window.set_click_through(off);
        // The first frame is drawn before the window shows, so it never shows empty.
        self.paced = Default::default();
        self.frame(now);
        self.window.show();
        crate::perf::mark(|| format!("panel shown {:.3} ms", began.elapsed().as_secs_f64() * 1000.0));
        // (Where it stands among the windows as it shows, for the journal with its opening: see below.)
        let standing = self.window.standing();
        if let Some(placement) = &self.placement {
            crate::widget::own_window_changed(placement.painted);
        }
        // An opening slow enough to be seen, and why, for the journal.
        let took = began.elapsed();
        if took > Duration::from_millis(50) {
            crate::journal::note(format!("panel: opened in {} ms (the desktop behind taken in {} ms)", took.as_millis(), taking.as_millis()));
        }
        // Not above all as it shows: said each time (it hides under the windows over its edge).
        if !standing.starts_with("above all") {
            crate::journal::note(format!("panel: shown {standing}"));
        }
    }

    fn begin_close(&mut self, now: Instant) {
        self.phase = Phase::Closing;
        self.let_go_todo();
        // Pinned and closed by hand: no longer opened as Glance starts.
        if std::mem::take(&mut self.pinned) && !self.floating() {
            if let Some(placement) = &self.placement {
                let (point, edge) = ((placement.anchor.x, placement.anchor.y), self.edge);
                std::thread::spawn(move || crate::app().pin_panel(point, edge, false));
            }
        }
        self.window.set_click_through(true);
        if crate::ui::motion::reduced() {
            self.opacity.retarget(0.0, crate::ui::motion::leaving(crate::ui::motion::REDUCED), crate::ui::motion::LINEAR, now);
        } else if self.floating() {
            self.opacity.retarget(0.0, CLOSE.0, crate::ui::motion::LINEAR, now);
        } else {
            self.shift.retarget(1.0, CLOSE.0, CLOSE.1, now);
            self.opacity.retarget(0.0, CLOSE.0, crate::ui::motion::LINEAR, now);
        }
    }

    /// The screens changed (`dpi` 0), or the window's scale did (to `dpi`):
    /// a panel placed, zoomed and backed for screens no longer so is taken
    /// down, to be opened afresh. Its own move to a monitor of another scale
    /// as it opens tells a scale it was already placed for, and is no change;
    /// nor is the scale of a window over the whole desktop (a panel away from
    /// the edge: see `Placement::window`), its largest screen's: only its own
    /// screen's scale counts.
    ///
    /// Open at an edge, it is to open again where it was (see `Reopen`): what is told back.
    fn screens_changed(&mut self, dpi: u32, now: Instant) -> Option<Reopen> {
        // Hidden, on the device of the screen its window is on now: one on a card that no longer drives it (a monitor
        // on the discrete card's port unplugged) is let go of, which would keep that card awake till it next opened.
        if !self.is_shown() && dpi == 0 {
            self.follow_device();
            gfx::let_go_of_strays();
        }
        // Dragged onto another screen, it is laid out for it as it is let
        // go; the screens themselves changing, seen to then.
        if self.drag.is_some() {
            self.screens_missed |= dpi == 0;
            return None;
        }
        let placement = self.placement.as_ref()?;
        let changed = if dpi == 0 {
            // A game leaving exclusive fullscreen sets the display mode back
            // just as the panel comes up over it, often to what it was: a
            // panel whose screen is as it was stays as it is.
            monitor_at(placement.anchor) != Some(placement.contact)
        } else {
            let monitor = placement.contact.monitor;
            let middle = POINT { x: (monitor.left + monitor.right) / 2, y: (monitor.top + monitor.bottom) / 2 };
            monitor_at(middle).is_none_or(|now| (now.scale - placement.contact.scale).abs() > 0.001)
        };
        if !changed {
            return None;
        }
        // Open, it opens again, laid out for the screens as they are now,
        // pinned if it was, and still with the game to bring back: where it
        // was, at its own edge of its own screen (see `Reopen`); on its way
        // out, it is gone at once, and the game comes back as when it has
        // closed (the game's own display mode change can come as late as
        // that).
        let (open, closing, pinned, game, floating) = (self.is_open(), matches!(self.phase, Phase::Closing), self.pinned, self.game, self.floating());
        let (anchor, edge) = (placement.anchor, self.edge);
        self.dismiss();
        if closing {
            bring_back(game);
        }
        if open && floating {
            self.open_by_hand(now);
            self.pinned = pinned;
        }
        (open && !floating).then_some(Reopen { anchor, edge, pinned, game })
    }

    /// What is written on its lanes written in `into` the to-dos' field, the calendar's form or where it was, it taking
    /// the keys (see `ui::todo::begin`). (A name written in where it shows on it kept first.)
    fn write_todo(&mut self, into: crate::ui::todo::Into) {
        if self.is_open() {
            self.stop_naming(false);
            crate::ui::todo::begin(&self.window, into);
            self.next_frame = Instant::now();
        }
    }

    /// What is written on its lanes written in as `write_todo` has it, pressed on `hit` at `client`: the caret put where
    /// its words were pressed.
    fn write_at(&mut self, hit: Hit, into: crate::ui::todo::Into, client: POINT) {
        self.write_todo(into);
        let left = self.hits.iter().find(|region| region.4 == hit).map(|region| region.0);
        if let Some(left) = left.filter(|_| crate::ui::hand::writing_in(self.window.hwnd, hit)) {
            let how = crate::ui::typing::Hand::Pressed { extend: false, twice: false };
            crate::ui::hand::act(self.window.hwnd, hit, &self.gfx, self.theme.body, self.dips(client).0 - left, how);
        }
    }

    /// `naming` written in where it shows on it, it taking the keys (see `ui::naming::begin`): a to-do written on it
    /// kept first.
    fn name(&mut self, naming: crate::ui::naming::Naming) {
        if self.is_open() {
            self.stop_todo(false);
            crate::ui::naming::begin(&self.window, naming);
            self.next_frame = Instant::now();
        }
    }

    /// A name written in where it shows on it given back its keys (see `ui::naming::end`): Esc where `escaped`.
    fn stop_naming(&mut self, escaped: bool) {
        if crate::ui::naming::holds(self.window.hwnd) {
            crate::ui::naming::end(&self.window, escaped);
            self.next_frame = Instant::now();
        }
    }

    /// What a name written in where it shows on it was tried as, answered (see `ui::naming::answered`).
    fn naming_answered(&mut self) {
        crate::ui::naming::answered(&self.window);
        self.next_frame = Instant::now();
    }

    /// The `n`th to-do, as `item`, written in where it shows on it, pressed on its words (`hit`) at `client`: the caret
    /// put where they were pressed (see `ui::todo::edit`).
    fn edit_todo(&mut self, hit: view::TodoHit, n: usize, item: crate::todo::Item, client: POINT) {
        if !self.is_open() {
            return;
        }
        self.stop_naming(false);
        let (x, _) = self.dips(client);
        let Some(into) = self.hits.iter().find(|region| region.4 == Hit::Todo(hit)).map(|region| x - region.0) else { return };
        let caret = crate::ui::todo::caret_at(&self.gfx, self.theme.body, n, &item, into);
        crate::ui::todo::edit(&self.window, n, item, caret);
        self.next_frame = Instant::now();
    }

    /// A to-do written on it no more: the keys given back (the front too, where `escaped`).
    fn stop_todo(&mut self, escaped: bool) {
        if crate::ui::todo::writing(self.window.hwnd) {
            crate::ui::todo::end(&self.window, escaped);
            self.next_frame = Instant::now();
        }
    }

    /// Going: a to-do written on it given back the keys, the calendar's form put away where it is empty, the picker of a
    /// time opened from it put away. A name written in where it shows on it kept.
    fn let_go_todo(&mut self) {
        self.stop_todo(false);
        crate::ui::todo::put_away_empty_form(self.window.hwnd);
        self.stop_naming(false);
        if crate::ui::pick::up_for(self.window.hwnd) {
            crate::ui::pick::close(false);
        }
        if crate::ui::calendar::edit::up_for(self.window.hwnd) {
            crate::ui::calendar::edit::close(false);
        }
    }

    /// Takes the panel down at once (for the settings, or screens no longer
    /// as they were): a game it opened over stays where it went.
    fn dismiss(&mut self) {
        if !self.is_shown() {
            return;
        }
        // (Its own page beside it goes with it; another's stays.)
        if crate::ui::beside::up_for(self.window.hwnd) {
            crate::ui::beside::close();
        }
        self.end_drag();
        // (Opened again, it starts from what it shows then.)
        self.station_was = None;
        // (It opens on this PC: the one it showed no longer viewed by it.)
        if self.pc.take().is_some() {
            crate::pcs::show(self.window.hwnd.0 as usize, None);
        }
        // (Going back to its own size: there at once, and kept.)
        self.step_restore(Instant::now(), true);
        self.let_go_todo();
        // (What it said under what the pointer was on goes with it: a drive's row, the line that switches players.)
        self.hover = None;
        self.unsay();
        self.recapture = false;
        self.generation += 1;
        self.torn = false;
        self.game = None;
        self.phase = Phase::Hidden;
        self.pinned = false;
        self.window.hide();
        crate::perf::mark(|| "panel hidden".into());
        if let Some(placement) = &self.placement {
            crate::widget::own_window_changed(placement.painted);
        }
        self.exclude();
        self.capturing = None;
        self.hidden();
        self.placement = None;
    }

    /// What was pressed since it last looked (`down`: a button is down now): whether anything was, and whether any of
    /// it was elsewhere, not on it nor its menu.
    fn presses_since(&mut self, down: bool) -> (bool, bool) {
        let (told, ours) = (PRESSES.load(Ordering::Relaxed), OURS.load(Ordering::Relaxed));
        let new_ours = ours - std::mem::replace(&mut self.ours_seen, ours);
        let new = if crate::source::linked() { told - std::mem::replace(&mut self.presses_seen, told) } else { u64::from(down && !self.was_down).max(new_ours) };
        self.was_down = down;
        let elsewhere;
        (self.ours_owed, elsewhere) = matched(new, new_ours, self.ours_owed);
        (new > 0, elsewhere)
    }

    /// Its menu closed (see `Controller::end_menu`), or it went from under the pointer (see `place_for`): the pointer
    /// not yet come onto it.
    fn not_yet_on(&mut self) {
        if let Phase::Open { entered, outside_since, .. } = &mut self.phase {
            *entered = false;
            *outside_since = None;
        }
    }

    /// Presses so far taken as seen: none of them a press elsewhere.
    fn forget_presses(&mut self) {
        self.presses_seen = PRESSES.load(Ordering::Relaxed);
        self.ours_seen = OURS.load(Ordering::Relaxed);
        self.ours_owed = 0;
        self.was_down = buttons_down();
    }

    /// Follows the pointer while the panel is open: closes it once the
    /// pointer has been away long enough, or on a press elsewhere.
    fn track(&mut self, now: Instant) {
        // Torn off, the widget not yet on the screen: the panel stays till
        // it is (see the input loop), wherever the pointer goes.
        if self.torn {
            return;
        }
        let (Some(placement), Some(cursor)) = (&self.placement, cursor_position()) else { return };
        // (Its buttons' row outside it is on it: see `Placement::rack`.)
        let on_panel = contains(&placement.panel, cursor) || placement.rack.is_some_and(|(rack, _)| contains(&rack, cursor));
        let racked = placement.rack.is_some();
        // (Where it is in the window, physical px.)
        let client = POINT { x: cursor.x - placement.window.left, y: cursor.y - placement.window.top };
        // (The card beside the AI component's dock, and the way to it from its ring, are the panel's while it is up.)
        let carded = (self.carding && crate::ui::hover_card::holds(cursor))
            || crate::ui::calendar::edit::keeps(self.window.hwnd, cursor)
            || (crate::ui::beside::sound_up_for(self.window.hwnd) && crate::ui::beside::sound_holds(cursor))
            || crate::ui::hidden_icons::holds(cursor);
        let in_reach = contains(&placement.reach, cursor) || carded;
        let close_delay = self.controller.config.lock().unwrap().close_delay;
        // Down now, or pressed (and perhaps let go) since it last looked; and of those presses, any not on it nor its
        // menu: a press elsewhere. (Told by the sensors' process, a press may come after the panel's menu took it and
        // closed: matched with those seen on its own windows, it is not taken for one elsewhere. Where that process
        // is not there, a press is a button come down since it last looked.)
        let down = buttons_down();
        let (pressed, elsewhere) = self.presses_since(down);
        let held = down || pressed;
        if !on_panel && !carded {
            // (Gone from it: nothing found under where it was as what is drawn moves, see `hover_again`. Its buttons'
            // row outside it no longer shown.)
            if self.pointer.take().is_some() && racked {
                self.next_frame = now;
            }
            // (What it said under it goes with it: a drive's row, the line that switches players, a name cut short. So
            // does the card beside the AI component's dock.)
            self.unsay();
            if self.hover.take().is_some() {
                self.next_frame = now;
            }
            self.follow_card();
        }
        // Off it but on a page opened from it, or on its way there (an event's card, a dock's), where it is is followed
        // here: its moves go elsewhere, and what it lights, looked at again, is found where it is, not where it left the
        // panel (over another event's row, on its way to the card of one).
        if !on_panel && carded && self.pointer.is_some_and(|was| was != client) {
            self.pointer = Some(client);
            self.hover_again();
        }
        // Come onto it while its window let clicks through, the pointer's moves went to what is under it: what it is on
        // is found now, not as it next moves (it may rest where it came).
        if on_panel && self.window.lets_clicks_through() {
            self.hover_at(client);
        }
        // An event's card opened from it holds the mouse (its moves come to the card): what the pointer is on lit as it
        // is looked at here, not as it moves, another event's row as the card's own.
        if on_panel && crate::ui::calendar::edit::up_for(self.window.hwnd) && self.pointer != Some(client) {
            self.pointer = Some(client);
            self.hover_again();
        }
        // Stopped on its way to a page (see `outputs::Way`), what it lights is looked at again as that runs out, though
        // it has not moved.
        if let Some(due) = on_panel.then(|| self.way_look.due(now)).flatten() {
            self.pointer = Some(client);
            self.hover_again();
            self.next_frame = self.next_frame.min(due.max(now + std::time::Duration::from_millis(16)));
        }
        // (What opens as the pointer rests on it, only where the pointer is on the panel, not on a window over it: see
        // `window::covered_at`.)
        let pointed = on_panel && !crate::ui::window::covered_at(self.window.hwnd, cursor);
        self.follow_sound(cursor, client, pointed, now);
        self.follow_tray(cursor, client, pointed, now);
        self.follow_pc_name(cursor, pointed, now);
        // Around the panel the window is only shadow; clicks there belong
        // to whatever is underneath.
        self.window.set_click_through(!on_panel);
        // (What is being written on it, a to-do or an event being added, holds it as the pointer leaves it, but a press
        // away from it still sends it away: what was written is kept, see `todo::went`.)
        let writing = crate::ui::todo::holds(self.window.hwnd);
        let stays = self.stays_firm();
        let Phase::Open { entered, outside_since, dragging } = &mut self.phase else { return };
        if stays {
            *outside_since = None;
            return;
        }
        // A press that begins away from the panel dismisses it; one that
        // begins on it keeps it open wherever the pointer then goes.
        let pressed_outside = elsewhere && !*dragging && !in_reach;
        *dragging = held && (*dragging || in_reach);
        *entered |= in_reach;
        if pressed_outside {
            // Something else was chosen: the game stays where it went.
            self.game = None;
            return self.begin_close(now);
        }
        if in_reach || *dragging || !*entered || writing {
            *outside_since = None;
        } else if now.duration_since(*outside_since.get_or_insert(now)) >= close_delay {
            self.begin_close(now);
        }
    }

    /// Follows the pointer, takes the desktop behind the glass again when
    /// it is live, and draws the panel if a frame is due.
    fn tick(&mut self, now: Instant) {
        // (What it draws and takes from behind it is sized as it is: see `gfx::room`.)
        let _sizing = gfx::sizing(self.drag.is_some_and(|drag| drag.edges.any()));
        if self.is_open() {
            self.track(now);
        } else {
            // (What was pressed before it opened is not a press elsewhere.)
            self.forget_presses();
        }
        // (Giving way to the settings, it is taken all the same: what is behind it is put together from the windows
        // under it, and the settings are in front of it, never among them; see `scene`.)
        if self.live && self.is_open() && self.capturing.is_none() {
            self.refresh_behind(now);
        }
        // A panel the desktop was taken behind, grown or moved past it
        // (dragged, sized, laid out afresh), takes it again; with live
        // refraction it is taken again anyway.
        if !self.live && self.drag.is_none() && self.skin.sees_backdrop() {
            let window = self.placement.as_ref().map(|placement| placement.painted);
            let taken = self.behind.as_ref().map(|behind| behind.capture.rect);
            if let (Some(window), Some(taken)) = (window, taken) {
                self.recapture |= !covers(taken, window);
            }
        }
        // (Taken again while it gives way to the settings too, as after the device was lost: what was taken on the
        // lost one cannot be drawn on the new one, and till it is taken again the glass has nothing behind it.)
        let rested = self.failed_behind.is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1));
        if self.recapture && rested && self.capturing.is_none() {
            self.recapture_behind();
        }
        if now >= self.next_frame {
            self.frame(now);
        }
    }

    /// With live refraction, looks at the windows behind again every so
    /// often (what they show comes as it changes: see `collect_behind`).
    fn refresh_behind(&mut self, now: Instant) {
        let Some(placement) = &self.placement else { return };
        if now.duration_since(self.tried_behind) < LIVE_INTERVAL {
            return;
        }
        self.tried_behind = now;
        let area = placement.painted;
        self.take_behind(area, false);
    }

    /// Seen by no one (see `unseen`): what is behind it no longer put together nor taken, till it is seen again; then
    /// taken again, what is behind having changed meanwhile, unwatched.
    fn rest_unseen(&mut self) {
        if let Some(scene) = &mut self.backdrop {
            scene.rest();
        }
        self.capturing = None;
        self.look_again = None;
        self.recapture |= self.behind.is_some();
    }

    /// Takes the desktop behind the glass again where the panel now is
    /// (see `collect_behind`).
    fn recapture_behind(&mut self) {
        let Some(placement) = &self.placement else { return };
        let area = placement.painted;
        self.recapture = false;
        self.take_behind(area, true);
    }

    /// Puts together what is behind the panel within `area`, where no one
    /// sees it (see `scene`), and awaits a frame of it if anything there
    /// changed; `afresh`, the theme follows what comes. The panel goes on
    /// with what it had meanwhile; nothing changed, that stands.
    fn take_behind(&mut self, area: RECT, afresh: bool) {
        // (Without the system's capture, Windows 10 before 1903: what was taken as it opened stands.)
        if !crate::ui::scene::supported() {
            return;
        }
        if self.backdrop.is_none() {
            let wake = std::sync::Arc::new(|| crate::app().controller.wake());
            self.backdrop = crate::ui::scene::Scene::new(area, wake, &self.gfx);
        }
        let Some(scene) = &mut self.backdrop else {
            // (It could not be put together: as when the screen cannot be read, tried again in a while.)
            self.failed_behind = Some(Instant::now());
            self.recapture |= afresh;
            return;
        };
        let changed = scene.arrange(area, self.window.hwnd);
        if changed || self.behind.is_none() {
            let menus = crate::ui::menu::SHOWN.load(Ordering::Relaxed);
            self.capturing = Some(PanelRequest { generation: self.generation, menus, afresh });
            // (Its first frame looked past as the last were.)
            self.look_again = None;
        }
    }

    /// A frame of what is behind come, if one has: the one awaited, or with
    /// live refraction one that came as what is behind changed. Of what is
    /// still so: taken again where the panel now is, its theme follows it
    /// (live refraction, refreshing over the same place, leaves the theme
    /// be, and only the frost follows); the same desktop as before, the
    /// last stands.
    fn collect_behind(&mut self, now: Instant) {
        // How light what comes is, read only where it is to be (see `scene::Scene::want`): on glass, frosted as it
        // needs; where it is taken afresh, the theme following it; with nothing taken yet.
        let weighed = self.theme.skin == Skin::Glass || self.behind.is_none() || self.capturing.as_ref().is_some_and(|request| request.afresh);
        let Some(scene) = &mut self.backdrop else { return };
        let Some(capture) = scene.ready() else {
            // Looked for again a while, and none came: what was taken stands, and the scene rests.
            if self.look_again.is_some_and(|till| now >= till) && !scene.reading() {
                self.look_again = None;
                scene.rest();
                return;
            }
            // (Live, as often as it is looked at: see `refresh_behind`; each as it comes where they come no oftener.)
            if self.capturing.is_some() || (self.live && self.behind.as_ref().is_none_or(|behind| scene.paced() || now.duration_since(behind.taken) >= LIVE_INTERVAL)) {
                scene.want(weighed);
            }
            return;
        };
        // Without live refraction, what is behind is as it was when taken, till it is taken again: the scene rests
        // meanwhile. Not at once: a frame put together while the compositor had put in only some of the windows
        // behind is followed by one with all of them, which is looked for a while (see `widget::LOOK_AGAIN`), and
        // taken in its place if it comes; then it rests.
        if !self.live {
            if self.look_again.take().is_some() {
                scene.rest();
            } else {
                self.look_again = Some(now + crate::widget::LOOK_AGAIN);
                scene.want(weighed);
            }
        }
        let capture = Some(capture);
        let request = self.capturing.take().unwrap_or(PanelRequest { generation: self.generation, menus: crate::ui::menu::SHOWN.load(Ordering::Relaxed), afresh: false });
        if request.generation != self.generation {
            return;
        }
        // A menu came or went meanwhile: it may be in it; taken again.
        if request.menus != crate::ui::menu::SHOWN.load(Ordering::Relaxed) {
            self.recapture |= request.afresh;
            return;
        }
        let Some(placement) = &self.placement else { return };
        let Some(capture) = capture else {
            self.failed_behind = Some(now);
            self.recapture |= request.afresh;
            return;
        };
        self.failed_behind = None;
        if !request.afresh && self.behind.as_ref().is_some_and(|behind| capture.digest == behind.digest) {
            if let Some(behind) = &mut self.behind {
                behind.taken = now;
            }
            return;
        }
        let tone = match capture.luminance(placement.panel, placement.px) {
            Some(tone) => Some(tone),
            // Not weighed (refreshed in place, its theme holding, on a skin with no frost): as it was.
            None if !request.afresh => self.behind.as_ref().map(|behind| behind.tone),
            None => None,
        };
        // (Wanted not weighed before it was to be: wanted again, weighed.)
        let Some(tone) = tone else {
            self.capturing = Some(request);
            return;
        };
        let weighed = capture.weighed();
        let behind = Behind::new(capture, tone, now);
        if request.afresh {
            self.behind = Some(behind);
            self.dress();
        } else {
            if weighed {
                self.frost = skins::frost(behind.tone.0, behind.tone.1, self.theme.dark);
            }
            self.behind = Some(behind);
        }
        self.next_frame = now;
    }

    /// The settings window came to the front (`Some`), or left it: the
    /// panel gives way to it meanwhile. Up over a desktop it sees, the
    /// desktop is taken again once the settings have gone, without them.
    fn settings_front(&mut self, settings: Option<HWND>) {
        let was = self.window.yielding();
        // (Drawn again: its settings' button lit while the settings asked from it are open.)
        self.next_frame = Instant::now();
        self.window.yield_to(settings);
        // (Said as it changes: a panel left under the settings is under every window over its edge.)
        if was != settings.is_some() {
            crate::journal::note(format!("panel: {} the settings ({})", if settings.is_some() { "gives way to" } else { "no longer gives way to" }, self.window.standing()));
        }
        // A capture under way may take the settings in: of no use when it
        // comes back, and taken again once they have gone.
        if settings.is_some() && self.capturing.is_some() {
            self.generation += 1;
            self.recapture = self.skin.sees_backdrop() && !self.live;
        }
        if was && settings.is_none() && self.is_shown() && self.skin.sees_backdrop() && !self.live {
            self.recapture = true;
            self.next_frame = Instant::now();
        }
    }

    /// How a menu opened on it looks: in its skin, light or dark, as frosted as it is drawn and as large.
    fn menu_look(&self) -> crate::ui::menu::Look {
        let zoom = self.placement.as_ref().map_or(1.0, |placement| placement.px / placement.contact.scale);
        crate::ui::menu::Look::of(self.theme.skin, self.theme.dark).frosted(self.frost, self.behind.is_some()).zoomed(zoom)
    }

    /// Whether it is moved away from the edge.
    fn floating(&self) -> bool {
        self.placement.as_ref().is_some_and(|placement| placement.floating.is_some() || placement.held.is_some())
    }

    /// Whether it stays up wherever the pointer goes: pinned, or moved away
    /// from the edge (it lives there until it is closed by hand, or moved
    /// back to the edge).
    fn stays(&self) -> bool {
        self.stays_firm() || crate::ui::todo::holds(self.window.hwnd)
    }

    /// Whether it stays up even as the pointer presses away from it: all that makes it stay but what is being written
    /// on it (a to-do, an event being added: kept as the pointer leaves, gone with a press away, see `track`).
    fn stays_firm(&self) -> bool {
        // (With the page beside it up: the two are one place, left by the page's own going. With a menu of its own up,
        // as large as it may be past its edge, the picker of a time among them: a press on the menu is on the panel's
        // behalf, and one away from both closes the menu first.)
        self.pinned || self.floating() || crate::ui::beside::up_for(self.window.hwnd) || crate::ui::look::up_for(self.window.hwnd) || self.menu_up || crate::ui::pick::up_for(self.window.hwnd) || crate::ui::naming::holds(self.window.hwnd) || crate::ui::rename::up_for(self.window.hwnd) || crate::ui::calendar::edit::up_for(self.window.hwnd) || crate::ui::hover_card::held_for(self.window.hwnd)
    }

    /// What may be looked at larger on it, as it was just drawn (see `ui::look`): each such thing, and where its tile is
    /// on the screen (physical px).
    fn looks(&self) -> Vec<(Hit, RECT)> {
        looks_in(&self.hits_on_screen())
    }

    /// What the pointer is taken to be over: while a look at a thing on it is up, that thing (another is had by the
    /// arrows or a click, never by the pointer passing over it).
    fn hover_shown(&self) -> Option<Hit> {
        match crate::ui::look::shown_for(self.window.hwnd) {
            Some(key) => self.hits.iter().map(|hit| hit.4).find(|hit| hit.looks() && hit.key() == key),
            None => self.hover.or_else(|| crate::ui::calendar::edit::shown_for(self.window.hwnd).map(|key| Hit::Calendar(view::calendar::CalendarHit::Event(key)))),
        }
    }

    /// The sound's page opened beside it, its first line level with the output's name (in line with it, under the top
    /// edge's panel); or, up, closed.
    fn toggle_sound(&self) {
        if crate::ui::beside::sound_up_for(self.window.hwnd) {
            crate::ui::beside::close();
            return;
        }
        self.open_sound();
    }

    /// The sound's page opened beside it, its first line level with the output's name (in line with it, under the top
    /// edge's panel).
    fn open_sound(&self) {
        let (Some(placement), Some(row)) = (&self.placement, self.hit_on_screen(Hit::Outputs)) else { return };
        let along = match self.edge {
            Edge::Top => row.left - placement.panel.left - (crate::ui::outputs::FIRST_COLUMN * placement.px).round() as i32,
            Edge::Left | Edge::Right => row.top - placement.panel.top - (crate::ui::outputs::FIRST_LINE * placement.px).round() as i32,
        };
        self.open_beside(crate::ui::beside::Page::Sound { along, about: row, pc: self.pc.clone() });
    }

    /// The pointer at `cursor` (on the screen; at `client` in its window, `on_panel` or not) as it rests on the output's
    /// name and leaves: the sound's page opened or closed so (see `outputs::Rest`).
    fn follow_sound(&mut self, cursor: POINT, client: POINT, on_panel: bool, now: Instant) {
        let up = crate::ui::beside::sound_up_for(self.window.hwnd);
        let on_name = on_panel && self.hit_at(client) == Some(Hit::Outputs);
        let holds = up && crate::ui::beside::sound_holds(cursor);
        match self.sound_rest.follow(on_name, holds, up, now) {
            crate::ui::outputs::Act::Open => self.open_sound(),
            crate::ui::outputs::Act::Close => crate::ui::beside::close(),
            crate::ui::outputs::Act::Wait(due) => self.next_frame = self.next_frame.min(due),
            crate::ui::outputs::Act::Nothing => {}
        }
    }

    /// The pointer at `cursor` (on the screen; at `client` in its window, `on_panel` or not) as it rests on the button by
    /// this PC's time and leaves: the hidden icons opened under it or closed so (see `outputs::Rest`).
    fn follow_tray(&mut self, cursor: POINT, client: POINT, on_panel: bool, now: Instant) {
        let up = crate::ui::hidden_icons::up_from(self.window.hwnd);
        let on_button = on_panel && self.hit_at(client) == Some(Hit::Time);
        match self.tray_rest.follow(on_button, crate::ui::hidden_icons::holds(cursor), up, now) {
            crate::ui::outputs::Act::Open => self.open_tray(),
            crate::ui::outputs::Act::Close => crate::ui::hidden_icons::close(),
            crate::ui::outputs::Act::Wait(due) => self.next_frame = self.next_frame.min(due),
            crate::ui::outputs::Act::Nothing => {}
        }
    }

    /// The pointer as it rests on the name of the PC shown and leaves it (and the list of the PCs, up): that list asked
    /// to be opened under it or closed so (see `outputs::Rest`). What it lists only shows: a choice in it is pressed.
    fn follow_pc_name(&mut self, cursor: POINT, on_panel: bool, now: Instant) {
        // (The name as the list judges it too, on the screen: see `Menu::pointer_left`.)
        let name = self.hits.iter().find(|hit| hit.4 == Hit::PcName).and_then(|&(x, y, w, h, _)| self.box_on_screen((x, y, w, h)));
        let on_name = on_panel && name.is_some_and(|name| contains(&name, cursor));
        // (On the list, or on the way to it from the name: see `outputs::on_way`.)
        if self.pcs_up.is_none() {
            self.pcs_way = Default::default();
        }
        let way = &mut self.pcs_way;
        let holds = self.pcs_up.zip(name).is_some_and(|(list, name)| crate::ui::outputs::on_way(cursor, list, name, way));
        let act = self.pcs_rest.follow(on_name, holds, self.pcs_up.is_some(), now);
        match act {
            crate::ui::outputs::Act::Open => self.pcs_hover = Some(true),
            crate::ui::outputs::Act::Close => self.pcs_hover = Some(false),
            crate::ui::outputs::Act::Wait(due) => self.next_frame = self.next_frame.min(due),
            crate::ui::outputs::Act::Nothing => {}
        }
    }

    /// The hidden icons opened under the button by this PC's time.
    fn open_tray(&self) {
        if let Some(button) = self.on_screen(Hit::Time) {
            crate::ui::hidden_icons::open(button, self.window.hwnd);
        }
    }

    /// `page` opened beside it on its inner side (under it at the top edge): quick launch's choosing, a note.
    fn open_beside(&self, page: crate::ui::beside::Page) {
        use crate::ui::beside::{Opening, Side};
        let Some(placement) = &self.placement else { return };
        let side = match self.edge {
            Edge::Left => Side::Right,
            Edge::Right => Side::Left,
            Edge::Top => Side::Below,
        };
        let zoom = placement.px / placement.contact.scale;
        crate::ui::beside::open(Opening { page, by: placement.panel, side, skin: self.theme.skin, dark: self.theme.dark, folder: None, owner: self.window.hwnd.0 as isize, zoom });
    }

    /// The edges of the panel a point `(x, y)` from its corner (DIPs) is
    /// on, if it is near them.
    fn edges_at(&self, x: f32, y: f32) -> Edges {
        let (width, height) = match (self.part, &self.opening, &self.placement) {
            (Part::Music, _, Some(placement)) => ((placement.panel.right - placement.panel.left) as f32 / placement.px, (placement.panel.bottom - placement.panel.top) as f32 / placement.px),
            (_, Some(opening), _) => opening.size,
            _ => return Edges::default(),
        };
        let zoom = self.placement.as_ref().map_or(1.0, |placement| placement.px / placement.contact.scale);
        // What plays, against its edge, is sized from its edges out on the screen (it stays against that one).
        let against = (self.part == Part::Music && !self.floating()).then_some(self.edge);
        sides_at((width, height), zoom, against, x, y)
    }

    /// What a press at `client` (physical px in the window) would do to the
    /// open panel: size it by the edges it is on, or move it, from anywhere
    /// on it that takes no press of its own (the process list too, which
    /// takes only the wheel); nothing, pinned (it stays as it is).
    fn grip_at(&self, client: POINT) -> Option<Edges> {
        let px = match &self.placement {
            Some(placement) if !self.pinned && self.is_open() => placement.px,
            _ => return None,
        };
        // (Its buttons' row outside it is no edge of it: a press there is the buttons'.)
        if self.on_rack(client) {
            return None;
        }
        let (x, y) = (client.x as f32 / px - self.corner.0, client.y as f32 / px - self.corner.1);
        let edges = self.edges_at(x, y);
        if edges.any() {
            return Some(edges);
        }
        // (A line of what plays takes a press too, as a tap: pulled, it moves the panel, or tears off what plays, as
        // a music widget's lines do. Most of a card is its lines.)
        self.hit_at(client).is_none_or(|hit| !hit.takes_press() || matches!(hit, Hit::Line(_))).then_some(edges)
    }

    /// The lane at `client` (physical px in the window), anywhere on a workbench's (its head, its free room, the clock's
    /// figures), by its head on the readings':
    /// its place among the opening's lanes, pulled, that lane alone torn off; none where the panel shows one lane only,
    /// or the point is on none (between them, round them: pulled there, the panel is torn off whole). (By its head
    /// alone, a lane was torn off only where its head was free, and a pull anywhere else on it took the whole panel.)
    fn head_at(&self, client: POINT) -> Option<usize> {
        let (placement, opening) = (self.placement.as_ref()?, self.opening.as_ref()?);
        let (x, y) = (client.x as f32 / placement.px - self.corner.0, client.y as f32 / placement.px - self.corner.1);
        let lanes = opening.layout.lanes();
        // (The dock is one piece, its lanes not shown.)
        if lanes.len() < 2 || opening.small().is_some() {
            return None;
        }
        // (The readings' lanes by their heads, as ever: pulled by its readings, the panel comes off whole.)
        let reach = |lane: &view::Rect| if self.part == Part::Workbench { lane.h } else { (self.theme.pad_top + view::HEAD_BAND).min(lane.h) };
        lanes.iter().position(|lane| x >= lane.x && x < lane.x + lane.w && y >= lane.y && y < lane.y + reach(lane))
    }

    /// Whether the press in hand is a tap so far: neither moved nor sized since.
    fn tapped(&self) -> bool {
        self.drag.is_some_and(|drag| !drag.edges.any() && !drag.sized) && self.placement.as_ref().is_some_and(|placement| placement.held.is_none())
    }

    /// Whether `client` (physical px in the window) is on the panel, not in its shadow's room or past it.
    fn on_panel(&self, client: POINT) -> bool {
        self.placement.as_ref().is_some_and(|placement| {
            let at = POINT { x: client.x + placement.window.left, y: client.y + placement.window.top };
            contains(&placement.panel, at)
        }) || self.on_rack(client)
    }

    /// Whether `client` (physical px in the window) is on the panel's buttons' row outside it (see `Placement::rack`).
    fn on_rack(&self, client: POINT) -> bool {
        self.placement.as_ref().is_some_and(|placement| {
            let at = POINT { x: client.x + placement.window.left, y: client.y + placement.window.top };
            placement.rack.is_some_and(|(rack, _)| contains(&rack, at))
        })
    }

    /// Whether `client` (physical px in the window) is on the panel's bar.
    fn on_bar(&self, client: POINT) -> bool {
        let Some(placement) = &self.placement else { return false };
        let (x, y) = (client.x as f32 / placement.px - self.corner.0, client.y as f32 / placement.px - self.corner.1);
        let bar = self.bar;
        x >= bar.x && x < bar.x + bar.w && y >= bar.y && y < bar.y + bar.h
    }

    /// A press on the panel at `client` (physical px in the window), `keys` held: unless
    /// it is pinned, on its edges it begins to size it, elsewhere (see
    /// `grip_at`) to move it.
    /// The pointer's button gone down at `client`: what it went down on held down, drawn smaller as long as it is (see
    /// `thumb::Dots::light`).
    /// The pointer pressed (`WM_LBUTTONDOWN`), moved or let go at `client` where words written on the panel are written
    /// in: the caret put there, a word chosen by a double press, more chosen as it moves held down (see
    /// `typing::Hand`). Whether it was theirs.
    fn hand_on_words(&mut self, message: u32, client: POINT) -> bool {
        use crate::ui::hand;
        use crate::ui::typing::{Hand, Held};
        let owner = self.window.hwnd;
        let over = |panel: &Panel| {
            let hit = panel.hit_at(client).filter(|hit| panel.on_panel(client) && hand::writes(*hit))?;
            Some((hit, panel.hits.iter().find(|region| region.4 == hit)?.0))
        };
        let how = match message {
            WM_LBUTTONDOWN => {
                let Some((hit, left)) = over(self) else { return false };
                let twice = self.on_words.clicks.press(client) == windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK;
                if !hand::writing_in(owner, hit) {
                    return false;
                }
                self.on_words.held = Some((hit, left));
                let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(owner) };
                Hand::Pressed { extend: Held::now().shift, twice }
            }
            WM_MOUSEMOVE if self.on_words.held.is_some() => Hand::Moved,
            WM_LBUTTONUP if self.on_words.held.take().is_some() => {
                crate::ui::window::let_go_of_capture(owner);
                return true;
            }
            crate::ui::window::CAPTURE_LOST => {
                self.on_words.held = None;
                return false;
            }
            _ => return false,
        };
        let Some((hit, left)) = self.on_words.held else { return false };
        let into = self.dips(client).0 - left;
        hand::act(owner, hit, &self.gfx, self.theme.body, into, how);
        self.next_frame = Instant::now();
        true
    }

    fn hold_down(&mut self, client: POINT, now: Instant) {
        self.held_down = self.on_panel(client).then(|| self.hit_at(client)).flatten();
        self.next_frame = now;
    }

    /// The pointer's button gone up (or the pointer taken by another window): what was held down let go, springing back.
    fn let_up(&mut self, now: Instant) {
        if self.held_down.take().is_some() {
            self.next_frame = now;
        }
    }

    fn press(&mut self, client: POINT, keys: crate::station::select::Keys) {
        // (Off the panel, in its window before it was told to let clicks through there: nothing of the panel's.)
        if !self.on_panel(client) {
            return;
        }
        // The sound's page beside it closed by a press anywhere on it but the output's name (which opens and closes it).
        if crate::ui::beside::sound_up_for(self.window.hwnd) && self.hit_at(client) != Some(Hit::Outputs) {
            crate::ui::beside::close();
        }
        // Where nothing may be chosen, pressed alone: nothing chosen here any more.
        if keys.none() && !self.hit_at(client).is_some_and(Hit::drags) {
            crate::station::select::leave(self.window.hwnd.0 as isize);
        }
        // On a note: pulled off, stuck on the desktop; else opened as it is let go (see `note_press`).
        if let (Some(Hit::Note(number)), Some(from)) = (self.hit_at(client), cursor_position()) {
            if let (Some(name), Some(card)) = (crate::notes::named(number), self.hit_on_screen(Hit::Note(number))) {
                self.note_press = Some((name, from, card));
                self.follow_pointer();
            }
            return;
        }
        // On a thing kept at hand: moved among them, or opened (see `station::apps::Moving`).
        if let (Some(Hit::App(number)), Some(from)) = (self.hit_at(client), cursor_position()) {
            if self.apps.press(number, from) {
                unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.window.hwnd) };
            }
            return;
        }
        // On a thing on its station: dragged off it, or pressed (see `shelf_press`).
        if let (Some(hit), Some(from)) = (self.hit_at(client).filter(|hit| hit.drags()), cursor_position()) {
            self.shelf_press = Some(crate::station::select::press(self.window.hwnd.0 as isize, hit, self.tab, view::lane_whole(&self.hits), keys, from));
            self.follow_pointer();
            return;
        }
        // On a list's bar: its thumb dragged along it till let go, the list scrolled as it goes.
        let at = self.dips(client);
        let thumb = view::under(&self.hits, at).next().and_then(|bar| view::Thumb::pressed(*bar, at.1, &self.scrolls));
        if let Some(thumb) = thumb {
            self.scrolling = Some(thumb);
            self.drag_thumb(client);
            self.follow_pointer();
            return;
        }
        // On the sound's track: it is slid along till let go.
        if let Some(slider) = self.hit_at(client).and_then(Hit::slider) {
            self.sliding = Some(slider);
            self.slide(client);
            unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.window.hwnd);
                SetTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER, FOLLOW_MS, None);
            }
            return;
        }
        let Some(edges) = self.grip_at(client) else { return };
        // A second press on its edges, as soon and as near as Windows tells a double click: back to its own size. (What
        // plays is sized by the room it is given instead.)
        if edges.any() && self.part != Part::Music {
            if self.edge_clicks.press(client) == windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK {
                self.restore(edges, Instant::now());
                return;
            }
        } else {
            self.edge_clicks = crate::ui::keys::Clicks::default();
        }
        let (Some(from), Some(placement)) = (cursor_position(), &self.placement) else { return };
        // (Taken in hand going back to its own size: as large as it has come, from there.)
        self.restoring = None;
        let rect = placement.panel;
        let room = self.music_room();
        // (Settling after a drag before: taken in hand where it is.)
        self.music_settle = None;
        // (Not while it turns into a new layout: the lanes are where they go only once it has.)
        let lane = (!edges.any() && !self.turn.turning(Instant::now())).then(|| self.head_at(client)).flatten();
        self.drag = Some(PanelDrag { from, rect, size: self.size, room, edges, sized: false, lane });
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.window.hwnd);
            SetTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER, FOLLOW_MS, None);
        }
    }

    /// The pointer taken, and followed wherever it goes while it is: the panel is never in front, and a window not in
    /// front is told of the pointer only over itself, its capture or not. (A note pressed could not be pulled off it:
    /// the pointer, past the panel's edge, was no longer heard of, but where something of Glance's in front had
    /// been clicked first.)
    fn follow_pointer(&self) {
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.window.hwnd);
            SetTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER, FOLLOW_MS, None);
        }
    }

    /// Whether a thing on its station or a note is pressed, to be pulled off as the pointer goes far enough.
    fn pressed_to_pull(&self) -> bool {
        self.shelf_press.is_some() || self.note_press.is_some()
    }

    /// The pointer followed with a thing on its station or a note pressed (see `follow_pointer`): let go where the
    /// panel was not told (past its edge), nothing pressed; far enough, the thing dragged off, or the note pulled off
    /// the panel (see `note_pulled`).
    fn follow_press(&mut self) -> Option<crate::widget::NotePulled> {
        if !buttons_down() {
            self.shelf_press = None;
            self.note_press = None;
        }
        self.shelf_moved();
        let pulled = self.note_pulled();
        if !self.pressed_to_pull() && !self.held() {
            unsafe {
                let _ = KillTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER);
            }
            crate::ui::window::let_go_of_capture(self.window.hwnd);
        }
        pulled
    }

    /// A note pressed and pulled, far enough (over the panel or past it): lifted off its card, to be stuck on the
    /// desktop under the hand (the panel stays): from where its card is, held where the card was pressed, gone as far
    /// as the hand went.
    fn note_pulled(&mut self) -> Option<crate::widget::NotePulled> {
        let (cursor, placement) = (cursor_position()?, self.placement.as_ref()?);
        let pulled = self.note_press.as_ref().is_some_and(|(_, from, _)| crate::station::run::drag_begins(*from, cursor));
        if !pulled {
            return None;
        }
        let (name, from, card) = self.note_press.take()?;
        Some(crate::widget::NotePulled { name, card, from, over: placement.panel, px: placement.px })
    }

    /// Where `client` (physical px in the window) is on a list of things that may be chosen together, one of them there
    /// (see `view::list_at`).
    fn choosing_at(&self, client: POINT) -> Option<Hit> {
        let px = self.placement.as_ref()?.px;
        view::list_at(&self.hits, client.x as f32 / px - self.corner.0, client.y as f32 / px - self.corner.1)
    }

    /// Where `hit` shows on the screen (physical px), as the panel was just drawn.
    fn hit_on_screen(&self, hit: Hit) -> Option<RECT> {
        let (x, y, w, h, _) = self.hits.iter().find(|(.., at)| *at == hit)?;
        self.box_on_screen((*x, *y, *w, *h))
    }

    /// Where the thing on its station pressed as `hit` has its face on the screen (physical px), as it was last drawn.
    fn face_on_screen(&self, hit: Hit) -> Option<RECT> {
        let (_, face) = self.faces.iter().find(|(at, _)| *at == hit)?;
        self.box_on_screen((face.x, face.y, face.w, face.h))
    }

    /// Where a box drawn at (`x`, `y`), `w` × `h` from its corner (DIPs, as `hits` are) is on the screen (physical px).
    fn box_on_screen(&self, (x, y, w, h): (f32, f32, f32, f32)) -> Option<RECT> {
        let placement = self.placement.as_ref()?;
        let (px, window) = (placement.px, placement.window);
        let screen = |at: f32, from: f32, origin: i32| origin + ((at + from) * px).round() as i32;
        Some(RECT { left: screen(x, self.corner.0, window.left), top: screen(y, self.corner.1, window.top), right: screen(x + w, self.corner.0, window.left), bottom: screen(y + h, self.corner.1, window.top) })
    }

    /// The pointer moved with a thing on its station pressed: far enough, it is dragged off (by the station, which
    /// takes the pointer from here), with what is chosen with it.
    fn shelf_moved(&mut self) {
        let (Some(press), Some(now)) = (self.shelf_press, cursor_position()) else { return };
        if crate::station::run::drag_begins(press.from, now) {
            self.shelf_press = None;
            crate::ui::window::let_go_of_capture(self.window.hwnd);
            // (What was said of what was pressed is not said while it is carried: the pointer is the drag's from here,
            // and the panel hears no more of it to take it away.)
            self.unsay();
            let carried = crate::station::select::drag(press);
            if let Some(drag) = crate::station::drag_off(&carried, unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }) {
                self.lifting = Some((press.hit, carried, drag, press.from));
                self.next_frame = Instant::now();
            }
        }
    }

    /// Whether it is being dragged (or the sound's track is, or a list's bar's thumb): till its window is told the
    /// button went up.
    fn held(&self) -> bool {
        self.drag.is_some() || self.sliding.is_some() || self.scrolling.is_some()
    }

    /// The list whose bar's thumb is in hand scrolled as far as the thumb goes with the hand at `client` (physical px in
    /// the window, off the bar too, as far as it goes).
    fn drag_thumb(&mut self, client: POINT) {
        let Some(thumb) = self.scrolling else { return };
        let (_, y) = self.dips(client);
        self.scrolls.hold(thumb.list(), thumb.scroll_at(y), thumb.most());
        self.next_frame = Instant::now();
    }

    /// A list's bar's thumb let go: the list left where it was taken.
    fn let_go_of_thumb(&mut self) {
        self.scrolling = None;
        unsafe {
            let _ = KillTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER);
        }
        crate::ui::window::let_go_of_capture(self.window.hwnd);
    }

    /// The track slid along as far as where `client` is along it (the pointer may have left the track: as far as it
    /// goes).
    fn slide(&mut self, client: POINT) -> Option<()> {
        let slider = self.sliding?;
        let px = self.placement.as_ref()?.px;
        let (x, y) = (client.x as f32 / px - self.corner.0, client.y as f32 / px - self.corner.1);
        let (hx, hy, w, h, hit) = *self.hits.iter().find(|hit| hit.4.slider() == Some(slider))?;
        // (A track standing up, along from its bottom.)
        let fraction = if hit.upright() { (hy + h - y) / h } else { (x - hx) / w };
        match &self.pc {
            Some(pc) => crate::pcs::playback::slide_along(pc, slider, fraction),
            None => crate::playing::slide_along(slider, fraction),
        }
        self.next_frame = Instant::now();
        Some(())
    }

    /// The track let go: as it was left.
    /// The slider in hand let go: where it is taken (`taken`), or given up.
    fn slid(&mut self, taken: bool) {
        let Some(slider) = self.sliding.take() else { return };
        unsafe {
            let _ = KillTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER);
        }
        crate::ui::window::let_go_of_capture(self.window.hwnd);
        match &self.pc {
            Some(pc) => crate::pcs::playback::slid(pc, slider, taken),
            None => crate::playing::slid(slider, taken),
        }
    }

    /// Follows the pointer while it is dragged: the panel moves with it,
    /// onto another screen too; or, held by its edges, grows and shrinks as
    /// a whole from the corner opposite them (its shape is its lanes').
    fn dragged(&mut self, now: Instant) {
        if self.sliding.is_some() || self.scrolling.is_some() {
            if let (Some(cursor), Some(window)) = (cursor_position(), self.placement.as_ref().map(|p| p.window)) {
                let client = POINT { x: cursor.x - window.left, y: cursor.y - window.top };
                self.slide(client);
                self.drag_thumb(client);
            }
            return;
        }
        let (Some(drag), Some(cursor)) = (self.drag, cursor_position()) else { return };
        point_at(&self.window, drag.edges);
        let (dx, dy) = (cursor.x - drag.from.x, cursor.y - drag.from.y);
        let r = drag.rect;
        let e = drag.edges;
        if !e.any() {
            let held = Held { at: POINT { x: r.left + dx, y: r.top + dy }, right: false, bottom: false };
            let Some(placement) = &mut self.placement else { return };
            if placement.held == Some(held) {
                return;
            }
            // Not moved yet: only once the pointer has gone far enough.
            let from = MOVE_FROM * placement.contact.scale;
            if placement.held.is_none() && ((dx * dx + dy * dy) as f32) < from * from {
                return;
            }
            // Pulled far enough: a widget torn off, the panel as it shows,
            // under the hand where it was taken; the panel goes once the
            // widget is drawn, so that one is on the screen throughout.
            // (Unless that is turned off: then pulling it does nothing.)
            let _ = held;
            if !self.controller.config.lock().unwrap().tear_off {
                return;
            }
            // What plays, torn off whole: a music widget as large as the panel, under the hand where it was taken.
            if self.part == Part::Music {
                let scale = placement.contact.scale;
                let size = ((placement.panel.right - placement.panel.left) as f32 / scale, (placement.panel.bottom - placement.panel.top) as f32 / scale);
                let at = POINT { x: placement.panel.left + dx, y: placement.panel.top + dy };
                self.tear_music = Some((size, at, POINT { x: cursor.x - at.x, y: cursor.y - at.y }));
                self.end_drag();
                self.torn = true;
                return;
            }
            let Some(opening) = &self.opening else { return };
            // Taken by a lane's head: that lane alone, a widget of its own (one column of it), its corner where the
            // lane's was; else the panel as it shows.
            let lane = drag.lane.and_then(|at| Some((opening.lane_ids().get(at)?.clone(), *opening.layout.lanes().get(at)?)));
            let (form, at, only) = match lane {
                Some((id, lane)) => {
                    let corner = |along: f32, corner: f32, window: i32| window + ((along + corner) * placement.px).round() as i32;
                    let at = POINT { x: corner(lane.x, self.corner.0, placement.window.left) + dx, y: corner(lane.y, self.corner.1, placement.window.top) + dy };
                    (Form::Lanes { detail: Detail::Full, columns: 1 }, at, Some(id))
                }
                // (The dock as it is.)
                None => (opening.choice.map_or(Form::Lanes { detail: Detail::Full, columns: opening.layout.columns }, |choice| choice.form), POINT { x: placement.panel.left + dx, y: placement.panel.top + dy }, None),
            };
            let size = ((placement.panel.right - placement.panel.left) as f32 / placement.contact.scale, (placement.panel.bottom - placement.panel.top) as f32 / placement.contact.scale);
            self.tear = Some((form, opening.zoom, at, POINT { x: cursor.x - at.x, y: cursor.y - at.y }, size, only, self.pc.clone()));
            self.end_drag();
            self.torn = true;
            return;
        }
        if self.part == Part::Music {
            self.size_music(drag, (dx, dy), now);
            return;
        }
        let (width, height) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        // (Centred on its edge, it grows on both sides along it: the side pulled follows the hand, so twice the pull.)
        let centred = !self.floating() && self.controller.config.lock().unwrap().anchor == crate::settings::Anchor::Center;
        let (twice_x, twice_y) = match (centred, self.edge) {
            (true, Edge::Top) => (2, 1),
            (true, _) => (1, 2),
            (false, _) => (1, 1),
        };
        let across = (e.left || e.right).then(|| (width + (if e.right { dx } else { -dx } * twice_x) as f32) / width);
        let down = (e.top || e.bottom).then(|| (height + (if e.bottom { dy } else { -dy } * twice_y) as f32) / height);
        let ratio = match (across, down) {
            (Some(a), Some(d)) => a.max(d),
            (Some(a), None) => a,
            (None, Some(d)) => d,
            (None, None) => 1.0,
        };
        // In hundredths: laid out afresh only as often as that changes. From
        // as large as it shows (a size past what its screen holds shows no
        // larger), and no larger than that: past either end, it says so.
        let wanted = (drag.size.min(self.largest) * ratio * 100.0).round() / 100.0;
        let limit = if wanted < SIZES.0 {
            Some(Limit::Smallest)
        } else if wanted > self.largest {
            Some(if self.largest < SIZES.1 { Limit::Screen } else { Limit::Largest })
        } else {
            None
        };
        let size = wanted.clamp(SIZES.0, self.largest.max(SIZES.0));
        if self.sizing != Some((size, limit)) {
            self.sizing = Some((size, limit));
            self.next_frame = now;
        }
        if size == self.size {
            return;
        }
        if let Some(drag) = &mut self.drag {
            drag.sized = true;
        }
        self.sized_to(size, e, r, now);
    }

    /// Back to its own size, its edges `edges` double-clicked: as large as it opens at, or as large as its screen holds
    /// it, eased there (see `restoring`), and kept so once there.
    fn restore(&mut self, edges: Edges, now: Instant) {
        let Some(placement) = &self.placement else { return };
        let to = own_size(self.largest);
        if (self.size - to).abs() < 0.005 {
            return;
        }
        self.restoring = Some((now, self.size, to, edges, placement.panel));
        self.next_frame = now;
    }

    /// Going back to its own size (see `restoring`): as large as it has come at `now`, laid out afresh each frame. There
    /// at once where `done` (the panel going), and kept once there.
    fn step_restore(&mut self, now: Instant, done: bool) {
        let Some((since, from, to, edges, rect)) = self.restoring else { return };
        // (With motion reduced, there at once.)
        let t = if done || crate::ui::motion::reduced() { 1.0 } else { (now.saturating_duration_since(since).as_secs_f32() / RESTORE.as_secs_f32()).min(1.0) };
        let size = restored(from, to, t);
        if size != self.size {
            self.sized_to(size, edges, rect, now);
        }
        if t < 1.0 {
            return;
        }
        self.restoring = None;
        // Away from the edge: kept where it came to rest, as it is where it is let go (see `let_go`).
        let rested = if self.floating() { self.kept_at() } else { None };
        if let Some(placement) = &mut self.placement {
            placement.held = None;
            if let Some(rested) = &rested {
                placement.floating = Some(rested.at);
            }
        }
        self.recapture |= self.skin.sees_backdrop();
        let (part, screen) = (self.part, self.screen.clone());
        crate::app().change(|settings| {
            if let Some(rested) = rested {
                settings.panel_at = Some(rested);
            }
            settings.size_panel(part, screen.as_deref(), to);
        });
    }

    /// Made `size` large by its edges `e`, `r` where it was as they were taken: away from the edge, the corner opposite
    /// them stays; against it, the panel stays against it.
    fn sized_to(&mut self, size: f32, e: Edges, r: RECT, now: Instant) {
        self.size = size;
        let floating = self.floating();
        if let Some(placement) = &mut self.placement {
            placement.held = floating.then_some(Held {
                at: POINT { x: if e.left { r.right } else { r.left }, y: if e.top { r.bottom } else { r.top } },
                right: e.left,
                bottom: e.top,
            });
        }
        if let Some(opening) = self.opening.take() {
            self.held = Some(opening.seen);
        }
        self.arrange();
        self.next_frame = now;
    }

    /// What plays, held by its edges `drag.edges` and pulled `(dx, dy)` (physical px) since: given as much more room
    /// or less as that, as a music widget is (its layout following: a strip, a player, a card, a stage), within its
    /// screen. The edges across from those held stay where they were.
    fn size_music(&mut self, drag: PanelDrag, (dx, dy): (i32, i32), now: Instant) {
        let e = drag.edges;
        let Some(placement) = &self.placement else { return };
        let (contact, px) = (placement.contact, placement.px);
        // Centred on its edge (as the settings place it), it grows and shrinks along the edge on both sides at once,
        // its middle where it was: the side pulled follows the hand, so twice as much is given or taken.
        let centred = !self.floating() && self.controller.config.lock().unwrap().anchor == crate::settings::Anchor::Center;
        let (along_x, along_y) = if self.edge == Edge::Top { (2.0, 1.0) } else { (1.0, 2.0) };
        let (twice_x, twice_y) = if centred { (along_x, along_y) } else { (1.0, 1.0) };
        let grown = (
            if e.right { dx } else if e.left { -dx } else { 0 } as f32 / px * twice_x,
            if e.bottom { dy } else if e.top { -dy } else { 0 } as f32 / px * twice_y,
        );
        let most = self.music_most(contact, px);
        let least = crate::ui::music::LEAST;
        let room = (
            (drag.room.0 + grown.0).clamp(least.0, most.0.max(least.0)),
            (drag.room.1 + grown.1).clamp(least.1, most.1.max(least.1)),
        );
        if self.sized_room == Some(room) {
            return;
        }
        if let Some(drag) = &mut self.drag {
            drag.sized = true;
        }
        self.music_sized_to(drag, room, now);
    }

    /// What plays given `room` by `drag` (as the hand sizes it, or as it settles after: see `music_settle`): as large
    /// as that, as a widget of what plays follows the hand (held to the range its layout is right in, it followed the
    /// hand only part of the way, and held back between one layout's range and the next's); placed with the edges the
    /// drag holds where they were.
    fn music_sized_to(&mut self, drag: PanelDrag, room: (f32, f32), now: Instant) {
        let (e, r) = (drag.edges, drag.rect);
        let Some(placement) = &self.placement else { return };
        let px = placement.px;
        let centred = !self.floating() && self.controller.config.lock().unwrap().anchor == crate::settings::Anchor::Center;
        self.sized_room = Some(room);
        let size = room;
        let (width, height) = ((size.0 * px).round() as i32, (size.1 * px).round() as i32);
        let (floating, edge) = (self.floating(), self.edge);
        let Some(placement) = &mut self.placement else { return };
        if floating {
            // Away from the edge: the corner across from the edges held stays.
            placement.held = Some(Held {
                at: POINT { x: if e.left { r.right } else { r.left }, y: if e.top { r.bottom } else { r.top } },
                right: e.left,
                bottom: e.top,
            });
        } else if !centred {
            // Against it, centred along it where it is held: the edge across from the one pulled stays.
            match edge {
                Edge::Left | Edge::Right if e.top => placement.anchor.y = r.bottom - height / 2,
                Edge::Left | Edge::Right if e.bottom => placement.anchor.y = r.top + height / 2,
                Edge::Top if e.left => placement.anchor.x = r.right - width / 2,
                Edge::Top if e.right => placement.anchor.x = r.left + width / 2,
                _ => {}
            }
        }
        self.arrange();
        self.next_frame = now;
    }

    /// The most room what plays has on the screen `contact` at `px` physical pixels a DIP: its work area, less the gaps
    /// round it and its shadow's room.
    fn music_most(&self, contact: Contact, px: f32) -> (f32, f32) {
        let round = 2.0 * (GAP * contact.scale + self.theme.margin * px) / px;
        ((contact.work.right - contact.work.left) as f32 / px - round, (contact.work.bottom - contact.work.top) as f32 / px - round)
    }

    /// The room what plays is given from the edge the panel is at (DIPs, at the panel's size 1): as the hand gives it
    /// now, or as it was kept.
    fn music_room(&self) -> (f32, f32) {
        self.sized_room.unwrap_or_else(|| self.controller.config.lock().unwrap().music_rooms.at(self.edge == Edge::Top))
    }

    /// Ends a drag under way.
    fn end_drag(&mut self) -> Option<PanelDrag> {
        self.sizing = None;
        let drag = self.drag.take()?;
        unsafe {
            let _ = KillTimer(Some(self.window.hwnd), crate::overlay::FOLLOW_TIMER);
        }
        crate::ui::window::let_go_of_capture(self.window.hwnd);
        Some(drag)
    }

    /// Let go: it stays where it was put and as large as it was made, laid
    /// out for that screen; what to keep, if it moved (where it is) or was
    /// sized (its size).
    fn let_go(&mut self, now: Instant) -> Option<(Kept, Option<f32>)> {
        let drag = self.end_drag()?;
        // (What plays keeps the room it was given instead: see `sized_room`.)
        let size = (drag.sized && self.part != Part::Music).then_some(self.size);
        // Moved or sized, the desktop behind is taken again for what it now covers.
        let moved = self.placement.as_ref().is_some_and(|placement| placement.held.is_some());
        self.recapture |= (drag.sized || moved) && self.skin.sees_backdrop();
        self.next_frame = now;
        let placement = self.placement.as_mut()?;
        if placement.held.is_none() {
            // Pressed and let go where it was, or sized against the edge.
            return Some((Kept::Unchanged, size));
        }
        let panel = placement.panel;
        let centre = POINT { x: (panel.left + panel.right) / 2, y: (panel.top + panel.bottom) / 2 };
        let contact = monitor_at(centre)?;
        // Let go against an edge of its screen that opens it: back to that
        // edge, centred where it was let go, to close as the pointer leaves
        // and open from the edge again.
        let lit = {
            let config = self.controller.config.lock().unwrap();
            crate::screens::lit(&config.edges.places, contact.monitor)
        };
        let sized = drag.sized;
        // (Gliding from where it was let go to its place, wherever that is: see `place`.)
        placement.homing = (!crate::ui::motion::reduced()).then_some((POINT { x: panel.left, y: panel.top }, now));
        if let Some(edge) = lit.each().find(|edge| docks(*edge, contact, panel)) {
            self.edge = edge;
            let other = contact != placement.contact;
            placement.contact = contact;
            placement.px = contact.scale;
            placement.floating = None;
            placement.held = None;
            placement.anchor = centre;
            if other {
                self.moved_to(contact.monitor, sized);
            }
            if let Some(opening) = self.opening.take() {
                self.held = Some(opening.seen);
            }
            self.arrange();
            return Some((Kept::Docked, size));
        }
        if contact != placement.contact {
            // Another screen: laid out afresh for it, its held corner where
            // it was let go.
            placement.contact = contact;
            placement.px = contact.scale;
            self.moved_to(contact.monitor, sized);
            if let Some(opening) = self.opening.take() {
                self.held = Some(opening.seen);
            }
            self.arrange();
        }
        // Where it now is, as far into the room on the screen's work area
        // as that (wholly on it, as it is placed from now on).
        let PanelAt { at, .. } = self.kept_at()?;
        let placement = self.placement.as_mut()?;
        placement.floating = Some(at);
        placement.held = None;
        self.arrange();
        let kept = self.kept_at()?;
        self.placement.as_mut()?.anchor = POINT { x: kept.screen.0, y: kept.screen.1 };
        Some((Kept::At(kept), size))
    }

    /// Let go on another screen, at `monitor`: that screen's, and as large as the panel is drawn there; as large as
    /// the hand made it, `sized`, to be kept for that screen.
    fn moved_to(&mut self, monitor: RECT, sized: bool) {
        self.screen = crate::screens::id_of(monitor);
        if !sized {
            self.size = self.controller.config.lock().unwrap().size_on(self.part, self.screen.as_deref());
        }
    }

    /// Where the panel is, as it is kept away from the edge: how far into
    /// the room on its screen's work area, and its middle.
    fn kept_at(&self) -> Option<PanelAt> {
        let placement = self.placement.as_ref()?;
        let panel = placement.panel;
        let contact = placement.contact;
        let (width, height) = (panel.right - panel.left, panel.bottom - panel.top);
        let gap = (GAP * contact.scale).round() as i32;
        let work = contact.work;
        let share = |at: i32, low: i32, room: i32| if room > 0 { ((at - low - gap) as f32 / room as f32).clamp(0.0, 1.0) } else { 0.0 };
        let at = (
            share(panel.left, work.left, work.right - work.left - 2 * gap - width),
            share(panel.top, work.top, work.bottom - work.top - 2 * gap - height),
        );
        Some(PanelAt { at, screen: (panel.left + width / 2, panel.top + height / 2), locked: self.pinned })
    }

    /// The window placed for what it shows: its lanes laid out (see `arrange_lanes`), or what plays at its size.
    fn arrange(&mut self) {
        match self.part {
            Part::Music => {
                self.music_size();
            }
            Part::Monitor | Part::Workbench | Part::Ai => {
                let readings = self.readings(Instant::now());
                self.arrange_lanes(&readings);
            }
        }
    }

    /// What plays, as large as it is shown from the edge the panel is at (as a card from a side, as a player across
    /// from the top), the window placed for it: drawn as large as a widget of what plays is (the panel's size is the
    /// readings'; what plays is made larger or smaller by its edges, as a widget is), so that the two look alike.
    fn music_size(&mut self) -> (f32, f32) {
        let shows = crate::ui::music::Shows::from(&self.controller.config.lock().unwrap().view);
        // (No larger than the screen it opens on holds: kept as it was made on a larger one, it reached past this one.)
        let room = self.music_room();
        let contact = self.placement.as_ref().unwrap().contact;
        let most = self.music_most(contact, contact.scale);
        let least = crate::ui::music::LEAST;
        let room = (room.0.min(most.0).max(least.0), room.1.min(most.1).max(least.1));
        // (As the hand gives it while it is sized or settles after; else within the range its layout is right in.)
        let size = if self.sized_room.is_some() { room } else { crate::ui::music::rests_at(room, &shows) };
        // As a strip, its buttons in a row outside it, as a widget's are (in its corner they lay over its keys).
        let rack = (self.music.layout_at(size, &shows) == crate::ui::music::Layout::Strip).then_some(RACK);
        self.place_for(size, 1.0, rack);
        size
    }

    /// Placed for a layout `size` DIPs large at `zoom` (see `place`), the page beside it following. Grown smaller or
    /// moved away from the pointer that was within its reach (another PC's page shown in fewer columns, a lane gone),
    /// it went from under the pointer, which did not leave it: the pointer is taken as not yet come onto it, as after
    /// its menu closed (it closes on a press elsewhere, or once the pointer has come onto it and left it).
    fn place_for(&mut self, size: (f32, f32), zoom: f32, rack: Option<(f32, f32)>) {
        let placement = self.placement.as_mut().unwrap();
        let was = placement.reach;
        place(placement, self.edge, &self.theme, size, zoom, rack);
        // (Its window holds its screen: what shows of Glance there is only what it draws on.)
        crate::ui::genie::draws_on(self.window.hwnd, Some(placement.painted));
        if cursor_position().is_some_and(|cursor| went_from_under(&was, &placement.reach, cursor)) {
            self.not_yet_on();
        }
        self.follow_beside();
    }

    /// The page beside it, where one is up from it, kept beside it as it is now: where it is (larger in another skin,
    /// its lanes grown), in its skin.
    fn follow_beside(&self) {
        if let Some(placement) = &self.placement {
            if crate::ui::beside::up_for(self.window.hwnd) {
                crate::ui::beside::follow(placement.panel, self.theme.skin, self.theme.dark);
            }
        }
    }

    /// Whether its lanes are laid out across (see `Prefs::across`): the AI component's, opened from a top edge, low and
    /// wide, its sources side by side, as its dock lies across there.
    fn lays_across(&self) -> bool {
        self.part == Part::Ai && self.edge == Edge::Top
    }

    /// The panel's lanes, laid out (once each opening, and held), and the
    /// window placed for them.
    fn arrange_lanes(&mut self, readings: &Readings) -> (Vec<view::Lane>, Layout) {
        // (At the edge it is laid out for now: it may have been let go at another since the settings last changed.)
        self.drawn.across = self.lays_across();
        let controller = self.controller;
        // Drawn from another than it was laid out for (another PC; a PC's page in place of its readings, or its readings
        // in place of its page): laid out anew, holding nothing of what that showed.
        let from = (self.pc.clone(), readings.pcs.as_ref().is_some_and(|pcs| pcs.status.page()));
        if self.laid_for.as_ref() != Some(&from) {
            self.opening = None;
            self.held = None;
            self.laid_for = Some(from);
        }
        let info = readings.info.clone();
        let now = readings.seen.clone();
        let contact = self.placement.as_ref().unwrap().contact;
        let work = (
            (contact.work.right - contact.work.left) as f32 / contact.scale,
            (contact.work.bottom - contact.work.top) as f32 / contact.scale,
        );
        // The game asked for or turned off by hand since it was laid out (from here, a widget, or the game gone):
        // its lane comes or goes, and it is laid out anew, holding what it held.
        let game = (view::front_is_game(), view::game_hidden());
        if game != self.game_at {
            if let Some(opening) = self.opening.take() {
                self.held = Some(opening.seen);
            }
            self.game_at = game;
        }
        // The AI component's lanes grown or shrunk since it was laid out (its first reading come, a lane opened or
        // closed by its head, a model or a session more): laid out anew, holding what it held. (What they show is not
        // readings that join a lane as they fit: each is shown whole, or drawn over the lane under it.)
        if self.part == Part::Ai && self.opening.is_some() {
            let probe = scene_from(controller, readings, &self.drawn, &self.theme, self.lang, self.scrolls, self.tab, self.hover, self.pinned, &now);
            if view::heights(&probe) != self.ai_heights {
                if let Some(opening) = self.opening.take() {
                    self.held = Some(opening.seen);
                }
            }
        }
        let (prefs, theme, lang, scroll, tab, hover, pinned) = (&self.drawn, &self.theme, self.lang, self.scrolls, self.tab, self.hover, self.pinned);
        // The lanes as they are drawn, made once a frame and measured as they are made: made again only where it is
        // laid out anew (each lane's blocks are made from the calendar's events, the station's items and the rest
        // afresh, and were made five times a frame to be measured).
        let mut drawn: Option<Vec<view::Lane>> = None;
        if let Some(opening) = &mut self.opening {
            // What the machine has shown since joins its lane where it fits (each lane measured holding what it would
            // hold).
            let probe = scene_from(controller, readings, prefs, theme, lang, scroll, tab, hover, pinned, &now);
            let height = |id: &str, seen: &Seen, detail| view::lane_height(&probe, id, seen, detail);
            opening.grow(&now, &info, height);
            let lanes = view::lanes(&scene_from(controller, readings, prefs, theme, lang, scroll, tab, hover, pinned, &opening.seen));
            // A lane come or gone since (the devices' as the first joins or the last leaves, Docker's, WSL's, a
            // volume's), or one holding more than its box now (devices it held come back with others): laid out
            // anew, holding what it held. (Holding all it has seen, what it draws is what it is measured by; else it
            // is measured as it would hold all, and at the detail it shows.)
            let ids: Vec<String> = if opening.seen == now { lanes.iter().map(|lane| lane.id().to_string()).collect() } else { view::shown_lanes(&probe) };
            let again = !opening.lays_out(&ids)
                || if opening.detail() == Detail::Full {
                    opening.overflows(|id, _, _| lanes.iter().find(|lane| lane.id() == id).map(|lane| lane.least(theme)))
                } else {
                    opening.overflows(|id, seen, detail| view::lane_least(&probe, id, seen, detail))
                };
            if again {
                self.held = self.opening.take().map(|opening| opening.seen);
            } else {
                drawn = Some(lanes);
            }
        }
        let opening = match &mut self.opening {
            Some(opening) => opening,
            None => {
                let now = match self.held.take() {
                    Some(held) => held.join(&now, &info),
                    None => now,
                };
                let scene = scene_from(controller, readings, prefs, theme, lang, scroll, tab, hover, pinned, &now);
                let heights = view::heights(&scene);
                if self.part == Part::Ai {
                    self.ai_heights = heights.clone();
                }
                let tall: Vec<f32> = heights.iter().map(|(_, height)| height[0]).collect();
                let rail = heights.iter().position(|(id, _)| id == "apps");
                let wide = view::wide(&scene);
                self.largest = arrange::largest(theme, self.edge, &tall, wide, work, self.columns, SIZES.1, rail);
                let lanes: Vec<(&str, arrange::Heights)> = heights.iter().map(|(id, height)| (id.as_str(), *height)).collect();
                // The AI component's dock (down its edge, across a top one), where it opens so and has sources to dock;
                // else laid out itself.
                let shows = crate::ui::forms::shows(&scene);
                let want = match shows {
                    crate::ui::forms::Shows::Ai(count, today) if self.docked && count > 0 => {
                        let dock = crate::ui::forms::Small::Dock { across: self.edge == Edge::Top, today };
                        arrange::Want::Kept(arrange::Choice { form: arrange::Form::Small(dock), scale: 1.0, extra: (0.0, 0.0) })
                    }
                    _ => arrange::Want::Itself,
                };
                // (Lanes with a list at their foot take what their column is made taller by, the others drawn as they
                // are: see `view::gives`.)
                self.opening.insert(arrange::Opening::new(theme, self.edge, &lanes, wide, shows, work, self.columns, self.size, want, now.clone(), 0.0).giving(view::gives(&scene)))
            }
        };
        let mut lanes = drawn.unwrap_or_else(|| view::lanes(&scene_from(controller, readings, prefs, theme, lang, scroll, tab, hover, pinned, &opening.seen)));
        view::todo::write_in(&mut lanes, &crate::ui::todo::field(self.window.hwnd, Instant::now()).0);
        let (layout, zoom, size) = (opening.layout.clone(), opening.zoom, opening.size);
        // The AI component's dock has no bar: its pin and its settings in a row outside it, as the strip of what plays
        // has them (see `DOCK_RACK`).
        let rack = matches!(opening.small(), Some(crate::ui::forms::Small::Dock { .. })).then_some(DOCK_RACK);
        self.place_for(size, zoom, rack);
        (lanes, layout)
    }

    /// Takes up this thread's graphics device for the screen it is drawn on if it is another (the last was lost, or the
    /// panel is on a screen another adapter drives: see `gfx::on_screen`), making the window's surface and layers
    /// again on it. False while there is no device to be had.
    fn follow_device(&mut self) -> bool {
        // (Where it is drawn: its window may hold the whole desktop, see `Placement::window`. Hidden, where its window
        // is.)
        let current = match &self.placement {
            Some(placement) => gfx::for_area(placement.painted),
            None => gfx::for_window(self.window.hwnd),
        };
        let Ok(current) = current else { return false };
        if Rc::ptr_eq(&current, &self.gfx) && self.surface.is_some() {
            return true;
        }
        // All it drew with, and kept, was the lost device's (see `life`); what was read of the desktop behind (how
        // light it is, which the theme follows) stands without its bitmap, and what is behind is put together on the
        // new one as it is next taken.
        let behind = self.behind.take();
        let had_scene = self.backdrop.is_some();
        // (A window has one composition target: the old one goes first.)
        self.gone();
        self.behind = behind.map(|mut behind| {
            behind.capture.forget_texture();
            Behind { bitmap: None, ..behind }
        });
        let surface = match Surface::new(&current, self.window.hwnd) {
            Ok(surface) => surface.clipped(),
            Err(error) => {
                gfx::failed("panel", &current, Some(&error));
                return false;
            }
        };
        self.surface = Some(surface);
        self.gfx = current;
        if had_scene {
            self.capturing = None;
            self.recapture = true;
        }
        true
    }

    /// Draws the panel as it is at `now` where it is laid out in its window, and finishes a closing that is done.
    fn frame(&mut self, now: Instant) {
        let began = Instant::now();
        // (Its readings going to what was read last as they go in it alone: see `view::drawing_for`.)
        let _drawing = view::drawing_for(self.window.hwnd.0 as isize);
        let _rooms = view::drawing_rooms(self.window.hwnd.0 as isize);
        let _timed = crate::perf::Timed::start("panel frame", || format!("{} moving={}", match self.phase { Phase::Hidden => "hidden", Phase::Closing => "closing", _ => "open" }, !(self.shift.done(now) && self.opacity.done(now))));
        let by_hand = self.drag.is_some_and(|drag| drag.edges.any());
        let _sizing = gfx::sizing(by_hand);
        // (What another window drew on this thread before forgotten: see `view::gliding_drawn`.)
        crate::ui::view::gliding_drawn();
        if matches!(self.phase, Phase::Closing) && self.shift.done(now) && self.opacity.done(now) {
            // Closed: a game the panel sent to the background comes back.
            let game = self.game.take();
            self.dismiss();
            bring_back(game);
            return;
        }
        if !self.follow_device() {
            self.next_frame = now + DEVICE_RETRY;
            return;
        }
        if self.is_shown() {
            self.shown();
        }
        let dt = self.paced.step(now);
        // (Each list scrolled as far as it was for what it shows: another view, or filter, of it starts at its top.)
        self.scrolls.follow(view::lists_show(self.tab));
        let lists_moving = self.scrolls.ease(dt, SCROLL_EASE);
        self.paced.moved(lists_moving);

        if self.part == Part::Music {
            self.frame_music(now);
            let whole = began.elapsed();
            if whole > SLOW_FRAME {
                crate::widget::note_sparingly("panel frame", || format!("panel: a frame of what plays took {:.1} ms", whole.as_secs_f32() * 1000.0));
            }
            return;
        }
        self.step_restore(now, false);
        // Gliding to its place, placed on along its way.
        let homing = self.placement.as_ref().is_some_and(|placement| placement.homing.is_some());
        if homing {
            self.arrange();
        }
        self.follow_pcs();
        self.follow_lit(now);
        let followed = began.elapsed();
        let readings = self.readings(now);
        let read = began.elapsed();
        // (A PC's page due to say it does not answer; readings from before, to be taken for not coming.)
        let pc_due = readings.pcs.as_ref().filter(|pcs| matches!(pcs.status, view::PcStatus::Connecting | view::PcStatus::Stale)).map(|_| self.pc_since + crate::pcs::ANSWER_WITHIN).filter(|due| *due > now);
        self.pcs_shown = readings.pcs.clone();
        let (lanes, layout) = self.arrange_lanes(&readings);
        let laid_out = began.elapsed();
        let (zoom, small) = self.opening.as_ref().map_or((1.0, None), |opening| (opening.zoom, opening.small().map(|small| (small, opening.size))));
        // Laid out anew (sized, the readings grown or shrunk, a lane come or gone): it turns into the new layout (see
        // `render::Turn`).
        // (Not drawn as lanes, a small form of it in their place, there is none: see `render::Turn::draw`.)
        let turn = self.turn.follow(0, &lanes, &layout, zoom, now, !crate::ui::motion::reduced() && small.is_none());
        let placement = self.placement.as_ref().unwrap();
        let px = placement.px;
        // Drawn in what it is painted in (the window, but while it is sized), placed in the window there.
        let window = placement.painted;
        let size = ((window.right - window.left) as u32, (window.bottom - window.top) as u32);
        let offset = (window.left - placement.window.left, window.top - placement.window.top);
        let (width, height) = small.map_or((layout.width(), layout.height()), |(_, size)| size);
        // Where the panel rests in the window, and where it is now, slid
        // out by `shift` of the way it comes in.
        let rest = ((placement.panel.left - window.left) as f32 / px, (placement.panel.top - window.top) as f32 / px);
        let shift = self.shift.value(now);
        let opacity = self.opacity.value(now);
        let travel = match self.theme.entrance {
            Entrance::Beyond(extra) => (if self.edge == Edge::Top { height } else { width }) + extra,
            Entrance::Slide(distance) => distance,
        };
        let (mut x, mut y) = rest;
        match self.edge {
            Edge::Left => x -= shift * travel,
            Edge::Right => x += shift * travel,
            Edge::Top => y -= shift * travel,
        }

        let controller = self.controller;
        let seen = &self.opening.as_ref().unwrap().seen;
        // The knob under the pointer, and the one held (the slider in hand's).
        let held = self.sliding.and_then(|sliding| self.hits.iter().map(|hit| hit.4).find(|hit| hit.slider() == Some(sliding)));
        let thumbs_moving = self.thumbs.step(now, self.hover.filter(|hit| hit.eases()), held);
        // (Its hovers' grounds coming and going, and what is held down, held while the pointer is on it. Not what is
        // carried off its room, nothing of it drawn there: lit once it is back, from unlit.)
        let lit = self.hover.filter(|hit| !view::carried_off(*hit));
        let thumbs_moving = self.thumbs.light(now, lit, self.held_down.filter(|held| self.hover == Some(*held))) | thumbs_moving;
        // (Its own buttons lit as what they do is on.)
        let on = self.buttons_on(Some(&readings.samples));
        let thumbs_moving = switch_buttons(&mut self.thumbs, now, &on) | thumbs_moving;
        // (What it shows of what is written on its lanes, switched on and off: see `todo::switched`.)
        let thumbs_moving = crate::ui::todo::switched(self.window.hwnd).into_iter().fold(thumbs_moving, |moving, (hit, on, ways)| self.thumbs.switch_by(now, hit, on, ways) | moving);
        // (What is chosen of several, its mark sliding to it as it changes: the station's page, the notes' view.)
        let thumbs_moving = self.thumbs.choose(now, &view::choices(self.tab)) | thumbs_moving;
        // (What was just copied from it, marked so a moment.)
        let thumbs_moving = self.thumbs.mark_copied(now, view::copied(), crate::station::run::COPIED_FOR) | thumbs_moving;
        // (What just came from a device nearby, coming in.)
        let thumbs_moving = self.thumbs.mark_arrived(now, view::arrived(), crate::station::run::ARRIVED_FOR) | thumbs_moving;
        // (What is chosen together on it, marked so.)
        let thumbs_moving = self.thumbs.choose_together(now, crate::station::select::marked(self.window.hwnd.0 as isize)) | thumbs_moving;
        // What is kept at hand: the one held where it would go, the others making room; one let go, kept where it went
        // till the order comes so.
        let order: Vec<String> = crate::station::apps::shown().iter().map(|app| app.target.clone()).collect();
        let hold = self.apps.hold(&order);
        let thumbs_moving = self.thumbs.apps(now, &order, hold) | thumbs_moving;
        // (The preview's shortcut said on what the pointer rests on that may be looked at larger: not while a look is
        // up from it.)
        let says = crate::ui::look::hint_says().filter(|_| !crate::ui::look::up_for(self.window.hwnd));
        let hint = self.hint.step(self.hover.filter(|_| says.is_some()), now).zip(says.as_deref()).map(|((hit, shown), says)| (hit, shown, says));
        // A name written in where it shows on it, as it is now (a tag just made, its page turned to as it is found).
        if let Some(tag) = crate::ui::naming::turn(self.window.hwnd, &crate::station::run::shown().tags) {
            self.tab = self.tab.tagged(tag);
            crate::station::select::turned(self.window.hwnd.0 as isize, self.tab);
        }
        let (naming, naming_due) = crate::ui::naming::shown(self.window.hwnd, now);
        if let Some(due) = naming_due {
            self.next_frame = self.next_frame.min(due);
        }
        let scene = Scene { thumbs: &self.thumbs, settings_lit: self.settings_lit(), hint, sound_open: crate::ui::beside::sound_up_for(self.window.hwnd), naming: naming.as_ref(), ..scene_from(controller, &readings, &self.drawn, &self.theme, self.lang, self.scrolls, self.tab, self.hover_shown(), self.pinned, seen) };
        let remote = scene.remote();
        let edge = (!self.floating()).then_some(self.edge);
        // What it turns from keeps to the side the panel keeps to: the corner held as it is sized, else its edge.
        let (keeps_right, keeps_bottom) = match placement.held {
            Some(held) => (held.right, held.bottom),
            None => (placement.floating.is_none() && self.edge == Edge::Right, false),
        };
        let centred = placement.held.is_none() && placement.floating.is_none() && self.edge == Edge::Top;
        // Its buttons' row outside it (the dock's, see `DOCK_RACK`), from its corner, while the pointer is on it or on
        // them, or the settings asked from them are open.
        let rack = placement.rack.map(|(_, under)| {
            let (w, h) = DOCK_RACK;
            (width - w, if under { height } else { -h }, w, h)
        });
        let settings_lit = self.settings_lit();
        let racked = rack.filter(|_| self.pointer.is_some_and(|pointer| self.on_panel(pointer)) || settings_lit.is_some());
        // (Coming and going: pressed only while it is there.)
        let rack_moving = self.rack_seen.toward(if racked.is_some() { 1.0 } else { 0.0 }, now, crate::ui::motion::HOVER_IN, crate::ui::motion::HOVER_OUT);
        let rack_seen = self.rack_seen.value(now);
        let rack_shown = rack.filter(|_| rack_seen > 0.0).map(|rack| (rack, racked.is_some()));
        if self.sizing.is_some() {
            self.badge_last = self.sizing;
        }
        let badge_moving = self.badge_seen.toward(if self.sizing.is_some() { 1.0 } else { 0.0 }, now, crate::ui::motion::HOVER_IN, crate::ui::motion::HOVER_OUT);
        let badge_seen = self.badge_seen.value(now);
        let badge = self.badge_last.filter(|_| badge_seen > 0.0);
        let turning = &mut self.turn;
        let (layers, behind, frost) = (&mut self.layers, &mut self.behind, self.frost);
        let (lang, theme) = (self.lang, &self.theme);
        let mut rack_hits: Vec<view::HitBox> = Vec::new();
        let mut drawn = None;
        // A thing on its station dragged off it: lifted off its room, as it was drawn there (see `carry`).
        // (With what is carried with it, those of them whose rooms show, each from its own room: see `carry::Tile`.)
        let lifting = self.lifting.take().filter(|(hit, ..)| self.hits.iter().any(|box_| box_.4 == *hit)).map(|(hit, carried, drag, from)| {
            let boxes: Vec<(Hit, (f32, f32))> = carried.iter().filter_map(|one| self.hits.iter().find(|box_| box_.4 == *one).map(|&(hx, hy, ..)| (*one, (hx, hy)))).take(crate::carry::FLOWN).collect();
            (hit, carried, drag, from, boxes)
        });
        let mut lifted = None;
        // What its station showed as last drawn, where it shows otherwise now (see `station_was`).
        let station_now = crate::station::Drawn::now();
        let station_was = self.station_was.replace((station_now.clone(), lanes.clone(), layout.clone())).filter(|(was, ..)| station_now.moved_from(was) && !crate::ui::motion::reduced());
        let away = &mut self.away;
        // Turned to another PC since it was last drawn: what showed then, drawn as it slides away (see `render::Slide`).
        let slide_from = self.slide_from.take();
        let old = slide_from.as_ref().map(|from| {
            let scene = scene_from(controller, &from.readings, &self.drawn, &self.theme, self.lang, view::Scrolls::default(), self.tab, None, self.pinned, &from.seen);
            let lanes = view::lanes(&scene);
            (scene, lanes)
        });
        let slide = &mut self.slide;
        let surface = self.surface.as_mut().unwrap();
        surface.offset(offset);
        let drawing = began.elapsed();
        view::faces();
        let painted = surface.draw(&self.gfx, size, px, |frame| {
            frame.origin(0.0, 0.0);
            if let Some((hit, carried, _, _, boxes)) = &lifting {
                lifted = Some(render::record_tiles(frame, &scene, &lanes, &layout, None, 1.0, (0.0, 0.0), boxes)).filter(|tiles| tiles.first().is_some_and(|(first, ..)| first == hit));
                if lifted.is_some() {
                    crate::ui::view::carry_tiles(carried.clone());
                }
            }
            if opacity < 1.0 {
                let everything = D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX };
                let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: everything, opacity, ..Default::default() };
                unsafe { frame.dc.PushLayer(&layer, None) };
            }
            let backdrop = behind.as_mut().and_then(|behind| behind.backdrop(&frame.dc, px, window, rest));
            let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small, size: (width, height), at: (0.0, 0.0), edge, backdrop, frost, rough: false };
            let local = Matrix3x2::translation(x, y);
            // A thing carried off its station put down and taken off it: turning from how it was drawn as it was
            // carried (its room outlined) into how it is drawn now.
            let gone_from = away.follow(|| render::record(frame, &scene, &lanes, &layout, None, 1.0, (0.0, 0.0))).filter(|_| turn.is_none());
            // What is on its station otherwise than it was drawn (something came, or begins to come, or was put on
            // it or taken off): turning from how it was drawn, each thing moving to where it is now, what came fading
            // in. (One under way, or laid out anew, turns on as it does.)
            // (Drawn as it was then: its lanes as they were, laid out as they were, kept to the side it keeps to.)
            let changed_from = || {
                station_was.filter(|_| turn.is_none()).map(|(was, old_lanes, old)| {
                    let (old_w, old_h) = (old.width(), old.height());
                    let at = (if keeps_right { width - old_w } else if centred { (width - old_w) / 2.0 } else { 0.0 }, if keeps_bottom { height - old_h } else { 0.0 });
                    was.as_was(|| view::as_was(|| render::record(frame, &scene, &old_lanes, &old, None, 1.0, at)))
                })
            };
            // (With motion reduced, at once.)
            let turn = match gone_from.or_else(changed_from).filter(|_| !crate::ui::motion::reduced() && small.is_none()) {
                Some(from) => {
                    turning.begin(now, from);
                    Some(0.0)
                }
                None => turn,
            };
            // (What showed, kept to the side the panel keeps to, as dimmed as it was.)
            if let (Some(from), Some((old_scene, old_lanes))) = (&slide_from, &old) {
                let (old_w, old_h) = (from.layout.width(), from.layout.height());
                let at = (if keeps_right { width - old_w } else if centred { (width - old_w) / 2.0 } else { 0.0 }, if keeps_bottom { height - old_h } else { 0.0 });
                let lit = render::lit_of(old_scene);
                // (Turned again mid-slide: on from where that one got to.)
                let parts = render::Slide::under_way(slide.take(), now).unwrap_or_else(|| {
                    view::as_was(|| render::record(frame, old_scene, old_lanes, &from.layout, None, 1.0, at)).into_iter().map(|part| if lit < 1.0 && !part.of_bar() { part.faded(lit) } else { part }).collect()
                });
                *slide = Some(render::Slide::new(now, from.ahead, parts));
            }
            let sliding = slide.as_ref().and_then(|slide| slide.at(now));
            drawn = Some(match (sliding, turn) {
                (Some(t), _) => slide.as_mut().unwrap().draw(frame, &picture, layers, local, px, t),
                // Turning: what it turns from kept to the side the panel keeps to.
                (None, Some(t)) => turning.draw(frame, &picture, layers, local, px, t, |old, old_zoom| {
                    let k = old_zoom / zoom;
                    let (old_w, old_h) = (old.width() * k, old.height() * k);
                    (if keeps_right { width - old_w } else if centred { (width - old_w) / 2.0 } else { 0.0 }, if keeps_bottom { height - old_h } else { 0.0 })
                }),
                (None, None) => layers.draw(frame, &picture, local, px),
            });
            // (Not shown, a frame part of which failed: see `Frame::fail`.)
            if let Some(Err(error)) = &drawn {
                frame.fail(error.clone());
            }
            if let Some(((rx, ry, rw, _), there)) = rack_shown {
                frame.origin(x, y);
                let mut going_hits = Vec::new();
                let hits = if there { &mut rack_hits } else { &mut going_hits };
                frame.faded(rack_seen, || paint_rack(frame, theme, (rx, ry, rw), &|hit, on| scene.on(hit, on), scene.pinned, settings_lit, (&|hit| scene.lit(hit), &|hit| scene.pressed(hit)), hits));
                frame.origin(0.0, 0.0);
            }
            if let Some((size, limit)) = badge {
                frame.place(Matrix3x2::translation(x, y));
                frame.faded(badge_seen, || size_badge(frame, theme, size, limit, lang, (width, height)));
                frame.origin(0.0, 0.0);
            }
            if opacity < 1.0 {
                unsafe { frame.dc.PopLayer() };
            }
        });
        drop(readings);
        let (drew, took) = (began.elapsed(), surface.took);
        let drawn = match (painted, drawn) {
            (Ok(()), Some(Ok(drawn))) => drawn,
            // Not drawn: drawn again shortly (the device gone, on a new one).
            (painted, drawn) => {
                gfx::failed("panel", &self.gfx, painted.as_ref().err().or(drawn.as_ref().and_then(|drawn| drawn.as_ref().err())));
                self.next_frame = now + DEVICE_RETRY;
                return;
            }
        };
        let (hits, moving, grounded) = (drawn.hits, drawn.moving, drawn.grounded);
        if let (Some((_, carried, drag, from, _)), Some(recorded)) = (lifting, lifted) {
            // (Each in its room on the screen, its box as large as it is drawn there.)
            let tiles: Vec<crate::carry::Tile> = recorded
                .into_iter()
                .filter_map(|(hit, parts, home)| {
                    let (.., w, h, _) = *self.hits.iter().find(|box_| box_.4 == hit)?;
                    let at = self.hit_on_screen(hit)?;
                    Some(crate::carry::Tile { hit: crate::carry::Off::Tile(hit), parts, home, size: (w, h), at: POINT { x: at.left, y: at.top } })
                })
                .collect();
            if !tiles.is_empty() {
                let count = crate::station::select::landing(&carried);
                let carried = carried.into_iter().map(crate::carry::Off::Tile).collect();
                let lifted = crate::carry::Lifted { carried, count, drag, tiles, from, px, over: placement.panel, window: self.window.hwnd, look: self.menu_look() };
                crate::carry::begin(&self.gfx, lifted);
            }
        }
        self.gfx.sweep();
        // Sized by hand, and now drawn at rest: what was made for it as it was sized is let go (see `Gfx::settle`).
        if by_hand {
            self.was_sized = true;
        } else if std::mem::take(&mut self.was_sized) {
            self.gfx.settle();
        }
        // The effects that drew the ground are not needed again until it
        // changes; what they hold is let go.
        if grounded {
            self.gfx.clear_caches();
        }
        // (Its own faces: what another window of this thread drew meanwhile was let go of as it began.)
        let faces = view::faces();
        let mut choices_moving = false;
        if let Some(hits) = hits {
            // (Its buttons over what is under them.)
            // (What moves with the charts first, over them.)
            self.hits = rack_hits.into_iter().chain(moving.iter().copied()).chain(hits).collect();
            self.moving = moving;
            // Another PC shown: nothing in it acts on either PC, nor is lit as though it would (see `remote_takes`), but
            // what plays there where it lets this PC control it.
            if remote {
                let controls = self.pcs_shown.as_ref().and_then(|pcs| pcs.playing.as_ref()).is_some_and(|there| there.control);
                self.hits.retain(|hit| remote_takes(hit.4, controls));
            }
            self.faces = faces;
            choices_moving = view::show_choice(&mut self.scrolls, &mut self.choice_shown, &self.hits, self.tab.there(&crate::station::run::shown()));
            self.follow_settings();
            self.hover_again();
        } else if self.turn.turning(now) {
            // Turning into its new layout: nothing on it is pressed where it was laid out before, nor anywhere till it
            // is where it goes (see `render::Turn::draw`), but its buttons outside it. Turned, its readings are drawn
            // anew, to be pressed where they are (laid out back as they were, they were otherwise drawn as kept).
            self.hits = rack_hits;
            self.layers.draw_anew();
            self.hover_again();
        } else if moving != self.moving {
            // (Where they are now, the rest as they were: the pointer over one now, or no longer, is told.)
            self.hits.retain(|hit| !self.moving.contains(hit));
            self.hits.splice(0..0, moving.iter().copied());
            self.moving = moving;
            if self.pointer.is_some_and(|at| self.lit_at(at) != self.hover) {
                self.hover_again();
            }
        }
        // (In the window: where it is painted in it, and where in that.)
        self.corner = (x + offset.0 as f32 / px, y + offset.1 as f32 / px);
        self.show_stations();
        self.bar = layout.bar();

        // At rest only the charts move, a plot's width over its span: the
        // panel is drawn again when they have crept a quarter of a pixel (or, with none, four times a second).
        let sliding = self.slide.as_ref().is_some_and(|slide| slide.at(now).is_some());
        if !sliding {
            self.slide = None;
        }
        let moving = thumbs_moving || settings_window::bounce(self.settings_from).is_some() || !self.shift.done(now) || !self.opacity.done(now) || lists_moving || choices_moving || crate::ui::view::gliding_drawn() || (self.carding && crate::ui::hover_card::gliding()) || self.turn.turning(now) || self.restoring.is_some() || homing || rack_moving || badge_moving || sliding || self.pc_lit.as_ref().is_some_and(|fade| fade.at(now) != fade.to);
        self.next_frame = if moving {
            now
        } else {
            let speed = layout.plot_width(&self.theme, &lanes).map(|width| width * px / self.prefs.chart_seconds as f32);
            now + settings_window::creeping(speed)
        };
        if let Some(due) = pc_due {
            self.next_frame = self.next_frame.min(due);
        }
        // (Sooner, the preview's shortcut due to be said, or coming in.)
        if let Some(due) = self.hint.due(now) {
            self.next_frame = self.next_frame.min(due);
        }
        // (Or an address's row due to stop saying it was copied.)
        if let Some(due) = crate::ui::view::copied_due(now) {
            self.next_frame = self.next_frame.min(due);
        }
        // The sound's page due to open or close as the pointer rests on the output's name or has left it (see
        // `outputs::Rest`).
        if let Some(due) = self.sound_rest.due() {
            self.next_frame = self.next_frame.min(due);
        }
        // (So are the hidden icons, by the button by the time.)
        if let Some(due) = self.tray_rest.due() {
            self.next_frame = self.next_frame.min(due);
        }
        // (And the list of the PCs, by the name of the one shown.)
        if let Some(due) = self.pcs_rest.due() {
            self.next_frame = self.next_frame.min(due);
        }
        // The card of what the pointer rests on, due; or due sooner; or gliding to its place (see `hover_card::gliding`).
        if self.resting.due().is_some() || (self.carding && crate::ui::hover_card::gliding()) {
            self.follow_card();
        }
        // A to-do written on it: its caret blinking, the input method's words put at it.
        let hwnd = self.window.hwnd;
        if let (_, Some(due)) = crate::ui::todo::field(hwnd, now) {
            self.next_frame = self.next_frame.min(due);
        }
        if crate::ui::todo::writing(hwnd) {
            if let Some(field) = self.on_screen(crate::ui::todo::caret_in(hwnd)) {
                crate::ui::todo::placed(hwnd, field, px);
            }
        }
        // A name written in where it shows on it: the input method's words put at its caret.
        if crate::ui::naming::writing(hwnd) {
            if let Some(field) = self.on_screen(Hit::Naming) {
                crate::ui::naming::placed(hwnd, field, px);
            }
        }
        // A frame slow enough to be seen, noted (as the widgets' and the settings' are). Each, part by part, for the
        // performance pass, while its marks are written.
        let whole = began.elapsed();
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        crate::perf::mark(|| {
            format!(
                "panel parts {:.2} ms: laid out {:.2} (followed {:.2}, read {:.2}, arranged {:.2}), made ready {:.2}, drawn {:.2} (given {:.2}, painted {:.2}, ended {:.2}; {}), handed {:.2}, after {:.2}; {:?}{}",
                ms(whole), ms(laid_out), ms(followed), ms(read - followed), ms(laid_out - read), ms(drawing - laid_out), ms(drew - drawing), ms(took.given), ms(took.painted), ms(took.ended), took.spent, ms(took.handed), ms(whole - drew), self.part, if moving { ", moving" } else { "" }
            )
        });
        if whole > SLOW_FRAME {
            let what = format!("{:?}, {} lanes, {}x{} px{}{}, {}", self.part, lanes.len(), size.0, size.1, if by_hand { ", sized by hand" } else { "" }, if moving { ", moving" } else { "" }, self.gfx.drawing_on());
            crate::widget::note_sparingly("panel frame", || {
                format!(
                    "panel: a frame took {:.1} ms: laid out {:.1}, made ready {:.1}, drawn {:.1} (its surface given in {:.1}, painted {:.1} (its drawing ended in {:.1}; of it {}), handed to the compositor {:.1}), after {:.1}; {what}",
                    ms(whole), ms(laid_out), ms(drawing - laid_out), ms(drew - drawing), ms(took.given), ms(took.painted), ms(took.ended), took.spent, ms(took.handed), ms(whole - drew)
                )
            });
        }
        // (Its lanes as drawn, to be drawn where they were as it turns into others: see `render::Turn::keep`.)
        self.turn.keep(lanes);
    }

    /// Draws what plays as it is at `now`, slid out by as much of the way as it has come (its frame's start is
    /// `frame`'s: a closing done is finished there, and the device followed).
    /// Whether what its own buttons do is on: the pin, the settings, and (as `history` says, where it shows readings)
    /// the overlay's and the game's.
    fn buttons_on(&self, history: Option<&[Arc<Sample>]>) -> Vec<(Hit, bool)> {
        let mut on = vec![(Hit::Pin, self.pinned), (Hit::Settings, self.settings_lit().is_some())];
        if let Some(history) = history {
            on.push((Hit::Overlay, self.controller.overlay_wanted()));
            on.push((Hit::Game, view::game_shown(history.last().map(std::slice::from_ref).unwrap_or_default())));
        }
        on
    }

    fn frame_music(&mut self, now: Instant) {
        let on = self.buttons_on(None);
        let switching = switch_buttons(&mut self.thumbs, now, &on);
        // Settling after it was sized (see `music_settle`): as a widget settles, from the hand's room to its layout's.
        if let Some((since, drag, from, to)) = self.music_settle {
            let t = (now.saturating_duration_since(since).as_secs_f32() / crate::widget::SETTLE.as_secs_f32()).min(1.0);
            let eased = crate::ui::motion::MOVE.at(t);
            let room = (from.0 + (to.0 - from.0) * eased, from.1 + (to.1 - from.1) * eased);
            self.music_sized_to(drag, room, now);
            if t >= 1.0 {
                self.music_settle = None;
                self.sized_room = None;
                // Away from the edge: kept where it came to rest, as it is kept where it is let go (see `let_go`; kept
                // where it was let go, larger, it was placed there as its corner was let go, and jumped).
                let rested = if self.floating() { self.kept_at() } else { None };
                if let Some(placement) = &mut self.placement {
                    placement.held = None;
                    if let Some(rested) = &rested {
                        placement.floating = Some(rested.at);
                    }
                }
                self.arrange();
                if let Some(rested) = rested {
                    if let Some(placement) = &mut self.placement {
                        placement.anchor = POINT { x: rested.screen.0, y: rested.screen.1 };
                    }
                    crate::app().change(|settings| settings.panel_at = Some(rested));
                }
            }
        }
        let size = self.music_size();
        let placement = self.placement.as_ref().unwrap();
        let px = placement.px;
        let window = placement.painted;
        let surface_size = ((window.right - window.left) as u32, (window.bottom - window.top) as u32);
        let offset = (window.left - placement.window.left, window.top - placement.window.top);
        let rest = ((placement.panel.left - window.left) as f32 / px, (placement.panel.top - window.top) as f32 / px);
        let (shift, opacity) = (self.shift.value(now), self.opacity.value(now));
        // In from beyond the edge, its shadow's room too.
        let travel = if self.edge == Edge::Top { size.1 } else { size.0 } + self.theme.margin;
        let (mut x, mut y) = rest;
        match self.edge {
            Edge::Left => x -= shift * travel,
            Edge::Right => x += shift * travel,
            Edge::Top => y -= shift * travel,
        }
        // Its buttons: in its top right corner, or in their row outside it (see `Placement::rack`), from its corner.
        let rack = placement.rack.map(|(_, under)| {
            let (w, h) = RACK;
            (size.0 - w, if under { size.1 } else { -h }, w, h)
        });
        let at = cursor_position().map(|cursor| ((cursor.x - window.left) as f32 / px - x, (cursor.y - window.top) as f32 / px - y));
        let within = |(px_x, px_y): (f32, f32), (rx, ry, rw, rh): (f32, f32, f32, f32)| px_x >= rx && px_y >= ry && px_x < rx + rw && px_y < ry + rh;
        let pointer = at.filter(|at| within(*at, (0.0, 0.0, size.0, size.1)));
        let at_buttons = at.filter(|at| pointer.is_some() || rack.is_some_and(|rack| within(*at, rack)));
        let settings_lit = self.settings_lit();
        let shows = crate::ui::music::Shows::from(&self.controller.config.lock().unwrap().view);
        let family = self.theme.body.family;
        let ground = crate::ui::music::Ground::of(&shows, self.theme.dark);
        let (theme, frost, behind, skin_ground) = (&self.theme, self.frost, &mut self.behind, &mut self.music_ground);
        let thumbs = &self.thumbs;
        let music = &mut self.music;
        let layer = &mut self.music_layer;
        self.music_frames += 1;
        let key = self.music_frames;
        let mut painted = None;
        let pinned = self.pinned;
        // Its settings and its pin (as the readings' bar has them) and the full screen, at its top right while the
        // pointer is over it.
        let mut buttons = Vec::new();
        let surface = self.surface.as_mut().unwrap();
        surface.offset(offset);
        // (Its record's middle may be handed to the compositor to turn, shown wholly: see `music::Spun`.)
        let hand = surface.spins() && opacity >= 1.0;
        let drawn = surface.draw(&self.gfx, surface_size, px, |frame| {
            if opacity < 1.0 {
                let everything = D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX };
                let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: everything, opacity, ..Default::default() };
                unsafe { frame.dc.PushLayer(&layer, None) };
            }
            // On the skin: its ground under it, as the readings' is under them.
            if let crate::ui::music::Ground::Skin { .. } = ground {
                frame.origin(0.0, 0.0);
                let backdrop = behind.as_mut().and_then(|behind| behind.backdrop(&frame.dc, px, window, rest));
                if let Err(error) = skin_ground.draw_whole(frame, theme, size, backdrop, frost, false, Matrix3x2::translation(x, y), px) {
                    crate::journal::note(format!("panel: what plays' ground not drawn: {error}"));
                }
            }
            frame.origin(x, y);
            // (Round it, the room for its shadow.)
            let area = (-24.0, -24.0, size.0 + 48.0, size.1 + 48.0);
            let in_pixels = frame.pixels_of(windows_numerics::Matrix3x2::identity());
            let hand = hand && crate::ui::music::Spun::handable(&in_pixels);
            let drew = layer.draw(frame, key, windows_numerics::Matrix3x2::identity(), area, px, None, |frame| {
                painted = Some(music.paint(frame, size, &shows, ground, family, px, pointer, now, hand));
                Ok(())
            });
            if drew.is_err() {
                painted = None;
            }
            if let Some(spun) = painted.as_mut().and_then(|painted: &mut crate::ui::music::Painted| painted.spun.take()) {
                spun.hand(frame, in_pixels);
            }
            if at_buttons.is_some() || settings_lit.is_some() {
                // (The pointer away: over none of them.)
                let (px_x, px_y) = at_buttons.unwrap_or((f32::NEG_INFINITY, f32::NEG_INFINITY));
                let colour = music.ground_colour(size);
                let (side, gap) = (crate::ui::buttons::SIZE, crate::ui::buttons::GAP);
                // (In its corner, or in their row.)
                let (top, right) = match rack {
                    Some((rx, ry, rw, _)) => (ry + RACK_INSET, rx + rw),
                    None => music.top_right(size),
                };
                for (index, (button, hit)) in [(crate::ui::buttons::Button::Pin, Hit::Pin), (crate::ui::buttons::Button::Settings, Hit::Settings), (crate::ui::buttons::Button::Full, Hit::Full)].into_iter().enumerate() {
                    let (bx, by) = (right - side - index as f32 * (side + gap), top);
                    let over = px_x >= bx && px_x < bx + side && px_y >= by && px_y < by + side;
                    let settings = button == crate::ui::buttons::Button::Settings;
                    let lit = thumbs.on(hit).unwrap_or(if (button == crate::ui::buttons::Button::Pin && pinned) || (settings && settings_lit.is_some()) { 1.0 } else { 0.0 });
                    let grown = if settings { settings_lit.unwrap_or(1.0) } else { 1.0 };
                    let centre = crate::ui::canvas::Point { x: bx + side / 2.0, y: by + side / 2.0 };
                    let over = thumbs.lit(hit).unwrap_or(if over { 1.0 } else { 0.0 });
                    // (On the skin, as the readings' are; else in the colour of its own ground there.)
                    frame.scaled(centre.x, centre.y, thumbs.pressed(hit), |frame| match ground {
                        crate::ui::music::Ground::Skin { .. } => crate::ui::buttons::paint(frame, centre, button, lit, over, theme.dark, theme.text3.alpha(0.5), grown),
                        _ => crate::ui::buttons::paint_on(frame, centre, button, lit, over, colour, grown),
                    });
                    buttons.push((bx, by, side, side, hit));
                }
            }
            frame.origin(0.0, 0.0);
            if opacity < 1.0 {
                unsafe { frame.dc.PopLayer() };
            }
        });
        let Some(painted) = painted.filter(|_| drawn.is_ok()) else {
            // Not drawn: drawn again shortly (the device gone, on a new one).
            gfx::failed("panel", &self.gfx, drawn.as_ref().err());
            self.next_frame = now + DEVICE_RETRY;
            return;
        };
        self.gfx.sweep();
        // (Its buttons over what is under them.)
        self.hits = buttons.into_iter().chain(painted.hits).collect();
        self.follow_settings();
        self.corner = (x + offset.0 as f32 / px, y + offset.1 as f32 / px);
        self.show_stations();
        self.bar = view::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
        // (Settling after it was sized, too: see `music_settle`.)
        let moving = switching || !self.shift.done(now) || !self.opacity.done(now) || painted.busy || self.music_settle.is_some() || self.restoring.is_some() || settings_window::bounce(self.settings_from).is_some();
        // (At rest, drawn again as what plays shows something else next: the track's fill, the time left, a word.)
        let rest = painted.due.map_or(Duration::from_millis(250), |due| due.saturating_duration_since(now).min(Duration::from_millis(250)));
        self.next_frame = if moving { now } else { now + rest };
    }

    /// Whether the settings, open, were asked from its settings' button (it shows so, lit, and they pour back into it).
    fn settings_here(&self) -> bool {
        let from = settings_window::asked_from();
        from.is_some() && from == self.settings_from
    }

    /// Its settings' button lit, and how large (see `view::Scene::settings_lit`): the settings asked from it open, or
    /// just poured back into it.
    fn settings_lit(&self) -> Option<f32> {
        if self.settings_here() { Some(1.0) } else { settings_window::bounce(self.settings_from) }
    }

    /// The settings asked from its settings' button, open: told where it is now, drawn somewhere else (the panel laid
    /// out anew), so they pour back into it there. Asked from elsewhere, or closed and done bouncing: no longer its.
    fn follow_settings(&mut self) {
        if !self.settings_here() {
            if settings_window::bounce(self.settings_from).is_none() {
                self.settings_from = None;
            }
            return;
        }
        let Some(now) = self.on_screen(Hit::Settings) else { return };
        if let Some(from) = self.settings_from.filter(|from| *from != now) {
            settings_window::asked_from_moved(from, Some(now));
            self.settings_from = Some(now);
        }
    }

    /// Where on the screen the region `hit` was last drawn (physical px), if it was.
    fn on_screen(&self, hit: Hit) -> Option<RECT> {
        let placement = self.placement.as_ref()?;
        let (px, window) = (placement.px, placement.window);
        let screen = |at: f32, from: f32, origin: i32| origin + ((at + from) * px).round() as i32;
        let (x, y, w, h, _) = self.hits.iter().find(|region| region.4 == hit)?;
        Some(RECT { left: screen(*x, self.corner.0, window.left), top: screen(*y, self.corner.1, window.top), right: screen(x + w, self.corner.0, window.left), bottom: screen(y + h, self.corner.1, window.top) })
    }

    /// Which hit region a point in the window's client area (physical px) is in.
    fn hit_at(&self, client: POINT) -> Option<Hit> {
        self.hits_at(client).next()
    }

    /// Which hit region a point on the screen (physical px) is in, as it was last drawn.
    fn hit_at_screen(&self, at: POINT) -> Option<Hit> {
        let window = self.placement.as_ref()?.window;
        self.hit_at(POINT { x: at.x - window.left, y: at.y - window.top })
    }

    /// Where each thing drawn is on the screen (physical px), as it was just drawn.
    fn hits_on_screen(&self) -> Vec<(RECT, Hit)> {
        let Some(placement) = &self.placement else { return Vec::new() };
        let (px, window) = (placement.px, placement.window);
        let screen = |at: f32, from: f32, origin: i32| origin + ((at + from) * px).round() as i32;
        self.hits
            .iter()
            .map(|(x, y, w, h, hit)| (RECT { left: screen(*x, self.corner.0, window.left), top: screen(*y, self.corner.1, window.top), right: screen(x + w, self.corner.0, window.left), bottom: screen(y + h, self.corner.1, window.top) }, *hit))
            .collect()
    }

    /// Where it shows a station, as it was just drawn, told to the station (see `station::run::shows_at`); where what
    /// may be looked at larger is, told to the look at one of them up (see `ui::look::tiles`).
    fn show_stations(&self) {
        let on_screen = self.hits_on_screen();
        // (Another PC's storage lane takes no folder: those told of there are its own.)
        let lands = |hit: &Hit| hit.lands().filter(|lands| self.pc.is_none() || !matches!(lands, crate::station::run::Lands::Folders));
        crate::station::run::shows_at(self.window.hwnd, on_screen.iter().filter_map(|(rect, hit)| Some((*rect, lands(hit)?))).collect());
        // (Its window the whole screen: what is opened from it, a file's card, put beside the panel.)
        crate::ui::held::shows_in(self.window.hwnd, self.placement.as_ref().map(|placement| placement.panel));
        crate::ui::look::tiles(self.window.hwnd, looks_in(&on_screen).into_iter().map(|(hit, rect)| (hit.key(), rect)).collect());
    }

    /// Each hit region a point in the window's client area (physical px) is in, in the order they were drawn.
    fn hits_at(&self, client: POINT) -> impl Iterator<Item = Hit> + '_ {
        view::under(&self.hits, self.dips(client)).map(|hit| hit.4)
    }

    /// A point in the window's client area (physical px) where the panel draws it (its DIPs, from its corner).
    fn dips(&self, client: POINT) -> (f32, f32) {
        let px = self.placement.as_ref().map_or(1.0, |placement| placement.px);
        (client.x as f32 / px - self.corner.0, client.y as f32 / px - self.corner.1)
    }

    /// Whether a thing kept at hand is being dragged among the others on it.
    fn dragging_app(&self) -> bool {
        self.apps.moved()
    }

    /// What is under the pointer found again where it stays as what is drawn moves under it (a list scrolled, things
    /// moving to new places): lit as it is.
    fn hover_again(&mut self) {
        let Some(at) = self.pointer else { return };
        let hover = self.lit_at(at);
        if hover != self.hover {
            // (What was said of what was there is not of what is there now.)
            self.unsay();
            self.hover = hover;
            self.next_frame = Instant::now();
        }
        self.follow_card();
    }

    /// The card beside it: of the spot of the AI component's dock the pointer is on (what every source spent today, a
    /// source's ring, the sessions at work), or of the folder in the storage lane it rests on, beside the panel away
    /// from its edge (kept as what it tells changes); else none.
    fn follow_card(&mut self) {
        // Held (see `hover_card::hold`): up wherever the pointer goes, of what it was held for, shown on only as it
        // comes; beside another window, none of this one's meanwhile.
        let held = match crate::ui::hover_card::held() {
            Some(owner) if owner != self.window.hwnd => return,
            Some(_) => crate::ui::hover_card::showing(),
            None => None,
        };
        // (Come in and held: as what it tells changes, drawn so, while what it is of shows here. Else as it is.)
        let settled = held.is_some() && !crate::ui::hover_card::gliding();
        if held.is_none() {
            // (Let go, it stays away while the pointer stays where it was: see `hover_card::kept_away`.)
            if crate::ui::hover_card::kept_away(self.window.hwnd, self.hover) {
                self.resting.off();
                self.carding = false;
                return;
            }
            if self.follow_event() {
                return;
            }
        }
        // (None while a card or a picker it opened is up over it: that is what the pointer is about. One to be held, of
        // what was pressed, at once, wherever the pointer went since.)
        let forced = held.or(self.holding);
        let hit = match (forced, self.hover) {
            (Some(hit), _) => hit,
            (None, Some(hit)) if hit.carded() && !crate::ui::calendar::edit::up_for(self.window.hwnd) && !crate::ui::pick::up_for(self.window.hwnd) => hit,
            _ => {
                self.resting.off();
                if std::mem::take(&mut self.carding) {
                    crate::ui::hover_card::hide();
                }
                return;
            }
        };
        let now = Instant::now();
        let shows = if forced.is_some() { now } else { self.resting.on(hit, self.carding, now) };
        if shows > now {
            self.next_frame = self.next_frame.min(shows);
            return;
        }
        let Some(placement) = self.placement.as_ref() else { return };
        // (Every spot that has one: what is behind each one's card is taken with this one's, see `hover_card::show`.)
        let spots: Vec<_> = self.hits.iter().filter(|hit| hit.4.carded()).filter_map(|&(x, y, w, h, hit)| Some((hit, self.box_on_screen((x, y, w, h))?))).collect();
        if settled && !spots.iter().any(|(spot, _)| Some(*spot) == held) {
            return;
        }
        use crate::ui::hover_card::Side;
        let side = match self.edge {
            Edge::Left => Side::Right,
            Edge::Right => Side::Left,
            Edge::Top => Side::Below,
        };
        let look = self.menu_look();
        // (Clear of its buttons' row, where it has one outside it: the card lay over them.)
        let clear = placement.rack.map(|(rack, _)| rack);
        let lane = self.hits.iter().find(|hit| hit.4 == Hit::FoldersArea).and_then(|&(x, y, w, h, _)| self.box_on_screen((x, y, w, h)));
        let by = crate::ui::hover_card::beside(hit, placement.panel, lane, side);
        self.resting.shown();
        // (Another PC shown: the folders it told of, none known yet where it told none.)
        let there = self.pc.as_ref().filter(|_| self.part == Part::Monitor).map(|pc| crate::pcs::machine(pc, |machine| machine.folders.clone()).unwrap_or_default());
        crate::ui::hover_card::show(self.window.hwnd, crate::ui::hover_card::Of { hit, theme: &self.theme, prefs: &self.drawn, lang: self.lang, look, whole: placement.panel, there }, by, &spots, side, clear);
        self.carding = true;
        if self.holding.take().is_some() {
            crate::ui::hover_card::hold();
        }
    }

    /// The card of the event whose row the pointer rests on, looked at (see `calendar::edit`): shown after its rest, at
    /// once where one is up (it goes from row to row with the pointer), put away as the pointer leaves the row and it.
    /// Held, it stays wherever the pointer goes. Whether that card is what the pointer is about (no other card then).
    fn follow_event(&mut self) -> bool {
        use crate::ui::calendar::edit;
        let hwnd = self.window.hwnd;
        let key = match self.hover {
            Some(Hit::Calendar(view::calendar::CalendarHit::Event(key))) => Some(key),
            _ => None,
        };
        if edit::held() || crate::ui::pick::up_for(hwnd) {
            return key.is_some() || edit::up_for(hwnd);
        }
        let Some(key) = key else {
            edit::let_go(hwnd);
            self.eventing = None;
            return false;
        };
        if std::mem::take(&mut self.carding) {
            crate::ui::hover_card::hide();
        }
        // (Up already, or put away while the pointer stayed on the row: as it is.)
        let up = edit::shown_for(hwnd);
        if up == Some(key) || (up.is_none() && self.eventing == Some(key)) {
            self.resting.shown();
            return true;
        }
        let now = Instant::now();
        let shows = self.resting.on(Hit::Calendar(view::calendar::CalendarHit::Event(key)), up.is_some(), now);
        if shows > now {
            self.next_frame = self.next_frame.min(shows);
            return true;
        }
        self.resting.shown();
        self.eventing = Some(key);
        if !self.open_event(key, false) {
            edit::let_go(hwnd);
        }
        true
    }

    /// The card of the event of the row keyed `key` opened beside it, level with the row, held or looked at alone
    /// (`held`, see `calendar::edit`). Whether it is up.
    fn open_event(&mut self, key: u64, held: bool) -> bool {
        let row = self.hits.iter().find(|one| one.4 == Hit::Calendar(view::calendar::CalendarHit::Event(key))).and_then(|&(x, y, w, h, _)| self.box_on_screen((x, y, w, h)));
        let (Some(row), Some(placement)) = (row, self.placement.as_ref()) else { return false };
        use crate::ui::hover_card::Side;
        let side = match self.edge {
            Edge::Left => Side::Right,
            Edge::Right => Side::Left,
            Edge::Top => Side::Below,
        };
        let whole = placement.panel;
        crate::ui::calendar::open_card(self.window.hwnd, key, whole, row, side, self.menu_look(), self.lang, crate::ui::calendar::grid(&self.drawn, self.lang), held)
    }

    /// What it said under the pointer taken away.
    fn unsay(&mut self) {
        if std::mem::take(&mut self.saying) {
            crate::ui::tip::hide();
        }
    }

    /// A thing kept at hand pressed, the pointer at `client` (physical px in the window): moved far enough, where it has
    /// it, and the place it would go (the one it is over, where it is over one), drawn so as soon as can be.
    fn held_at(&mut self, client: POINT) {
        let Some(now) = cursor_position() else { return };
        let px = self.placement.as_ref().map_or(1.0, |placement| placement.px);
        // (The place it is over, which stands still as the others make room: whatever else is drawn there, the "+"
        // after them among it.)
        let slot = self.hits_at(client).find_map(|hit| if let Hit::AppSlot(slot) = hit { Some(slot) } else { None });
        if self.apps.follow(now, (client.x as f32 / px - self.corner.0, client.y as f32 / px - self.corner.1), slot) {
            self.next_frame = Instant::now();
        }
    }

    /// What the pointer at `client` (physical px in the window) lights: what it is on (a list itself is not lit, its
    /// rows are), or, on its way from a spot of the AI component's dock to the card beside it (over the rest of the
    /// dock, across to the card), that spot still, its card up.
    fn lit_at(&self, client: POINT) -> Option<Hit> {
        let hover = self.hit_at(client).filter(|hit| hit.lights());
        match (hover, self.hover) {
            // (Not on its buttons, which may lie on that way: see `DOCK_RACK`.)
            // (What the card shows of, where the pointer passed over other days on its way to a day's.)
            (hover, Some(kept)) if kept.carded() && !hover.is_some_and(|hover| matches!(hover, Hit::Pin | Hit::Settings)) && self.carding && self.placement.as_ref().is_some_and(|placement| crate::ui::hover_card::holds(POINT { x: client.x + placement.window.left, y: client.y + placement.window.top })) => Some(crate::ui::hover_card::showing().unwrap_or(kept)),
            // (So on the way from an event's row to its card, looked at: that row still, its card up.)
            // (Over another event's row, only as it heads on over it to the card.)
            (hover, Some(kept @ Hit::Calendar(view::calendar::CalendarHit::Event(_)))) if !hover.is_some_and(|hover| matches!(hover, Hit::Pin | Hit::Settings)) && self.placement.as_ref().is_some_and(|placement| crate::ui::calendar::edit::keeps_over(self.window.hwnd, POINT { x: client.x + placement.window.left, y: client.y + placement.window.top }, matches!(hover, Some(Hit::Calendar(view::calendar::CalendarHit::Event(other))) if Some(other) != crate::ui::calendar::edit::shown_for(self.window.hwnd)))) => Some(kept),
            // (On the way from the output's name to the sound's page beside it, or on the page: the name still.)
            (hover, Some(Hit::Outputs)) if hover != Some(Hit::Outputs) && crate::ui::beside::sound_up_for(self.window.hwnd) && self.placement.as_ref().is_some_and(|placement| crate::ui::beside::sound_holds(POINT { x: client.x + placement.window.left, y: client.y + placement.window.top })) && !hover.is_some_and(|hover| hover.slider().is_some() || matches!(hover, Hit::Media(crate::playing::Key::Mute, _))) => Some(Hit::Outputs),
            (hover, _) => hover,
        }
    }

    /// The pointer moved over the panel: lights what it is over.
    fn hover_at(&mut self, client: POINT) {
        // (Come onto it or gone off it: its buttons' row outside it shown or not, see `DOCK_RACK`.)
        let rack = self.placement.as_ref().is_some_and(|placement| placement.rack.is_some());
        if rack && self.pointer.is_some_and(|was| self.on_panel(was)) != self.on_panel(client) {
            self.next_frame = Instant::now();
        }
        self.pointer = Some(client);
        // Off the panel (its window holds its screen): clicks there are let through at once, not as the pointer is
        // next followed (see `track`), which a quick click comes before.
        if !self.held() && !self.on_panel(client) {
            self.window.set_click_through(true);
            return;
        }
        // Unpinned, its edges and its bar show what a drag there does (the
        // rest moves it too, under the reader's arrow).
        match self.drag.map(|drag| drag.edges).or_else(|| self.grip_at(client).filter(|edges| edges.any() || self.on_bar(client))) {
            Some(edges) => point_at(&self.window, edges),
            // Over a to-do's words, written in where they show: the I-beam. Over what a press does something with (a
            // button, a drive's row): a hand.
            None if matches!(self.hit_at(client), Some(Hit::Todo(view::TodoHit::Words(..)) | Hit::Naming)) => self.window.point(windows::Win32::UI::WindowsAndMessaging::IDC_IBEAM),
            None if self.hit_at(client).is_some_and(|hit| hit.takes_press()) => self.window.point(windows::Win32::UI::WindowsAndMessaging::IDC_HAND),
            None => self.window.point(windows::Win32::UI::WindowsAndMessaging::IDC_ARROW),
        }
        let hover = self.lit_at(client);
        if hover != self.hover {
            // What a press does, said under what says so (a drive's row, the line that switches players). Nothing while
            // a thing is dragged off a station's lane: the pointer is the drag's, and nothing here would hear it go
            // to take it away.
            match (hover.and_then(|hit| Some((hit, self.pc_says(hit).or_else(|| says(hit, self.lang, &self.hits))?))), self.placement.as_ref()) {
                (Some((hit, said)), Some(placement)) if !crate::station::drag::under_way() => {
                    if let Some(&(x, y, w, h, _)) = self.hits.iter().find(|one| one.4 == hit) {
                        let on_screen = |dx: f32, dy: f32| ((placement.window.left as f32 + (self.corner.0 + dx) * placement.px).round() as i32, (placement.window.top as f32 + (self.corner.1 + dy) * placement.px).round() as i32);
                        let ((left, top), (right, bottom)) = (on_screen(x, y), on_screen(x + w, y + h));
                        crate::ui::tip::show(self.window.hwnd, &said, RECT { left, top, right, bottom }, crate::os::apps_dark());
                        self.saying = true;
                    }
                }
                _ => self.unsay(),
            }
            // (The gear under the pointer: the settings made ready, to come up at once as it is pressed.)
            if hover == Some(Hit::Settings) {
                crate::ui::settings_window::prepare();
            }
            self.hover = hover;
            self.next_frame = Instant::now();
            self.follow_card();
        }
    }

    fn click(&mut self, client: POINT) {
        self.next_frame = Instant::now();
        let hit = self.hit_at(client);
        let pressed = self.shelf_press.take();
        if pressed.is_some() {
            crate::ui::window::let_go_of_capture(self.window.hwnd);
        }
        // A to-do being written: a press away from where it is written gives back the keys (see `ui::todo::keeps`).
        if !hit.is_some_and(crate::ui::todo::keeps) {
            self.stop_todo(false);
        }
        // A name written in where it shows: a press on it puts the caret there, one away from it keeps it (see
        // `ui::naming`).
        if hit == Some(Hit::Naming) {
            let (x, _) = self.dips(client);
            if let Some(into) = self.hits.iter().find(|region| region.4 == Hit::Naming).map(|region| x - region.0) {
                crate::ui::naming::press(&self.window, &self.gfx, into);
            }
            return;
        }
        self.stop_naming(false);
        // Let go on what was pressed with Ctrl or Shift: chosen, and nothing more.
        if let Some(press) = pressed.filter(|press| hit == Some(press.hit)) {
            if !crate::station::select::release(press) {
                return;
            }
        }
        match hit {
            Some(Hit::Todo(hit)) => match crate::ui::todo::pressed(hit) {
                crate::ui::todo::Act::Nothing => {}
                crate::ui::todo::Act::Write => self.write_at(Hit::Todo(hit), crate::ui::todo::Into::Field, client),
                crate::ui::todo::Act::Edit(n, item) => self.edit_todo(hit, n, item, client),
                crate::ui::todo::Act::Pick(of) => {
                    if let Some(anchor) = self.on_screen(Hit::Todo(hit)) {
                        crate::ui::pick::open_todo(self.window.hwnd, of, anchor, self.menu_look(), self.lang, crate::ui::calendar::grid(&self.drawn, self.lang));
                    }
                }
            },
            Some(Hit::Calendar(hit)) => match crate::ui::calendar::pressed(hit) {
                crate::ui::calendar::Act::Nothing => {}
                // (Its card held: in front, where it is changed.)
                crate::ui::calendar::Act::Event(key) => {
                    if self.open_event(key, true) {
                        self.carding = false;
                        self.eventing = Some(key);
                    }
                }
                crate::ui::calendar::Act::Write => self.write_at(Hit::Calendar(hit), crate::ui::todo::Into::Form, client),
                crate::ui::calendar::Act::Pick => {
                    if let (Some(anchor), Some(placement)) = (self.on_screen(Hit::Calendar(view::calendar::CalendarHit::When)), self.placement.as_ref()) {
                        crate::ui::pick::open_form(self.window.hwnd, anchor, placement.panel, self.menu_look(), self.lang, crate::ui::calendar::grid(&self.drawn, self.lang));
                    }
                }
                crate::ui::calendar::Act::Repeat => {
                    if let (Some(anchor), Some(placement)) = (self.on_screen(Hit::Calendar(view::calendar::CalendarHit::Repeat)), self.placement.as_ref()) {
                        crate::ui::repeat::open_form(self.window.hwnd, anchor, placement.panel, self.menu_look(), self.lang, crate::ui::calendar::grid(&self.drawn, self.lang));
                    }
                }
                crate::ui::calendar::Act::Problem => crate::show_calendar_settings(self.on_screen(Hit::Calendar(view::calendar::CalendarHit::Problem))),
            },
            Some(Hit::Ai(source)) => view::ai::toggle(source),
            Some(Hit::PortServices) => view::ports::toggle_services(),
            Some(Hit::Pc(at)) => {
                let shown = self.pcs_shown.as_ref().map_or(0, |pcs| pcs.shown);
                self.show_dot(at as usize, at as usize > shown);
            }
            Some(Hit::PcRetry) => self.retry_pc(),
            Some(Hit::PcHome) => self.turn_to(None, false),
            // (No place known and nothing read: a city chosen. Else its card, up at once, held.)
            // (Unless the press let its card go: put away so.)
            Some(Hit::Weather) if crate::ui::hover_card::press_let_go() => {}
            Some(Hit::Weather) if view::weather::wants_place() => crate::show_workbench_settings(self.on_screen(Hit::Weather)),
            Some(Hit::Weather) => {
                crate::ui::hover_card::ask_again();
                self.holding = Some(Hit::Weather);
                self.follow_card();
            }
            Some(Hit::Settings) => {
                self.settings_from = self.on_screen(Hit::Settings);
                crate::show_settings(self.settings_from);
            }
            Some(Hit::Full) => {
                self.full_asked = self.placement.as_ref().map(|placement| placement.contact);
            }
            Some(Hit::Pin) => {
                // Pinned, it stays as it is: not moved, not sized, and not
                // closed as the pointer leaves. Away from the edge, kept so
                // across restarts.
                self.pinned ^= true;
                if self.floating() {
                    crate::app().place_panel(self.kept_at());
                } else {
                    // At its edge, kept so across restarts too (that edge's alone).
                    if let Some(placement) = &self.placement {
                        crate::app().pin_panel((placement.anchor.x, placement.anchor.y), self.edge, self.pinned);
                    }
                }
            }
            Some(Hit::Game) => {
                // (Its lane comes or goes at the next frame: see `arrange`.)
                crate::widget::press_game();
                self.next_frame = Instant::now();
            }
            Some(Hit::Overlay) => {
                // As it is on screen now: shown, it closes; not, it opens.
                self.controller.set_overlay(!self.controller.overlay_wanted());
            }
            Some(Hit::Media(key, follow)) => match &self.pc {
                Some(pc) => crate::pcs::playback::act(pc, crate::playing::Act::Key(key)),
                None => crate::playing::act_on(follow, crate::playing::Act::Key(key)),
            },
            Some(Hit::Line(index)) => {
                crate::ui::music::play_line(index);
                self.music.back_to_now();
            }
            // (Another PC's are not opened here: see `view::folders::Row`.)
            Some(Hit::Drive(letter)) if self.pc.is_none() => open_drive(letter),
            Some(Hit::Folder(number)) if self.pc.is_none() => open_folder(number),
            Some(Hit::Address(address)) => {
                copy_address(address, self.window.hwnd);
                self.next_frame = Instant::now();
            }
            Some(Hit::AiKey(source)) => crate::show_ai_key(source.id(), self.on_screen(Hit::AiKey(source))),
            Some(Hit::Stop) => crate::show_history(self.on_screen(Hit::Stop)),
            Some(hit) if crate::station::pressed(hit) => {}
            Some(Hit::Tab(tab)) => {
                self.tab = tab;
                crate::station::select::turned(self.window.hwnd.0 as isize, tab);
            }
            Some(Hit::AddApp) => self.open_beside(crate::ui::beside::Page::Picker),
            Some(Hit::Outputs) => {
                self.sound_rest.pressed();
                self.toggle_sound();
            }
            Some(Hit::NewNote) => self.open_beside(crate::ui::beside::Page::Note(None)),
            Some(Hit::Search) => crate::ui::find::toggle(),
            // The hidden icons under the button by the time (opened as the pointer rests there too); up, closed.
            Some(Hit::Time) => {
                self.tray_rest.pressed();
                if crate::ui::hidden_icons::up().is_some() {
                    crate::ui::hidden_icons::close();
                } else {
                    self.open_tray();
                }
            }
            Some(Hit::Note(number)) => {
                if let Some(name) = crate::notes::named(number) {
                    self.open_beside(crate::ui::beside::Page::Note(Some(name)));
                }
            }
            Some(Hit::Sort(sort)) if sort != self.drawn.processes.sort => {
                self.prefs.processes.sort = sort;
                self.drawn.processes.sort = sort;
                self.scrolls.reset();
                // Kept for next time, as if chosen in the settings.
                crate::sort_processes(sort);
            }
            _ => {}
        }
    }

    /// A wheel turn with the pointer at `screen`: scrolls the list under it (under what is on it: the wheel over a thing
    /// on the station scrolls the station, and over its bar too).
    /// The wheel turned by `delta` over it at `screen`, or (`across`) turned across: as `view::wheel` has it, or what
    /// plays' lines turned (not across).
    fn wheel(&mut self, screen: POINT, delta: i16, across: bool) {
        let Some(window) = self.placement.as_ref().map(|p| p.window) else { return };
        // What plays: its lines turned.
        if self.part == Part::Music {
            if across {
                return;
            }
            let on_sound = self.hit_at(POINT { x: screen.x - window.left, y: screen.y - window.top }).is_some_and(Hit::of_sound);
            self.music.wheel(delta, on_sound);
            self.next_frame = Instant::now();
            return;
        }
        let client = POINT { x: screen.x - window.left, y: screen.y - window.top };
        // PCs paired: the wheel over the bar turns to another; a swipe across the panel does, where nothing under it
        // scrolls across.
        if self.pcs_shown.is_some() && !across && self.on_bar(client) {
            self.wheel_pcs(delta, false);
            return;
        }
        let under: Vec<Hit> = self.hits_at(client).collect();
        // (Over a day whose card shows: its card's list scrolled.)
        if let Some(moved) = crate::ui::hover_card::wheel_over(&under, delta, across) {
            if moved {
                self.follow_card();
            }
            return;
        }
        // (Over another PC's sound: its own turned.)
        if let Some(pc) = self.pc.as_ref().filter(|_| !across && under.first().is_some_and(|hit| hit.of_sound())) {
            crate::pcs::playback::wheel(pc, &mut self.scrolls.sound_wheeled, delta);
            return;
        }
        if view::wheel(&mut self.scrolls, &under, delta, across) {
            self.next_frame = Instant::now();
        } else if across && self.pcs_shown.is_some() {
            self.wheel_pcs(delta, true);
        }
    }

    /// The wheel turned by `delta` over the bar, or (`across`) a swipe across the panel: the next PC reached shown, or
    /// the one before, as `Swipe::turns` says.
    fn wheel_pcs(&mut self, delta: i16, across: bool) {
        let Some(ahead) = self.swipe.turns(delta, across, Instant::now()) else { return };
        if let Some(to) = self.pcs_shown.as_ref().and_then(|pcs| pcs.turned(ahead)) {
            self.show_dot(to, ahead);
        }
    }

    /// Shows the PC of dot `at` on its bar as it was drawn (see `view::Pcs`), sliding to it as to the next (`ahead`) or
    /// the one before: one unpaired since, not at all.
    fn show_dot(&mut self, at: usize, ahead: bool) {
        let Some(dot) = self.pcs_shown.as_ref().and_then(|pcs| pcs.dots.get(at)) else { return };
        match dot.pc.clone() {
            None => self.turn_to(None, ahead),
            Some(pc) if crate::pcs::listed().iter().any(|paired| paired.fingerprint.eq_ignore_ascii_case(&pc)) => self.turn_to(Some(pc), ahead),
            Some(_) => {}
        }
    }

    /// Shows `pc` (none: this PC) from now, sliding to it from what it showed as to the next PC (`ahead`) or the one
    /// before (fading into it where it is, motion reduced): the helper told which PCs are viewed, and it laid out anew for what it shows;
    /// a page in place of the readings as tall as they were.
    fn turn_to(&mut self, pc: Option<String>, ahead: bool) {
        let same = |a: &Option<String>, b: &Option<String>| a.as_deref().map(str::to_ascii_uppercase) == b.as_deref().map(str::to_ascii_uppercase);
        if same(&self.pc, &pc) {
            return;
        }
        // (A slider in hand is given up, and the sound's page closed: they were the PC's turned from, not the one
        // turned to.)
        self.slid(false);
        if crate::ui::beside::sound_up_for(self.window.hwnd) {
            crate::ui::beside::close();
        }
        let now = Instant::now();
        let was = self.opening.as_ref().map(|opening| (opening.layout.clone(), opening.seen.clone()));
        if let Some((layout, seen)) = was {
            let (top, bottom) = layout.lanes().iter().fold((f32::MAX, 0.0f32), |(top, bottom), lane| (top.min(lane.y), bottom.max(lane.y + lane.h)));
            let (left, right) = layout.lanes().iter().fold((f32::MAX, 0.0f32), |(left, right), lane| (left.min(lane.x), right.max(lane.x + lane.w)));
            self.pc_tall = (bottom - top - self.theme.pad_top - self.theme.pad_bottom).max(0.0).round() as u32;
            self.pc_wide = (right - left).max(0.0).round() as u32;
            if self.is_open() {
                let readings = self.readings(now);
                self.slide_from = Some(SlideFrom { readings, layout, seen, ahead });
            }
        }
        crate::pcs::show(self.window.hwnd.0 as usize, pc.as_deref());
        self.pc = pc;
        self.pc_since = now;
        // (The PC turned to shown as lit as it is at once: the slide dims what is dimmed.)
        self.pc_lit = None;
        // (What the PC shown before drew took presses there: none is taken till the one shown now is drawn, the slide
        // drawing none.)
        self.hits.clear();
        self.scrolls.reset();
        self.hover = None;
        self.unsay();
        self.turn.release();
        self.next_frame = now;
    }

    /// The PC shown's readings to be lit as they are now (dimmed where they are not current, see `PcStatus::dim`):
    /// faded there from as lit as they were, where that changed.
    fn follow_lit(&mut self, now: Instant) {
        let status = match &self.pc {
            Some(pc) => crate::pcs::machine(pc, |machine| crate::pcs::status(Some(machine), self.pc_since, now)).unwrap_or_else(|| crate::pcs::status(None, self.pc_since, now)),
            None => view::PcStatus::Here,
        };
        LitFade::toward(&mut self.pc_lit, if status.dim() { render::DIMMED } else { 1.0 }, now, !crate::ui::motion::reduced());
    }

    /// The PC shown reached afresh (its page's Retry): asked for as if it were shown anew.
    fn retry_pc(&mut self) {
        let Some(pc) = self.pc.clone() else { return };
        let panel = self.window.hwnd.0 as usize;
        crate::pcs::show(panel, None);
        crate::pcs::show(panel, Some(&pc));
        self.pc_since = Instant::now();
        self.next_frame = self.pc_since;
    }

    /// The PC shown unpaired since (removed here or by it), or the panel turned to show another part: back on this PC.
    /// The PC shown paired again after Glance was installed anew on it: shown as it is paired now (see `pcs::now_of`).
    fn follow_pcs(&mut self) {
        let Some(pc) = &self.pc else { return };
        if self.part == Part::Monitor {
            if let Some(now) = crate::pcs::now_of(pc) {
                crate::pcs::show(self.window.hwnd.0 as usize, Some(&now));
                self.pc = Some(now);
                self.next_frame = Instant::now();
                return;
            }
        }
        if self.part != Part::Monitor || !crate::pcs::listed().iter().any(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)) {
            self.turn_to(None, false);
        }
    }

    /// What its readings are drawn from at `now`: the PC it shows (see `pcs::status`), its readings where it has them
    /// to show; this PC's own, for this PC, a PC's page, and the other parts. The PCs its bar shows with them, where
    /// any is paired.
    fn readings(&self, now: Instant) -> Readings {
        let controller = self.controller;
        let own = |pcs: Option<view::Pcs>| Readings { info: controller.info(), samples: controller.history.samples(), seen: controller.seen.lock().unwrap().clone(), interval: None, pcs, prefs: None };
        if self.part != Part::Monitor {
            return own(None);
        }
        let paired = crate::pcs::listed();
        if paired.is_empty() {
            return own(None);
        }
        let dots = pc_dots(&paired);
        let shown = self.pc.as_ref().and_then(|pc| paired.iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)));
        let (Some(pc), Some(at)) = (&self.pc, shown) else { return own(Some(view::Pcs { dots, shown: 0, status: view::PcStatus::Here, tall: 0, wide: 0, lit: 1.0, playing: None, folders: Default::default() })) };
        let since = self.pc_since;
        let known = crate::pcs::machine(pc, |machine| (crate::pcs::status(Some(machine), since, now), machine.info.clone(), machine.history.samples(), machine.seen.clone(), machine.interval_ms, machine.playback.shown(), machine.folders.clone()));
        let status = known.as_ref().map_or_else(|| crate::pcs::status(None, since, now), |known| known.0);
        let lit = self.pc_lit.as_ref().map_or(if status.dim() { render::DIMMED } else { 1.0 }, |fade| fade.at(now));
        // (Its controls act on it only while its readings are current: not on what was last heard of it.)
        let playing = known.as_ref().and_then(|known| known.5.as_ref()).map(|played| crate::pcs::playback::there(played, crate::pcs::playback::now_ms(), status == view::PcStatus::Current));
        let folders = known.as_ref().map(|known| known.6.clone()).unwrap_or_default();
        let pcs = view::Pcs { dots, shown: at + 1, status, tall: self.pc_tall, wide: self.pc_wide, lit, playing, folders };
        match known {
            Some((status, Some(info), samples, seen, interval_ms, _, _)) if !status.page() && !samples.is_empty() => {
                // (At the edge it is laid out for now, as `arrange_lanes` has this PC's.)
                let mut prefs = remote_prefs(&self.drawn, &info, false);
                prefs.across = self.lays_across();
                Readings { prefs: Some(prefs), info, samples, seen, interval: Some(Duration::from_millis(interval_ms.max(1))), pcs: Some(pcs) }
            }
            _ => own(Some(pcs)),
        }
    }

    /// What is said over its PCs as the pointer comes over them (see `says`): each dot's PC by its name; the name of the
    /// one shown, where its readings stopped coming, that they did.
    fn pc_says(&self, hit: Hit) -> Option<String> {
        let pcs = self.pcs_shown.as_ref()?;
        match hit {
            Hit::Pc(at) => pcs.dots.get(at as usize).map(|dot| dot.name.clone()),
            // (Another PC's players, there.)
            Hit::Media(crate::playing::Key::Player, _) => pcs.playing.as_ref().map(|there| next_player_says(there.now.players, self.lang)),
            Hit::PcName if pcs.status == view::PcStatus::Lost => view::pc_said(pcs.status, pcs.name(), self.lang),
            _ => None,
        }
    }

    /// The list of the PCs its bar shows, opened at the name of the one shown: each with how busy it is (as its hello
    /// told; this PC's as it reads), not reached said so, the one shown marked (a list to pick from, see
    /// `Menu::open_picker`); then the devices' page.
    fn pcs_menu(&self, looked: bool) -> Option<(crate::ui::menu::Menu, MenuFor)> {
        let pcs = self.pcs_shown.as_ref()?;
        let (mut items, choices) = pc_list(self.lang, own_loads(&self.controller), pcs.dots[pcs.shown].pc.as_deref(), &crate::pcs::listed());
        items.push(manage_devices(self.lang));
        let under = self.on_screen(Hit::PcName)?;
        let open = if looked { crate::ui::menu::Menu::open_picker_looked(items, self.menu_look(), under, true)? } else { crate::ui::menu::Menu::open_picker(items, self.menu_look(), under, None, true)? };
        Some((open, MenuFor::Pcs(choices)))
    }
}

/// The rows of a list of the PCs to show (the panel's, a widget's), and the PC each shows (none: this PC): this PC by
/// its name, how busy it is as it reads (`own`), then those `paired`, each with how busy it is as its hello told (not
/// reached said so, dimmed unless it is the one shown); the one shown (`shown`, none: this PC) marked.
pub(crate) fn pc_list(lang: Lang, own: Option<String>, shown: Option<&str>, paired: &[crate::pcs::Paired]) -> (Vec<crate::ui::menu::Item<'static>>, Vec<Option<String>>) {
    use crate::ui::icons::Icon;
    use crate::ui::menu::{Item, Mark};
    let mut items = vec![Item { detail: own.map(Into::into), ..Item::new(crate::pcs::own_name(), Some(Mark::Icon(Icon::Monitor)), shown.is_none(), false) }];
    let mut choices = vec![None];
    for paired in paired {
        let chosen = shown.is_some_and(|pc| pc.eq_ignore_ascii_case(&paired.fingerprint));
        let said = paired_said(&paired.fingerprint, lang);
        let mut item = Item::new(paired.alias.clone(), Some(Mark::Icon(Icon::Monitor)), chosen, false);
        item.dimmed = !chosen && said.as_ref().is_some_and(|(_, reached)| !reached);
        item.detail = said.map(|(said, _)| said.into());
        items.push(item);
        choices.push(Some(paired.fingerprint.clone()));
    }
    (items, choices)
}

/// The last row of a list of the PCs opened from where the one shown is named: the devices' page.
pub(crate) fn manage_devices(lang: Lang) -> crate::ui::menu::Item<'static> {
    use crate::ui::icons::Icon;
    use crate::ui::menu::{Item, Mark};
    Item::new(lang.pick("管理设备", "Manage devices"), Some(Mark::Icon(Icon::Settings)), false, true)
}

/// How busy this PC is as `controller` last read it, as a list of the PCs says it (see `loads_said`).
pub(crate) fn own_loads(controller: &Controller) -> Option<String> {
    controller.history.latest().and_then(|latest| loads_said(latest.cpu, latest.gpus.iter().filter_map(|gpu| gpu.usage).reduce(f32::max)))
}

/// How busy a PC is, as a list of its PCs says under its name: its CPU and its busiest GPU, those it has read.
fn loads_said(cpu: Option<f32>, gpu: Option<f32>) -> Option<String> {
    let said: Vec<String> = [("CPU", cpu), ("GPU", gpu)].into_iter().filter_map(|(what, load)| Some(format!("{what} {:.0}%", load?))).collect();
    (!said.is_empty()).then(|| said.join(" · "))
}

/// What a list of PCs says under the name of the paired PC `pc`, as it last answered its hello: that it is not reached,
/// else how busy it is where it lets this PC view it (see `loads_said`); and whether it is reached. Nothing heard of
/// it, nothing said, and taken for reached.
pub(crate) fn paired_said(pc: &str, lang: Lang) -> Option<(String, bool)> {
    match crate::pcs::machine(pc, |machine| machine.hello).flatten() {
        Some(hello) if !hello.reached && hello.blocked => Some((lang.pick("无法直接连接", "No direct connection").to_string(), false)),
        Some(hello) if !hello.reached => Some((lang.pick("未连接", "Not connected").to_string(), false)),
        Some(hello) => hello.loads.filter(|_| hello.view).and_then(|told| loads_said(told.cpu, told.gpu)).map(|said| (said, true)),
        None => None,
    }
}

/// The samples kept, oldest first, as they were when taken (see `History`).
pub type Samples = Arc<[Arc<Sample>]>;

/// The samples of the longest chart span, oldest first: written by the sampler, a sample at a time, and drawn from by
/// every thread that draws (the panel's, the widgets', the settings'). Each takes the samples as they are, a pointer's
/// copy under the lock and no more, and draws from them with nothing held: a new sample makes a new list in their place
/// (each sample shared with the last, not copied), so no drawing, however long, keeps the sampler waiting, nor the
/// others waiting behind it.
#[derive(Default)]
pub struct History {
    now: Mutex<Samples>,
}

impl History {
    /// The samples as they are now.
    pub fn samples(&self) -> Samples {
        self.now.lock().unwrap().clone()
    }

    /// The last sample read, if any yet.
    pub fn latest(&self) -> Option<Arc<Sample>> {
        self.now.lock().unwrap().last().cloned()
    }

    /// `sample` added, the oldest let go so that no more than `keep` are kept.
    pub fn push(&self, sample: Sample, keep: usize) {
        let sample = Arc::new(sample);
        let mut now = self.now.lock().unwrap();
        let from = (now.len() + 1).saturating_sub(keep);
        *now = now[from..].iter().cloned().chain(std::iter::once(sample)).collect();
    }

    /// The clock was set back, and those read ahead of it now are moved to it: all `by` ms earlier, as far apart as they
    /// were.
    pub fn earlier(&self, by: u64) {
        let mut now = self.now.lock().unwrap();
        *now = now.iter().map(|sample| Arc::new(Sample { t: sample.t.saturating_sub(by), ..Sample::clone(sample) })).collect();
    }

    /// Those read after `t` let go of.
    pub fn until(&self, t: u64) {
        let mut now = self.now.lock().unwrap();
        *now = now.iter().filter(|sample| sample.t <= t).cloned().collect();
    }
}

/// What the readings are drawn with at this moment.
fn scene<'s>(
    controller: &'s Controller,
    info: &'s StaticInfo,
    prefs: &'s Prefs,
    theme: &'s Theme,
    lang: Lang,
    scrolls: view::Scrolls,
    tab: view::Tab,
    hover: Option<Hit>,
    pinned: bool,
    history: &'s [Arc<Sample>],
    seen: &'s Seen,
) -> Scene<'s> {
    let interval = controller.config.lock().unwrap().interval;
    let overlay = controller.overlay_wanted();
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0;
    Scene {
        thumbs: &crate::ui::view::RESTING,
        info,
        prefs,
        theme,
        lang,
        history,
        seen,
        pen_ms: wall - interval.as_secs_f64() * 1000.0 - PEN_LAG_MS,
        scrolls,
        tab,
        hover,
        pinned,
        overlay,
        buttons: true,
        newer: crate::update::available().is_some(),
        settings_lit: None,
        music_apart: false,
        sound_open: false,
        hint: None,
        naming: None, pcs: None,
    }
}

/// What a panel's readings are drawn from (see `Panel::readings`): this PC's, or those of a PC paired with it, as they
/// are now; its interval, another PC's (its charts drawn by it; none: this PC's); the PCs its bar shows; and the
/// choices it is drawn by, made for another PC's hardware (none: the panel's own).
struct Readings {
    info: Arc<StaticInfo>,
    samples: Samples,
    seen: Seen,
    interval: Option<Duration>,
    pcs: Option<view::Pcs>,
    prefs: Option<Prefs>,
}

/// What a panel showed as it was turned to another PC, laid out how and holding what, to slide from to the next
/// (`ahead`) or the one before (see `render::Slide`).
struct SlideFrom {
    readings: Readings,
    layout: Layout,
    seen: Seen,
    ahead: bool,
}

/// A touchpad's swipe across a panel or a widget, turning it to another PC (see `Panel::wheel_pcs`, `turns`): how far it
/// has turned since it began, when it last turned, and whether it turned the panel already.
#[derive(Clone, Copy, Default)]
pub(crate) struct Swipe {
    sum: i32,
    at: Option<Instant>,
    turned: bool,
}

impl Swipe {
    /// The wheel turned by `delta`, or (`across`) a touchpad swiped across, at `now`: whether that turns to the next PC
    /// (the wheel down, a swipe to the right) or the one before, or to none yet. A wheel's notch turns one PC, each
    /// notch at once; a touchpad, which turns in small steps, turns one as they add up to a notch, and no more till it
    /// rests (`SWIPE_REST`): a fling turns one.
    pub(crate) fn turns(&mut self, delta: i16, across: bool, now: Instant) -> Option<bool> {
        let forward = if across { delta as i32 } else { -(delta as i32) };
        if self.at.is_none_or(|at| now.saturating_duration_since(at) >= SWIPE_REST) {
            *self = Swipe::default();
        }
        self.at = Some(now);
        if !across && forward.abs() >= NOTCH {
            return Some(forward > 0);
        }
        if self.turned {
            return None;
        }
        self.sum += forward;
        if self.sum.abs() < NOTCH {
            return None;
        }
        self.turned = true;
        Some(self.sum > 0)
    }
}

/// The PCs a panel's bar shows, or a widget's pill (see `widget::Pill`): this PC first, then those `paired` in their
/// order, each with whether it was reached (nothing heard of it yet, taken for reached).
pub(crate) fn pc_dots(paired: &[crate::pcs::Paired]) -> Vec<view::PcDot> {
    let mut dots = vec![view::PcDot { pc: None, name: crate::pcs::own_name(), reached: true }];
    dots.extend(paired.iter().map(|paired| view::PcDot { pc: Some(paired.fingerprint.clone()), name: paired.alias.clone(), reached: crate::pcs::machine(&paired.fingerprint, |machine| crate::pcs::reached(Some(machine))).unwrap_or(true) }));
    dots
}

/// A wheel's notch, and how long a touchpad rests between two swipes.
const NOTCH: i32 = 120;
const SWIPE_REST: Duration = Duration::from_millis(250);

/// What the readings are drawn with from `readings` (see `scene`): its PCs, its charts by its interval, by the choices
/// made for its hardware.
#[allow(clippy::too_many_arguments)]
fn scene_from<'s>(controller: &'s Controller, readings: &'s Readings, prefs: &'s Prefs, theme: &'s Theme, lang: Lang, scrolls: view::Scrolls, tab: view::Tab, hover: Option<Hit>, pinned: bool, seen: &'s Seen) -> Scene<'s> {
    let mut drawn = scene(controller, &readings.info, readings.prefs.as_ref().unwrap_or(prefs), theme, lang, scrolls, tab, hover, pinned, &readings.samples, seen);
    drawn.pcs = readings.pcs.as_ref();
    pen_by(controller, &mut drawn, readings.interval);
    drawn
}

/// `drawn`'s charts drawn by another PC's `interval` (where it is another's): as far behind its last sample as this PC's
/// are behind theirs (see `PEN_LAG_MS`).
fn pen_by(controller: &Controller, drawn: &mut Scene, interval: Option<Duration>) {
    if let Some(interval) = interval {
        let own = controller.config.lock().unwrap().interval;
        drawn.pen_ms += own.as_secs_f64() * 1000.0 - interval.as_secs_f64() * 1000.0;
    }
}

/// How long another PC's readings take to fade between dimmed and lit (see `Pcs::lit`): as a colour changes.
pub(crate) const LIT_FADE: Duration = crate::ui::motion::QUICK;

/// The PC shown's readings fading from as lit as `from` to `to` (see `Pcs::lit`), since `since`.
pub(crate) struct LitFade {
    from: f32,
    to: f32,
    since: Instant,
}

impl LitFade {
    /// How lit they are at `now`: eased from one to the other over `LIT_FADE`.
    pub(crate) fn at(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.since).as_secs_f32() / LIT_FADE.as_secs_f32()).min(1.0);
        if t >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * crate::ui::motion::MOVE.at(t)
    }

    /// `fade` to end at `to` from `now`: faded there from as lit as it is (`motion`; else at once), where it was to end
    /// elsewhere; none yet, there at once.
    pub(crate) fn toward(fade: &mut Option<Self>, to: f32, now: Instant, motion: bool) {
        match fade {
            Some(fade) if fade.to == to => {}
            Some(fade) => *fade = LitFade { from: if motion { fade.at(now) } else { to }, to, since: now },
            None => *fade = Some(LitFade { from: to, to, since: now }),
        }
    }
}

/// The choices `prefs` made for another PC's hardware (`info`): its GPUs' lanes in place of this PC's, where this PC's
/// are among them, each as this PC's of its slot is chosen (else as this PC's first; this PC with none, on); the rest
/// as they are. Choices of one lane `alone` (a widget's of one lane) are of that lane there too: a GPU's, its GPU of
/// that slot (else its first), and no GPU's lane added to another's.
pub(crate) fn remote_prefs(prefs: &Prefs, info: &StaticInfo, alone: bool) -> Prefs {
    use crate::ui::prefs::ModuleEntry;
    let gpu = |entry: &ModuleEntry| entry.id.starts_with("gpu:");
    let mut prefs = prefs.clone();
    if alone {
        if let Some(entry) = prefs.modules.iter_mut().find(|entry| gpu(entry)) {
            let theirs: Vec<String> = info.gpu_modules().collect();
            if let Some(first) = theirs.first().filter(|_| !theirs.contains(&entry.id)) {
                entry.id = first.clone();
            }
        }
        return prefs;
    }
    let modules = std::mem::take(&mut prefs.modules);
    let like = modules.iter().find(|entry| gpu(entry)).cloned();
    let theirs: Vec<ModuleEntry> = info
        .gpu_modules()
        .map(|id| {
            modules.iter().find(|entry| entry.id == id).cloned().unwrap_or_else(|| match &like {
                Some(like) => ModuleEntry { id, ..like.clone() },
                None => ModuleEntry { id, on: true, items: Default::default() },
            })
        })
        .collect();
    // (Where this PC's first was; with none, after the CPU's.)
    let at = match modules.iter().position(gpu) {
        Some(first) => modules[..first].iter().filter(|entry| !gpu(entry)).count(),
        None => modules.iter().position(|entry| entry.id == "cpu").map_or(0, |cpu| cpu + 1),
    };
    let mut kept: Vec<ModuleEntry> = modules.into_iter().filter(|entry| !gpu(entry)).collect();
    kept.splice(at.min(kept.len())..at.min(kept.len()), theirs);
    prefs.modules = kept;
    prefs
}

/// How a wheel's `message` (with its `wparam`) turns: by how much, and whether across. The wheel turned with Shift held
/// turns across, as it scrolls across in Windows' own programs: down to the right (so that over the panel it turns to
/// the next PC wherever the pointer is on it, as a swipe across does, without a wheel that tilts).
fn wheel_turned(message: u32, wparam: usize) -> (i16, bool) {
    let delta = (wparam >> 16) as u16 as i16;
    match message {
        WM_MOUSEHWHEEL => (delta, true),
        _ if wparam & windows::Win32::System::SystemServices::MK_SHIFT.0 as usize != 0 => (delta.saturating_neg(), true),
        _ => (delta, false),
    }
}

/// Whether what `hit` is takes a press, or is lit, while another PC is shown: the pin, the settings, the PCs on the
/// bar and a PC's page; the lists' scrolling, the processes' order and what tells a name whole; its output's name,
/// which opens its sound's page (set there only where it lets this PC control it: see `outputs`); its folders, whose
/// cards tell what they hold. (All else acts on this PC, or on the other: nothing does.)
pub(crate) fn remote_takes(hit: Hit, controls: bool) -> bool {
    matches!(hit, Hit::Pin | Hit::Settings | Hit::Pc(_) | Hit::PcName | Hit::PcNamed | Hit::PcRetry | Hit::PcHome | Hit::List(..) | Hit::Bar(..) | Hit::Pages(..) | Hit::NextPage(..) | Hit::Thread(_) | Hit::Shortened | Hit::Sort(_) | Hit::Outputs)
        // (What plays there and how loud, where it lets this PC control them: its outputs are its own to choose.)
        || (controls && matches!(hit, Hit::Media(..) | Hit::Volume | Hit::VolumeUp | Hit::Seek(_)))
        // (A folder's card tells what it holds there: it is not opened here. It stands beside the folders' lane, as this
        // PC's does: the lane is kept, though nothing is let go on it, see `lands`.)
        || matches!(hit, Hit::Folder(_) | Hit::FoldersArea)
}

/// What a desktop widget's readings are drawn with at this moment, of the machine `info` says (`Controller::info`): of
/// another PC, as `pcs` shows it, its charts by its `interval` (see `pen_by`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn scene_for<'s>(controller: &'s Controller, info: &'s StaticInfo, prefs: &'s Prefs, theme: &'s Theme, lang: Lang, history: &'s [Arc<Sample>], seen: &'s Seen, pcs: Option<&'s view::Pcs>, interval: Option<Duration>) -> Scene<'s> {
    let mut drawn = Scene { buttons: false, pcs, ..scene(controller, info, prefs, theme, lang, view::Scrolls::default(), view::Tab::default(), None, false, history, seen) };
    pen_by(controller, &mut drawn, interval);
    drawn
}

/// The sink's procedure: the input loop takes its messages before they are dispatched.
unsafe extern "system" fn sink_procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // The session locked or unlocked, the displays turned off or on (see `unseen`): the loop told, if what can be seen
    // changed.
    if let Some(changed) = crate::unseen::heard(message, wparam, lparam) {
        if changed {
            let _ = unsafe { PostMessageW(Some(hwnd), SEEN_CHANGED, WPARAM(0), LPARAM(0)) };
        }
        if message == windows::Win32::UI::WindowsAndMessaging::WM_POWERBROADCAST {
            return LRESULT(1);
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Its own buttons switched as `on` says (see `Panel::buttons_on`, `thumb::Dots::switch`): whether any is on its way
/// still.
fn switch_buttons(thumbs: &mut crate::ui::thumb::Dots<Hit>, now: Instant, on: &[(Hit, bool)]) -> bool {
    on.iter().fold(false, |moving, &(hit, on)| thumbs.switch(now, hit, on) | moving)
}

/// A row of buttons outside the panel (see `Placement::rack`): its width and height (DIPs), at its right end.
const RACK: (f32, f32) = (3.0 * crate::ui::buttons::SIZE + 2.0 * crate::ui::buttons::GAP, crate::ui::buttons::SIZE + 2.0 * RACK_INSET);
/// The room between such a row and the panel, and round it.
const RACK_INSET: f32 = 6.0;

/// The rack's buttons along the top of `rack` (its left, top and width), at its right: the pin, then the settings.
/// Each lit while it is on (pinned, the settings asked from it open, grown as they open), as a widget's are; the one
/// `hover` names (the pointer over it) tinted, not lit: lit then too, the pin unpinned by a press stayed lit, as if
/// pinned still, while the pointer was on it. Where each is pressed, into `hits`.
#[allow(clippy::too_many_arguments)]
fn paint_rack(frame: &dyn crate::ui::canvas::Canvas, theme: &Theme, (rx, ry, rw): (f32, f32, f32), switched: &dyn Fn(Hit, bool) -> f32, pinned: bool, settings_lit: Option<f32>, (hover, pressed): (&dyn Fn(Hit) -> f32, &dyn Fn(Hit) -> f32), hits: &mut Vec<view::HitBox>) {
    let side = crate::ui::buttons::SIZE;
    for (index, hit) in [Hit::Pin, Hit::Settings].into_iter().enumerate() {
        let (bx, by) = (rx + rw - side - index as f32 * (side + crate::ui::buttons::GAP), ry + RACK_INSET);
        let (button, settings) = if hit == Hit::Pin { (crate::ui::buttons::Button::Pin, false) } else { (crate::ui::buttons::Button::Settings, true) };
        let lit = switched(hit, (hit == Hit::Pin && pinned) || (settings && settings_lit.is_some()));
        let grown = if settings { settings_lit.unwrap_or(1.0) } else { 1.0 };
        let centre = crate::ui::canvas::Point { x: bx + side / 2.0, y: by + side / 2.0 };
        frame.zoomed(centre.x, centre.y, pressed(hit), &mut || crate::ui::buttons::paint(frame, centre, button, lit, hover(hit), theme.dark, theme.text3.alpha(0.5), grown));
        hits.push((bx, by, side, side, hit));
    }
}
/// The least rectangle holding both `a` and `b`.
fn union(a: RECT, b: RECT) -> RECT {
    RECT { left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom) }
}

/// The row outside the AI component's dock: its pin and its settings (the dock has no bar to hold them, as the
/// readings' panel has).
const DOCK_RACK: (f32, f32) = (2.0 * crate::ui::buttons::SIZE + crate::ui::buttons::GAP, crate::ui::buttons::SIZE + 2.0 * RACK_INSET);

/// Whether the panel, its reach `was` before and `now` after it was placed anew, went from under the pointer at `cursor`:
/// within its reach before, outside it now.
fn went_from_under(was: &RECT, now: &RECT, cursor: POINT) -> bool {
    contains(was, cursor) && !contains(now, cursor)
}

/// Positions the panel for a layout `size` DIPs large, in its window (see `Placement::window`); with a row of buttons
/// `rack` large outside it at its right end (above it, or under it where its screen has no room above), where it has
/// one.
fn place(placement: &mut Placement, edge: Edge, theme: &Theme, size: (f32, f32), zoom: f32, rack: Option<(f32, f32)>) {
    let Contact { monitor, work, scale } = placement.contact;
    let px = scale * zoom;
    let (width, height) = ((size.0 * px).round() as i32, (size.1 * px).round() as i32);
    let gap = (GAP * scale).round() as i32;
    let inset = (theme.inset * px).round() as i32;
    let centred = |at: i32, length: i32, low: i32, high: i32| (at - length / 2).min(high - gap - length).max(low + gap);
    // Moved away from the edge: where the pointer holds it, or as far into
    // the room on its screen's work area as it was put, wholly on it.
    let into = |share: f32, low: i32, high: i32, length: i32| low + gap + (share.clamp(0.0, 1.0) * (high - low - 2 * gap - length).max(0) as f32).round() as i32;
    let (left, top) = match (placement.held, placement.floating, edge) {
        (Some(held), ..) => (if held.right { held.at.x - width } else { held.at.x }, if held.bottom { held.at.y - height } else { held.at.y }),
        (None, Some((x, y)), _) => (into(x, work.left, work.right, width), into(y, work.top, work.bottom, height)),
        (None, None, Edge::Left) => (monitor.left + inset, centred(placement.anchor.y, height, work.top, work.bottom)),
        (None, None, Edge::Right) => (monitor.right - inset - width, centred(placement.anchor.y, height, work.top, work.bottom)),
        (None, None, Edge::Top) => (centred(placement.anchor.x, width, work.left, work.right), monitor.top + inset),
    };
    // Let go off its place: on its way there from where it was let go (see `Placement::homing`).
    let (left, top) = match placement.homing.filter(|_| placement.held.is_none()) {
        Some((from, since)) => {
            let t = since.elapsed().as_secs_f32() / HOMING.as_secs_f32();
            if t >= 1.0 {
                placement.homing = None;
                (left, top)
            } else {
                let along = crate::ui::motion::MOVE.at(t);
                let between = |a: i32, b: i32| a + ((b - a) as f32 * along).round() as i32;
                (between(from.x, left), between(from.y, top))
            }
        }
        None => (left, top),
    };
    let panel = RECT { left, top, right: left + width, bottom: top + height };
    let rack = rack.map(|(w, h)| {
        let (w, h) = ((w * px).ceil() as i32, (h * px).ceil() as i32);
        let under = panel.top - h < work.top;
        let top = if under { panel.bottom } else { panel.top - h };
        (RECT { left: panel.right - w, top, right: panel.right, bottom: top + h }, under)
    });
    let margin = (theme.margin * px).ceil() as i32;
    // The shadow's room, kept on this monitor (while it is sized away from
    // the edge, past it too); and its buttons' row's.
    let mut painted = RECT { left: left - margin, top: top - margin, right: panel.right + margin, bottom: panel.bottom + margin };
    if let Some((r, _)) = rack {
        painted = union(painted, r);
    }
    if placement.held.is_none() {
        painted = RECT {
            left: painted.left.max(monitor.left),
            top: painted.top.max(monitor.top),
            right: painted.right.min(monitor.right),
            bottom: painted.bottom.min(monitor.bottom),
        };
    }
    let tolerance = (LEAVE_TOLERANCE * scale).round() as i32;
    let mut reach = RECT {
        left: panel.left - tolerance,
        top: panel.top - tolerance,
        right: panel.right + tolerance,
        bottom: panel.bottom + tolerance,
    };
    // The pointer arrives from the screen edge, if it is against it: from where it pushed into it too, wherever
    // along it that is. (Opened in the middle of the edge from a push near its end, the pointer was never within
    // its reach, and the panel took it for one opened from afar, which stays till the pointer comes: moved away from
    // it, it stayed.)
    if placement.floating.is_none() && placement.held.is_none() {
        match edge {
            Edge::Left => reach.left = monitor.left,
            Edge::Right => reach.right = monitor.right,
            Edge::Top => reach.top = monitor.top,
        }
        if let Some(from) = placement.came_from {
            reach = RECT {
                left: reach.left.min(from.x - tolerance),
                top: reach.top.min(from.y - tolerance),
                right: reach.right.max(from.x + tolerance),
                bottom: reach.bottom.max(from.y + tolerance),
            };
        }
    }
    // (The pointer going to its buttons' row is still at it.)
    if let Some((r, _)) = rack {
        reach = union(reach, r);
    }
    placement.rack = rack;
    if placement.painted != painted {
        // Where it was and where it is: a widget that took the desktop with
        // it there takes it again.
        crate::widget::own_window_changed(placement.painted);
        crate::widget::own_window_changed(painted);
    }
    placement.panel = panel;
    placement.painted = painted;
    placement.reach = reach;
    placement.px = px;
}

/// Over the middle of a panel `area` DIPs large while it is sized by its
/// edges: the size it is at, or the limit it has reached (see `tag`).
fn size_badge(frame: &gfx::Frame, theme: &Theme, size: f32, limit: Option<Limit>, lang: Lang, area: (f32, f32)) {
    let percent = format!("{:.0}%", size * 100.0);
    let text = match limit {
        None => percent,
        Some(Limit::Smallest) => format!("{} {percent}", lang.pick("最小", "Smallest:")),
        Some(Limit::Largest) => format!("{} {percent}", lang.pick("最大", "Largest:")),
        Some(Limit::Screen) => lang.pick("已占满屏幕", "Fills the screen").to_string(),
    };
    tag(frame, theme, &text, (area.0 / 2.0, area.1 / 2.0), limit.is_some());
}

/// Whether `outer` holds all of `inner`.
fn covers(outer: RECT, inner: RECT) -> bool {
    inner.left >= outer.left && inner.top >= outer.top && inner.right <= outer.right && inner.bottom <= outer.bottom
}

/// Whether a panel at `panel` (physical px) on `contact`'s screen is near
/// enough to the edge it opens from to be taken back to it (see `DOCK`).
fn docks(edge: Edge, contact: Contact, panel: RECT) -> bool {
    let (monitor, near) = (contact.monitor, (DOCK * contact.scale).round() as i32);
    match edge {
        Edge::Left => panel.left - monitor.left <= near,
        Edge::Right => monitor.right - panel.right <= near,
        Edge::Top => panel.top - monitor.top <= near,
    }
}

/// A word on what a drag does, centred at `centre` (DIPs), in the look of
/// the panel's skin (its sheet, ink and type); `heed`, its edge and words in
/// the skin's signal colour.
fn tag(frame: &gfx::Frame, theme: &Theme, text: &str, centre: (f32, f32), heed: bool) {
    use crate::ui::canvas::{Align, Canvas, Color, Fill};
    let font = theme.title;
    let (ascent, descent) = frame.baseline(font);
    let (pad_x, pad_y) = (14.0, 7.0);
    let (width, height) = (frame.measure(text, font) + 2.0 * pad_x, ascent + descent + 2.0 * pad_y);
    let (x, y) = (centre.0 - width / 2.0, centre.1 - height / 2.0);
    // Each skin's own sheet: paper, Windows 11's tint under its stroke, or
    // glass under its rim.
    let (ground, edge, radius) = match theme.skin {
        Skin::Paper => (theme.paper, theme.text, theme.control_radius),
        Skin::Fluent => (Color { a: 0.96, ..theme.tint }, theme.stroke, theme.control_radius.max(6.0)),
        Skin::Glass => (Color { a: 0.9, ..theme.glass }, theme.legibility, theme.radius.min(height / 2.0)),
    };
    let (edge, ink) = if heed { (theme.signal, theme.signal) } else { (edge, theme.text) };
    frame.fill_rounded(ground, x, y, width, height, radius);
    let line = 1.0;
    frame.stroke_rounded(Fill::Solid(edge), x, y, width, height, radius, line);
    Canvas::text(frame, text, font, ink, x + pad_x, y + pad_y, width, Align::Start);
}

/// A press away from a menu that closed it: all the menu's, its button's coming up too. (Else, let go on the button that
/// had opened the menu, pressed again where it was, it opened it again: a menu could not be closed by its own button.)
/// So too a press on a thing that a look shows (see `ui::look`): the look's, not a click on that thing (which, let go,
/// copied it or opened it).
#[derive(Default)]
struct ClosingPress {
    /// The message its button comes up with, till it has.
    up: Option<u32>,
}

impl ClosingPress {
    /// The menu closed by `message`: by a press, that press is the menu's.
    fn closed_by(&mut self, message: u32) {
        use windows::Win32::UI::WindowsAndMessaging::{WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP};
        self.up = match message {
            WM_LBUTTONDOWN => Some(WM_LBUTTONUP),
            WM_RBUTTONDOWN => Some(WM_RBUTTONUP),
            WM_MBUTTONDOWN => Some(WM_MBUTTONUP),
            _ => None,
        };
    }

    /// Whether `message` is its button coming up, nothing more. (Another press first: that one is not the menu's, nor
    /// what comes up after it.)
    fn takes(&mut self, message: u32) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{WM_MBUTTONDOWN, WM_RBUTTONDOWN};
        let Some(up) = self.up else { return false };
        if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            self.up = None;
            return false;
        }
        if message == up {
            self.up = None;
            return true;
        }
        false
    }
}

/// The work area of the monitor under the pointer, and its scale factor.
pub fn work_area_at_cursor() -> Option<(RECT, f64)> {
    let contact = monitor_at(cursor_position()?)?;
    Some((contact.work, contact.scale as f64))
}

pub(crate) fn contains(rect: &RECT, point: POINT) -> bool {
    (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
}

/// Where the pointer is; `None` while another desktop has the input (a UAC
/// prompt, the lock screen).
/// Brings a game the panel sent to the background back to the front, if it
/// is not there already. One that went down (minimized) is restored as a
/// click on its taskbar button does it: it restores itself (a protected
/// game's window refuses ShowWindow from another process) and takes the
/// screen back.
fn bring_back(game: Option<HWND>) {
    let Some(game) = game.filter(|&game| unsafe { GetForegroundWindow() } != game) else { return };
    unsafe {
        let _ = SetForegroundWindow(game);
        if IsIconic(game).as_bool() {
            let _ = PostMessageW(Some(game), WM_SYSCOMMAND, WPARAM(SC_RESTORE as usize), LPARAM(0));
        }
    }
}

/// Whether a game holds the screen: in exclusive fullscreen, or in a
/// borderless window in front covering its screen as it presents frames.
/// Over one, the settings say what may open the panel (see
/// `OverFullscreen`): a push into the edge may be an accident mid-game.
fn fullscreen_game() -> bool {
    exclusive_fullscreen() || crate::presents::presenting().iter().any(|game| game.in_front && game.fills_screen)
}

/// Whether a game keeps the edges of `screen` (physical px) from opening the panel: any screen's, in exclusive
/// fullscreen (a window shown may send it to the background, whichever screen it shows on), else those of the screen
/// its window covers alone. On another, the pointer is off the game, and the panel does not come over it: a remote
/// desktop or a film filling one screen, taken for a game by the frames it presents, kept every screen's edges shut.
fn edge_held(screen: RECT) -> bool {
    exclusive_fullscreen() || held_by(&crate::presents::presenting(), screen)
}

/// Whether one of `programs` in front covers `screen`, alone or among others (or where its window is, is not known).
fn held_by(programs: &[crate::presents::Presenting], screen: RECT) -> bool {
    programs.iter().any(|game| game.in_front && game.fills_screen && game.window.is_none_or(|[left, top, right, bottom]| left <= screen.left && top <= screen.top && right >= screen.right && bottom >= screen.bottom))
}

/// The screens a game in front holds (physical px): its screen in exclusive fullscreen, or a borderless window's in
/// front covering it as it presents frames. What would show over it steps out of its way there, but for what is meant
/// to show over a game (a game's widget, the overlay): a window over it, the system composes the game with it, which
/// holds the game to the screen's refresh rate (a 60 Hz screen's 60 frames a second), its frames going to the screen
/// no longer as they are made. Looked at again a few times a second.
pub(crate) fn game_screens() -> Vec<RECT> {
    static SEEN: Mutex<Option<(Instant, Vec<RECT>)>> = Mutex::new(None);
    const AGAIN: Duration = Duration::from_millis(250);
    let mut seen = SEEN.lock().unwrap();
    if let Some((_, screens)) = seen.as_ref().filter(|(at, _)| at.elapsed() < AGAIN) {
        return screens.clone();
    }
    let mut screens: Vec<RECT> = crate::presents::presenting().iter().filter(|game| game.in_front && game.fills_screen).filter_map(|game| game.screen).map(|[left, top, right, bottom]| RECT { left, top, right, bottom }).collect();
    if exclusive_fullscreen() {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        unsafe {
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut info).as_bool() && !screens.contains(&info.rcMonitor) {
                screens.push(info.rcMonitor);
            }
        }
    }
    *seen = Some((Instant::now(), screens.clone()));
    screens
}

/// Whether a program holds the screen in exclusive fullscreen (Direct3D's
/// own, not a borderless window): a window shown over it sends it to the
/// background.
fn exclusive_fullscreen() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// What a press on the row of the drive `name` does, said.
pub(crate) fn opens_drive(name: &str, lang: Lang) -> String {
    match lang {
        Lang::Zh => format!("打开 {name}"),
        Lang::En => format!("Open {name}"),
    }
}

/// Of what is drawn where (`on_screen`, as it was just drawn), what may be looked at larger (see `ui::look`), each once,
/// in the order it is drawn, and where its tile is.
pub(crate) fn looks_in(on_screen: &[(RECT, Hit)]) -> Vec<(Hit, RECT)> {
    let mut looks: Vec<(Hit, RECT)> = Vec::new();
    for &(rect, hit) in on_screen {
        if hit.looks() && !looks.iter().any(|(seen, _)| *seen == hit) {
            looks.push((hit, rect));
        }
    }
    looks
}

/// What is said under `hit` as the pointer comes over it (`hits` as last drawn): what a press on it does, for what
/// says so (a drive's row; the line that switches players); a thing's whole name, where it shows shortened.
/// What the key to the next player says, of `players`.
pub(crate) fn next_player_says(players: u8, lang: Lang) -> String {
    match lang {
        Lang::Zh => format!("切换到下一个播放器（共 {players} 个）"),
        Lang::En => format!("Switch to the next player ({players} in total)"),
    }
}

pub(crate) fn says(hit: Hit, lang: Lang, hits: &[crate::ui::view::HitBox]) -> Option<String> {
    if let Some(name) = crate::ui::view::named(hits, hit, lang) {
        return Some(name);
    }
    match hit {
        Hit::Drive(letter) => Some(opens_drive(&format!("{letter}:"), lang)),
        // (The address whole: a long one shows shortened.)
        Hit::Address(address) => {
            let latest = crate::app().controller.history.latest()?;
            let value = address.of(latest.network.as_ref()?)?.to_string();
            Some(match lang {
                Lang::Zh => format!("单击以复制 {value}"),
                Lang::En => format!("Click to copy {value}"),
            })
        }
        Hit::Media(crate::playing::Key::Player, _) => Some(next_player_says(crate::playing::now().map_or(0, |now| now.players), lang)),
        Hit::PinThing(thing) => Some(if crate::station::marks(&[thing]).0 { lang.pick("取消固定", "Unpin") } else { lang.pick("固定", "Pin") }.into()),
        Hit::TagThing(_) => Some(lang.pick("标签", "Tags").into()),
        Hit::TagMore(_) => Some(lang.pick("标签选项", "Tag options").into()),
        _ => None,
    }
}

/// Opens the drive seen at `place` (see `Hit::Drive`) where the user browses files, on another thread (the shell may
/// take a while).
pub(crate) fn open_drive(letter: char) {
    std::thread::spawn(move || {
        let root = windows::core::HSTRING::from(format!("{letter}:\\"));
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            windows::Win32::UI::Shell::ShellExecuteW(None, windows::core::w!("open"), &root, windows::core::PCWSTR::null(), windows::core::PCWSTR::null(), windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL);
        }
    });
}

/// The network's address `address` (as it is now) put on the clipboard, its row saying so for a while (see
/// `view::Address::copied`).
pub(crate) fn copy_address(address: crate::ui::view::Address, owner: HWND) {
    let Some(latest) = crate::app().controller.history.latest() else { return };
    let Some(value) = latest.network.as_ref().and_then(|network| address.of(network)) else { return };
    if crate::clipboard::put(owner, &[(crate::clipboard::TEXT, crate::clipboard::utf16_z(value))]) {
        address.noted_copied(Instant::now());
    }
}

/// The folder told of that `number` stands for opened in Explorer (see `folders`).
pub(crate) fn open_folder(number: u64) {
    if let Some(folder) = crate::folders::numbered(number) {
        crate::folders::open(folder.path);
    }
}

/// Whether a mouse button is down: as the sensors' process says while there is one (it reads them truly whatever
/// window is in front), else as read here.
pub(crate) fn buttons_down() -> bool {
    if crate::source::linked() {
        return BUTTONS_DOWN.load(Ordering::Relaxed);
    }
    crate::mouse::buttons_held()
}

/// The buttons as the sensors' process last said: whether one is down, and how many presses it has told.
static BUTTONS_DOWN: AtomicBool = AtomicBool::new(false);
static PRESSES: AtomicU64 = AtomicU64::new(0);
/// Presses told (`new`) matched with those seen on the panel's own windows (`ours`, and `owed`: seen before and not
/// yet matched, the telling coming after): those of its own not yet matched now, and whether any told was elsewhere.
fn matched(new: u64, ours: u64, owed: u64) -> (u64, bool) {
    let ours = ours + owed;
    (ours.saturating_sub(new), new > ours)
}

/// The presses seen on the panel's own windows (it, its menu): see `Panel::presses_since`.
static OURS: AtomicU64 = AtomicU64::new(0);

/// What the sensors' process says of the buttons (see `Told::Buttons`).
pub(crate) fn heard_buttons(down: bool, pressed: bool) {
    BUTTONS_DOWN.store(down, Ordering::Relaxed);
    if pressed {
        PRESSES.fetch_add(1, Ordering::Relaxed);
    }
}

/// Where the pointer has come from: the screen it is on (and its scale), how far it has been from each of that
/// screen's sides (left, top, right, bottom; physical px) since it came on, and the screen it last came across from,
/// and when. A screen it was on only by its side, no further in than it may overshoot (`SEAM_OVERSHOOT`), it is not
/// taken to have come across from: it was not making for that side from inside it, it had gone past the seam the
/// other way and come back.
#[derive(Default)]
struct Approach {
    on: Option<(RECT, f32)>,
    reach: [i32; 4],
    crossed: Option<(RECT, Instant)>,
}

impl Approach {
    /// The pointer at `cursor`, on the screen `here` (and its scale), at `now`.
    fn moved(&mut self, cursor: POINT, here: Option<(RECT, f32)>, now: Instant) {
        let away = |m: RECT| [cursor.x - m.left, cursor.y - m.top, m.right - 1 - cursor.x, m.bottom - 1 - cursor.y];
        if here.map(|(m, _)| m) == self.on.map(|(m, _)| m) {
            if let Some((m, _)) = here {
                self.reach = std::array::from_fn(|side| self.reach[side].max(away(m)[side]));
            }
            return;
        }
        if let Some((from, scale)) = self.on {
            // The side of it the pointer has gone past, and whether it had been well in from that side.
            let past = away(from);
            let deep = (0..4).filter(|&side| past[side] < 0).any(|side| self.reach[side] > (SEAM_OVERSHOOT * scale).round() as i32);
            if deep {
                self.crossed = Some((from, now));
            }
        }
        self.on = here;
        self.reach = here.map_or([0; 4], |(m, _)| away(m));
    }

    /// The screen the pointer came across from lately (see `SEAM_CROSSED`).
    fn came_from(&self, now: Instant) -> Option<RECT> {
        self.crossed.filter(|(_, at)| now.duration_since(*at) < SEAM_CROSSED).map(|(from, _)| from)
    }
}

/// The screen to open on when the pointer is on the seam where a screen's
/// `edge` meets another screen: within a few pixels of that line, on
/// either side of it (further past it, on the other screen, when it has
/// just come across from `came_from`, the edge's screen: it overshot),
/// clear of the line's ends, visible, no button held (or one held as
/// another program drags what that edge's station takes: see
/// `catch::opens_station`). The screen whose edge it is.
fn seam_contact(cursor: POINT, edge: Edge, came_from: Option<RECT>) -> Option<Contact> {
    let here = monitor_at(cursor)?;
    let m = here.monitor;
    let near = (SEAM_ZONE * here.scale).round() as i32;
    // How far from its own side the pointer may be on this screen, when the
    // seam is on that side and the screen behind it is the edge's.
    let behind_point = match edge {
        Edge::Right => POINT { x: m.left - 1, y: cursor.y },
        Edge::Left => POINT { x: m.right, y: cursor.y },
        Edge::Top => POINT { x: cursor.x, y: m.bottom },
    };
    let overshot = came_from.is_some_and(|from| monitor_at(behind_point).is_some_and(|behind| behind.monitor == from));
    let far = if overshot { (SEAM_OVERSHOOT * here.scale).round() as i32 } else { near };
    let exists = |point: POINT| !unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) }.is_invalid();
    // Near this screen's own edge where the pointer passes on from it, or
    // near the opposite side of it with a screen behind it whose edge that
    // is.
    let (own, along, other, behind) = match edge {
        Edge::Right => (cursor.x >= m.right - near, cursor.y, cursor.x < m.left + far, behind_point),
        Edge::Left => (cursor.x < m.left + near, cursor.y, cursor.x >= m.right - far, behind_point),
        Edge::Top => (cursor.y < m.top + near, cursor.x, cursor.y >= m.bottom - far, behind_point),
    };
    let target = if own && crate::screens::passes(m, edge, along) {
        here
    } else if other && exists(behind) {
        monitor_at(behind)?
    } else {
        return None;
    };
    let t = target.monitor;
    let corner = (CORNER_EXCLUSION * target.scale as f64).round() as i32;
    let clear = match edge {
        Edge::Left | Edge::Right => (t.top + corner..t.bottom - corner).contains(&cursor.y),
        Edge::Top => (t.left + corner..t.right - corner).contains(&cursor.x),
    };
    // (A button held, only as another program drags what the station there takes.)
    (clear && cursor_showing() && (!buttons_down() || crate::station::catch::opens_station(t, edge))).then_some(target)
}

/// Whether a mouse move told to a window being dragged says the button it is dragged by is up: what the window is
/// told, which it is told under its capture whatever window is in front (an elevated one too, where reading the
/// button's state would say "up" all along).
fn let_go(message: &MSG) -> bool {
    message.message == WM_MOUSEMOVE && message.wParam.0 & windows::Win32::System::SystemServices::MK_LBUTTON.0 as usize == 0
}

#[cfg(test)]
mod tests {
    /// A program covering one screen as it presents frames keeps that screen's edges from opening the panel, no other's:
    /// not one behind another window, nor one in a window.
    #[test]
    fn a_game_keeps_the_edges_of_its_own_screen_alone() {
        use windows::Win32::Foundation::RECT;
        let (wide, laptop) = (RECT { left: -3840, top: -222, right: 0, bottom: 1938 }, RECT { left: 0, top: 0, right: 2880, bottom: 1800 });
        let game = crate::presents::Presenting {
            pid: 7,
            stats: crate::frames::FrameStats { fps: 60.0, low: None, longest_ms: 17.0 },
            title: "Game".into(),
            fills_screen: true,
            under_pointer: false,
            in_front: true,
            refresh_hz: Some(60),
            screen: Some([-3840, -222, 0, 1938]),
            window: Some([-3840, -222, 0, 1938]),
        };
        let held = |game: &crate::presents::Presenting, screen| super::held_by(std::slice::from_ref(game), screen);
        assert!(held(&game, wide) && !held(&game, laptop));
        // (Across both screens, both.)
        let across = crate::presents::Presenting { window: Some([-3840, -222, 2880, 1938]), ..game.clone() };
        assert!(held(&across, wide) && held(&across, laptop));
        assert!(held(&crate::presents::Presenting { window: None, ..game.clone() }, laptop));
        for no in [crate::presents::Presenting { in_front: false, ..game.clone() }, crate::presents::Presenting { fills_screen: false, ..game.clone() }] {
            assert!(!held(&no, wide));
        }
    }

    /// The wheel and a touchpad turning a panel or a widget to another PC (see `Swipe::turns`): a wheel's notch one PC
    /// each, down to the next; a touchpad's small steps one as they add up to a notch, across to the right the next, and
    /// no more till it rests however far it goes on; after a rest, one again.
    /// An edge that holds what plays, set to open only while music plays, does not open while none does (the empty
    /// panel slid out at every pass of the pointer). Another component's edge opens as ever.
    #[test]
    fn an_edge_of_music_waits_for_music_where_asked() {
        assert!(!edge_opens(Some(Part::Music), true, false));
        assert!(edge_opens(Some(Part::Music), true, true));
        assert!(edge_opens(Some(Part::Music), false, false));
        assert!(edge_opens(Some(Part::Monitor), true, false));
    }

    #[test]
    fn the_wheel_and_a_swipe_turn_one_pc_at_a_time() {
        use super::{Swipe, NOTCH, SWIPE_REST};
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut swipe = Swipe::default();
        assert_eq!((swipe.turns(-(NOTCH as i16), false, now), swipe.turns(-(NOTCH as i16), false, now), swipe.turns(NOTCH as i16, false, now)), (Some(true), Some(true), Some(false)));
        let mut swipe = Swipe::default();
        let step = Duration::from_millis(10);
        assert_eq!(swipe.turns(40, true, now), None);
        assert_eq!(swipe.turns(40, true, now + step), None);
        assert_eq!(swipe.turns(40, true, now + 2 * step), Some(true));
        assert_eq!(swipe.turns(400, true, now + 3 * step), None);
        let later = now + 3 * step + SWIPE_REST;
        assert_eq!(swipe.turns(-200, true, later), Some(false));
        // (A touchpad's small steps up and down add up the same: down is ahead.)
        let mut swipe = Swipe::default();
        assert_eq!((swipe.turns(-60, false, now), swipe.turns(-60, false, now + step)), (None, Some(true)));
    }

    /// A panel at the right edge grown narrower under the pointer (two columns to one, as another PC's page shows) went
    /// from under it where the pointer is on the part gone, not where it is still on the panel, nor where it was
    /// already away (leaving, it closes as it did).
    #[test]
    fn a_panel_grown_narrower_went_from_under_the_pointer_on_the_part_gone() {
        use super::{went_from_under, POINT, RECT};
        let two = RECT { left: 2300, top: 80, right: 3420, bottom: 1280 };
        let one = RECT { left: 2860, top: 80, right: 3420, bottom: 1280 };
        assert!(went_from_under(&two, &one, POINT { x: 2800, y: 1200 }));
        assert!(!went_from_under(&two, &one, POINT { x: 3000, y: 1200 }));
        assert!(!went_from_under(&two, &one, POINT { x: 2000, y: 1200 }));
    }

    /// The AI component's rack: its pin unpinned under the pointer (as a press on it leaves it) is drawn tinted, not
    /// lit as pinned (it stayed lit, so that a press seemed not to unpin it), nor as it rests; pinned, lit. The
    /// settings' button alike.
    #[test]
    fn the_rack_s_pin_unpinned_under_the_pointer_is_not_lit() {
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        for dark in [false, true] {
            let theme = Theme::new(crate::ui::theme::Skin::Glass, dark);
            let side = crate::ui::buttons::SIZE;
            let (w, h) = (2.0 * side + crate::ui::buttons::GAP, side + RACK_INSET);
            // (The plate's colour by the button's edge, clear of its mark.)
            let plate = |hit: Hit, pinned: bool, settings: Option<f32>, hover: Option<Hit>| {
                let mut hits = Vec::new();
                let pixels = gfx.draw_offscreen((w.ceil() as u32, h.ceil() as u32), 1.0, |frame| paint_rack(frame, &theme, (0.0, 0.0, w), &|_, on| if on { 1.0 } else { 0.0 }, pinned, settings, (&|hit| if hover == Some(hit) { 1.0 } else { 0.0 }, &|_| 1.0), &mut hits)).unwrap();
                let &(bx, by, bw, bh, _) = hits.iter().find(|box_| box_.4 == hit).unwrap();
                let (x, y) = ((bx + bw / 2.0) as usize, (by + bh * 0.85) as usize);
                let at = (y * w.ceil() as usize + x) * 4;
                [pixels[at], pixels[at + 1], pixels[at + 2]]
            };
            let apart = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).map(|(a, b)| (*a as i32 - b as i32).abs()).max().unwrap();
            for (hit, lit) in [(Hit::Pin, (true, None)), (Hit::Settings, (false, Some(1.0)))] {
                let resting = plate(hit, false, None, None);
                let hovered = plate(hit, false, None, Some(hit));
                let on = plate(hit, lit.0, lit.1, None);
                assert!(apart(hovered, on) > 100, "{hit:?} dark {dark}: under the pointer {hovered:?}, lit {on:?}");
                assert!(apart(hovered, resting) > 8, "{hit:?} dark {dark}: under the pointer {hovered:?}, resting {resting:?}");
            }
        }
    }

    use super::*;

    /// The PCs on the panel's bar, drawn: this PC shown, another (its readings coming, from before and dimmed, stopped
    /// with the red dot by its name), the pages of one being reached, not reached, not letting this PC view it and not
    /// running Glance, and halfway through a slide from this PC to another; in two skins, light and dark (in
    /// `target/pcs`).
    #[test]
    #[cfg(feature = "studio")]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_pcs_on_the_bar_and_their_pages() {
        use crate::ui::theme::Skin;
        use crate::ui::view::{PcDot, PcStatus, Pcs};
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        let gfx = gfx::held().unwrap();
        let out = std::path::PathBuf::from(format!("{}/target/pcs", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let mut known = vec!["cpu".to_string()];
        known.extend(info.gpu_modules());
        known.extend(["memory", "network", "time"].map(String::from));
        let prefs = Prefs::resolve(&serde_json::Value::Null, &known);
        let history: Vec<Arc<Sample>> = (0..120).map(|at| Arc::new(crate::studio::made_up(&info, 1_760_000_000_000.0 + at as f64 * 1000.0, at as u64, 0.4, None))).collect();
        let seen = Seen::of(&history);
        let pen = history.last().unwrap().t as f64 - 1000.0 - PEN_LAG_MS;
        let dots = vec![PcDot { pc: None, name: "DESKTOP-7K2QM".into(), reached: true }, PcDot { pc: Some("AA".into()), name: "WORKSTATION".into(), reached: true }, PcDot { pc: Some("BB".into()), name: "LAB-PC".into(), reached: false }];
        let scale = 2.0;
        for skin in [Skin::Fluent, Skin::Glass] {
            for dark in [false, true] {
                let theme = Theme::new(skin, dark);
                macro_rules! scene_of {
                    ($pcs:expr, $lang:expr) => {
                        Scene { music_apart: false, hint: None, thumbs: &crate::ui::view::RESTING, info: &info, prefs: &prefs, theme: &theme, lang: $lang, history: &history, seen: &seen, pen_ms: pen, scrolls: view::Scrolls::default(), tab: view::Tab::default(), hover: None, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: Some($pcs) }
                    };
                }
                let laid = |scene: &Scene| {
                    let lanes = view::lanes(scene);
                    let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(&theme)).collect(), 1, &theme);
                    (lanes, layout)
                };
                let here = Pcs { dots: dots.clone(), shown: 0, status: PcStatus::Here, tall: 0, wide: 0, lit: 1.0, playing: None, folders: Default::default() };
                let (here_lanes, here_layout) = laid(&scene_of!(&here, Lang::Zh));
                let tall = (here_layout.lanes().iter().map(|lane| lane.y + lane.h).fold(0.0, f32::max) - here_layout.lanes()[0].y - theme.pad_top - theme.pad_bottom).round() as u32;
                let wide = here_layout.lanes()[0].w.round() as u32;
                for (name, lang, shown, status, sliding) in [
                    ("here", Lang::Zh, 0, PcStatus::Here, false),
                    ("there", Lang::Zh, 1, PcStatus::Current, false),
                    ("stale", Lang::Zh, 1, PcStatus::Stale, false),
                    ("lost", Lang::Zh, 1, PcStatus::Lost, false),
                    ("connecting", Lang::Zh, 2, PcStatus::Connecting, false),
                    ("unreached", Lang::Zh, 2, PcStatus::Unreached, false),
                    ("refused-en", Lang::En, 2, PcStatus::Refused, false),
                    ("not-running", Lang::Zh, 2, PcStatus::NotRunning, false),
                    ("sliding", Lang::Zh, 1, PcStatus::Current, true),
                ] {
                    let pcs = Pcs { dots: dots.clone(), shown, status, tall, wide, lit: if status.dim() { crate::ui::render::DIMMED } else { 1.0 }, playing: None, folders: Default::default() };
                    let scene = scene_of!(&pcs, lang);
                    let (lanes, layout) = laid(&scene);
                    let (width, height) = (layout.width().max(here_layout.width()), layout.height().max(here_layout.height()));
                    let size = ((width * scale).ceil() as u32, (height * scale).ceil() as u32);
                    let here_scene = scene_of!(&here, Lang::Zh);
                    let pixels = gfx
                        .draw_offscreen(size, scale, |frame| {
                            let mut layers = PanelLayers::default();
                            let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop: None, frost: 0.4, rough: false };
                            if sliding {
                                let from = render::record(frame, &here_scene, &here_lanes, &here_layout, None, 1.0, (0.0, 0.0));
                                render::Slide::new(Instant::now(), true, from).draw(frame, &picture, &mut layers, Matrix3x2::identity(), scale, 0.5).unwrap();
                            } else {
                                layers.draw(frame, &picture, Matrix3x2::identity(), scale).unwrap();
                            }
                        })
                        .unwrap();
                    let theme_name = if dark { "dark" } else { "light" };
                    crate::studio::save_png(&out.join(format!("{skin:?}-{theme_name}-{name}.png")), size.0, size.1, &pixels).unwrap();
                }
            }
        }
    }

    /// The panel's charts going on from the readings kept before a stop Windows logged, the stop marked, and the mark's
    /// card, in each skin, light and dark, in Chinese and English (in `target/stop`).
    #[test]
    #[cfg(feature = "studio")]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_stop_on_the_charts() {
        use crate::history::{Field, HardwareError, Part, Restart, Second, Stopped, FIELDS};
        use crate::ui::theme::Skin;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        let gfx = gfx::held().unwrap();
        let out = std::path::PathBuf::from(format!("{}/target/stop", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let mut known = vec!["cpu".to_string()];
        known.extend(info.gpu_modules());
        known.extend(["memory", "network"].map(String::from));
        let prefs = Prefs::resolve(&serde_json::Value::Null, &known);
        // Forty seconds kept before the stop, hot and busy, eight unread while the PC started again, then twenty read.
        let start = 1_765_000_000u64;
        let kept = |at: u64| {
            let mut values = [None; FIELDS];
            let wave = ((at % 7) as f32 - 3.0) * 0.8;
            for (field, value) in [(Field::CpuTemp, 92.0), (Field::CpuPower, 225.0), (Field::CpuGhz, 5.4), (Field::CpuLoad, 95.0), (Field::GpuTemp, 83.0), (Field::GpuHotSpot, 103.0), (Field::GpuPower, 310.0), (Field::GpuLoad, 98.0), (Field::MemoryLoad, 71.0), (Field::NetDown, 1.2e6), (Field::NetUp, 0.2e6)] {
                values[field as usize] = Some(value + wave);
            }
            Second { at: at as u32, interval_ms: 1000, cpu_limit: None, gpu_limit: None, values }
        };
        let seconds: Vec<Second> = (start..start + 40).map(kept).collect();
        let mut samples: Vec<Sample> = seconds.iter().map(|second| crate::history::sample_of(Some(second), 0, &info)).collect();
        samples.push(crate::history::sample_of(None, (start + 41) * 1000, &info));
        let back = start + 48;
        samples.extend((0..20).map(|at| crate::studio::made_up(&info, ((back + at) * 1000) as f64, at, 0.2, None)));
        let history: Vec<Arc<Sample>> = samples.into_iter().map(Arc::new).collect();
        let seen = Seen::of(&history);
        let pen = history.last().unwrap().t as f64 - 1000.0 - PEN_LAG_MS;
        let last = seconds.last().unwrap().clone();
        crate::history::pretend_stopped(Some(Stopped {
            at_ms: (last.at as u64 + 1) * 1000,
            restart: Restart { logged: (back - 2) * 1000, bug_check: None },
            errors: vec![HardwareError { logged: (start + 39) * 1000, part: Part::Processor, fatal: false }],
            last,
        }));
        let scale = 2.0;
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [false, true] {
                for lang in [Lang::Zh, Lang::En] {
                    let theme = Theme::new(skin, dark);
                    let scene = Scene { music_apart: false, hint: None, thumbs: &crate::ui::view::RESTING, info: &info, prefs: &prefs, theme: &theme, lang, history: &history, seen: &seen, pen_ms: pen, scrolls: view::Scrolls::default(), tab: view::Tab::default(), hover: Some(Hit::Stop), pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let name = format!("{skin:?}-{}-{}", if dark { "dark" } else { "light" }, if lang == Lang::Zh { "zh" } else { "en" });
                    for (what, lanes) in [("panel", view::lanes(&scene)), ("card", vec![view::stop_card(&scene).unwrap()])] {
                        let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(&theme)).collect(), 1, &theme);
                        let size = ((layout.width() * scale).ceil() as u32, (layout.height() * scale).ceil() as u32);
                        let mut moving = Vec::new();
                        let pixels = gfx
                            .draw_offscreen(size, scale, |frame| {
                                let mut layers = PanelLayers::default();
                                let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop: None, frost: 0.4, rough: false };
                                moving = layers.draw(frame, &picture, Matrix3x2::identity(), scale).unwrap().moving;
                            })
                            .unwrap();
                        crate::studio::save_png(&out.join(format!("{name}-{what}.png")), size.0, size.1, &pixels).unwrap();
                        // (Each chart's mark may be pointed at, there alone.)
                        if what == "panel" {
                            assert!(!moving.is_empty() && moving.iter().all(|hit| hit.4 == Hit::Stop && hit.2 < 20.0), "{name}: {moving:?}");
                        }
                    }
                }
            }
        }
        crate::history::pretend_stopped(None);
    }

    /// The calendar's lane, with made-up events today and on days about it, in each skin, light and dark, in Chinese and
    /// English (in `target/calendar`).
    #[test]
    #[cfg(feature = "studio")]
    #[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
    fn draws_the_calendar_lane() {
        use crate::calendar::{ics, store};
        use crate::ui::theme::Skin;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let info = crate::metrics::Sampler::new().info.clone();
        let gfx = gfx::held().unwrap();
        let out = std::path::PathBuf::from(format!("{}/target/calendar", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let today = crate::todo::Day::today();
        let date = |day: crate::todo::Day| format!("{:04}{:02}{:02}", day.year, day.month, day.day);
        let here = crate::calendar::zone::windows_zones::this_pc_name();
        let event = |uid: &str, day: crate::todo::Day, from: &str, to: &str, more: &str| {
            format!("BEGIN:VEVENT
UID:{uid}
DTSTART;TZID={here}:{}T{from}00
DTEND;TZID={here}:{}T{to}00
{more}END:VEVENT
", date(day), date(day))
        };
        let mut text = String::from("BEGIN:VCALENDAR
VERSION:2.0
");
        text += &event("weekly", today, "1000", "1100", "SUMMARY:项目周会
DESCRIPTION:https://us02web.zoom.us/j/8123456789
RRULE:FREQ=WEEKLY
");
        text += &event("talk", today, "1500", "1545", "SUMMARY:与导师讨论开题
LOCATION:https://meeting.tencent.com/dm/AbCdEf
");
        text += &event("game", today, "1930", "2100", "SUMMARY:羽毛球
LOCATION:体育馆 2 号场
X-GLANCE-COLOR:6
");
        // (More today than its list has room for, its card's either: both scroll.)
        for (n, (from, to, title, place)) in [("0800", "0900", "晨读", "图书馆"), ("1130", "1200", "午间答疑", "教学楼 204"), ("1300", "1400", "线性代数", "2500 教学楼"), ("1600", "1700", "操作系统", "1060 工学楼"), ("1730", "1800", "取快递", ""), ("2130", "2200", "和家里视频", "")].into_iter().enumerate() {
            text += &event(&format!("more{n}"), today, from, to, &format!("SUMMARY:{title}
LOCATION:{place}
"));
        }
        text += &event("lab", today.plus(2), "0900", "1130", "SUMMARY:实验课
X-GLANCE-COLOR:2
");
        text += &format!("BEGIN:VEVENT
UID:trip
SUMMARY:会议出差
DTSTART;VALUE=DATE:{}
DTEND;VALUE=DATE:{}
X-GLANCE-COLOR:11
END:VEVENT
", date(today.plus(9)), date(today.plus(12)));
        text += "END:VCALENDAR
";
        let calendar = ics::read(text.as_bytes()).unwrap().remove(0);
        store::pretend(vec![store::Calendar::of(store::LOCAL, "本机日历", store::ACCENT, store::Kind::Local, true, &calendar, store::State::Ready)]);
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &["cpu".to_string()]).holding(crate::settings::Part::Workbench);
        for module in &mut prefs.modules {
            module.on = module.id == "calendar";
        }
        let history: Vec<Arc<Sample>> = (0..4).map(|at| Arc::new(crate::studio::made_up(&info, 1_760_000_000_000.0 + at as f64 * 1000.0, at as u64, 0.4, None))).collect();
        let seen = Seen::of(&history);
        let pen = history.last().unwrap().t as f64 - 1000.0 - PEN_LAG_MS;
        let scale = 2.0;
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [true, false] {
                for lang in [Lang::Zh, Lang::En] {
                    let theme = Theme::new(skin, dark);
                    let scene = Scene { music_apart: false, hint: None, thumbs: &crate::ui::view::RESTING, info: &info, prefs: &prefs, theme: &theme, lang, history: &history, seen: &seen, pen_ms: pen, scrolls: view::Scrolls::default(), tab: view::Tab::default(), hover: None, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let lanes = view::lanes(&scene);
                    let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(&theme)).collect(), 1, &theme);
                    let size = ((layout.width() * scale).ceil() as u32, (layout.height() * scale).ceil() as u32);
                    let pixels = gfx
                        .draw_offscreen(size, scale, |frame| {
                            let mut layers = PanelLayers::default();
                            let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop: None, frost: 0.4, rough: false };
                            layers.draw(frame, &picture, Matrix3x2::identity(), scale).unwrap();
                        })
                        .unwrap();
                    let name = format!("{skin:?}-{}-{}", if dark { "dark" } else { "light" }, if lang == Lang::Zh { "zh" } else { "en" });
                    crate::studio::save_png(&out.join(format!("{name}.png")), size.0, size.1, &pixels).unwrap();
                    // Each event's card, as the pointer resting on its row shows it.
                    for title in ["与导师讨论开题", "羽毛球"] {
                        let key = view::calendar::titled(title).unwrap();
                        let lanes = vec![view::calendar::card(&scene, key).unwrap()];
                        let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(&theme)).collect(), 1, &theme);
                        let size = ((layout.width() * scale).ceil() as u32, (layout.height() * scale).ceil() as u32);
                        let pixels = gfx
                            .draw_offscreen(size, scale, |frame| {
                                let mut layers = PanelLayers::default();
                                let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop: None, frost: 0.4, rough: false };
                                layers.draw(frame, &picture, Matrix3x2::identity(), scale).unwrap();
                            })
                            .unwrap();
                        crate::studio::save_png(&out.join(format!("{name}-card-{key:x}.png")), size.0, size.1, &pixels).unwrap();
                    }
                    // Today's card, as the pointer resting on its cell shows it: at its top, and scrolled.
                    for (named, at) in [("top", 0.0), ("scrolled", 2.0 * view::calendar::DAY_ITEM)] {
                        let mut scrolls = view::Scrolls::default();
                        scrolls.set(view::List::DayCard, at);
                        let scene = Scene { scrolls, ..scene };
                        let lanes = vec![view::calendar::day_card(&scene, today.number()).unwrap()];
                        let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(&theme)).collect(), 1, &theme);
                        let size = ((layout.width() * scale).ceil() as u32, (layout.height() * scale).ceil() as u32);
                        let pixels = gfx
                            .draw_offscreen(size, scale, |frame| {
                                let mut layers = PanelLayers::default();
                                let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop: None, frost: 0.4, rough: false };
                                layers.draw(frame, &picture, Matrix3x2::identity(), scale).unwrap();
                            })
                            .unwrap();
                        crate::studio::save_png(&out.join(format!("{name}-day-{named}.png")), size.0, size.1, &pixels).unwrap();
                    }
                    // The form to add, written in: empty, with words, a to-do's, and its thumb sliding to the event, an
                    // event that repeats, by what is said short and long.
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
                    for (form, words, event, sliding) in [("form", "", true, false), ("form-words", "组会：讨论开题报告的修改意见和下一步的实验安排", true, false), ("form-todo", "交报告", false, false), ("form-sliding", "", true, true), ("form-repeats", "健身", true, false), ("form-repeats-long", "健身", true, false)] {
                        let mut adding = crate::ui::calendar::add::Adding::new(today, now, Some(store::LOCAL.into()));
                        adding.switch(event);
                        if sliding {
                            adding.switch(false);
                            adding.switch(true);
                            adding.switched = Some((Instant::now() - Duration::from_millis(90), 1.0));
                        } else {
                            adding.switched = None;
                        }
                        if form.starts_with("form-repeats") {
                            use crate::calendar::repeat::{Ends, Repeat, Unit};
                            let weekly = Repeat::every(Unit::Week, today, false);
                            let long = Repeat { every: 2, weekdays: [true, false, true, false, true, false, false], ends: Ends::Count(12), ..weekly };
                            adding.set_repeat(Some(if form == "form-repeats" { weekly } else { long }));
                            adding.repeated = None;
                        }
                        adding.typing.put(&words.encode_utf16().collect::<Vec<_>>());
                        let field = view::todo::Field { form: Some(view::calendar::Form::of(&adding, true, true, today, lang, Instant::now())), ..Default::default() };
                        let mut lanes = view::lanes(&scene);
                        view::todo::write_in(&mut lanes, &field);
                        let pixels = gfx
                            .draw_offscreen(size, scale, |frame| {
                                let mut layers = PanelLayers::default();
                                let picture = render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop: None, frost: 0.4, rough: false };
                                layers.draw(frame, &picture, Matrix3x2::identity(), scale).unwrap();
                            })
                            .unwrap();
                        crate::studio::save_png(&out.join(format!("{name}-{form}.png")), size.0, size.1, &pixels).unwrap();
                    }
                }
            }
        }
    }

    /// Another PC shown, only its bar's and page's buttons, the pin and the settings, and what scrolls or orders a list
    /// take a press: nothing acts on either PC.
    #[test]
    fn another_pcs_readings_fade_between_dimmed_and_lit() {
        let start = Instant::now();
        let mut fade = None;
        LitFade::toward(&mut fade, render::DIMMED, start, true);
        assert_eq!(fade.as_ref().unwrap().at(start), render::DIMMED, "the PC turned to: as it is at once");
        // (New readings come: they light up over LIT_FADE, from as dimmed as they were.)
        let came = start + Duration::from_secs(2);
        LitFade::toward(&mut fade, 1.0, came, true);
        let lit = |after: Duration| fade.as_ref().unwrap().at(came + after);
        assert_eq!(lit(Duration::ZERO), render::DIMMED);
        let halfway = lit(LIT_FADE / 2);
        assert!(render::DIMMED < halfway && halfway < 1.0, "{halfway}");
        assert!(lit(LIT_FADE / 4) < halfway);
        assert_eq!(lit(LIT_FADE), 1.0);
        // (Told the same again, it goes on as it went.)
        LitFade::toward(&mut fade, 1.0, came + LIT_FADE / 2, true);
        assert_eq!(fade.as_ref().unwrap().at(came + LIT_FADE / 2), halfway);
        // (Dimmed again halfway: from where it is, not from lit.)
        LitFade::toward(&mut fade, render::DIMMED, came + LIT_FADE / 2, true);
        assert_eq!(fade.as_ref().unwrap().at(came + LIT_FADE / 2), halfway);
        // (With motion reduced, at once.)
        LitFade::toward(&mut fade, 1.0, came + LIT_FADE, false);
        assert_eq!(fade.as_ref().unwrap().at(came + LIT_FADE), 1.0);
    }

    /// The wheel turns across with Shift held, down to the right as a tilted wheel's right is (a positive turn across),
    /// as it does in Windows' own programs; without it, as it is turned; a tilted wheel across, as it is turned.
    #[test]
    fn the_wheel_with_shift_held_turns_across() {
        let wheel = |delta: i16, keys: usize| ((delta as u16 as usize) << 16) | keys;
        assert_eq!(wheel_turned(WM_MOUSEWHEEL, wheel(-120, 0)), (-120, false));
        assert_eq!(wheel_turned(WM_MOUSEWHEEL, wheel(-120, windows::Win32::System::SystemServices::MK_SHIFT.0 as usize)), (120, true));
        assert_eq!(wheel_turned(WM_MOUSEWHEEL, wheel(120, windows::Win32::System::SystemServices::MK_SHIFT.0 as usize)), (-120, true));
        assert_eq!(wheel_turned(WM_MOUSEWHEEL, wheel(i16::MIN, windows::Win32::System::SystemServices::MK_SHIFT.0 as usize)), (i16::MAX, true));
        assert_eq!(wheel_turned(WM_MOUSEHWHEEL, wheel(120, 0)), (120, true));
    }

    #[test]
    fn nothing_acts_while_another_pc_is_shown() {
        // (A folder of it, for its card: it is not opened here. The folders' lane, the card stood beside it.)
        for hit in [Hit::Pin, Hit::Settings, Hit::Pc(1), Hit::PcName, Hit::PcRetry, Hit::PcHome, Hit::Sort(crate::ui::prefs::ProcessSort::Cpu), Hit::Shortened, Hit::Folder(1), Hit::FoldersArea] {
            assert!(remote_takes(hit, false), "{hit:?}");
        }
        for hit in [Hit::Game, Hit::Overlay, Hit::Drive('C'), Hit::Volume, Hit::Search, Hit::NewNote, Hit::Full, Hit::AddApp] {
            assert!(!remote_takes(hit, false), "{hit:?}");
        }
        // What plays there and how loud, where it lets this PC control them. Its output's name opens its sound's page
        // either way (set there only where it may be).
        for hit in [Hit::Media(crate::playing::Key::Toggle, crate::playing::Follow::Any), Hit::Volume, Hit::VolumeUp, Hit::Seek(crate::playing::Follow::Any)] {
            assert!(remote_takes(hit, true) && !remote_takes(hit, false), "{hit:?}");
        }
        assert!(remote_takes(Hit::Outputs, true) && remote_takes(Hit::Outputs, false));
    }

    /// Another PC's choices: its GPUs' lanes where this PC's were, each as this PC's of its slot is chosen, else as this
    /// PC's first; this PC with none, after the CPU's, on.
    #[test]
    fn another_pc_s_gpus_are_chosen_as_this_pc_s() {
        use crate::ui::prefs::ModuleEntry;
        let entry = |id: &str, on: bool| ModuleEntry { id: id.into(), on, items: Default::default() };
        let mut info = crate::ui::view::tests::info();
        let gpu = info.gpus[0].clone();
        info.gpus = (0..3).map(|slot| crate::reading::GpuInfo { slot, ..gpu.clone() }).collect();
        let shown = |prefs: &Prefs| prefs.modules.iter().map(|entry| (entry.id.clone(), entry.on)).collect::<Vec<_>>();
        let pair = |id: &str, on: bool| (id.to_string(), on);
        let mut prefs = Prefs::default();
        prefs.modules = vec![entry("cpu", true), entry("gpu:1", true), entry("gpu:0", false), entry("memory", true)];
        assert_eq!(shown(&remote_prefs(&prefs, &info, false)), [pair("cpu", true), pair("gpu:0", false), pair("gpu:1", true), pair("gpu:2", true), pair("memory", true)]);
        prefs.modules = vec![entry("cpu", true), entry("memory", true)];
        assert_eq!(shown(&remote_prefs(&prefs, &info, false)), [pair("cpu", true), pair("gpu:0", true), pair("gpu:1", true), pair("gpu:2", true), pair("memory", true)]);
        // One lane alone (a widget's): that lane there, no GPU's added; a GPU's, its of that slot, else its first.
        prefs.modules = vec![entry("cpu", true)];
        assert_eq!(shown(&remote_prefs(&prefs, &info, true)), [pair("cpu", true)]);
        prefs.modules = vec![entry("gpu:2", true)];
        assert_eq!(shown(&remote_prefs(&prefs, &info, true)), [pair("gpu:2", true)]);
        prefs.modules = vec![entry("gpu:5", true)];
        assert_eq!(shown(&remote_prefs(&prefs, &info, true)), [pair("gpu:0", true)]);
    }

    /// The samples drawn from are held as they were taken while a new one comes and others are taken: a drawing however
    /// long keeps neither the sampler nor another drawing waiting (the settings' preview held the history's read lock
    /// through its drawing, the sampler waited on it to write, and the panel, behind the sampler, stalled with it). No
    /// more than are to be kept are kept, the oldest let go.
    #[test]
    fn samples_held_while_drawn_keep_no_one_waiting() {
        let at = |t: u64| Sample { t, ..crate::ui::view::tests::sample(None, None, None) };
        let history = Arc::new(History::default());
        history.push(at(1), 3);
        history.push(at(2), 3);
        let drawn = history.samples();
        let (told, heard) = std::sync::mpsc::channel();
        let other = Arc::clone(&history);
        std::thread::spawn(move || {
            other.push(at(3), 3);
            other.push(at(4), 3);
            told.send(other.samples().iter().map(|sample| sample.t).collect::<Vec<_>>()).unwrap();
        });
        let now = heard.recv_timeout(Duration::from_secs(5)).expect("the sampler and a second drawing kept waiting");
        assert_eq!(now, [2, 3, 4]);
        assert_eq!(drawn.iter().map(|sample| sample.t).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(history.latest().map(|sample| sample.t), Some(4));
        // (The samples kept still in the list drawn from are the same ones, not copies.)
        assert!(Arc::ptr_eq(&drawn[1], &history.samples()[0]));
    }

    /// A panel opens as large as what it shows was made on its screen, and dealt into its own columns, however the other
    /// component's are: as far as the settings offer, what the file says aside. What plays, drawn as designed (made larger
    /// or smaller by its edges).
    #[test]
    fn a_panel_is_as_large_as_its_component_was_made() {
        let mut settings = Settings::default();
        settings.panel_size = 1.25;
        settings.size_panel(Part::Workbench, Some("a"), 0.8);
        settings.size_panel(Part::Monitor, Some("a"), 9.0);
        settings.set_columns(Part::Workbench, Some(3));
        let config = config_from(&settings);
        assert_eq!(config.size_on(Part::Workbench, Some("a")), 0.8);
        assert_eq!(config.size_on(Part::Monitor, Some("a")), SIZES.1);
        assert_eq!(config.size_on(Part::Workbench, Some("b")), 1.25);
        assert_eq!(config.size_on(Part::Music, Some("a")), 1.0);
        assert_eq!((config.columns, config.workbench_columns), (None, Some(3)));
    }

    /// A panel's sides are as easy to take however large it is drawn: as many DIPs on the screen from its sides at half
    /// its size and at twice it, its own DIPs shrinking and growing with it (taken in its own, a panel made small was
    /// all but impossible to take by its side, one made large took presses well inside it); its corner as wide.
    #[test]
    fn a_panel_s_sides_are_as_wide_on_the_screen_at_any_size() {
        let size = (400.0, 600.0);
        for zoom in [0.5, 1.0, 2.0] {
            let own = |screen: f32| screen / zoom;
            assert!(sides_at(size, zoom, None, own(EDGE - 0.5), 300.0).left, "{zoom}: just inside its side's reach");
            assert!(!sides_at(size, zoom, None, own(EDGE + 0.5), 300.0).any(), "{zoom}: just past it");
            assert!(sides_at(size, zoom, None, 200.0, size.1 - own(EDGE - 0.5)).bottom);
            assert!(!sides_at(size, zoom, None, 200.0, size.1 - own(EDGE + 0.5)).any());
            let corner = sides_at(size, zoom, None, own(CORNER - 0.5), size.1 - own(1.0));
            assert!(corner.left && corner.bottom, "{zoom}: its corner's reach");
            let past = sides_at(size, zoom, None, own(CORNER + 0.5), size.1 - own(1.0));
            assert!(!past.left && past.bottom, "{zoom}: past its corner's reach");
        }
        // Against its edge, never by the side on it.
        assert!(!sides_at(size, 1.0, Some(Edge::Left), 1.0, 300.0).any());
        assert!(sides_at(size, 1.0, Some(Edge::Left), 1.0, size.1 - 1.0).bottom);
    }

    /// A panel double-clicked by its side goes back to its own size: as large as designed where that fits, as large as
    /// fits where it does not, never smaller than a panel may be; there from where it was evenly, nothing jumping,
    /// growing or shrinking all the way, and there at the end.
    #[test]
    fn a_panel_goes_back_to_its_own_size_evenly() {
        assert_eq!(own_size(1.6), 1.0);
        assert_eq!(own_size(0.7), 0.7);
        assert_eq!(own_size(0.2), SIZES.0);
        for (from, to) in [(0.5, 1.0), (1.8, 1.0), (1.4, 0.7)] {
            assert_eq!(restored(from, to, 0.0), from);
            assert_eq!(restored(from, to, 1.0), to);
            let mut was = from;
            for at in 1..=100 {
                let size = restored(from, to, at as f32 / 100.0);
                assert!((size - was).abs() <= 0.05 && (size - was) * (to - from) >= 0.0, "{from} to {to}, {at} %: {was} to {size}");
                was = size;
            }
        }
    }

    /// The pointer that went past the seam a little and came back has not come across from the screen it went
    /// onto: it was making for its own screen's edge (the owner's portrait screen at 200 % left of the wide one at
    /// 150 %, the panel of the portrait one's right edge opened with the pointer back on the wide one). Come across
    /// from well inside a screen, it has, the other way as this.
    #[test]
    fn a_pointer_back_from_past_the_seam_has_not_come_from_there() {
        let tall = (RECT { left: -2905, top: -1459, right: -745, bottom: 2381 }, 2.0);
        let wide = (RECT { left: -745, top: -1440, right: 2695, bottom: 0 }, 1.5);
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let point = |x: i32| POINT { x, y: -700 };
        // From the middle of the wide screen to its left side, 30 px onto the tall one, and back.
        let mut approach = Approach::default();
        for (ms, x, on) in [(0, 900, wide), (100, -600, wide), (200, -775, tall), (300, -740, wide)] {
            approach.moved(point(x), Some(on), at(ms));
        }
        assert_ne!(approach.came_from(at(400)), Some(tall.0));
        // From well inside the wide screen onto the tall one: come across from the wide one, lately.
        let mut approach = Approach::default();
        for (ms, x, on) in [(0, 900, wide), (100, -760, tall)] {
            approach.moved(point(x), Some(on), at(ms));
        }
        assert_eq!(approach.came_from(at(200)), Some(wide.0));
        assert_eq!(approach.came_from(at(100) + SEAM_CROSSED), None);
        // From well inside the tall screen onto the wide one.
        let mut approach = Approach::default();
        for (ms, x, on) in [(0, -2000, tall), (100, -800, tall), (200, -730, wide)] {
            approach.moved(point(x), Some(on), at(ms));
        }
        assert_eq!(approach.came_from(at(300)), Some(tall.0));
    }

    /// A menu closed by a press away from it, on the button that opened it: that press is the menu's, its button let
    /// go there too (not taken by the button, as a press of it, to open the menu again); the next press is not.
    #[test]
    fn a_press_that_closes_a_menu_is_the_menus_as_it_is_let_go() {
        use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_RBUTTONDOWN, WM_RBUTTONUP};
        let mut press = ClosingPress::default();
        press.closed_by(WM_LBUTTONDOWN);
        assert!(!press.takes(WM_MOUSEMOVE));
        assert!(!press.takes(WM_RBUTTONUP));
        assert!(press.takes(WM_LBUTTONUP));
        assert!(!press.takes(WM_LBUTTONUP));
        // Closed by a key: no press of it.
        press.closed_by(WM_KEYDOWN);
        assert!(!press.takes(WM_LBUTTONUP));
        // Another press before it is let go: that press, and its letting go, are not the menu's.
        press.closed_by(WM_RBUTTONDOWN);
        assert!(!press.takes(WM_LBUTTONDOWN));
        assert!(!press.takes(WM_RBUTTONUP));
    }

    /// A press told by the sensors' process is one elsewhere only where no press on the panel or its menu accounts
    /// for it, whichever came first: the menu's press seen before it is told (the menu closed meanwhile), or told
    /// before it is seen.
    #[test]
    fn a_press_on_the_panels_own_menu_is_no_press_elsewhere() {
        // Seen on the menu, told after: nothing elsewhere then, nor as it is told.
        assert_eq!(matched(0, 1, 0), (1, false));
        assert_eq!(matched(1, 0, 1), (0, false));
        // Seen and told at once.
        assert_eq!(matched(1, 1, 0), (0, false));
        // Told, none seen: elsewhere.
        assert_eq!(matched(1, 0, 0), (0, true));
        // Two told, one of them the menu's: one elsewhere.
        assert_eq!(matched(2, 1, 0), (0, true));
    }
}
