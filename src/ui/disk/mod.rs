//! The disk organizer: a page of the settings window (see `settings_window`, `Page::Disk`) showing what a drive holds
//! as a map of blocks, each file its kind's colour, each folder what it holds, two levels at a time (see `disk::map`);
//! beside it the largest files, the files by type and by time; under them a place to gather what is to go, moved to
//! the Recycle Bin together. The drives are its tabs. Opened from the settings' pages, from a folder found in search,
//! or by its name in search (a drive's row in the panel opens the drive in Explorer). Everything it shows is read from
//! the drive's search index (see `worker`): no drive is scanned. A paired PC's drives are shown too, read-only, as that
//! PC reads them from its own index (see `pcs::disk`, `docs/multi-pc.md` step 3).

mod input;
mod keys;
mod paint;
pub(crate) use paint::fill;
pub(crate) mod worker;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW, WM_APP};

use crate::disk::map::{Block, Item, Rect};
use crate::disk::{Filter, Kind, Light, Rank, What};
use crate::ui::gfx::Frame;
use crate::ui::motion::Easing;
use crate::ui::settings_window::controls;
use crate::ui::text::Lang;
use worker::{Ask, Info, Shown, Told, Worker};

/// What the window the organizer is in is told: a reading come (see `worker`), an act done (see `Acted`). Taken there
/// by `took_shown` and `took_acts`.
pub const SHOWN: u32 = WM_APP + 52;
pub const ACTED: u32 = WM_APP + 53;

/// How long what is gathered waits, once it is to go, for its going to be undone (see `Pending`); how long the word
/// that it went stays; how long a word said stays (see `Said`).
const UNDO_FOR: Duration = Duration::from_secs(5);
const WENT_FOR: Duration = Duration::from_secs(9);
const SAID_FOR: Duration = Duration::from_millis(2600);
/// How often the drives are looked for while none is shown (and whether the paired PC shown may still be).
const DRIVES_EVERY: Duration = Duration::from_millis(500);
/// How long a fetch's end is told in the foot.
const FETCH_TOLD_FOR: Duration = Duration::from_secs(3);
/// How long the map takes to move from one layout to the next (as a layout changes): going in or out of a folder, the
/// drive changing under it, another drive.
const ZOOM: Duration = crate::ui::motion::LARGE;
const FOLD: Duration = crate::ui::motion::LARGE;
const FADE: Duration = crate::ui::motion::LARGE;

/// How long things take, in seconds (see `motion`): a hover's or a colour's change; a small thing coming or moving; a
/// layout changing.
const QUICK: f32 = crate::ui::motion::QUICK.as_secs_f32();
/// How long a hover's ground takes to come up (see `motion::HOVER_IN`).
const HOVER: f32 = crate::ui::motion::HOVER_IN.0.as_secs_f32();
const STANDARD: f32 = crate::ui::motion::STANDARD.as_secs_f32();
const LARGE: f32 = crate::ui::motion::LARGE.as_secs_f32();

/// The curves things move on (see `motion`): what changes or moves where it is, and what comes into place.
const MOVE: Easing = crate::ui::motion::MOVE;
const ENTER: Easing = crate::ui::motion::ENTER;

/// A value going to another over `lasts` seconds on `curve`, from where it was when told where to go.
#[derive(Clone, Copy)]
struct Tween {
    from: f64,
    to: f64,
    since: Instant,
    lasts: f32,
    curve: Easing,
}

impl Tween {
    fn new(at: f64, lasts: f32, curve: Easing) -> Tween {
        Tween { from: at, to: at, since: Instant::now(), lasts, curve }
    }

    fn at(&self, now: Instant) -> f64 {
        let t = (now.saturating_duration_since(self.since).as_secs_f32() / self.lasts).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * self.curve.at(t) as f64
    }

    /// Going to `to` from where it is now (as it was going, if it was told so before).
    fn go(&mut self, to: f64, now: Instant) {
        if to != self.to {
            self.from = self.at(now);
            self.to = to;
            self.since = now;
        }
    }

    /// At `to` at once.
    fn set(&mut self, to: f64) {
        self.from = to;
        self.to = to;
    }

    fn moving(&self, now: Instant) -> bool {
        self.from != self.to && now < self.since + Duration::from_secs_f32(self.lasts)
    }
}

/// The bar under the tab shown, going to another chosen as the settings' own tabs' does: its end toward it first,
/// stretching it, its other end after, drawing it in again.
#[derive(Clone, Copy)]
pub(crate) struct Mark {
    left: Tween,
    right: Tween,
}

impl Mark {
    /// Under the middle `middle`.
    pub(crate) fn new(middle: f32) -> Mark {
        let (left, right) = Mark::ends(middle);
        Mark { left: Tween::new(left, 1.0, MOVE), right: Tween::new(right, 1.0, MOVE) }
    }

    fn ends(middle: f32) -> (f64, f64) {
        let half = (crate::ui::settings_window::TAB_MARK / 2.0) as f64;
        (middle as f64 - half, middle as f64 + half)
    }

    /// Going under the middle `middle` (there at once, with less motion asked for).
    pub(crate) fn go(&mut self, middle: f32, now: Instant) {
        let (left, right) = Mark::ends(middle);
        if crate::ui::motion::reduced() {
            self.left.set(left);
            self.right.set(right);
            return;
        }
        if left == self.left.to {
            return;
        }
        use crate::ui::settings_window::{TAB_MARK_LEADS as LEADS, TAB_MARK_TRAILS as TRAILS};
        let rightward = left > self.left.to;
        let (left_how, right_how) = if rightward { (TRAILS, LEADS) } else { (LEADS, TRAILS) };
        for (end, to, (lasts, curve)) in [(&mut self.left, left, left_how), (&mut self.right, right, right_how)] {
            end.from = end.at(now);
            end.to = to;
            end.since = now;
            end.lasts = lasts.as_secs_f32();
            end.curve = curve;
        }
    }

    /// Where its ends are now.
    pub(crate) fn at(&self, now: Instant) -> (f32, f32) {
        (self.left.at(now) as f32, self.right.at(now) as f32)
    }

    pub(crate) fn moving(&self, now: Instant) -> bool {
        self.left.moving(now) || self.right.moving(now)
    }
}

/// Something over the page as it comes and goes (a tag, a card, a menu, what is dragged): what it is, when it came,
/// when it went (drawn going till it has faded).
#[derive(Clone, Debug)]
struct Coming<T> {
    what: T,
    came: Instant,
    went: Option<Instant>,
}

impl<T> Coming<T> {
    fn new(what: T, now: Instant) -> Coming<T> {
        Coming { what, came: now, went: None }
    }

    /// How far it has come over `lasts` seconds (0 to 1, on `curve`), and gone again since it went: from as far as it had
    /// come, in two thirds of the time, as a thing leaves (`motion::LEAVE`).
    fn shown(&self, now: Instant, lasts: f32, curve: Easing) -> f32 {
        let part = |from: Instant, to: Instant, lasts: f32| (to.saturating_duration_since(from).as_secs_f32() / lasts).clamp(0.0, 1.0);
        match self.went {
            None => curve.at(part(self.came, now, lasts)),
            Some(went) => {
                let had = curve.at(part(self.came, went, lasts));
                had * (1.0 - crate::ui::motion::LEAVE.at(part(went, now, Self::leaving(lasts))))
            }
        }
    }

    /// How long it takes to go that took `lasts` seconds to come.
    fn leaving(lasts: f32) -> f32 {
        lasts * 2.0 / 3.0
    }

    /// Whether it is done going (or coming) over `lasts` seconds (going, in two thirds of them).
    fn settled(&self, now: Instant, lasts: f32) -> bool {
        match self.went {
            Some(went) => now.saturating_duration_since(went).as_secs_f32() >= Self::leaving(lasts),
            None => now.saturating_duration_since(self.came).as_secs_f32() >= lasts,
        }
    }
}

/// `coming` kept in step with what is to be shown (`now_is`): come anew where that is new (or another), gone where
/// there is none, let go of once gone; `same` telling whether two are the one shown still (else what it is now is
/// taken in as it stays). Whether it moves still over `lasts` seconds.
fn keep<T: Clone>(coming: &mut Option<Coming<T>>, now_is: Option<&T>, same: impl Fn(&T, &T) -> bool, now: Instant, lasts: f32) -> bool {
    match (coming.as_mut(), now_is) {
        (Some(shown), Some(is)) if shown.went.is_none() && same(&shown.what, is) => shown.what = is.clone(),
        (_, Some(is)) => *coming = Some(Coming::new(is.clone(), now)),
        (Some(shown), None) => {
            if shown.went.is_none() {
                shown.went = Some(now);
            } else if shown.settled(now, lasts) {
                *coming = None;
            }
        }
        (None, None) => {}
    }
    coming.as_ref().is_some_and(|shown| !shown.settled(now, lasts))
}

/// What is dragged, drawn by the pointer: its icon, its name and size, or the reason it may not go; where the pointer
/// is.
#[derive(Clone, Debug, PartialEq)]
struct Ghost {
    icon: crate::ui::icons::Icon,
    name: String,
    size: String,
    why_not: Option<String>,
    at: (f32, f32),
}

/// What the organizer was last asked to show, till the settings window takes it (see `take_asked`).
static ASKED: Mutex<Option<Asked>> = Mutex::new(None);
/// What a shell thread did (see `act`), for the organizer to take in as its window is told (`ACTED`).
static ACTS: Mutex<Vec<Acted>> = Mutex::new(Vec::new());

/// What the organizer is asked to show: a drive (none: the one shown last, or the system's), a folder on it, and where
/// it was asked from (physical px: the settings pour out of there, see `genie`). The drive is this PC's, or the paired
/// PC `pc`'s (by its fingerprint). Neither drive nor folder asked: the PC shown as it was left.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    pub pc: Option<String>,
    pub root: Option<String>,
    pub folder: Option<PathBuf>,
    pub place: Option<RECT>,
}

/// The organizer opened (or, open, turned) to the folder at `path`, on its drive.
pub fn open_folder(path: &Path, place: Option<RECT>) {
    open(Asked { pc: None, root: root_of(path), folder: Some(path.to_path_buf()), place });
}

/// The organizer opened (or, open, turned) to the folder at `path` of the paired PC `pc` (its fingerprint).
pub fn open_pc_folder(pc: &str, path: &Path, place: Option<RECT>) {
    open(Asked { pc: Some(pc.to_string()), root: root_of(path), folder: Some(path.to_path_buf()), place });
}

/// The root of the drive `path` is on, where it is on a drive letter's.
fn root_of(path: &Path) -> Option<String> {
    path.to_string_lossy().get(..3).filter(|root| root.ends_with(":\\")).map(|root| root.to_ascii_uppercase())
}

/// The organizer opened on the drive it showed last, else the system's.
pub fn open_last(place: Option<RECT>) {
    open(Asked { pc: None, root: None, folder: None, place });
}

/// The paired PCs the organizer may show (their fingerprints and names, in the order they were paired): each but
/// those whose last hello reached them and said they do not let this PC view them. (One not reached is offered, as
/// search's scope offers it: asked, it tells why it is not shown.)
pub(crate) fn viewable() -> Vec<(String, String)> {
    crate::pcs::listed()
        .iter()
        .filter(|paired| crate::pcs::machine(&paired.fingerprint, |machine| machine.hello.is_none_or(|hello| !hello.reached || hello.view)).unwrap_or(true))
        .map(|paired| (paired.fingerprint.clone(), paired.alias.clone()))
        .collect()
}

/// Whether the drive at `root` is one the organizer can show: one search knows every file of.
pub fn shows(root: &str) -> bool {
    crate::search::standing().iter().any(|standing| standing.root.eq_ignore_ascii_case(root))
}

/// The settings window opened (or raised) at the organizer's page, to show what `asked` says.
fn open(asked: Asked) {
    let place = asked.place;
    *ASKED.lock().unwrap() = Some(asked);
    crate::ui::settings_window::open_at_disk(place);
}

/// What the organizer was asked to show and has not yet: none, asked for by its page alone.
pub fn take_asked() -> Option<Asked> {
    ASKED.lock().unwrap().take()
}

/// How the organizer draws: Windows 11's colours, as the settings window takes them (see `settings_window::Palette`),
/// and the map's own (each kind's, after Explorer's icons and Fluent's).
#[derive(Clone)]
pub(crate) struct Palette {
    pub(crate) dark: bool,
    /// The settings window's own, which its controls are drawn in (see `settings_window::controls`).
    pub(crate) window: crate::ui::settings_window::Palette,
    pub(crate) text: crate::ui::canvas::Color,
    pub(crate) text2: crate::ui::canvas::Color,
    pub(crate) text3: crate::ui::canvas::Color,
    pub(crate) hover: crate::ui::canvas::Color,
    pub(crate) control: crate::ui::canvas::Color,
    /// A hairline's (a share's track, the list's scroll thumb).
    pub(crate) rule: crate::ui::canvas::Color,
    pub(crate) card: crate::ui::canvas::Color,
    pub(crate) card_stroke: crate::ui::canvas::Color,
    /// A first-level folder's ground; a chosen row's; a meter's track.
    pub(crate) ground: crate::ui::canvas::Color,
    pub(crate) chosen: crate::ui::canvas::Color,
    pub(crate) meter: crate::ui::canvas::Color,
    /// A flyout's fill and its hairline.
    pub(crate) fly: crate::ui::canvas::Color,
    pub(crate) fly_stroke: crate::ui::canvas::Color,
    pub(crate) accent: crate::ui::canvas::Color,
    pub(crate) on_accent: crate::ui::canvas::Color,
    /// What warns (a drive nearly full).
    pub(crate) signal: crate::ui::canvas::Color,
    /// A block's outline under the pointer; the ring inside a chosen block's (the card's colour).
    pub(crate) edge: crate::ui::canvas::Color,
    pub(crate) ring: crate::ui::canvas::Color,
    /// The stripes over what is gathered to go.
    pub(crate) stripe: crate::ui::canvas::Color,
    /// Each kind's colour, as its icons are drawn, and as a block of it is filled (mixed into the card's), and filled
    /// under the pointer.
    pub(crate) hue: [crate::ui::canvas::Color; 9],
    pub(crate) fill: [crate::ui::canvas::Color; 9],
    pub(crate) fill_hot: [crate::ui::canvas::Color; 9],
}

impl Palette {
    pub(crate) fn new(dark: bool) -> Palette {
        use crate::ui::canvas::Color;
        let white = |a| Color::hex(0xFFFFFF, a);
        let black = |a| Color::hex(0x000000, a);
        let hues: [u32; 9] = if dark {
            [0xB48CF5, 0x4BA9EE, 0xEE9384, 0x9DB3CC, 0xE3B84A, 0x3FB8B8, 0x6CC56C, 0xA0A0A0, 0xB4B4B4]
        } else {
            [0x8A4FE0, 0x1488D8, 0xD9705E, 0x6F8CAD, 0xC8961A, 0x0F8A8A, 0x2E8B2E, 0x7A7A7A, 0x9A9A9A]
        };
        let card = if dark { (43.0, 43.0, 43.0) } else { (255.0, 255.0, 255.0) };
        let mix = |hue: u32, share: f32| {
            let part = |shift: u32, of: f32| ((of + (((hue >> shift) & 0xFF) as f32 - of) * share).round() as u32).min(255);
            Color::hex(part(16, card.0) << 16 | part(8, card.1) << 8 | part(0, card.2), 1.0)
        };
        let (soft, strong) = if dark { (0.6, 0.72) } else { (0.44, 0.56) };
        let accent = crate::ui::theme::accent(dark);
        let window = crate::ui::settings_window::Palette::new(dark);
        if dark {
            Palette {
                dark,
                window,
                text: white(1.0),
                text2: white(0.76),
                text3: white(0.5),
                hover: white(0.06),
                control: white(0.06),
                rule: white(0.08),
                card: white(0.05),
                card_stroke: black(0.2),
                ground: white(0.035),
                chosen: white(0.06),
                meter: white(0.14),
                fly: Color::hex(0x2C2C2C, 1.0),
                fly_stroke: white(0.09),
                accent,
                on_accent: black(1.0),
                signal: Color::hex(0xFF99A4, 1.0),
                edge: white(0.75),
                ring: Color::hex(0x1C1C1C, 1.0),
                stripe: white(0.28),
                hue: hues.map(|hue| Color::hex(hue, 1.0)),
                fill: hues.map(|hue| mix(hue, soft)),
                fill_hot: hues.map(|hue| mix(hue, strong)),
            }
        } else {
            Palette {
                dark,
                window,
                text: black(0.9),
                text2: black(0.6),
                text3: black(0.44),
                hover: black(0.04),
                control: black(0.05),
                rule: black(0.08),
                card: white(0.7),
                card_stroke: black(0.06),
                ground: black(0.035),
                chosen: black(0.05),
                meter: black(0.1),
                fly: Color::hex(0xF9F9F9, 1.0),
                fly_stroke: black(0.1),
                accent,
                on_accent: white(1.0),
                signal: Color::hex(0xC42B1C, 1.0),
                edge: black(0.5),
                ring: white(1.0),
                stripe: black(0.16),
                hue: hues.map(|hue| Color::hex(hue, 1.0)),
                fill: hues.map(|hue| mix(hue, soft)),
                fill_hot: hues.map(|hue| mix(hue, strong)),
            }
        }
    }
}

/// A block, or a piece of one, as it is known from one layout to the next: by its place in the index (a file's or a
/// folder's), the folder whose small things are together in it (a piece of several together in a block of several of
/// the same folder's, its own), or what is in no file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Key {
    Place(u32),
    Many(u32),
    ManyWithin(u32),
    Unlisted,
}

/// A block of the map as it is known from one reading to the next: what it is, and its path (its folder's, of several
/// small things).
#[derive(Clone, PartialEq, Eq, Debug)]
struct BlockId {
    many: bool,
    what: What,
    path: PathBuf,
}

/// A block of the map as laid out, with the reading it was laid out from (a block moving away is drawn from the one it
/// came from).
#[derive(Clone)]
struct Placed {
    key: Key,
    block: Block,
    shown: Rc<Shown>,
}

/// A block moving from one layout to the next (see `Anim`): from where, how seen, to where; how much a ground it is
/// from and to (a block becoming a folder's ground going in, or a ground a block going out, crosses from one look to
/// the other), and what it was before (drawn as its pieces as it crosses); going (not in the next layout).
#[derive(Clone)]
struct Moving {
    placed: Placed,
    from: Rect,
    to: Rect,
    from_alpha: f32,
    to_alpha: f32,
    from_ground: f32,
    to_ground: f32,
    was: Option<Placed>,
    gone: bool,
}

/// A block as it is seen now (moving, as far as it has): its layout, where it is, how clear, how much a ground it is
/// (0 to 1), and what it was before it moved.
#[derive(Clone)]
struct Seen {
    placed: Placed,
    at: Rect,
    alpha: f32,
    ground: f32,
    was: Option<Placed>,
}

struct Anim {
    moving: Vec<Moving>,
    began: Instant,
    lasts: Duration,
}

/// What the map's layout moves to from the last: the map going into a folder (the block at `Rect` growing to fill it),
/// out of one (into the block at `Rect`), each block from where it was or into its middle (the drive changed under it),
/// or fading (another drive).
#[derive(Clone, Copy, Debug)]
enum Change {
    In(Rect),
    Out(Rect),
    Fold,
    Fade,
}

/// A step of the path: a folder, and how many of the ways into what is too small to draw in it shown are taken there
/// (see `Ask`).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub path: PathBuf,
    pub within: usize,
}

/// The tabs of the list beside the map.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Largest,
    Types,
    Ages,
}

/// Something gathered to go.
#[derive(Clone, Debug, PartialEq)]
struct Gathered {
    path: PathBuf,
    name: String,
    bytes: u64,
    folder: bool,
    kind: Kind,
}

/// What was gathered, about to go to the Recycle Bin: its going undoable till `UNDO_FOR` has passed.
#[derive(Clone)]
struct Pending {
    items: Vec<Gathered>,
    since: Instant,
}

/// What the foot tells once what was gathered went: how many, how much; till when.
struct Went {
    count: usize,
    bytes: u64,
    until: Instant,
}

/// A word said over the foot for a while (see `SAID_FOR`), with its icon.
#[derive(Clone, Debug, PartialEq)]
struct Said {
    words: String,
    icon: crate::ui::icons::Icon,
    since: Instant,
}

/// What a card over the map tells of (see `Plate`).
#[derive(Clone, Debug, PartialEq)]
enum PlateOf {
    /// A system item: what it is (none: any of the system's), its name, its path, its size and files.
    System { info: Option<Info>, name: String, path: PathBuf, bytes: u64, files: u64 },
    /// Hibernation's turning off, as told of from its file's card.
    Hibernation { bytes: u64 },
    /// What a paired PC does not show of a folder (or of a file: not fetched), as told of from its card.
    Shut { name: String, file: bool },
    /// The Recycle Bin to be emptied: asked first.
    Empty,
}

/// A card over the window telling of a system item, its acts on it, at a point (above it, where `above`).
#[derive(Clone, Debug, PartialEq)]
struct Plate {
    of: PlateOf,
    at: (f32, f32),
    above: bool,
}

/// A menu the window puts up (see `menu_items`): of what, under (or over) which box.
#[derive(Clone, Debug, PartialEq)]
enum MenuOf {
    /// The sizes the files shown may be filtered by.
    Sizes,
    /// The PCs whose drives may be shown: this PC (none), the paired PCs that let it view them.
    Pcs(Vec<Option<String>>),
    /// What may be done with a file or folder of a paired PC's (see `Item`).
    Item(ItemMenu),
    /// The steps on the way to what is shown not shown in the path: each's name and where it is (see `Step`), the
    /// nearest first.
    Crumbs(Vec<(String, Step)>),
    /// The drives whose tabs do not fit (by their place among the drives).
    Drives(Vec<usize>),
    /// What is gathered and not shown in the foot.
    Gathered(Vec<usize>),
}

/// A file or folder of a paired PC's right-clicked: its path, its name, whether it is a file, whether it is shut (not
/// to be fetched: see `Shown::shut`).
#[derive(Clone, Debug, PartialEq)]
struct ItemMenu {
    path: PathBuf,
    name: String,
    file: bool,
    shut: bool,
    /// Of this PC (not a paired one's): its file's programs holding it may be looked at (see `ui::held`).
    own: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Menu {
    of: MenuOf,
    under: Rect,
    above: bool,
}

/// A press held on the map or a row of the list, to be a click as it is let go, or dragged off.
#[derive(Clone, Debug)]
struct Press {
    at: (f32, f32),
    on: Pressed,
}

#[derive(Clone, Debug)]
enum Pressed {
    /// A block of the map (by its place in the layout).
    Block(usize),
    /// A file's row in the list (by its place among the rows).
    Row(usize),
    /// Any other spot (see `Target`): what it does, done as it is let go of over it.
    Spot(Target),
    /// The list's scroll thumb, held this far down from its top.
    Thumb(f32),
}

/// Which look of a spot fades (see `paint::fade`): under the pointer; on (pressed, lit, there to be used); its tools
/// shown (a row's, under the pointer).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Hot,
    On,
    Tools,
    /// Held down by the pointer.
    Held,
}

/// Something dragged to the foot: what it is (as it was taken up: the map or the list read anew meanwhile, it is still
/// what goes), the reason it may not go (none: it may), where the pointer is.
struct Drag {
    about: paint::About,
    why_not: Option<String>,
    at: (f32, f32),
}

/// What a press on the window's spots does (see `input`).
#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A drive's tab, the menu of those that do not fit, a drive in it (by its root).
    Drive(usize),
    DriveMore(Vec<usize>),
    MenuDrive(String),
    Back,
    Crumb(Step),
    CrumbMore(Vec<(String, Step)>),
    FilterOld,
    FilterSize,
    FilterPreset,
    /// A drive on no disk of this PC's: read from now on, or no longer (see `search::read_drive_asked`).
    ReadDrive,
    /// The file index turned on, as it was off (see `search::on`).
    IndexOn,
    StopReading,
    Map,
    /// The hover tools on the map's block under the pointer: gathered (or told of, a system item's), freed to the cloud.
    AddTool(usize),
    ReleaseTool(usize),
    Legend(Kind),
    Tab(Tab),
    AddAll,
    Row(usize),
    RowAdd(usize),
    RowRelease(usize),
    TypeRow(String),
    AgeRow(usize),
    /// A gathered thing's way out (by its path), the menu of those not shown, all of them out, their going, its undoing, the bin
    /// emptied.
    Ungather(PathBuf),
    GatheredMore(Vec<usize>),
    UngatherAll,
    Commit,
    Undo,
    EmptyNow,
    Foot,
    MenuSize(u64),
    MenuCrumb(Step),
    MenuUngather(PathBuf),
    PlateAct(PlateAct),
    /// A card or menu, over what is under it.
    Over,
    /// The list's scroll thumb.
    Thumb,
    /// The PC picker, a PC in its menu (none: this PC).
    Pcs,
    MenuPc(Option<String>),
    /// A paired PC's file fetched to the station, a path copied (see `ItemMenu`).
    MenuFetch,
    MenuCopyPath,
    /// This PC's file's programs holding it shown, beside the window (see `ui::held`).
    MenuInUse,
    /// The fetch told in the foot stopped.
    StopFetch,
    /// A paired PC that did not answer asked again, or this PC shown.
    Retry,
    ViewLocal,
}

/// What a card's buttons and links do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PlateAct {
    Open(crate::disk::act::Page),
    Hibernation,
    CopyCommand,
    AskEmpty,
    Empty,
    OpenBin,
    Close,
}

/// What a shell thread did, told to the window.
enum Acted {
    /// Gathered things of the drive at `root` moved to the Recycle Bin: those that went, those that did not.
    Recycled { root: String, went: Vec<Gathered>, kept: Vec<Gathered> },
    /// A OneDrive file or folder left to the cloud alone: its name, how much it frees, whether any was marked.
    Released { bytes: u64, marked: bool },
    /// A drive's Recycle Bin emptied: how much it freed, whether it was.
    Emptied { bytes: u64, done: bool },
}

/// The organizer's state, on the settings window's thread: kept while that window is open, whichever of its pages is
/// shown (what is gathered stays gathered, what waits to go goes as its time is up).
pub struct Organizer {
    /// The window it is drawn in, told what its threads read and did.
    hwnd: HWND,
    lang: Lang,
    palette: Palette,
    next_frame: Instant,
    /// The time its motions are stepped by each frame (see `motion::Paced`).
    paced: crate::ui::motion::Paced,
    /// When the drives were last looked for, none shown.
    drives_at: Instant,
    worker: Worker,
    serial: u64,
    /// The drives offered, the one shown, the folder shown (as asked: shown as soon as it is read).
    drives: Vec<crate::disk::act::Drive>,
    root: String,
    focus: PathBuf,
    /// Of the folder shown, what is shown: all it holds, or what is past the last of these in its order (see `Ask`).
    after: Vec<Rank>,
    /// What was read last, and its drive's state: its files being found still, or it gone.
    shown: Option<Rc<Shown>>,
    listing: bool,
    /// What was asked last (its serial aside), and what was read of the folder shown and of those above it as they
    /// were asked so: going up to one is shown from it at once, as it is read anew.
    asked: Option<Ask>,
    read_above: Vec<(Ask, Rc<Shown>)>,
    /// Each drive's root as it was last read (shown, or read ahead), as asked: turned to, a drive is shown from it at
    /// once, as it is read anew. The drives asked to be read ahead (once, as the first reading comes), and as what.
    drive_read: Vec<(Ask, Rc<Shown>)>,
    ahead: Option<Vec<Ask>>,
    /// How far what is shown has given way to its being read (0 to 1, eased in `paint`): a drive turned to before it
    /// is read, what the one before showed fading out as the words saying it is read come.
    reading: f32,
    /// The map as laid out (its size), moving from the last, and what each block and piece is dimmed to (eased).
    laid: Vec<Placed>,
    laid_size: (f32, f32),
    anim: Option<Anim>,
    change: Option<Change>,
    dims: HashMap<Key, f32>,
    /// How lit each block is as the pointer comes onto it and leaves it (0 to 1, eased as `dims` are).
    hots: HashMap<Key, f32>,
    /// The block under the pointer (its place in the layout); the file chosen (by its path).
    hover: Option<usize>,
    chosen: Option<PathBuf>,
    filter: Filter,
    light: Option<Light>,
    peek: Option<Light>,
    tab: Tab,
    /// Where the mark under the list's tab shown is (its left, sliding to it), and the drive whose tab is shown and
    /// since when (its mark growing in under it).
    tab_mark: Option<Mark>,
    drive_mark: Option<Mark>,
    scroll: f32,
    scroll_to: f32,
    gathered: Vec<Gathered>,
    pending: Option<Pending>,
    /// What is being moved to the Recycle Bin now (its undoing past), till the shell's thread tells how it went.
    going: Vec<Gathered>,
    went: Option<Went>,
    said: Option<Said>,
    plate: Option<Plate>,
    menu: Option<Menu>,
    /// Whether the menu was put up by the window (see `take_menu`).
    menu_up: bool,
    /// The keyboard's focus on the page (see `keys`), whether its ring shows (the keyboard used last, not the pointer),
    /// and where the pointer was then: it says nothing of what it is over till it moves from there.
    focus_on: controls::Focus<Target>,
    /// What had the focus before a card came up.
    focus_before: Option<Target>,
    /// The file whose row the focus is on, and what block of the map the keyboard is on: known by what they are, as their
    /// places change with every reading (see `keys::refocus`).
    row_on: Option<PathBuf>,
    block_on: Option<BlockId>,
    /// What each item of the menu up does, as it was put up: what it lists may change meanwhile.
    menu_acts: Vec<Target>,
    keyboard: bool,
    pointer_was: Option<(f32, f32)>,
    press: Option<Press>,
    /// What the last click on the map was on (a file's or folder's path): what a double-click shows in Explorer.
    clicked: Option<PathBuf>,
    drag: Option<Drag>,
    pointer: Option<(f32, f32)>,
    targets: Vec<(Rect, Target)>,
    /// The drive's use as its words tell it (what is used, counted to what it is) and as its meter shows it (what is
    /// used but for the Recycle Bin, what is gathered at its end, the Recycle Bin's after it), for which drive.
    used_told: Tween,
    meter: [Tween; 3],
    meter_of: String,
    /// The time this frame is drawn at; each spot's look under the pointer (or pressed, or shown) as it fades to it,
    /// and whether any fades still.
    now: Instant,
    fades: Vec<(Target, Look, crate::ui::motion::Transition, bool)>,
    fading: bool,
    /// What is over the page as it comes and goes: the tag of the block under the pointer (its place in the layout,
    /// where the pointer is), the tools on it, a card, what is dragged.
    tag_shown: Option<Coming<(usize, (f32, f32))>>,
    drive_tag: Option<Coming<usize>>,
    tools_shown: Option<Coming<paint::BlockTools>>,
    plate_shown: Option<Coming<Plate>>,
    ghost: Option<Coming<Ghost>>,
    said_shown: Option<Coming<Said>>,
    /// What the foot shows (told by a sum of it), and since when: it comes up anew as that changes. And whether the
    /// menu of what is gathered and not shown is to open again once the foot is drawn anew (one taken out of it).
    foot_seen: (u64, Instant),
    reopen_gathered: bool,
    /// Where the map was last drawn (DIPs in the window), and the foot.
    map_at: Rect,
    foot_at: Rect,
    /// This PC's OneDrive folders: what is in them may be left in the cloud alone.
    clouds: Vec<PathBuf>,
    /// The paired PC whose drives are shown (its fingerprint; none: this PC's), whether it told them yet, which is its
    /// system's, why it did not answer what was asked last, and the drive shown last of each PC shown since the window
    /// opened. When it was last looked at whether it may still be shown.
    pc: Option<String>,
    pc_told: bool,
    pc_system: Option<String>,
    unread: Option<crate::pcs::disk::Unread>,
    pc_roots: Vec<(String, String)>,
    pcs_at: Instant,
    /// The fetch started last from the organizer: its number, its name, and since when its end is told (none: going).
    fetching: Option<(u64, String, Option<Instant>)>,
}

impl Drop for Organizer {
    /// Its window closed: what waits to go goes now.
    fn drop(&mut self) {
        self.commit_now();
    }
}

/// The date a file time (100 ns since 1601) falls on by this PC's clock: its year, month and day.
fn local_date(written: i64) -> (u16, u16, u16) {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let file = FILETIME { dwLowDateTime: written as u32, dwHighDateTime: (written >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let read = unsafe { FileTimeToSystemTime(&file, &mut utc).ok().and_then(|_| SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()) };
    match read {
        Some(()) => (local.wYear, local.wMonth, local.wDay),
        None => (utc.wYear, utc.wMonth, utc.wDay),
    }
}

impl Organizer {
    /// The organizer, drawn in the window `hwnd` (told there what its threads read and did: `SHOWN`, `ACTED`), light or
    /// `dark`, in `lang`. Nothing shown till it is turned to a drive (see `turn`).
    pub fn new(hwnd: HWND, dark: bool, lang: Lang) -> Organizer {
        Organizer {
            hwnd,
            lang,
            palette: Palette::new(dark),
            next_frame: Instant::now(),
            paced: Default::default(),
            drives_at: Instant::now(),
            worker: Worker::start(hwnd, SHOWN),
            serial: 0,
            drives: crate::disk::act::drives(),
            root: String::new(),
            focus: PathBuf::new(),
            after: Vec::new(),
            shown: None,
            listing: false,
            asked: None,
            read_above: Vec::new(),
            drive_read: Vec::new(),
            ahead: None,
            reading: 0.0,
            laid: Vec::new(),
            laid_size: (0.0, 0.0),
            anim: None,
            change: None,
            dims: HashMap::new(),
            hots: HashMap::new(),
            hover: None,
            chosen: None,
            filter: Filter::default(),
            light: None,
            peek: None,
            tab: Tab::Largest,
            tab_mark: None,
            drive_mark: None,
            scroll: 0.0,
            scroll_to: 0.0,
            gathered: Vec::new(),
            pending: None,
            going: Vec::new(),
            went: None,
            said: None,
            plate: None,
            menu: None,
            menu_up: false,
            focus_on: Default::default(),
            focus_before: None,
            row_on: None,
            block_on: None,
            menu_acts: Vec::new(),
            keyboard: false,
            pointer_was: None,
            press: None,
            clicked: None,
            drag: None,
            pointer: None,
            targets: Vec::new(),
            used_told: Tween::new(0.0, LARGE, ENTER),
            meter: [Tween::new(0.0, LARGE, MOVE); 3],
            meter_of: String::new(),
            now: Instant::now(),
            fades: Vec::new(),
            fading: false,
            tag_shown: None,
            drive_tag: None,
            tools_shown: None,
            plate_shown: None,
            ghost: None,
            said_shown: None,
            foot_seen: (0, Instant::now()),
            reopen_gathered: false,
            map_at: Rect::default(),
            foot_at: Rect::default(),
            clouds: crate::disk::Places::of_this_pc().onedrive,
            pc: None,
            pc_told: false,
            pc_system: None,
            unread: None,
            pc_roots: Vec::new(),
            pcs_at: Instant::now(),
            fetching: None,
        }
    }

    /// Light or `dark`, in `lang`, as its window is now.
    pub fn restyle(&mut self, dark: bool, lang: Lang) {
        if self.palette.dark != dark {
            self.palette = Palette::new(dark);
        }
        self.lang = lang;
        self.next_frame = Instant::now();
    }

    /// When it is to be drawn next: at once while something moves or the pointer did, else as a timer is due.
    pub fn next_frame(&self) -> Instant {
        self.next_frame
    }

    /// Turned to what `asked` says: a PC's drive (its root, a folder on it), as it is now; with nothing asked, to the
    /// drive shown last of the PC shown (as it was left, if it is shown still).
    pub fn turn(&mut self, asked: &Asked) {
        let as_left = asked.root.is_none() && asked.folder.is_none();
        if !as_left && asked.pc != self.pc {
            self.to_pc(asked.pc.clone());
        }
        let (last, system) = match &self.pc {
            None => {
                // (The drives come from search's: found now, the machine settled or not.)
                crate::search::asked();
                self.drives = crate::disk::act::drives();
                let system = std::env::var("SystemDrive").map(|drive| format!("{}\\", drive.to_ascii_uppercase())).unwrap_or_else(|_| "C:\\".into());
                (crate::app().settings.lock().unwrap().disk_drive.clone(), system)
            }
            Some(pc) => (self.pc_roots.iter().find(|(of, _)| of == pc).map(|(_, root)| root.clone()), self.pc_system.clone().unwrap_or_default()),
        };
        // (A paired PC's drives not told yet: the drive asked is asked of it as it is, its answer telling them.)
        let untold = self.pc.is_some() && !self.pc_told;
        let root = asked
            .root
            .clone()
            .or((!self.root.is_empty()).then(|| self.root.clone()))
            .or(last)
            .filter(|root| untold || self.drives.iter().any(|drive| drive.root.eq_ignore_ascii_case(root)))
            .or_else(|| self.drives.iter().find(|drive| drive.root.eq_ignore_ascii_case(&system)).map(|drive| drive.root.clone()))
            .or_else(|| self.drives.first().map(|drive| drive.root.clone()));
        let Some(root) = root else {
            self.root.clear();
            if untold {
                self.ask_drives();
            }
            self.next_frame = Instant::now();
            return;
        };
        if !root.eq_ignore_ascii_case(&self.root) {
            self.to_drive(&root);
        }
        match (asked.folder.clone(), &asked.root) {
            (Some(folder), _) => self.go_to(folder),
            // (Turned to with no drive asked: as it was left, what it showed read anew.)
            (None, None) if self.shown.is_some() => self.ask(),
            (None, _) => self.go_to(PathBuf::from(&root)),
        }
    }

    /// The drive at `root` shown, from its root: what was gathered on the one before goes (what waits to go, now).
    fn to_drive(&mut self, root: &str) {
        self.commit_now();
        self.focus_elsewhere();
        self.gathered.clear();
        self.went = None;
        self.root = root.to_string();
        self.focus = PathBuf::from(root);
        self.after.clear();
        self.chosen = None;
        self.light = None;
        self.peek = None;
        self.plate = None;
        self.menu = None;
        self.change = Some(Change::Fade);
        self.listing = false;
        self.scroll = 0.0;
        self.scroll_to = 0.0;
        let root = root.to_string();
        match self.pc.clone() {
            None => crate::app().change(|settings| settings.disk_drive = Some(root)),
            Some(pc) => {
                self.pc_roots.retain(|(of, _)| *of != pc);
                self.pc_roots.push((pc, root));
            }
        }
        // Read before as it is asked now: shown from that at once (fading in as the drive before fades out), the
        // reading anew shown as it comes.
        let asking = self.asking(0);
        let read = self.drive_read.iter().find(|(asked, _)| same_but_area(asked, &asking)).map(|(_, shown)| shown.clone());
        if let Some(read) = read {
            self.shown = Some(read);
            let change = self.change.take();
            self.relay(change);
        }
        self.ask();
    }

    /// The drives of the PC `pc` shown from now (none: this PC's), as they were left of it (else its system's): what
    /// was gathered goes (what waits to go, now), and nothing of the PC shown before is shown.
    fn to_pc(&mut self, pc: Option<String>) {
        self.commit_now();
        self.gathered.clear();
        self.went = None;
        self.pc = pc;
        self.pc_told = false;
        self.pc_system = None;
        self.unread = None;
        self.drives = if self.pc.is_none() { crate::disk::act::drives() } else { Vec::new() };
        self.root.clear();
        self.focus = PathBuf::new();
        self.after.clear();
        self.shown = None;
        self.laid.clear();
        self.anim = None;
        self.hover = None;
        self.read_above.clear();
        self.chosen = None;
        self.light = None;
        self.peek = None;
        self.plate = None;
        self.menu = None;
        self.listing = false;
        self.change = Some(Change::Fade);
        self.focus_elsewhere();
        // (What was asked of the PC before: not taken as it comes.)
        self.serial += 1;
        self.next_frame = Instant::now();
    }

    /// The PC picked in the picker shown (none: this PC), as it was left.
    fn pick_pc(&mut self, pc: Option<String>) {
        if pc == self.pc {
            return;
        }
        self.to_pc(pc);
        self.turn(&Asked::default());
    }

    /// The paired PC shown asked for its drives alone (none of them shown yet).
    fn ask_drives(&mut self) {
        self.serial += 1;
        self.worker.ask(Ask { pc: self.pc.clone(), root: String::new(), focus: PathBuf::new(), after: Vec::new(), filter: self.filter, light: None, area: 0.0, serial: self.serial });
        self.next_frame = Instant::now();
    }

    /// Whether a paired PC's drives are shown: nothing here changes them.
    pub(super) fn viewing(&self) -> bool {
        self.pc.is_some()
    }

    /// The name of the paired PC shown (its fingerprint where it is no longer paired).
    pub(super) fn pc_name(&self) -> String {
        let Some(pc) = &self.pc else { return String::new() };
        crate::pcs::listed().iter().find(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)).map_or_else(|| pc.clone(), |paired| paired.alias.clone())
    }

    /// The PC's drives as they are now: this PC's looked for again (a paired PC's are told with its answers).
    fn drives_now(&mut self) {
        if self.pc.is_none() {
            self.drives = crate::disk::act::drives();
        }
    }

    /// Shown as if search had found `drives`, the one at `root` turned to (nothing read of it yet), its files being
    /// found where `listing`: for a test's pictures.
    #[cfg(all(test, feature = "studio"))]
    pub fn pretend(&mut self, drives: Vec<crate::disk::act::Drive>, root: &str, listing: bool) {
        self.serial += 1;
        self.drives = drives;
        self.root = root.to_string();
        self.focus = PathBuf::from(root);
        self.after.clear();
        self.shown = None;
        self.laid.clear();
        self.listing = listing;
        self.reading = 1.0;
        self.next_frame = Instant::now();
    }

    /// How far the drive shown is read (none where there is none).
    fn drive_read_as(&self) -> Option<crate::disk::act::Read> {
        self.drives.iter().find(|drive| drive.root.eq_ignore_ascii_case(&self.root)).map(|drive| drive.read)
    }

    /// The drive shown, one on no disk of this PC's, read from now on as its user asked (see
    /// `search::read_drive_asked`).
    fn read_drive(&mut self) {
        crate::search::read_drive_asked(&self.root);
        self.drives_now();
        self.ask();
    }

    /// The drive shown read no more, as its user asked (see `search::stop_reading`): what was gathered on it goes (what
    /// waits to go, now), and what was read of it is let go of.
    fn stop_reading(&mut self) {
        self.commit_now();
        self.gathered.clear();
        self.went = None;
        crate::search::stop_reading(&self.root);
        let root = self.root.clone();
        self.drive_read.retain(|(read, _)| !read.root.eq_ignore_ascii_case(&root));
        // (A reading of it ahead, under way: not taken as it comes.)
        if let Some(ahead) = self.ahead.as_mut() {
            ahead.retain(|ask| !ask.root.eq_ignore_ascii_case(&root));
        }
        self.read_above.clear();
        self.shown = None;
        self.laid.clear();
        self.anim = None;
        self.hover = None;
        self.focus = PathBuf::from(&root);
        self.after.clear();
        self.chosen = None;
        self.light = None;
        self.peek = None;
        self.plate = None;
        self.menu = None;
        self.drives_now();
        self.ask();
    }

    /// The drive shown gone (taken out): what was read of it let go of, and another shown, or the drives looked for
    /// till one comes.
    fn drive_gone(&mut self) {
        let gone = std::mem::take(&mut self.root);
        self.drive_read.retain(|(read, _)| !read.root.eq_ignore_ascii_case(&gone));
        self.read_above.clear();
        self.shown = None;
        self.laid.clear();
        self.next_frame = Instant::now();
        if !self.drives.is_empty() {
            self.turn(&Asked::default());
        }
    }

    /// Whether what is shown is of another drive than the one turned to (its reading awaited).
    fn waiting(&self) -> bool {
        self.shown.as_ref().is_none_or(|shown| !shown.root.eq_ignore_ascii_case(&self.root))
    }

    /// The folder at `path` shown (as soon as it is read).
    fn go_to(&mut self, path: PathBuf) {
        self.go_within(path, Vec::new());
    }

    /// The folder at `path` shown: all it holds, or what is past the last of `after` in its order (see `Ask`).
    fn go_within(&mut self, path: PathBuf, after: Vec<Rank>) {
        self.plate = None;
        self.menu = None;
        if path == self.focus && after == self.after && self.shown.as_ref().is_some_and(|shown| shown.focus == path && shown.after == after) {
            return;
        }
        // In or out: from the block it is drawn as, or into the one the folder shown was.
        if self.change.is_none() {
            let map = Rect { x: 0.0, y: 0.0, w: self.laid_size.0, h: self.laid_size.1 };
            let drawn = |target: &Path| self.drawn_rect(target);
            self.change = Some(if path.starts_with(&self.focus) && path != self.focus {
                drawn(&path).map_or(Change::Fade, Change::In)
            } else if (path == self.focus && self.after.starts_with(&after)) || (path != self.focus && self.focus.starts_with(&path)) {
                Change::Out(Rect { w: map.w.max(1.0), h: map.h.max(1.0), ..map })
            } else {
                Change::Fade
            });
        }
        self.focus = path;
        self.after = after;
        self.scroll = 0.0;
        self.scroll_to = 0.0;
        // A folder above, read before as it is asked now: shown from that at once (moving as it was to), the reading
        // anew shown as it comes.
        let read = self.read_above.iter().find(|(asked, _)| *asked == self.asking(0)).map(|(_, shown)| shown.clone());
        if let Some(read) = read {
            self.shown = Some(read);
            let change = self.change.take();
            self.relay(change);
        }
        self.ask();
    }

    /// A step back: out of what is too small to draw taken last, else the folder above the one shown.
    pub fn up_a_folder(&mut self) {
        if let Some((_, before)) = self.after.split_last() {
            self.go_within(self.focus.clone(), before.to_vec());
        } else if let Some(parent) = self.focus.parent().filter(|_| !self.at_root()) {
            self.go_to(parent.to_path_buf());
        }
    }

    fn at_root(&self) -> bool {
        self.focus.as_os_str().len() <= self.root.len() && self.after.is_empty()
    }

    /// Esc: a menu or a card closed, else the folder above shown; at the drive's root, whether the window is to close.
    pub fn escape(&mut self) -> bool {
        self.next_frame = Instant::now();
        if self.menu.take().is_some() || self.plate.take().is_some() {
            return false;
        }
        if self.at_root() {
            return true;
        }
        self.up_a_folder();
        false
    }

    /// The reading asked for what is to be shown now (none of a drive not read: see `act::Read::Not`, what was asked
    /// before let go of).
    fn ask(&mut self) {
        if self.root.is_empty() {
            return;
        }
        if self.drive_read_as() == Some(crate::disk::act::Read::Not) {
            self.serial += 1;
            self.listing = false;
            self.next_frame = Instant::now();
            return;
        }
        self.serial += 1;
        let ask = self.asking(self.serial);
        self.asked = Some(Ask { serial: 0, ..ask.clone() });
        self.worker.ask(ask);
        self.next_frame = Instant::now();
    }

    /// What is to be asked now, as `serial`.
    pub(super) fn asking(&self, serial: u64) -> Ask {
        // (As large as the map can be: the tree is copied out as far down as that could draw.)
        let (width, height) = self.client();
        let card = paint::geo(width, height).card;
        let area = ((card.w - 24.0) * (card.h - 60.0)).max(10_000.0);
        Ask { pc: self.pc.clone(), root: self.root.clone(), focus: self.focus.clone(), after: self.after.clone(), filter: self.filter, light: self.light.clone(), area, serial }
    }

    /// Its window's size (DIPs).
    fn client(&self) -> (f32, f32) {
        let mut rect = RECT::default();
        let scale = unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
            GetDpiForWindow(self.hwnd)
        } as f32
            / 96.0;
        let scale = if scale > 0.0 { scale } else { 1.0 };
        ((rect.right - rect.left) as f32 / scale, (rect.bottom - rect.top) as f32 / scale)
    }

    /// What the reading thread read, taken in: the map laid out anew from it, moving from the last.
    pub fn take_shown(&mut self) {
        for told in self.worker.take() {
            self.take_told(told);
        }
        self.next_frame = Instant::now();
    }

    fn take_told(&mut self, told: Told) {
        match told {
            Told::Ahead(shown) => {
                // (A drive not read, as it was read no more meanwhile: what was read of it not kept.)
                if self.drives.iter().any(|drive| drive.root.eq_ignore_ascii_case(&shown.root) && drive.read == crate::disk::act::Read::Not) {
                    return;
                }
                let Some(asked) = self.ahead.as_ref().and_then(|ahead| ahead.iter().find(|ask| ask.root.eq_ignore_ascii_case(&shown.root))).cloned() else { return };
                // (Read since as it is shown: that is kept.)
                if !self.drive_read.iter().any(|(read, _)| read.root.eq_ignore_ascii_case(&asked.root)) {
                    self.drive_read.push((asked, Rc::new(*shown)));
                }
            }
            // (Of what was asked before: what is asked now comes after.)
            Told::Listing(serial) | Told::Nowhere(serial) if serial != self.serial => {}
            Told::Listing(_) => {
                self.listing = true;
            }
            Told::Nowhere(_) => {
                self.listing = false;
                self.drives_now();
                if !self.drives.iter().any(|drive| drive.root.eq_ignore_ascii_case(&self.root)) {
                    self.drive_gone();
                }
            }
            // A paired PC's drives, told with its answer: the one shown turned to as they come, or another as it is gone.
            Told::Drives { serial, pc, drives, system } => {
                if serial != self.serial || self.pc.as_deref() != Some(pc.as_str()) {
                    return;
                }
                self.unread = None;
                self.pc_told = true;
                self.pc_system = system;
                self.drives = drives;
                if self.root.is_empty() {
                    if !self.drives.is_empty() {
                        self.turn(&Asked::default());
                    }
                } else if !self.drives.iter().any(|drive| drive.root.eq_ignore_ascii_case(&self.root)) {
                    self.drive_gone();
                }
            }
            Told::Unread { serial, pc, why } => {
                if serial == self.serial && self.pc.as_deref() == Some(pc.as_str()) {
                    self.unread = Some(why);
                    self.listing = false;
                }
            }
            Told::Shown(shown) => {
                self.listing = false;
                // (A reading of what was asked before, read anew as it changed or not: what is asked now comes after.)
                if shown.serial != self.serial {
                    return;
                }
                self.unread = None;
                let replaced = self.shown.as_ref().is_some_and(|before| before.replaced != shown.replaced || before.root != shown.root);
                let change = match self.change.take() {
                    Some(change) => change,
                    None => Change::Fold,
                };
                let change = if replaced && !matches!(change, Change::Fade) { Change::Fold } else { change };
                if (shown.focus != self.focus || shown.after != self.after) && shown.serial == self.serial {
                    self.focus = shown.focus.clone();
                    self.after = shown.after.clone();
                }
                // (What went is no longer gathered: as the drive's index tells, not asked of the drive on this thread.)
                self.gathered.retain(|gathered| crate::search::there(&gathered.path) != Some(false));
                if let Some(drive) = self.drives.iter_mut().find(|drive| drive.root.eq_ignore_ascii_case(&shown.root)) {
                    drive.total = shown.total;
                    drive.free = shown.free;
                }
                let shown = Rc::new(*shown);
                // Kept as read for what was asked, with what was read of the folders above it asked as it was.
                if let Some(asked) = self.asked.clone().filter(|_| shown.serial == self.serial) {
                    self.read_above.retain(|(above, _)| is_above(above, &asked));
                    self.read_above.push((asked, shown.clone()));
                }
                // A drive's root kept as read last; the other drives read ahead, once the first reading has come.
                if shown.focus.as_os_str().len() <= shown.root.len() {
                    if let Some(asked) = self.asked.clone().filter(|asked| asked.root.eq_ignore_ascii_case(&shown.root) && asked.focus == shown.focus && asked.after.is_empty()) {
                        self.drive_read.retain(|(read, _)| !read.root.eq_ignore_ascii_case(&shown.root));
                        self.drive_read.push((asked, shown.clone()));
                    }
                }
                // (A paired PC's drives are not read ahead: each is asked of it as it is turned to.)
                if self.ahead.is_none() && self.pc.is_none() {
                    let asking = self.asking(0);
                    let ahead: Vec<Ask> = self
                        .drives
                        .iter()
                        .filter(|drive| !drive.root.eq_ignore_ascii_case(&shown.root) && drive.read != crate::disk::act::Read::Not)
                        .map(|drive| Ask { pc: None, root: drive.root.clone(), focus: PathBuf::from(&drive.root), after: Vec::new(), light: None, ..asking.clone() })
                        .collect();
                    self.worker.read_ahead(ahead.clone());
                    self.ahead = Some(ahead);
                }
                self.shown = Some(shown);
                self.relay(Some(change));
            }
        }
    }

    /// The map laid out anew for the reading shown, at the map's size, moving from the last as `change` says (none:
    /// at once).
    fn relay(&mut self, change: Option<Change>) {
        self.lay(change);
        self.refocus();
    }

    /// As `relay`, the focus left as it is.
    fn lay(&mut self, change: Option<Change>) {
        // (A press on a block, a row or a tool of one, by its place: laid out anew, another may be there. Let go of.)
        let by_place = match &self.press {
            Some(Press { on: Pressed::Block(_) | Pressed::Row(_), .. }) => true,
            Some(Press { on: Pressed::Spot(target), .. }) => matches!(target, Target::AddTool(_) | Target::ReleaseTool(_) | Target::Row(_) | Target::RowAdd(_) | Target::RowRelease(_)),
            _ => false,
        };
        if by_place {
            self.press = None;
        }
        let Some(shown) = self.shown.clone() else { return };
        let (width, height) = self.laid_size;
        if width < 1.0 || height < 1.0 {
            return;
        }
        let blocks = crate::disk::map::lay_out(&shown.tree, width, height);
        let next: Vec<Placed> = blocks.into_iter().map(|block| Placed { key: key_of(&shown, &block.item), block, shown: shown.clone() }).collect();
        // Laid out as it was (the drive changed, not what the map shows of it): nothing starts moving, what moves keeps
        // on as it was, the tools and the tag kept.
        let same = next.len() == self.laid.len() && next.iter().zip(&self.laid).all(|(next, was)| next.key == was.key && same_rect(next.block.at, was.block.at));
        if same {
            self.laid = next;
            return;
        }
        // Going out: into where the folder shown before is drawn now, else the drive changed under it.
        let change = match change {
            Some(Change::Out(_)) => {
                let before = self.laid.first().map(|placed| Key::Place(placed.shown.tree.nodes[0].place));
                Some(before.and_then(|key| drawn_as(&next, key)).map_or(Change::Fold, Change::Out))
            }
            change => change,
        };
        match change {
            Some(change) if !self.laid.is_empty() && !crate::ui::motion::reduced() => {
                let now = self.now_rects(Instant::now());
                self.anim = Some(moving(now, &next, change, width, height));
            }
            _ => self.anim = None,
        }
        self.laid = next;
        // (The keyboard's block gone is let go of: another made by its name later is not it.)
        if self.block_selected().is_none() {
            self.block_on = None;
        }
        // The block under the pointer, as laid out now (its tag and tools gone: they come again once the map is still).
        self.hover = self.pointer.and_then(|(x, y)| self.block_at(x, y));
        self.tag_shown = None;
        self.tools_shown = None;
    }

    /// The block of the map at (`x`, `y`) in the window, the deepest there: its place in the layout.
    fn block_at(&self, x: f32, y: f32) -> Option<usize> {
        // (None while the map moves from one layout to the next: what is pressed is what is seen, where it is.)
        if !self.map_at.contains(x, y) || self.anim.is_some() {
            return None;
        }
        let (x, y) = (x - self.map_at.x, y - self.map_at.y);
        let mut found: Option<usize> = None;
        for (at, placed) in self.laid.iter().enumerate() {
            if placed.block.at.contains(x, y) && found.is_none_or(|found| self.laid[found].block.level < placed.block.level) {
                found = Some(at);
            }
        }
        found
    }

    /// The blocks as they are seen now (moving, as far as they have).
    fn now_rects(&self, now: Instant) -> Vec<Seen> {
        match &self.anim {
            Some(anim) => {
                let t = anim_t(anim, now);
                anim.moving
                    .iter()
                    .map(|moving| Seen {
                        placed: moving.placed.clone(),
                        at: lerp_rect(moving.from, moving.to, t),
                        alpha: moving.from_alpha + (moving.to_alpha - moving.from_alpha) * t,
                        ground: moving.from_ground + (moving.to_ground - moving.from_ground) * t,
                        was: moving.was.clone(),
                    })
                    .collect()
            }
            None => self.laid.iter().map(|placed| Seen { placed: placed.clone(), at: placed.block.at, alpha: 1.0, ground: if placed.block.group { 1.0 } else { 0.0 }, was: None }).collect(),
        }
    }

    /// Where the file at `path` itself is drawn on the map now: its block, or the piece of a block it is (told so).
    fn exact_rect(&self, path: &Path) -> Option<(Rect, bool)> {
        for placed in &self.laid {
            let shown = &placed.shown;
            let is = |item: &Item| matches!(item, Item::Node(node) if matches!(shown.tree.nodes[*node].what, What::File { .. }) && shown.paths[*node] == path);
            if is(&placed.block.item) {
                return Some((placed.block.at, false));
            }
            let at = placed.block.at;
            if let Some(piece) = placed.block.pieces.iter().find(|piece| is(&piece.item)) {
                return Some((Rect { x: at.x + piece.at.x * at.w, y: at.y + piece.at.y * at.h, w: piece.at.w * at.w, h: piece.at.h * at.h }, true));
            }
        }
        None
    }

    /// Where the file or folder at `path` is drawn on the map now: its block, or the piece of a block it is, or the
    /// block it is in.
    fn drawn_rect(&self, path: &Path) -> Option<Rect> {
        let mut found: Option<(usize, Rect)> = None;
        for placed in &self.laid {
            let shown = &placed.shown;
            let mut look = |item: &Item, at: Rect| {
                let node = match item {
                    Item::Node(node) => *node,
                    Item::Many { folder, .. } => *folder,
                };
                let of = &shown.paths[node];
                if path.starts_with(of) {
                    let depth = of.components().count() + usize::from(matches!(item, Item::Node(_)));
                    if found.is_none_or(|(deepest, _)| depth > deepest) {
                        found = Some((depth, at));
                    }
                }
            };
            look(&placed.block.item, placed.block.at);
            for piece in &placed.block.pieces {
                let at = placed.block.at;
                look(&piece.item, Rect { x: at.x + piece.at.x * at.w, y: at.y + piece.at.y * at.h, w: piece.at.w * at.w, h: piece.at.h * at.h });
            }
        }
        found.map(|(_, at)| at).filter(|at| at.w > 0.0 && at.h > 0.0)
    }

    /// Timers: what waits to go, going once its time to be undone is past; what was said, and that it went, unsaid.
    pub fn timers(&mut self, now: Instant) {
        if self.pending.as_ref().is_some_and(|pending| now >= pending.since + UNDO_FOR) {
            self.commit_now();
        }
        if self.said.as_ref().is_some_and(|said| now >= said.since + SAID_FOR) {
            self.said = None;
            self.next_frame = now;
        }
        if self.went.as_ref().is_some_and(|went| now >= went.until) {
            self.went = None;
            self.next_frame = now;
        }
        // The paired PC shown removed, or no longer letting this PC view it: this PC shown. Paired again after Glance
        // was installed anew on it: shown as it is paired now (see `pcs::now_of`).
        if self.pc.is_some() && now >= self.pcs_at + DRIVES_EVERY {
            self.pcs_at = now;
            if !viewable().iter().any(|(pc, _)| Some(pc) == self.pc.as_ref()) {
                let now_of = self.pc.as_deref().and_then(crate::pcs::now_of).filter(|now| viewable().iter().any(|(pc, _)| pc == now));
                self.pick_pc(now_of);
            }
        }
        // The fetch told in the foot, as it goes (its end told a while).
        if let Some((job, _, ended)) = self.fetching.clone() {
            match crate::pcs::seek::all().into_iter().find(|fetch| fetch.job == job).map(|fetch| fetch.state) {
                Some(crate::pcs::seek::State::Came { .. } | crate::pcs::seek::State::Failed(_)) | None => match ended {
                    None => {
                        if let Some(fetching) = self.fetching.as_mut() {
                            fetching.2 = Some(now);
                        }
                        self.next_frame = now;
                    }
                    Some(since) if now >= since + FETCH_TOLD_FOR => {
                        self.fetching = None;
                        crate::pcs::seek::forget(job, crate::pcs::seek::By::DiskOrganizer);
                        self.next_frame = now;
                    }
                    Some(since) => self.next_frame = self.next_frame.min(since + FETCH_TOLD_FOR),
                },
                // (Going: how far it is, told as it comes.)
                Some(_) => self.next_frame = self.next_frame.min(now + Duration::from_millis(250)),
            }
        }
        // The drive shown being read, or not read: looked at again now and then, how far it is read told as it goes
        // (asked to be read meanwhile, its reading asked). (A paired PC's: told with its answers.)
        if self.pc.is_none() && !self.root.is_empty() && self.drive_read_as().is_some_and(|read| read != crate::disk::act::Read::Whole) {
            if now >= self.drives_at + DRIVES_EVERY {
                self.drives_at = now;
                let was = self.drive_read_as();
                let drives = crate::disk::act::drives();
                if drives != self.drives {
                    self.drives = drives;
                    self.next_frame = now;
                    match self.drive_read_as() {
                        // (Gone, its letter taken away: another shown, as one taken out is.)
                        None => self.drive_gone(),
                        Some(read) if was == Some(crate::disk::act::Read::Not) && read != crate::disk::act::Read::Not => self.ask(),
                        Some(_) => {}
                    }
                }
            }
            self.next_frame = self.next_frame.min(self.drives_at + DRIVES_EVERY);
        }
        // No drive shown: looked for again, and turned to the first come. (A paired PC's: told with its answers.)
        if self.pc.is_none() && self.root.is_empty() && now >= self.drives_at + DRIVES_EVERY {
            self.drives_at = now;
            self.drives = crate::disk::act::drives();
            if !self.drives.is_empty() {
                self.turn(&Asked::default());
            }
            self.next_frame = now;
        }
    }

    /// When what waits to go is to go, where anything does.
    pub fn going_at(&self) -> Option<Instant> {
        self.pending.as_ref().map(|pending| pending.since + UNDO_FOR)
    }

    fn say(&mut self, words: String, icon: crate::ui::icons::Icon) {
        self.said = Some(Said { words, icon, since: Instant::now() });
        self.next_frame = Instant::now();
    }

    /// What was gathered set to go, undoable for a while.
    fn start_commit(&mut self) {
        if self.gathered.is_empty() {
            return;
        }
        let items = std::mem::take(&mut self.gathered);
        self.pending = Some(Pending { items, since: Instant::now() });
        self.went = None;
        self.next_frame = Instant::now();
    }

    fn undo(&mut self) {
        // (What was gathered meanwhile kept with it, after it.)
        if let Some(pending) = self.pending.take() {
            let meanwhile = std::mem::take(&mut self.gathered);
            for item in pending.items.into_iter().chain(meanwhile) {
                self.put_gathered(item);
            }
        }
        self.next_frame = Instant::now();
    }

    /// `item` gathered: none where it is, or is in, one gathered already, and what is in it, gathered, in it now.
    fn put_gathered(&mut self, item: Gathered) {
        if self.gathered.iter().any(|gathered| item.path.starts_with(&gathered.path)) {
            return;
        }
        if item.folder {
            self.gathered.retain(|gathered| !gathered.path.starts_with(&item.path));
        }
        self.gathered.push(item);
    }

    /// What waits to go moved to the Recycle Bin now, on a thread of the shell's.
    fn commit_now(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        self.going.extend(pending.items.iter().cloned());
        let (hwnd, root) = (self.hwnd, self.root.clone());
        act(hwnd, move || {
            let (went, kept): (Vec<Gathered>, Vec<Gathered>) = pending.items.into_iter().partition(|item| crate::disk::act::recycle(&item.path));
            Acted::Recycled { root, went, kept }
        });
        self.next_frame = Instant::now();
    }

    /// What a shell thread did, taken in.
    fn acted(&mut self, acted: Acted) {
        let lang = self.lang;
        match acted {
            Acted::Recycled { root, went, kept } => {
                self.going.retain(|item| !went.contains(item) && !kept.contains(item));
                // (Of the drive shown, what went is told with its bin's emptying, and what did not is gathered again;
                // of one left meanwhile, what did not go is only told.)
                let here = root.eq_ignore_ascii_case(&self.root);
                if !went.is_empty() && here {
                    self.went = Some(Went { count: went.len(), bytes: went.iter().map(|item| item.bytes).sum(), until: Instant::now() + WENT_FOR });
                }
                if !kept.is_empty() {
                    let count = kept.len();
                    if here {
                        for item in kept {
                            self.put_gathered(item);
                        }
                    }
                    self.say(format!("{} {}", count_text(count as u64), lang.pick("项未能移至回收站，可能没有权限或正在使用", "items couldn't be moved to the Recycle Bin (no permission, or in use)")), crate::ui::icons::Icon::Info);
                }
                // (What is shown at once as it is now: the drive's change comes in a moment.)
                if self.chosen.as_ref().is_some_and(|chosen| went.iter().any(|item| chosen.starts_with(&item.path))) {
                    self.chosen = None;
                }
            }
            Acted::Released { bytes, marked } => {
                if marked {
                    self.say(format!("{} {}{}", lang.pick("将释放", "Frees"), size_text(bytes, lang), lang.pick("，文件只保留在 OneDrive 中", ", keeping the files in OneDrive only")), crate::ui::icons::Icon::Cloud);
                } else {
                    self.say(lang.pick("未能释放空间", "Couldn't free space").into(), crate::ui::icons::Icon::Info);
                }
            }
            Acted::Emptied { bytes, done } => {
                if done {
                    self.went = None;
                    self.say(format!("{}{}", lang.pick("已清空回收站，释放 ", "Recycle Bin emptied, freed "), size_text(bytes, lang)), crate::ui::icons::Icon::CircleCheck);
                } else {
                    self.say(lang.pick("未能清空回收站", "Couldn't empty the Recycle Bin").into(), crate::ui::icons::Icon::Info);
                }
            }
        }
        self.drives_now();
        self.next_frame = Instant::now();
    }

    /// Drawn on `frame` (the window's, from its corner, the settings' pages' list left of it) as it is now: whether
    /// anything moves still. When it is to be drawn next is kept (see `next_frame`).
    pub fn draw(&mut self, frame: &Frame, now: Instant) -> bool {
        let dt = self.paced.step(now);
        let moving = self.paint(frame, now, dt);
        self.paced.moved(moving);
        // Moving: the next frame at once (the screen's next); else when a timer is due, or a while.
        // (No drive shown: this PC's looked for again. A paired PC's are told with its answers.)
        let looking = (self.pc.is_none() && self.root.is_empty()).then(|| self.drives_at + DRIVES_EVERY);
        // (A paired PC shown: whether it may still be looked at now and then. A fetch told: as it goes.)
        let pcs = self.pc.as_ref().map(|_| self.pcs_at + DRIVES_EVERY);
        let fetch = self.fetching.as_ref().map(|(_, _, ended)| ended.map_or(now + Duration::from_millis(250), |since| since + FETCH_TOLD_FOR));
        let due = [self.pending.as_ref().map(|pending| pending.since + UNDO_FOR), self.said.as_ref().map(|said| said.since + SAID_FOR), self.went.as_ref().map(|went| went.until), looking, pcs, fetch].into_iter().flatten().min();
        self.next_frame = if moving || self.pending.is_some() { now } else { due.unwrap_or(now + Duration::from_secs(3600)).max(now + Duration::from_millis(8)) };
        moving
    }

    /// What shell threads did, taken in, as its window is told (`ACTED`).
    pub fn took_acts(&mut self) {
        let acts = std::mem::take(&mut *ACTS.lock().unwrap());
        for acted in acts {
            self.acted(acted);
        }
    }

    /// What was pressed or dragged let go of where it is: the pointer taken by another window.
    pub fn pointer_lost(&mut self) {
        self.press = None;
        self.drag = None;
        self.next_frame = Instant::now();
    }
}

/// `act` run on a shell thread, the window told what it did.
fn act(hwnd: HWND, act: impl FnOnce() -> Acted + Send + 'static) {
    let window = hwnd.0 as isize;
    crate::disk::act::by_the_shell(move || {
        let acted = act();
        ACTS.lock().unwrap().push(acted);
        let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), ACTED, WPARAM(0), LPARAM(0)) };
    });
}

/// How a block's item is known from one layout to the next.
fn key_of(shown: &Shown, item: &Item) -> Key {
    match item {
        Item::Node(node) if shown.tree.nodes[*node].what == What::Unlisted => Key::Unlisted,
        Item::Node(node) => Key::Place(shown.tree.nodes[*node].place),
        Item::Many { folder, .. } => Key::Many(shown.tree.nodes[*folder].place),
    }
}

/// How a piece (its item `piece`) of a block (its item `block`) of `shown` is known (see `Key`).
fn piece_key(shown: &Shown, block: &Item, piece: &Item) -> Key {
    match key_of(shown, piece) {
        Key::Many(place) if key_of(shown, block) == Key::Many(place) => Key::ManyWithin(place),
        key => key,
    }
}

/// Where the block or piece known as `key` is in `blocks`.
fn drawn_as(blocks: &[Placed], key: Key) -> Option<Rect> {
    for placed in blocks {
        if placed.key == key {
            return Some(placed.block.at);
        }
        let at = placed.block.at;
        for piece in &placed.block.pieces {
            if piece_key(&placed.shown, &placed.block.item, &piece.item) == key {
                return Some(Rect { x: at.x + piece.at.x * at.w, y: at.y + piece.at.y * at.h, w: piece.at.w * at.w, h: piece.at.h * at.h });
            }
        }
    }
    None
}

/// How far `anim` has gone at `now`, eased (as a thing moves where it is: `motion::MOVE`).
fn anim_t(anim: &Anim, now: Instant) -> f32 {
    let t = (now.duration_since(anim.began).as_secs_f32() / anim.lasts.as_secs_f32()).clamp(0.0, 1.0);
    MOVE.at(t)
}

/// Whether `above` asks for what is above what `asked` asks for (on the way up to the drive's root), as it is asked: a
/// folder above it, or the same folder shown further out of what is too small to draw in it.
fn is_above(above: &Ask, asked: &Ask) -> bool {
    let up = if above.focus == asked.focus { asked.after.len() > above.after.len() && asked.after.starts_with(&above.after) } else { asked.focus.starts_with(&above.focus) && above.after.is_empty() };
    up && Ask { focus: asked.focus.clone(), after: asked.after.clone(), ..above.clone() } == *asked
}

/// Whether `a` asks what `b` does, but for the map's size.
fn same_but_area(a: &Ask, b: &Ask) -> bool {
    Ask { area: b.area, serial: b.serial, ..a.clone() } == *b
}

fn same_rect(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.5 && (a.y - b.y).abs() < 0.5 && (a.w - b.w).abs() < 0.5 && (a.h - b.h).abs() < 0.5
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t, w: a.w + (b.w - a.w) * t, h: a.h + (b.h - a.h) * t }
}

/// `r` in the box `from` taken to where it is in `to` (`from` stretched over `to`).
fn mapped(from: Rect, to: Rect, r: Rect) -> Rect {
    Rect { x: to.x + (r.x - from.x) * to.w / from.w, y: to.y + (r.y - from.y) * to.h / from.h, w: r.w * to.w / from.w, h: r.h * to.h / from.h }
}

fn centre(r: Rect) -> Rect {
    Rect { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0, w: 0.0, h: 0.0 }
}

/// The blocks moving from how they are seen now (`now`) to the layout `next` (a map `width` × `height`), as `change`
/// says.
fn moving(now: Vec<Seen>, next: &[Placed], change: Change, width: f32, height: f32) -> Anim {
    let map = Rect { x: 0.0, y: 0.0, w: width, h: height };
    let (enter, exit): (Box<dyn Fn(Rect) -> (Rect, f32)>, Box<dyn Fn(Rect) -> (Rect, f32)>) = match change {
        Change::In(at) => (Box::new(move |r| (mapped(map, at, r), 0.0)), Box::new(move |r| (mapped(at, map, r), 0.0))),
        // (Into the block the folder shown before is drawn as now: what comes grows out of it as what goes shrinks in.)
        Change::Out(at) => (Box::new(move |r| (mapped(at, map, r), 0.0)), Box::new(move |r| (mapped(map, at, r), 0.0))),
        Change::Fold => (Box::new(|r| (centre(r), 0.0)), Box::new(|r| (centre(r), 0.0))),
        Change::Fade => (Box::new(|r| (r, 0.0)), Box::new(|r| (r, 0.0))),
    };
    let lasts = match change {
        Change::In(_) | Change::Out(_) => ZOOM,
        Change::Fold => FOLD,
        Change::Fade => FADE,
    };
    let fading = matches!(change, Change::Fade);
    let ground_of = |placed: &Placed| if placed.block.group { 1.0 } else { 0.0 };
    let mut moves = Vec::new();
    for placed in next {
        let from = now.iter().find(|seen| !fading && seen.placed.key == placed.key && seen.alpha > 0.01);
        match from {
            Some(seen) => moves.push(Moving {
                placed: placed.clone(),
                from: seen.at,
                to: placed.block.at,
                from_alpha: seen.alpha,
                to_alpha: 1.0,
                from_ground: seen.ground,
                to_ground: ground_of(placed),
                was: Some(seen.placed.clone()),
                gone: false,
            }),
            None => {
                let (at, alpha) = enter(placed.block.at);
                moves.push(Moving { placed: placed.clone(), from: at, to: placed.block.at, from_alpha: alpha, to_alpha: 1.0, from_ground: ground_of(placed), to_ground: ground_of(placed), was: None, gone: false });
            }
        }
    }
    for seen in now {
        if seen.alpha > 0.01 && (fading || !next.iter().any(|placed| placed.key == seen.placed.key)) {
            let (to, to_alpha) = exit(seen.at);
            moves.push(Moving { placed: seen.placed, from: seen.at, to, from_alpha: seen.alpha, to_alpha, from_ground: seen.ground, to_ground: seen.ground, was: seen.was, gone: true });
        }
    }
    // (What goes drawn under what comes, as deep as each is.)
    moves.sort_by_key(|moving| (moving.placed.block.level, !moving.gone));
    Anim { moving: moves, began: Instant::now(), lasts }
}

/// A size as the organizer writes it: bytes, KB, MB, GB, a tenth where it is under a hundred.
fn size_text(bytes: u64, lang: Lang) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    // (The figure and its unit joined by a space no line breaks at.)
    if b < KB {
        return format!("{bytes}{NBSP}{}", lang.pick("字节", "bytes"));
    }
    if b < MB {
        return format!("{:.0}{NBSP}KB", b / KB);
    }
    let (value, unit) = if b < GB { (b / MB, "MB") } else { (b / GB, "GB") };
    if value >= 100.0 { format!("{value:.0}{NBSP}{unit}") } else { format!("{value:.1}{NBSP}{unit}") }
}

/// A space a line is not broken at.
const NBSP: char = '\u{a0}';

/// A count with its thousands set apart (18,400).
fn count_text(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A file time's date, as the organizer writes it.
fn date_text(written: i64, lang: Lang) -> String {
    if written <= 0 {
        return "—".into();
    }
    let (year, month, day) = local_date(written);
    match lang {
        Lang::Zh => format!("{year}年{month}月{day}日"),
        Lang::En => {
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            format!("{} {day}, {year}", MONTHS[(month.clamp(1, 12) - 1) as usize])
        }
    }
}

#[cfg(test)]
mod viewing_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_counts_are_written_as_the_mockup_writes_them() {
        assert_eq!(size_text(0, Lang::Zh), "0\u{a0}字节");
        assert_eq!(size_text(512, Lang::Zh), "512\u{a0}字节");
        assert_eq!(size_text(20 * 1024, Lang::En), "20\u{a0}KB");
        assert_eq!(size_text(5 * 1024 * 1024 + 300 * 1024, Lang::En), "5.3\u{a0}MB");
        assert_eq!(size_text(250 * 1024 * 1024, Lang::En), "250\u{a0}MB");
        assert_eq!(size_text(25 * (1 << 30) + (1 << 29), Lang::En), "25.5\u{a0}GB");
        assert_eq!(size_text(150 * (1 << 30), Lang::En), "150\u{a0}GB");
        assert_eq!(count_text(7), "7");
        assert_eq!(count_text(18_400), "18,400");
        assert_eq!(count_text(1_234_567), "1,234,567");
    }

    #[test]
    fn a_block_is_mapped_from_one_box_into_another() {
        let from = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        let to = Rect { x: 10.0, y: 20.0, w: 50.0, h: 100.0 };
        assert_eq!(mapped(from, to, from), to);
        assert_eq!(mapped(from, to, Rect { x: 50.0, y: 25.0, w: 10.0, h: 5.0 }), Rect { x: 35.0, y: 70.0, w: 5.0, h: 10.0 });
    }

    #[test]
    fn what_is_under_a_folder_is_told_by_whole_names() {
        let under = |path: &str, top: &str| paint::under(Path::new(path), Path::new(top));
        assert!(under(r"D:\Research\why-drift\experiments\a.bin", r"D:\Research\why-drift\experiments"));
        assert!(under(r"D:\Research\why-drift\experiments", r"D:\Research\why-drift\experiments"));
        assert!(under(r"D:\Research", r"D:\"));
        assert!(!under(r"D:\Research\why-drift\experiments-old", r"D:\Research\why-drift\experiments"));
        assert!(!under(r"D:\Research", r"D:\Research\why-drift"));
    }
}
