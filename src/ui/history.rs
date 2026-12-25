//! The history page of the settings window (see `settings_window`, `Page::History`): the readings kept of the last day
//! (see `crate::history`) listed on the left with what each read at the pointer and its least, mean and most in the
//! range, those chosen from the list laid over one chart on the right (each over its own range, in the window's accent
//! and the disk organizer's colours), what held the processors back as lanes under it, and under those the whole day
//! drawn small with a box over the range shown; above them each start after a stop Windows logged, with what it logged
//! of it and what was read last before it. The range is the last ten minutes as the page opens (or the ten before the
//! latest stop), moved or stretched by its box on the day's strip, dragged over the charts to be looked at closer (down
//! to ten seconds), the wheel turned over them to zoom about the pointer. "Now" takes it to the present as long as it
//! is, a double-click back to the last ten minutes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

mod keys;
pub(crate) mod looked;

pub(crate) use looked::{look, LookAsk, Looked};
use crate::busiest::{Moment, Program, PERIOD};
use crate::disk::map::Rect;
use crate::history::{stops_of, Field, HardwareError, Limit, Part, Restart, Second, Stop, SECONDS};
use crate::ui::canvas::{fitted_middle, Align, Canvas, Color, Family, Fill, Font, Point};
use crate::pcs::disk::Unread;
use crate::ui::disk::{fill, Palette};
use crate::ui::gfx::Frame;
use crate::ui::icons::Icon;
use crate::ui::motion::{self, Easing, Lights, Swap, Swapping, Transition, SWAP_SHIFT};
use crate::ui::settings_window::controls::{self, Focus, MenuAsked, Weight};
use crate::ui::text::Lang;
use crate::ui::theme::Theme;

/// Where the page begins, as the settings' pages do; its title's top.
const PAGE_X: f32 = 236.0;
const TITLE_Y: f32 = 28.0;
const CARDS_Y: f32 = 88.0;
const GAP: f32 = 12.0;
const CARD_RADIUS: f32 = 8.0;
const SWITCH_H: f32 = 68.0;
const STOP_H: f32 = 74.0;
/// The stops listed at most, the latest first.
const STOPS_SHOWN: usize = 3;
/// The readings' list: how wide it is at most, its head's height, a row's and a group's name's, the room of a unit.
const TABLE_W: f32 = 440.0;
const HEAD_H: f32 = 22.0;
const ROW_H: f32 = 26.0;
const GROUP_H: f32 = 24.0;
const UNIT_W: f32 = 34.0;
/// A limit's lane under the chart: its name and what held the part back in the range told over its track, and as much
/// room again after it as there is above the first.
const LANE_LABEL: f32 = 16.0;
const LANE_TRACK: f32 = 8.0;
const LANE_ROOM: f32 = 10.0;
const LANE_H: f32 = LANE_LABEL + 4.0 + LANE_TRACK + LANE_ROOM;
/// How tall the row over the chart is (how long the range is, where it is, the way to the present).
const BAR_H: f32 = 32.0;
/// The day's strip under the chart: how tall it is, its corners, how near an end of its box takes that end.
const STRIP_H: f32 = 40.0;
const STRIP_RADIUS: f32 = 6.0;
const STRIP_GRAB: f32 = 8.0;
/// The shortest range looked at.
const SHORTEST: u32 = 10;
/// How long before a stop the range before it shows.
const BEFORE: u32 = 600;
/// The busiest programs' card under the chart: its title's row, its table's head, a row, the rows it has at least and
/// at most, and how tall the chart's card is kept as long as it holds more than the fewest.
const PROGRAMS_TOP: f32 = 46.0;
const PROGRAMS_HEAD: f32 = 22.0;
const PROGRAMS_ROW: f32 = 34.0;
const PROGRAMS_SHOWN: usize = 8;
const PROGRAMS_SEEN: usize = 3;
const CHARTS_KEPT: f32 = 520.0;
/// How far a notch of the wheel scrolls the page.
const NOTCH: f32 = 64.0;
/// How often what was kept since is read while the page shows.
const READ_EVERY: Duration = Duration::from_secs(1);
/// How often a paired PC is asked again for what it showed, the range sliding on with the day (sooner as it is asked
/// another way), and after it did not answer: not reached or late, else refused (as the panel asks a PC it views).
const ASKED_EVERY: Duration = Duration::from_secs(2);
const AGAIN_LOST: Duration = Duration::from_secs(2);
const AGAIN_REFUSED: Duration = Duration::from_secs(10);
/// How tall the card is that says why a paired PC's history is not shown.
const NOTICE_H: f32 = 230.0;

fn body(size: f32, weight: f32) -> Font {
    Font::new(Family::Segoe, size, weight)
}

/// The readings as the list groups them, each group named.
const GROUPS: [(&str, &str, &[Field]); 3] = [
    ("CPU", "CPU", &[Field::CpuTemp, Field::CpuPower, Field::CpuGhz, Field::CpuLoad, Field::CpuFan]),
    ("GPU", "GPU", &[Field::GpuTemp, Field::GpuHotSpot, Field::GpuMemoryTemp, Field::GpuPower, Field::GpuMhz, Field::GpuLoad, Field::GpuFan]),
    ("其他", "Other", &[Field::MemoryLoad, Field::BoardTemp, Field::DriveTemp, Field::NetDown, Field::NetUp, Field::DiskRead, Field::DiskWrite]),
];

/// The room over each chart for its name, where there are more than one (DIPs), and between one chart and the next.
const PANE_SAYS: f32 = 18.0;
const PANE_GAP: f32 = 14.0;

/// Where each of `count` charts is in the chart's room from `top`, `tall` (DIPs): its top and height, as tall as each
/// other, `PANE_GAP` apart.
fn pane_rooms(top: f32, tall: f32, count: usize) -> Vec<(f32, f32)> {
    let each = (tall - (count - 1) as f32 * PANE_GAP) / count as f32;
    (0..count).map(|at| (top + at as f32 * (each + PANE_GAP), each)).collect()
}

/// How wide the chart is on a page `page_w` wide (DIPs): its card's room less the list's, as `paint_charts` lays them.
fn chart_w(page_w: f32) -> f32 {
    let inner_w = page_w - 36.0;
    (inner_w - TABLE_W.min(inner_w * 0.5) - 18.0).max(60.0)
}

/// Where a reading is in its group (see `GROUPS`): its line's colour's place (see `line_colours`).
fn place_in_group(field: Field) -> usize {
    GROUPS.iter().find_map(|(.., fields)| fields.iter().position(|one| *one == field)).unwrap_or(0)
}

/// The charts the lines chosen are drawn on, top to bottom (see `GROUPS`): one for each group with a line chosen, its
/// name, and its lines in the list's order. None with none chosen.
fn panes(lines: &[Field], lang: Lang) -> Vec<(&'static str, Vec<Field>)> {
    GROUPS
        .iter()
        .map(|(zh, en, fields)| (lang.pick(zh, en), fields.iter().copied().filter(|field| lines.contains(field)).collect::<Vec<_>>()))
        .filter(|(_, fields)| !fields.is_empty())
        .collect()
}

/// A chart's name, its unit and how many decimals its values are told with, and what a value kept is divided by for
/// that unit (rates are kept in bytes a second).
fn chart_of(field: Field, lang: Lang) -> (&'static str, &'static str, usize, f32) {
    let (name, unit, decimals) = named(field, lang);
    let per = if matches!(field, Field::NetDown | Field::NetUp | Field::DiskRead | Field::DiskWrite) { 1e6 } else { 1.0 };
    (name, unit, decimals, per)
}

fn named(field: Field, lang: Lang) -> (&'static str, &'static str, usize) {
    match field {
        Field::CpuTemp => (lang.pick("CPU 温度", "CPU temperature"), "°C", 0),
        Field::CpuPower => (lang.pick("CPU 功耗", "CPU power"), "W", 0),
        Field::CpuGhz => (lang.pick("CPU 频率", "CPU clock"), "GHz", 2),
        Field::CpuLoad => (lang.pick("CPU 占用", "CPU load"), "%", 0),
        Field::GpuTemp => (lang.pick("GPU 温度", "GPU temperature"), "°C", 0),
        Field::GpuHotSpot => (lang.pick("GPU 热点", "GPU hot spot"), "°C", 0),
        Field::GpuMemoryTemp => (lang.pick("显存温度", "GPU memory"), "°C", 0),
        Field::GpuPower => (lang.pick("GPU 功耗", "GPU power"), "W", 0),
        Field::GpuMhz => (lang.pick("GPU 频率", "GPU clock"), "MHz", 0),
        Field::GpuLoad => (lang.pick("GPU 占用", "GPU load"), "%", 0),
        Field::GpuFan => (lang.pick("GPU 风扇", "GPU fan"), "RPM", 0),
        Field::CpuFan => (lang.pick("CPU 风扇", "CPU fan"), "RPM", 0),
        Field::MemoryLoad => (lang.pick("内存占用", "Memory"), "%", 0),
        Field::BoardTemp => (lang.pick("主板温度", "Board temperature"), "°C", 0),
        Field::DriveTemp => (lang.pick("硬盘温度", "Drive temperature"), "°C", 0),
        Field::NetDown => (lang.pick("网络下载", "Download"), "MB/s", 1),
        Field::NetUp => (lang.pick("网络上传", "Upload"), "MB/s", 1),
        Field::DiskRead => (lang.pick("磁盘读取", "Disk read"), "MB/s", 1),
        Field::DiskWrite => (lang.pick("磁盘写入", "Disk write"), "MB/s", 1),
    }
}

/// The range each of `lines` is drawn over, from each one's least and most (`range_of`; none where it read nothing):
/// those of one unit over the range of them all, so that one reading more than another is drawn above it (a GPU's hot
/// spot over its temperature), those of different units each over their own.
fn shared_ranges(lines: &[Field], range_of: impl Fn(Field) -> Option<(f32, f32)>) -> Vec<Option<(f32, f32)>> {
    let unit = |field: Field| named(field, Lang::En).1;
    lines
        .iter()
        .map(|&field| {
            range_of(field)?;
            lines.iter().filter(|&&other| unit(other) == unit(field)).filter_map(|&other| range_of(other)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
        })
        .collect()
}

/// What the pointer may be over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Switch,
    Stop(u32),
    /// The way to the present, the range as long as it is.
    Now,
    /// The busiest programs told of the moment chosen (false) or over the range shown (true).
    Programs(bool),
    /// A column's head in the busiest programs' table: the table ordered by it, the other way where it already is.
    ProgramsBy(By),
    /// A reading's row in the list: its line laid over the chart or taken off.
    Row(Field),
    /// The list's scroll thumb.
    Thumb,
    /// The PC picker.
    Pcs,
    /// The charts, as the keyboard moves the range on them (see `keys`).
    Chart,
    /// A paired PC that did not answer asked again, or this PC shown.
    Retry,
    ViewLocal,
}

/// What came of an ask of a paired PC, by its number.
type Came = (u64, Result<crate::pcs::history::Answer, Unread>);

/// A paired PC whose history is shown (see `Viewer::pc`): what is asked of it, on a thread of its own (see `asking`),
/// each ask numbered, the newest's number (an older one waited for is let go of, what comes of it not taken), what
/// came, the ask last sent and when, whether an answer is waited for, and what it told: whether it records, why it
/// did not answer.
struct Remote {
    asks: mpsc::Sender<(u64, LookAsk)>,
    newest: Arc<AtomicU64>,
    came: Arc<Mutex<Option<Came>>>,
    wanted: Arc<AtomicBool>,
    asked: Option<(LookAsk, Instant)>,
    waiting: bool,
    recording: Option<bool>,
    unread: Option<Unread>,
}

impl Remote {
    /// Asking the paired PC `pc` from now.
    fn of(pc: String) -> Remote {
        let (asks, asked) = mpsc::channel();
        let came = Arc::new(Mutex::new(None));
        let wanted = Arc::new(AtomicBool::new(true));
        let newest = Arc::new(AtomicU64::new(0));
        let (came_in, wanted_in, newest_in) = (came.clone(), wanted.clone(), newest.clone());
        let _ = std::thread::Builder::new().name("glance: history of a paired PC asked".into()).spawn(move || asking(&pc, &asked, &came_in, &wanted_in, &newest_in));
        Remote { asks, newest, came, wanted, asked: None, waiting: false, recording: None, unread: None }
    }

    /// `ask` sent, an answer waited for (none of one sent before taken).
    fn send(&mut self, ask: LookAsk, now: Instant) {
        let number = self.newest.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.asks.send((number, ask.clone()));
        self.asked = Some((ask, now));
        self.waiting = true;
    }

    /// What came of the newest ask, where it came (what came of an older one passed over).
    fn take_came(&self) -> Option<Result<crate::pcs::history::Answer, Unread>> {
        let (number, came) = self.came.lock().unwrap().take()?;
        (number == self.newest.load(Ordering::Relaxed)).then_some(came)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.wanted.store(false, Ordering::Relaxed);
    }
}

/// The paired PC `pc` asked what `asks` asks, the newest of those waiting each time, what it answered put in `came`
/// with the ask's number, while it is `wanted` (the page shows it): one waited for let go of as a newer is sent
/// (`newest`), what came of it never put.
fn asking(pc: &str, asks: &mpsc::Receiver<(u64, LookAsk)>, came: &Mutex<Option<Came>>, wanted: &AtomicBool, newest: &AtomicU64) {
    while let Ok(mut ask) = asks.recv() {
        while let Ok(newer) = asks.try_recv() {
            ask = newer;
        }
        if !wanted.load(Ordering::Relaxed) {
            return;
        }
        let (number, ask) = ask;
        let still = || wanted.load(Ordering::Relaxed) && newest.load(Ordering::Relaxed) == number;
        if let Some(answer) = crate::pcs::history::ask(pc, &ask, still) {
            *came.lock().unwrap() = Some((number, answer));
        }
    }
}

/// Whether `ask` only slid on from `was` as the day went: the strip's day later (by the time gone since), the range
/// where it was, or later by as much where both end at the present (following it), as long, all else alike. A range
/// moved elsewhere, however long, did not slide (one of the past moved on by just the time gone among them).
fn slid(was: &LookAsk, ask: &LookAsk) -> bool {
    let Some(gone) = ask.day_from.checked_sub(was.day_from) else { return false };
    let at_present = |ask: &LookAsk| ask.till == ask.day_from + SECONDS;
    let followed = ask.from == was.from || (ask.from.checked_sub(was.from) == Some(gone) && at_present(was) && at_present(ask));
    followed && was.till - was.from == ask.till - ask.from && LookAsk { from: was.from, till: was.till, day_from: was.day_from, ..ask.clone() } == *was
}

/// Why a paired PC's history is not shown: what is said, what more, and whether it may be asked again.
struct Said {
    icon: Icon,
    title: String,
    more: String,
    again: bool,
}

/// What the busiest programs' table is ordered by: a column, and whether from the least (as a name is, from A).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Name,
    Cpu,
    Memory,
    Disk,
    Gpu,
}

impl By {
    const COLUMNS: [By; 4] = [By::Cpu, By::Memory, By::Disk, By::Gpu];

    /// Which way it is ordered as first chosen: names from A, what was used from the most.
    fn rising_first(self) -> bool {
        self == By::Name
    }

    /// `programs` in its order, rising or not.
    fn order(self, programs: &mut [Program], rising: bool) {
        let used = |program: &Program| match self {
            By::Name => 0.0,
            By::Cpu => program.cpu,
            By::Memory => program.mem,
            By::Disk => program.io,
            By::Gpu => program.gpu.unwrap_or(-1.0),
        };
        programs.sort_by(|a, b| {
            let order = if self == By::Name { a.name.to_lowercase().cmp(&b.name.to_lowercase()) } else { used(a).total_cmp(&used(b)) };
            let order = if rising { order } else { order.reverse() };
            // (Even, by processor and then name: as they are told by default.)
            order.then_with(|| b.cpu.total_cmp(&a.cpu)).then_with(|| a.name.cmp(&b.name))
        });
    }
}

/// The range looked at, seconds since the Unix epoch (from, till before), and whether it ends at the present: so, it
/// follows it, as long as it was.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    from: u32,
    till: u32,
    live: bool,
}

impl View {
    /// The last ten minutes: as the page opens, its line sliding on as the panel's do.
    const LAST: View = View { from: 0, till: BEFORE, live: true };

    /// The range from `from` till before `till`, it being `now`: following the present where it reaches it (within the
    /// second it is being read in).
    fn of((from, till): (u32, u32), now: u32) -> View {
        View { from, till, live: till + 1 >= now + 1 }
    }

    /// The ten minutes before the stop whose last second kept is `last`.
    fn before(last: u32) -> View {
        View { from: last.saturating_add(1).saturating_sub(BEFORE), till: last.saturating_add(1), live: false }
    }

    /// Its range (from, till before), it being `at`.
    fn bounds(self, at: u32) -> (u32, u32) {
        if self.live { (at + 1 - (self.till - self.from), at + 1) } else { (self.from, self.till) }
    }
}

/// What of the box on the day's strip is held: its left end, its right, or all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    From,
    Till,
    Whole,
}

/// The box on the day's strip held: by what, where the pointer took it (px), and the range it was then.
#[derive(Clone, Copy, Debug)]
struct Held {
    grip: Grip,
    x: f32,
    from: u32,
    till: u32,
}

/// A drag over the charts: where it began and where it is now, as shares of the charts' width.
#[derive(Clone, Copy, Debug)]
struct Pick {
    from: f32,
    to: f32,
}

pub struct Viewer {
    hwnd: HWND,
    lang: Lang,
    palette: Palette,
    next_frame: Instant,
    /// The seconds kept, in order, and when they were last read.
    seconds: Vec<Second>,
    /// The busiest programs of each five seconds kept, in order (read as the seconds are).
    moments: Vec<Moment>,
    /// The second clicked on the chart, whose five seconds' busiest programs are told (none: the latest in the range),
    /// and whether the busiest over the range shown are told instead.
    picked: Option<u32>,
    over_range: bool,
    /// What the busiest programs' table is ordered by, and whether rising.
    programs_by: (By, bool),
    read_at: Option<Instant>,
    /// What Windows logged, read on a thread of its own as the page opens.
    reading_log: Option<JoinHandle<(Vec<Restart>, Vec<HardwareError>)>>,
    logged: (Vec<Restart>, Vec<HardwareError>),
    stops: Vec<Stop>,
    /// The range looked at.
    view: View,
    /// Where the day's strip is drawn, as last drawn, and its box held while it is.
    strip: Rect,
    held: Option<Held>,
    /// How soon the chart has moved by half a pixel, where it follows the present: drawn again then.
    moves_every: Option<Duration>,
    pointer: Option<(f32, f32)>,
    pick: Option<Pick>,
    pressed: Option<Target>,
    targets: Vec<(Rect, Target)>,
    /// Where the charts are drawn, as last drawn.
    plot: Rect,
    /// The switch pressed, to be turned by the window (see `take_flip`).
    flip: bool,
    /// Whether a range was chosen yet: till one is, the latest stop's is shown as it is found.
    chosen: bool,
    /// The readings whose lines are laid over the charts, in the order chosen, and whether that changed since the
    /// window last asked (see `take_lines`).
    lines: Vec<Field>,
    lines_changed: bool,
    /// What is shown of the range (see `Looked`), as last made, and how many times what was kept was read anew when it
    /// was (made again as that changes, or what is asked does).
    looked: Option<Looked>,
    looked_turn: u64,
    turn: u64,
    /// Where the list's rows are drawn, how far they scroll, how far they are scrolled, and how far down its thumb was
    /// taken hold of while it is held.
    list: Rect,
    list_most: f32,
    scroll: f32,
    /// How far the page is scrolled (where the window is too short for all of it) and how far it can be.
    page_scroll: f32,
    page_most: f32,
    thumb_held: Option<f32>,
    /// The paired PC whose history is shown (its fingerprint; none: this PC's) and what is asked of it, the picker's
    /// menu while it is open (the PCs in it, none for this PC), and the PC chosen shown in place of the one shown (the
    /// one to show from once the one shown has gone, while it has not).
    pc: Option<String>,
    remote: Option<Remote>,
    menu: Option<Vec<Option<String>>>,
    /// Whether the menu was put up by the window (see `take_menu`).
    menu_up: bool,
    swap: Option<(Swap<u64>, Option<Option<String>>)>,
    swaps: u64,
    /// The range chosen shown in place of the one shown (see `turn`): the one to show from once the chart shown has
    /// gone, and where the box on the day's strip goes from, and since when.
    turning: Option<(Swap<u64>, Option<View>)>,
    glide: Option<((u32, u32), Instant)>,
    /// How far the page and the list are to be scrolled (eased to: see `scrolls`), and the time their motions are
    /// stepped by.
    page_to: f32,
    scroll_to: f32,
    paced: motion::Paced,
    /// What is lit under the pointer and held down, the values going to others by name (see `way`), the time this frame
    /// is drawn at, and whether anything moves still.
    lights: Lights<Target>,
    ways: Vec<(&'static str, Transition)>,
    now: Instant,
    moving: bool,
    /// The keyboard's focus on the page (see `keys`), whether its ring shows (the keyboard used last), where the pointer
    /// was then, and how far down the list each reading's row is.
    focus: Focus<Target>,
    keyboard: bool,
    pointer_was: Option<(f32, f32)>,
    row_tops: Vec<(Field, f32)>,
}

impl Viewer {
    /// Made with the lines of the readings `lines` (by `Field::key`, as the settings keep them) laid over the chart.
    pub fn new(hwnd: HWND, dark: bool, lang: Lang, lines: &[String]) -> Viewer {
        let mut viewer = Viewer {
            hwnd,
            lang,
            palette: Palette::new(dark),
            next_frame: Instant::now(),
            seconds: Vec::new(),
            moments: Vec::new(),
            picked: None,
            over_range: false,
            programs_by: (By::Cpu, false),
            read_at: None,
            reading_log: None,
            logged: (Vec::new(), Vec::new()),
            stops: Vec::new(),
            view: View::LAST,
            strip: Rect::default(),
            held: None,
            moves_every: None,
            pointer: None,
            pick: None,
            pressed: None,
            targets: Vec::new(),
            plot: Rect::default(),
            flip: false,
            chosen: false,
            lines: lines.iter().filter_map(|key| Field::of_key(key)).collect(),
            lines_changed: false,
            looked: None,
            looked_turn: 0,
            turn: 0,
            list: Rect::default(),
            list_most: 0.0,
            scroll: 0.0,
            page_scroll: 0.0,
            page_most: 0.0,
            thumb_held: None,
            pc: None,
            remote: None,
            menu: None,
            menu_up: false,
            swap: None,
            swaps: 0,
            turning: None,
            glide: None,
            page_to: 0.0,
            scroll_to: 0.0,
            paced: Default::default(),
            lights: Lights::new(),
            ways: Vec::new(),
            now: Instant::now(),
            moving: false,
            focus: Default::default(),
            keyboard: false,
            pointer_was: None,
            row_tops: Vec::new(),
        };
        viewer.opened();
        viewer
    }

    /// Shown again: what was kept read afresh, what Windows logged asked again.
    pub fn opened(&mut self) {
        self.read_at = None;
        if self.reading_log.is_none() {
            self.reading_log = Some(std::thread::spawn(|| crate::history::told_by_windows(Duration::from_secs(SECONDS as u64 + 3600))));
        }
        self.next_frame = Instant::now();
    }

    /// The ten minutes before the stop whose last second kept is `last` looked at, as though chosen: from its mark on
    /// the panel's charts.
    pub fn look_before(&mut self, last: u32) {
        // (The stop is this PC's: shown at once, whatever PC was shown or chosen.)
        if self.pc.is_some() || self.swap.is_some() {
            self.swap = None;
            self.menu = None;
            self.show_pc(None);
        }
        self.look(View::before(last));
        self.next_frame = Instant::now();
    }

    pub fn restyle(&mut self, dark: bool, lang: Lang) {
        if self.palette.dark != dark {
            self.palette = Palette::new(dark);
        }
        self.lang = lang;
        self.next_frame = Instant::now();
    }

    pub fn next_frame(&self) -> Instant {
        self.next_frame
    }

    /// Whether its switch was pressed since this was last asked: the window turns the recording on or off.
    pub fn take_flip(&mut self) -> bool {
        std::mem::take(&mut self.flip)
    }

    /// The readings whose lines are laid over the chart (by `Field::key`), where they changed since this was last asked:
    /// the window keeps them in the settings.
    pub fn take_lines(&mut self) -> Option<Vec<String>> {
        std::mem::take(&mut self.lines_changed).then(|| self.lines.iter().map(|field| field.key().to_string()).collect())
    }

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

    /// What was kept since it was last read taken in, and what Windows logged as it comes: the stops found again.
    fn read(&mut self, now: Instant, at: u32) {
        let mut changed = false;
        if self.read_at.is_none_or(|read| now.duration_since(read) >= READ_EVERY) {
            if self.read_at.is_none() {
                self.seconds.clear();
                self.moments.clear();
            }
            // (The last second read again: read as it was being taken, it may have been written over since.)
            let again = self.seconds.pop();
            let from = again.as_ref().map_or(at.saturating_sub(SECONDS), |last| last.at);
            let moments_from = self.moments.last().map_or(at.saturating_sub(SECONDS), |last| last.at + PERIOD);
            let moments = crate::busiest::read(moments_from, at + 1);
            changed |= !moments.is_empty();
            self.moments.extend(moments);
            let gone = self.moments.partition_point(|moment| moment.at < at.saturating_sub(SECONDS));
            self.moments.drain(..gone);
            let more = crate::history::read(from, at + 1);
            changed |= self.read_at.is_none() || match &again {
                Some(again) => more.len() != 1 || more[0] != *again,
                None => !more.is_empty(),
            };
            self.seconds.extend(more);
            let gone = self.seconds.partition_point(|second| second.at < at.saturating_sub(SECONDS));
            self.seconds.drain(..gone);
            self.read_at = Some(now);
        }
        changed |= self.take_logged();
        if changed {
            self.turn += 1;
            self.stops = stops_of(&self.seconds, &self.logged.0, &self.logged.1).into_iter().filter(|stop| stop.logged + SECONDS > at).collect();
            // Till a range is chosen: before the latest stop that has readings, else the last ten minutes.
            if !self.chosen {
                self.view = self.stops.iter().rev().find_map(|stop| stop.last).map_or(View::LAST, View::before);
            }
        }
    }

    /// What Windows logged taken in, where its reading has ended: whether it has (whatever PC is shown, so that it is
    /// not waited for on).
    fn take_logged(&mut self) -> bool {
        if !self.reading_log.as_ref().is_some_and(|reading| reading.is_finished()) {
            return false;
        }
        self.logged = self.reading_log.take().unwrap().join().unwrap_or_default();
        true
    }

    /// The range looked at (seconds since the Unix epoch, from, till before), it being `at` now.
    fn bounds(&self, at: u32) -> (u32, u32) {
        self.view.bounds(at)
    }

    /// The range shown as `view`, chosen (no longer the one before the latest stop as it is found).
    fn look(&mut self, view: View) {
        self.view = view;
        self.chosen = true;
        self.turning = None;
        self.glide = None;
    }

    /// The range `view` chosen by a press or a key, not dragged to: the chart shown gives way to its own (see `Swap`),
    /// the box on the day's strip going there meanwhile, so that where it lies of the one before is seen.
    fn turn(&mut self, view: View) {
        if self.range_chosen() == view {
            return;
        }
        let now = Instant::now();
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        self.glide = Some((self.boxed(at, now), now));
        let from = self.swaps;
        self.swaps += 1;
        self.turning = Some((Swap::after(self.turning.as_ref().map(|(swap, _)| swap), from, self.swaps, now), Some(view)));
        self.chosen = true;
        self.next_frame = now;
    }

    /// The range chosen last, shown yet or not.
    fn range_chosen(&self) -> View {
        self.turning.as_ref().and_then(|(_, to)| *to).unwrap_or(self.view)
    }

    /// The range the box on the day's strip is over, it being `at`: the one chosen, or on its way there (see `turn`).
    fn boxed(&self, at: u32, now: Instant) -> (u32, u32) {
        let (from, till) = self.range_chosen().bounds(at);
        let Some(((was_from, was_till), since)) = self.glide.filter(|_| !motion::reduced()) else { return (from, till) };
        let t = motion::MOVE.at(now.saturating_duration_since(since).as_secs_f32() / motion::LARGE.as_secs_f32());
        let way = |was: u32, to: u32| (was as f64 + (to as f64 - was as f64) * t as f64).round() as u32;
        (way(was_from, from), way(was_till, till))
    }

    /// The value known as `key` going to `to` as `how` says, from where it is (there at once as it is first asked for,
    /// or with motion reduced).
    fn way(&mut self, key: &'static str, to: f32, how: (Duration, Easing)) -> f32 {
        let at = self.ways.iter().position(|(of, _)| *of == key).unwrap_or_else(|| {
            self.ways.push((key, Transition::settled(to)));
            self.ways.len() - 1
        });
        let way = &mut self.ways[at].1;
        if motion::reduced() {
            way.jump(to);
        }
        self.moving |= way.toward(to, self.now, how, how);
        way.value(self.now)
    }

    /// The page and the list scrolled on to where they are to be, as every list scrolls (see `panel::SCROLL_EASE`).
    fn scrolls(&mut self) {
        let dt = self.paced.step(self.now);
        let k = if motion::reduced() { 1.0 } else { 1.0 - (-dt / crate::panel::SCROLL_EASE).exp() };
        for (at, to) in [(&mut self.page_scroll, self.page_to), (&mut self.scroll, self.scroll_to)] {
            *at += (to - *at) * k;
            if (to - *at).abs() > 0.3 {
                self.moving = true;
            } else {
                *at = to;
            }
        }
    }

    /// How lit the button `target` is, and how large it is drawn of its size as it is held down.
    fn button_look(&self, target: Target) -> (f32, f32) {
        (self.lights.lit(&target, false), self.lights.pressed(&target))
    }

    /// Drawn on `frame` as it is now, the recording `on` or not, in the colours of `theme` (the skin chosen): whether
    /// anything moves still.
    pub fn draw(&mut self, frame: &Frame, now: Instant, on: bool, theme: &Theme) -> bool {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let at = since.as_secs() as u32;
        // (How far into this second it is: a chart that follows the present slides on by as much.)
        let part = since.subsec_nanos() as f32 / 1e9;
        self.now = now;
        self.moving = self.swap.is_some() || self.turning.is_some();
        // (The range chosen shown in place of the one shown, as its chart has gone: see `turn`.)
        let turned = self.turning.as_ref().and_then(|(swap, _)| swap.at(now));
        if !matches!(turned, Some(Swapping::Out { .. })) {
            if let Some(view) = self.turning.as_mut().and_then(|(_, to)| to.take()) {
                self.view = view;
            }
        }
        if turned.is_none() {
            self.turning = None;
        }
        if self.glide.is_some_and(|(_, since)| now >= since + motion::LARGE) {
            self.glide = None;
        }
        self.moving |= self.glide.is_some();
        self.scrolls();
        // The PC chosen shown in place of the one shown, as the one shown has gone (see `Swap`).
        let swapping = self.swap.as_ref().and_then(|(swap, _)| swap.at(now));
        if !matches!(swapping, Some(Swapping::Out { .. })) {
            if let Some((_, to)) = self.swap.as_mut().and_then(|(_, to)| to.take().map(|to| ((), to))) {
                self.show_pc(to);
            }
        }
        if swapping.is_none() {
            self.swap = None;
        }
        if self.remote.is_none() {
            self.read(now, at);
        } else if self.take_logged() {
            // (Read afresh as this PC is shown again.)
            self.read_at = None;
        }
        // (What is under the pointer as the page was last drawn, before what is drawn now is spotted.)
        let hot = self.hot();
        let held = self.pressed.filter(|pressed| hot == Some(*pressed));
        self.moving |= self.lights.light(now, hot.as_ref(), held.as_ref());
        self.targets.clear();
        let p = self.palette.clone();
        let lang = self.lang;
        let (width, height) = self.client();
        let page_w = (width - PAGE_X - 36.0).max(480.0);
        let title_font = Font::new(Family::SegoeDisplay, 28.0, 600.0);
        let scrolled = self.page_scroll;
        let title = lang.pick("历史记录", "History");
        frame.text(title, title_font, p.text, PAGE_X, frame.line_in(title_font, TITLE_Y - scrolled, 44.0), page_w, Align::Start);
        // The PC picker beside it, while a paired PC may be shown, as the disk organizer has it: the PC shown, its menu
        // the PCs.
        if self.pc.is_some() || !crate::ui::disk::viewable().is_empty() {
            let font = body(14.0, 400.0);
            let name = self.pc_name();
            let name_w = frame.measure(&name, font).min(180.0);
            let r = Rect { x: PAGE_X + frame.measure(title, title_font) + 16.0, y: TITLE_Y + 6.0 - scrolled, w: 12.0 + 16.0 + 8.0 + name_w + 8.0 + 12.0 + 10.0, h: 32.0 };
            controls::button(frame, &p.window, r, Weight::Plain, self.button_look(Target::Pcs), |frame, ink| {
                frame.icon(Icon::Monitor, Point { x: r.x + 12.0 + 8.0, y: r.y + r.h / 2.0 }, 16.0, p.text2);
                frame.text(&fitted_middle(frame, &name, font, name_w + 2.0), font, ink, r.x + 12.0 + 16.0 + 8.0, frame.line_in(font, r.y, r.h), name_w + 2.0, Align::Start);
                frame.icon(Icon::ChevronDown, Point { x: r.x + r.w - 10.0 - 6.0, y: r.y + r.h / 2.0 }, 12.0, p.text2);
            });
            // (Its red dot, where the PC shown did not answer.)
            if self.remote.as_ref().is_some_and(|remote| remote.unread.is_some()) {
                frame.fill_circle(theme.signal, Point { x: r.x + r.w - 4.0, y: r.y + 4.0 }, 3.5);
            }
            self.spot(r, Target::Pcs);
        }
        // The page under it: faded and moved aside as the PC shown is swapped for another (see `Swap`).
        let (opacity, shift) = match swapping {
            Some(Swapping::Out { opacity, .. }) => (opacity, 0.0),
            Some(Swapping::In { opacity, shift, .. }) => (opacity, shift * SWAP_SHIFT),
            None => (1.0, 0.0),
        };
        frame.faded(opacity, || {
            let _moved = (shift != 0.0).then(|| frame.moved(windows_numerics::Matrix3x2::translation(shift, 0.0)));
            self.paint_page(frame, &p, theme, now, at, part, on, hot, (width, height, page_w));
        });
        self.paint_focus(frame, &p);
        // (Next as what was kept is read again, or as the chart following the present has moved by a quarter of a pixel,
        // sooner as the pointer moves: see `moved`; at once while the PCs swap, or what a paired PC is asked is waited.)
        let read = if self.reading_log.is_some() || self.remote.as_ref().is_some_and(|remote| remote.waiting) { Duration::from_millis(100) } else { READ_EVERY };
        self.paced.moved(self.moving);
        let read = if self.moving { motion::frame() } else { read };
        self.next_frame = now + self.moves_every.map_or(read, |every| every.min(read));
        false
    }

    /// The page under its title, as `draw` draws it (the window `size` and the page as wide as it says).
    #[allow(clippy::too_many_arguments)]
    fn paint_page(&mut self, frame: &Frame, p: &Palette, theme: &Theme, now: Instant, at: u32, part: f32, on: bool, hot: Option<Target>, (width, height, page_w): (f32, f32, f32)) {
        let scrolled = self.page_scroll;
        let mut y = CARDS_Y - scrolled;
        // A paired PC's: whether it records, as it told (none of it is changed from here), else this PC's switch.
        let on = match &self.remote {
            Some(remote) => {
                // (Not said while it is not known: not answered yet, or not answering now.)
                let recording = remote.recording.filter(|_| remote.unread.is_none());
                self.paint_recording(frame, p, Rect { x: PAGE_X, y, w: page_w, h: SWITCH_H }, recording);
                recording.unwrap_or(true)
            }
            None => {
                self.paint_switch(frame, p, Rect { x: PAGE_X, y, w: page_w, h: SWITCH_H }, on, hot);
                on
            }
        };
        y += SWITCH_H + GAP;
        // What is shown of the range, made again as what was kept or what is asked changed (asked of a paired PC):
        // asked of as many columns as the chart is wide (see `chart_w`).
        let ask = self.ask(at, chart_w(page_w));
        self.make_looked(ask.clone(), now);
        // A paired PC that did not answer, or keeps nothing: why, and the ways on.
        if let Some(said) = self.unanswered() {
            // (Nothing of a chart or a list to press on or scroll meanwhile.)
            self.plot = Rect::default();
            self.strip = Rect::default();
            self.list = Rect::default();
            self.row_tops.clear();
            let card = Rect { x: PAGE_X, y, w: page_w, h: NOTICE_H };
            self.paint_notice(frame, p, card, said);
            self.page_scrolls((card.y + card.h + scrolled + 28.0 - height).max(0.0));
            self.moves_every = None;
            return;
        }
        let stops: Vec<(Stop, Option<Second>, looked::ErrorsTold)> = self.looked.as_ref().map_or_else(Vec::new, |looked| looked.stops.clone());
        for (stop, last, errors) in stops.iter().rev().take(STOPS_SHOWN) {
            self.paint_stop(frame, p, theme, Rect { x: PAGE_X, y, w: page_w, h: STOP_H }, stop, last.as_ref(), errors);
            y += STOP_H + GAP;
        }
        // The chart's card down to the window's foot, the busiest programs' under it: the chart kept at least so tall,
        // the first rows of programs in view where the window allows, the page scrolled to the rest.
        let room = height - (y + scrolled) - 28.0;
        let programs_top = PROGRAMS_TOP + PROGRAMS_HEAD + 12.0;
        let programs_h = programs_top + PROGRAMS_SHOWN as f32 * PROGRAMS_ROW;
        let charts_h = if on { (room - GAP - programs_top - PROGRAMS_SEEN as f32 * PROGRAMS_ROW).max(CHARTS_KEPT) } else { room.max(200.0) };
        let card = Rect { x: PAGE_X, y, w: page_w, h: charts_h };
        // (A paired PC's answer to what was asked before another way, drawn faded till the answer to this comes: what
        // it tells is of the range, or the programs, asked before.)
        let stale = self.remote.is_some() && self.looked.as_ref().is_some_and(|looked| !slid(&looked.ask, &ask) && looked.ask != ask);
        let mut bottom = card.y + card.h;
        let clear = self.way("stale", if stale { 0.45 } else { 1.0 }, (motion::QUICK, motion::MOVE));
        frame.faded(clear, || {
            self.paint_charts(frame, p, theme, card, at, part, on);
            if on {
                self.paint_programs(frame, p, Rect { x: PAGE_X, y: bottom + GAP, w: page_w, h: programs_h }, at, PROGRAMS_SHOWN);
                bottom += GAP + programs_h;
            }
        });
        self.page_scrolls((bottom + scrolled + 28.0 - height).max(0.0));
        // A thin bar along the window's edge where the page scrolls, as far down as it is.
        if self.page_most > 0.5 {
            let whole = height + self.page_most;
            let h = (height * height / whole).max(32.0);
            let y = 4.0 + (self.page_scroll / self.page_most) * (height - 8.0 - h);
            fill(frame, p.rule, width - 8.0, y, 4.0, h, 2.0);
        }
    }

    /// The page as far as it can be scrolled now: `most`.
    fn page_scrolls(&mut self, most: f32) {
        self.page_most = most;
        self.page_to = self.page_to.min(most);
        self.page_scroll = self.page_scroll.min(most);
    }

    /// What is asked of what was kept, it being `at`, the chart `plot_w` wide (DIPs): the range in columns of as many
    /// whole seconds as fit a pixel (counted from 1970: as the range moves on, the seconds in each stay together, the
    /// line sliding along, not drawn anew), the day's strip a point every two pixels, the lines chosen, the programs
    /// asked for.
    fn ask(&self, at: u32, plot_w: f32) -> LookAsk {
        let (from, till) = self.bounds(at);
        let span = (till - from).max(1);
        // (No more columns than a PC may be asked for, however wide the window: see `looked::MOST_COLUMNS`.)
        let most = looked::MOST_COLUMNS - 2;
        LookAsk {
            from,
            till,
            bucket_s: ((span as f32 / plot_w).ceil() as u32).max(span.div_ceil(most)).max(1),
            day_from: at + 1 - SECONDS,
            strip_s: ((SECONDS as f32 / (plot_w / 2.0).max(1.0)).ceil() as u32).max(SECONDS.div_ceil(most)).max(1),
            lines: self.lines.clone(),
            picked: self.picked.filter(|picked| (from..till).contains(picked)),
            over: self.over_range,
        }
    }

    /// What `ask` is shown, made again where it, or what was kept, changed since it was last made; of a paired PC, as it
    /// last answered, asked again as `ask` changed (a range that follows the present every `ASKED_EVERY`), at `now`.
    fn make_looked(&mut self, ask: LookAsk, now: Instant) {
        let Some(remote) = self.remote.as_mut() else {
            if self.looked.as_ref().is_some_and(|looked| looked.ask == ask) && self.looked_turn == self.turn {
                return;
            }
            self.looked = Some(look(&self.seconds, &self.moments, &self.stops, &ask));
            self.looked_turn = self.turn;
            return;
        };
        if let Some(came) = remote.take_came() {
            remote.waiting = false;
            match came {
                Ok(answer) => {
                    remote.recording = Some(answer.recording);
                    remote.unread = None;
                    // (Till a range is chosen: before the latest stop that has readings, as this PC's, else the last
                    // ten minutes.)
                    if !self.chosen {
                        self.view = answer.looked.stops.iter().rev().find_map(|(stop, ..)| stop.last).map_or(View::LAST, View::before);
                    }
                    self.looked = Some(answer.looked);
                }
                Err(why) => {
                    remote.unread = Some(why);
                    // (Asked again a while after it failed: see `AGAIN_LOST`.)
                    if let Some((_, at)) = remote.asked.as_mut() {
                        *at = now;
                    }
                }
            }
        }
        // Asked as what is asked changes: at once where it is asked another way, every `ASKED_EVERY` where it only
        // slides on with the day (the range following the present, the strip's day); after it did not answer, again
        // after a while (sooner where it was not reached or late).
        let due = match &remote.asked {
            None => true,
            Some((asked, at)) => {
                let slid = slid(asked, &ask);
                let elapsed = now.duration_since(*at);
                let again = match remote.unread {
                    Some(Unread::NotReached | Unread::Late) => Some(AGAIN_LOST),
                    Some(_) => Some(AGAIN_REFUSED),
                    None => None,
                };
                match again {
                    // (Asked another way: at once, the one waited for let go of.)
                    _ if *asked != ask && !slid => true,
                    Some(again) => !remote.waiting && elapsed >= again,
                    None => !remote.waiting && *asked != ask && elapsed >= ASKED_EVERY,
                }
            }
        };
        if due {
            remote.send(ask, now);
        }
    }

    /// The name of the PC shown: this PC, else the paired PC's (its fingerprint where it is no longer paired).
    fn pc_name(&self) -> String {
        match &self.pc {
            None => self.lang.pick("本机", "This PC").to_string(),
            Some(pc) => crate::pcs::listed().iter().find(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)).map_or_else(|| pc.clone(), |paired| paired.alias.clone()),
        }
    }

    /// The PC `pc` chosen (none: this PC): shown in place of the one shown, as that one goes (see `Swap`).
    fn choose_pc(&mut self, pc: Option<String>) {
        let pending = self.swap.as_ref().and_then(|(_, to)| to.clone());
        if pending.as_ref().unwrap_or(&self.pc) == &pc {
            return;
        }
        let now = Instant::now();
        let from = self.swaps;
        self.swaps += 1;
        let swap = Swap::after(self.swap.as_ref().map(|(swap, _)| swap), from, self.swaps, now);
        self.swap = Some((swap, Some(pc)));
        self.next_frame = now;
    }

    /// The history of the PC `pc` shown from now (none: this PC's): its last ten minutes, nothing of the one shown
    /// before kept.
    fn show_pc(&mut self, pc: Option<String>) {
        self.remote = pc.clone().map(Remote::of);
        self.pc = pc;
        self.looked = None;
        self.view = View::LAST;
        self.chosen = false;
        self.picked = None;
        self.over_range = false;
        self.pick = None;
        self.held = None;
        (self.scroll, self.scroll_to) = (0.0, 0.0);
        (self.page_scroll, self.page_to) = (0.0, 0.0);
        (self.turning, self.glide) = (None, None);
        // (This PC's read again whole as it is shown again: nothing of it was read meanwhile.)
        self.read_at = None;
        self.turn += 1;
    }

    /// Why the paired PC shown has no history to show, where it has none: it did not answer, or keeps nothing.
    fn unanswered(&self) -> Option<Said> {
        let remote = self.remote.as_ref()?;
        let lang = self.lang;
        let name = self.pc_name();
        let said = |icon, zh: String, en: String, more_zh: &str, more_en: &str, again| Some(Said { icon, title: if lang == Lang::Zh { zh } else { en }, more: lang.pick(more_zh, more_en).to_string(), again });
        match remote.unread {
            Some(Unread::NotReached | Unread::Late) => said(Icon::Network, format!("{name} 未响应"), format!("{name} isn't responding"), "那台电脑可能已关机、休眠或断开了网络。", "It may be off, asleep or disconnected from the network.", true),
            Some(Unread::Refused) => said(
                Icon::Lock,
                format!("{name} 不允许本机查看"),
                format!("{name} doesn't allow this PC to view it"),
                "在那台电脑的设置中，进入「设备」页，为本机打开「可以查看本机」后即可查看。",
                "On that PC, open Settings, go to Devices and turn on “Can view this PC” for this PC.",
                false,
            ),
            Some(Unread::NotRunning) => said(Icon::Monitor, format!("{name} 上的 Glance 未运行"), format!("Glance isn't running on {name}"), "Glance 在那台电脑上运行后即可查看。", "It can be viewed once Glance runs on that PC.", true),
            Some(Unread::Old) => said(
                Icon::Update,
                format!("{name} 的 Glance 版本较旧"),
                format!("Glance on {name} is out of date"),
                "查看其他电脑的历史记录需要 0.5.6 或更新版本。那台电脑更新后即可查看。",
                "Viewing another PC's history needs version 0.5.6 or later. It can be viewed once that PC is updated.",
                false,
            ),
            Some(Unread::Elevated | Unread::IndexOff | Unread::TooLarge | Unread::Unreadable) => said(Icon::History, format!("无法读取 {name} 的历史记录"), format!("Can't read the history of {name}"), "", "", true),
            None if remote.recording == Some(false) && self.looked.as_ref().is_some_and(|looked| !looked.any) => said(
                Icon::History,
                format!("{name} 未记录历史读数"),
                format!("{name} isn't recording readings"),
                "那台电脑的历史记录已关闭，没有可显示的读数。在那台电脑的设置中开启后即可查看。",
                "Recording is off on that PC and nothing was recorded. It can be viewed once recording is turned on there.",
                false,
            ),
            None => None,
        }
    }

    fn spot(&mut self, r: Rect, target: Target) {
        self.targets.push((r, target));
    }

    fn hot(&self) -> Option<Target> {
        let (x, y) = self.pointer?;
        self.targets.iter().rev().find(|(r, _)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).map(|(_, target)| *target)
    }

    fn card(frame: &Frame, p: &Palette, r: Rect) {
        fill(frame, p.card_stroke, r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, CARD_RADIUS + 1.0);
        fill(frame, p.card, r.x, r.y, r.w, r.h, CARD_RADIUS);
    }

    fn paint_switch(&mut self, frame: &Frame, p: &Palette, r: Rect, on: bool, hot: Option<Target>) {
        let lang = self.lang;
        Self::card(frame, p, r);
        let font = body(14.0, 400.0);
        let note = body(12.0, 400.0);
        frame.text(lang.pick("记录历史读数", "Record readings"), font, p.text, r.x + 18.0, frame.line_in(font, r.y + 14.0, 20.0), r.w - 120.0, Align::Start);
        frame.text(
            lang.pick(
                "每秒记录一次温度、功耗、频率、占用、风扇转速以及网络和磁盘速率，每 5 秒记录一次最忙的程序，保留最近 24 小时，约占 18 MB，仅保存在本机",
                "Records temperatures, power, clocks, load, fan speeds, and network and disk rates every second, and the busiest programs every 5 seconds, for the last 24 hours, about 18 MB, kept on this PC only",
            ),
            note,
            p.text2,
            r.x + 18.0,
            frame.line_in(note, r.y + 36.0, 18.0),
            r.w - 120.0,
            Align::Start,
        );
        let s = Rect { x: r.x + r.w - 18.0 - 40.0, y: r.y + (r.h - 22.0) / 2.0, w: 40.0, h: 22.0 };
        let held = self.pressed == Some(Target::Switch) && hot == Some(Target::Switch);
        let at = self.way("switch", if on { 1.0 } else { 0.0 }, (motion::STANDARD, motion::MOVE)).clamp(0.0, 1.0);
        let held = self.way("switch held", if held { 1.0 } else { 0.0 }, if held { motion::PRESS_IN } else { (motion::QUICK, motion::MOVE) });
        controls::switch(frame, &p.window, s.x, s.y + 11.0, controls::Switched { at, dim: 0.0, lit: self.button_look(Target::Switch).0, held, on });
        self.spot(Rect { x: s.x - 8.0, y: r.y, w: s.w + 16.0, h: r.h }, Target::Switch);
    }

    /// A paired PC's recording, as it told it: what it keeps and where, and whether it records (none: not known),
    /// nothing to switch.
    fn paint_recording(&mut self, frame: &Frame, p: &Palette, r: Rect, recording: Option<bool>) {
        let lang = self.lang;
        Self::card(frame, p, r);
        let font = body(14.0, 400.0);
        let note = body(12.0, 400.0);
        let name = self.pc_name();
        let title = match lang {
            Lang::Zh => format!("{name} 的历史读数"),
            Lang::En => format!("History of {name}"),
        };
        frame.text(&title, font, p.text, r.x + 18.0, frame.line_in(font, r.y + 14.0, 20.0), r.w - 180.0, Align::Start);
        frame.text(
            lang.pick(
                "每秒记录的温度、功耗、频率、占用与风扇转速，以及每 5 秒记录的最忙的程序，保留最近 24 小时，保存在那台电脑上",
                "Temperatures, power, clocks, load and fan speeds recorded every second, and the busiest programs every 5 seconds, for the last 24 hours, kept on that PC",
            ),
            note,
            p.text2,
            r.x + 18.0,
            frame.line_in(note, r.y + 36.0, 18.0),
            r.w - 180.0,
            Align::Start,
        );
        let Some(recording) = recording else { return };
        let said = if recording { lang.pick("正在记录", "Recording") } else { lang.pick("已关闭记录", "Recording off") };
        let small = body(13.0, 400.0);
        let w = frame.measure(said, small) + 2.0;
        let x = r.x + r.w - 18.0 - w;
        frame.fill_circle(if recording { p.hue[6] } else { p.text3 }, Point { x: x - 10.0, y: r.y + r.h / 2.0 }, 3.5);
        frame.text(said, small, p.text2, x, frame.line_in(small, r.y, r.h), w, Align::Start);
    }

    /// Why a paired PC's history is not shown (`said`), in the card `r`: its picture, what is said and more, and the ways
    /// on, asking it again (where that may help) and this PC's shown.
    fn paint_notice(&mut self, frame: &Frame, p: &Palette, r: Rect, said: Said) {
        let lang = self.lang;
        Self::card(frame, p, r);
        let middle = r.x + r.w / 2.0;
        frame.icon(said.icon, Point { x: middle, y: r.y + 52.0 }, 36.0, p.text3);
        let title = body(16.0, 600.0);
        centred(frame, &said.title, title, p.text, r.x + 24.0, frame.line_in(title, r.y + 84.0, 26.0), r.w - 48.0);
        let note = body(13.0, 400.0);
        centred(frame, &said.more, note, p.text2, r.x + 24.0, frame.line_in(note, r.y + 114.0, 20.0), r.w - 48.0);
        let buttons: Vec<(&str, Target)> = said.again.then_some((lang.pick("重试", "Retry"), Target::Retry)).into_iter().chain([(lang.pick("查看本机", "View this PC"), Target::ViewLocal)]).collect();
        let font = body(13.0, 400.0);
        let widths: Vec<f32> = buttons.iter().map(|(label, _)| frame.measure(label, font) + 32.0).collect();
        let mut x = middle - (widths.iter().sum::<f32>() + 8.0 * (buttons.len() - 1) as f32) / 2.0;
        for (at, ((label, target), w)) in buttons.into_iter().zip(widths).enumerate() {
            let b = Rect { x, y: r.y + 156.0, w, h: 32.0 };
            // (The first the way on: in the accent.)
            let weight = if at == 0 { Weight::Main } else { Weight::Plain };
            controls::button(frame, &p.window, b, weight, self.button_look(target), |frame, ink| centred(frame, label, font, ink, b.x, frame.line_in(font, b.y, b.h), b.w));
            self.spot(b, target);
            x += w + 8.0;
        }
    }

    /// The menu asked for since this was last asked (the PCs, each with whether it was reached at its last hello, the one
    /// shown marked): the window puts it up (see `controls::MenuAsked`), and tells what was chosen (`menu_done`).
    pub fn take_menu(&mut self) -> Option<MenuAsked> {
        let lang = self.lang;
        let pcs = self.menu.as_ref().filter(|_| !self.menu_up)?;
        let named = crate::ui::disk::viewable();
        let items = pcs
            .iter()
            .map(|pc| {
                let name = match pc {
                    None => lang.pick("本机", "This PC").to_string(),
                    Some(pc) => named.iter().find(|(of, _)| of == pc).map_or_else(|| pc.clone(), |(_, name)| name.clone()),
                };
                let reached = pc.as_deref().is_none_or(|pc| crate::pcs::machine(pc, |machine| crate::pcs::reached(Some(machine))).unwrap_or(true));
                let mut item = crate::ui::menu::Item::new(name, Some(crate::ui::menu::Mark::Icon(Icon::Monitor)), *pc == self.pc, false);
                item.detail = (!reached).then(|| lang.pick("未连接", "Not connected").into());
                item
            })
            .collect();
        let from = self.targets.iter().find(|(_, target)| *target == Target::Pcs).map(|(r, _)| *r)?;
        self.menu_up = true;
        Some(MenuAsked { items, from: from.into(), button: true })
    }

    /// The menu put up done with: the PC at `choice` chosen (none: left).
    pub fn menu_done(&mut self, choice: Option<usize>) {
        self.menu_up = false;
        self.next_frame = Instant::now();
        if let Some(pc) = self.menu.take().zip(choice).and_then(|(pcs, at)| pcs.into_iter().nth(at)) {
            self.choose_pc(pc);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_stop(&mut self, frame: &Frame, p: &Palette, theme: &Theme, r: Rect, stop: &Stop, last: Option<&Second>, errors: &looked::ErrorsTold) {
        let lang = self.lang;
        Self::card(frame, p, r);
        frame.fill_circle(theme.signal, Point { x: r.x + 22.0, y: r.y + 23.0 }, 4.0);
        let font = body(14.0, 400.0);
        let note = body(12.0, 400.0);
        let words_w = r.w - 44.0 - 160.0;
        let title = stop_title(stop.last.unwrap_or(stop.logged), lang);
        frame.text(&title, font, p.text, r.x + 36.0, frame.line_in(font, r.y + 13.0, 20.0), words_w, Align::Start);
        frame.text(&windows_said(stop, errors, lang), note, p.text2, r.x + 36.0, frame.line_in(note, r.y + 34.0, 17.0), words_w, Align::Start);
        frame.text(&last_read(last, lang), note, p.text2, r.x + 36.0, frame.line_in(note, r.y + 51.0, 17.0), words_w, Align::Start);
        // Its range's button, where something was kept before it.
        if let Some(last) = stop.last {
            let label = lang.pick("查看重启前", "Show before restart");
            let label_font = body(13.0, 400.0);
            let w = frame.measure(label, label_font) + 28.0;
            let b = Rect { x: r.x + r.w - 18.0 - w, y: r.y + (r.h - 32.0) / 2.0, w, h: 32.0 };
            // (The range before it shown now: on, as a filter is.)
            let shown = self.range_chosen() == View::before(last);
            controls::chosen(frame, &p.window, b, if shown { 1.0 } else { 0.0 }, self.button_look(Target::Stop(last)), |frame, ink| centred(frame, label, label_font, ink, b.x, frame.line_in(label_font, b.y, b.h), b.w));
            self.spot(b, Target::Stop(last));
        }
    }

    /// The chart's card, it being `at` and `part` of the next second.
    #[allow(clippy::too_many_arguments)]
    fn paint_charts(&mut self, frame: &Frame, p: &Palette, theme: &Theme, r: Rect, at: u32, part: f32, on: bool) {
        let lang = self.lang;
        Self::card(frame, p, r);
        let inner = Rect { x: r.x + 18.0, y: r.y + 14.0, w: r.w - 36.0, h: r.h - 26.0 };
        // Over the chart: how long the range is and where (up to now, else its ends), the way to the present.
        let bar = Rect { x: inner.x, y: inner.y, w: inner.w, h: BAR_H };
        let (from, till) = self.bounds(at);
        let span = (till - from).max(1);
        let live = self.view.live;
        let long = body(14.0, 600.0);
        let font = body(13.0, 400.0);
        let lasts = span_said(span, lang);
        let lasts_w = frame.measure(&lasts, long) + 2.0;
        frame.text(&lasts, long, p.text, bar.x, frame.line_in(long, bar.y, bar.h), lasts_w, Align::Start);
        let place = if live { lang.pick("截至现在", "Up to now").to_string() } else { format!("{} – {}", moment(from, from, till, lang), moment(till, from, till, lang)) };
        frame.text(&place, font, p.text2, bar.x + lasts_w + 10.0, frame.line_in(font, bar.y, bar.h), (bar.w / 2.0 - lasts_w).max(0.0), Align::Start);
        let label = lang.pick("现在", "Now");
        let now_w = frame.measure(label, font) + 24.0 + 20.0;
        let b = Rect { x: bar.x + bar.w - now_w, y: bar.y, w: now_w, h: bar.h };
        // (Where the range ends now already, there to be seen and not to be pressed.)
        controls::button(frame, &p.window, b, Weight::Plain, if live { (0.0, 1.0) } else { self.button_look(Target::Now) }, |frame, ink| {
            let ink = if live { p.text3 } else { ink };
            frame.text(label, font, ink, b.x + 12.0, frame.line_in(font, b.y, b.h), now_w, Align::Start);
            frame.icon(Icon::ArrowRightToLine, Point { x: b.x + b.w - 12.0 - 7.0, y: b.y + b.h / 2.0 }, 14.0, ink);
        });
        if !live {
            self.spot(b, Target::Now);
        }
        let told_right = b.x - 14.0;
        // The list on the left, the chart on the right.
        let top = bar.y + bar.h + 16.0;
        // (Under it the time along it, and the day's strip.)
        let foot = 4.0 + 16.0 + 6.0 + STRIP_H;
        let area_h = (inner.y + inner.h - foot - top).max(120.0);
        let table = Rect { x: inner.x, y: top, w: TABLE_W.min(inner.w * 0.5), h: area_h };
        let plot_x = table.x + table.w + 18.0;
        let plot_w = (inner.x + inner.w - plot_x).max(60.0);
        self.plot = Rect { x: plot_x, y: top, w: plot_w, h: area_h };
        // (Taken out while drawn, given back at the end: the targets are spotted as the rows are drawn.)
        let Some(looked) = self.looked.take() else {
            // (Nothing of a chart or a list to press on or scroll meanwhile.)
            self.plot = Rect::default();
            self.list = Rect::default();
            self.row_tops.clear();
            // (A paired PC's, till it first answers.)
            if self.remote.is_some() {
                let said = match lang {
                    Lang::Zh => format!("正在读取 {} 的历史记录", self.pc_name()),
                    Lang::En => format!("Reading the history of {}", self.pc_name()),
                };
                frame.text(&said, body(13.0, 400.0), p.text2, inner.x, frame.line_in(body(13.0, 400.0), top + 8.0, 20.0), inner.w, Align::Start);
            }
            self.moves_every = None;
            self.strip = Rect::default();
            return;
        };
        // The limits' lanes kept, under the chart.
        let lanes: Vec<bool> = [true, false].into_iter().filter(|cpu| looked.lanes[usize::from(!*cpu)]).collect();
        let chart_h = (area_h - lanes.len() as f32 * LANE_H).max(60.0);
        let kept = looked.kept.clone();
        if !on && !looked.any || kept.is_empty() {
            let said = if on { lang.pick("尚无记录。Glance 运行时会每秒记录一次。", "Nothing recorded yet. Glance records every second while it runs.") } else { lang.pick("记录已关闭。", "Recording is off.") };
            frame.text(said, body(13.0, 400.0), p.text2, inner.x, frame.line_in(body(13.0, 400.0), top + 8.0, 20.0), inner.w, Align::Start);
            // (Nothing of a chart or a list to press on, scroll or come to with the keyboard.)
            (self.plot, self.list, self.strip) = (Rect::default(), Rect::default(), Rect::default());
            self.row_tops.clear();
            self.moves_every = None;
            self.looked = Some(looked);
            return;
        }
        // (Its columns as they were asked: drawn where they are in the range shown till what is asked now comes.)
        let bucket_s = looked.ask.bucket_s;
        let stops: Vec<Stop> = looked.stops.iter().map(|(stop, ..)| stop.clone()).collect();
        // (A range that ends now slides on as the second goes, by a quarter of a pixel a frame at most, as the panel's
        // charts creep: drawn again as soon as it has moved so far, where that is within the second it is read in.)
        let live = till > at;
        let shift = if live { part } else { 0.0 };
        let quarter_pixel = span as f32 / plot_w / 4.0;
        self.moves_every = (live && quarter_pixel < 1.0).then(|| Duration::from_secs_f32(quarter_pixel));
        let summary = &looked.summary;
        // The second the values are told of: under the pointer (as the chart draws it there), else the range's last.
        let under = self.pointer.filter(|(x, y)| self.pick.is_none() && self.held.is_none() && *x >= plot_x && *x < plot_x + plot_w && *y >= top && *y < top + area_h).map(|(x, _)| (from + (((x - plot_x) / plot_w) * span as f32 + shift) as u32).min(till - 1));
        let told = match under {
            Some(second) => looked.at(second),
            None => looked.last.clone(),
        };
        let told = told.as_ref();
        let told_at = under.or(told.map(|second| second.at));
        if let Some(second) = told_at {
            let said = match under {
                None if till > at => format!("{} {}", lang.pick("现在", "Now"), clock(second, true)),
                None if stops.iter().any(|stop| stop.last == Some(second)) => format!("{} {}", lang.pick("重启前最后一次读数", "Last readings before the restart"), clock(second, true)),
                _ => clock(second, true),
            };
            let font = body(13.0, 400.0);
            let w = frame.measure(&said, font) + 2.0;
            frame.text(&said, font, p.text2, told_right - w, frame.line_in(font, bar.y, bar.h), w, Align::Start);
        }
        let colours = line_colours(p);
        // (Those chosen the range kept readings of, in the list's order.)
        let lines: Vec<Field> = GROUPS.iter().flat_map(|(.., fields)| fields.iter().copied()).filter(|field| self.lines.contains(field) && kept.contains(field)).collect();
        let colour_of = |field: Field| lines.contains(&field).then(|| colours[place_in_group(field)]);

        // The list: a head, then each group's readings kept, the limits after.
        let small = body(12.0, 400.0);
        let tiny = body(11.0, 400.0);
        let cols = table_columns(table);
        // (The values' column headed by the second they are of: "now" only where they are the present's, else its time,
        // the second under the pointer or a range's last before the present. Headed "now" there, a range of the past
        // looked as if what it told had stopped changing.)
        let of_when = match told_at {
            Some(second) if under.is_some() || till <= at => clock(second, true),
            _ => lang.pick("当前", "Now").to_string(),
        };
        let head = [lang.pick("读数", "Reading"), of_when.as_str(), lang.pick("最低", "Min"), lang.pick("平均", "Avg"), lang.pick("最高", "Max")];
        frame.text(head[0], tiny, p.text3, cols.name, frame.line_in(tiny, table.y, HEAD_H), 80.0, Align::Start);
        for (at, said) in head[1..].iter().enumerate() {
            let (x, w) = cols.numbers[at];
            frame.text(said, tiny, p.text3, x, frame.line_in(tiny, table.y, HEAD_H), w, Align::End);
        }
        let list = Rect { x: table.x, y: table.y + HEAD_H, w: table.w, h: table.h - HEAD_H };
        self.list = list;
        let mut rows: Vec<Row> = Vec::new();
        for (zh, en, fields) in GROUPS {
            let fields: Vec<Field> = fields.iter().copied().filter(|field| kept.contains(field)).collect();
            if fields.is_empty() {
                continue;
            }
            rows.push(Row::Group(lang.pick(zh, en)));
            rows.extend(fields.into_iter().map(Row::Reading));
        }
        if !lanes.is_empty() {
            rows.push(Row::Group(lang.pick("限速原因", "Limits")));
            rows.extend(lanes.iter().map(|cpu| Row::Limit(*cpu)));
        }
        let whole: f32 = rows.iter().map(Row::height).sum();
        self.list_most = (whole - list.h).max(0.0);
        self.scroll_to = self.scroll_to.clamp(0.0, self.list_most);
        self.scroll = self.scroll.clamp(0.0, self.list_most);
        self.row_tops.clear();
        let mut down = 0.0;
        for row in &rows {
            if let Row::Reading(field) = row {
                self.row_tops.push((*field, down));
            }
            down += row.height();
        }
        frame.clip(list.x, list.y, list.w, list.h);
        let mut y = list.y - self.scroll;
        let value_font = body(12.5, 600.0);
        for row in &rows {
            let h = row.height();
            if y + h >= list.y && y <= list.y + list.h {
                match *row {
                    Row::Group(name) => frame.text(name, tiny, p.text3, cols.name - 22.0, frame.line_in(tiny, y + 6.0, h - 6.0), 200.0, Align::Start),
                    Row::Reading(field) => {
                        let b = Rect { x: table.x, y, w: table.w - 10.0, h: h - 2.0 };
                        let colour = colour_of(field);
                        // (Its mark tells it is on the chart: the row is lit under the pointer alone.)
                        fill(frame, p.hover.alpha(self.button_look(Target::Row(field)).0), b.x, b.y, b.w, b.h, 4.0);
                        // Its mark: filled in its line's colour where it is on the chart, an empty box where not.
                        let m = Rect { x: table.x + 8.0, y: y + (h - 12.0) / 2.0 - 1.0, w: 12.0, h: 12.0 };
                        match colour {
                            Some(colour) => fill(frame, colour, m.x, m.y, m.w, m.h, 3.0),
                            None => frame.stroke_rounded(Fill::Solid(p.text3), m.x + 0.75, m.y + 0.75, m.w - 1.5, m.h - 1.5, 2.5, 1.5),
                        }
                        let (name, unit, decimals, per) = chart_of(field, lang);
                        frame.text(name, small, p.text, cols.name, frame.line_in(small, y, h - 2.0), cols.numbers[0].0 - cols.name - 4.0, Align::Start);
                        let said = |value: Option<f32>| value.map_or("—".to_string(), |value| format!("{:.decimals$}", value / per));
                        let (now_x, now_w) = cols.numbers[0];
                        let unit_w = UNIT_W;
                        frame.text(unit, tiny, p.text3, now_x + now_w - unit_w + 2.0, frame.line_in(tiny, y + 1.0, h - 2.0), unit_w, Align::Start);
                        frame.text(&said(told.and_then(|second| second.get(field))), value_font, p.text, now_x, frame.line_in(value_font, y, h - 2.0), now_w - unit_w, Align::End);
                        let stat = summary.stats[field as usize];
                        for (at, value) in [stat.map(|s| s.least), stat.map(|s| (s.sum / s.count as f64) as f32), stat.map(|s| s.most)].into_iter().enumerate() {
                            let (x, w) = cols.numbers[at + 1];
                            frame.text(&said(value), small, p.text2, x, frame.line_in(small, y, h - 2.0), w, Align::End);
                        }
                        let visible = Rect { x: b.x, y: b.y.max(list.y), w: b.w, h: (b.y + b.h).min(list.y + list.h) - b.y.max(list.y) };
                        if visible.h > 0.0 {
                            self.spot(visible, Target::Row(field));
                        }
                    }
                    Row::Limit(cpu) => {
                        // (No box to tick before it: from where its group's name begins, not after a box's room.)
                        frame.text(if cpu { "CPU" } else { "GPU" }, small, p.text, cols.name - 22.0, frame.line_in(small, y, h - 2.0), 120.0, Align::Start);
                        let now_limit = told.and_then(|second| if cpu { second.cpu_limit } else { second.gpu_limit });
                        let (now_x, now_w) = cols.numbers[0];
                        frame.text(limit_said(now_limit, lang), value_font, now_limit.and_then(|limit| limit_colours(p, limit).map(|(hue, _)| hue)).unwrap_or(p.text2), now_x, frame.line_in(value_font, y, h - 2.0), now_w - UNIT_W, Align::End);
                    }
                }
            }
            y += h;
        }
        frame.unclip();
        // A thin scroll thumb, as the disk organizer's list has (held and dragged to scroll).
        if let Some(thumb) = self.thumb() {
            let lit = if self.thumb_held.is_some() { 1.0 } else { self.button_look(Target::Thumb).0 };
            fill(frame, p.rule.mix(p.text3, lit), thumb.x, thumb.y, thumb.w, thumb.h, 2.0);
            self.spot(Rect { x: thumb.x - 3.0, w: thumb.w + 6.0, ..thumb }, Target::Thumb);
        }

        // The charts, one for each group with a line chosen (see `panes`), one over another in the chart's height, all
        // along the same time: a few rules across each, each line over its range in the time shown (lines of one unit
        // over the range of them all, see `shared_ranges`), its first washed under; each named where there are more.
        let panes = panes(&lines, lang);
        let rooms = pane_rooms(top, chart_h, panes.len().max(1));
        // (Another range chosen: the chart shown goes, and its own comes in its place. See `turn`.)
        let clear = match self.turning.as_ref().and_then(|(swap, _)| swap.at(self.now)) {
            Some(Swapping::Out { opacity, .. } | Swapping::In { opacity, .. }) => opacity,
            None => 1.0,
        };
        frame.faded(clear, || {
        let named_panes = panes.len() > 1;
        // (Seconds told from the range's first: as many since 1970 are more than an `f32` holds to the second. What slid
        // past the chart's left is cut off.)
        let x_of = |since: f32| plot_x + (since - shift) / span as f32 * plot_w;
        let bucket_at = |bucket: usize| ((summary.first + bucket as u32) as i64 * bucket_s as i64 - from as i64) as f32;
        for &(pane_top, pane_h) in &rooms {
            for rule in 1..4 {
                frame.fill(p.rule, plot_x, pane_top + pane_h * rule as f32 / 4.0, plot_w, 1.0);
            }
            frame.fill(p.rule, plot_x, pane_top + pane_h - 1.0, plot_w, 1.0);
        }
        frame.clip(plot_x, top - 6.0, plot_w, area_h + 6.0);
        for ((name, fields), &(pane_top, pane_h)) in panes.iter().zip(&rooms) {
            // (Its lines under its name, where it is named.)
            let (lines_top, lines_h) = if named_panes { (pane_top + PANE_SAYS, pane_h - PANE_SAYS) } else { (pane_top, pane_h) };
            let ranges = shared_ranges(fields, |field| summary.stats[field as usize].map(|stat| (stat.least, stat.most)));
            for (order, field) in fields.iter().enumerate().rev() {
                let colour = colours[place_in_group(*field)];
                let Some((least, most)) = ranges[order] else { continue };
                let pad = ((most - least) * 0.12).max(most.abs() * 0.02).max(1e-3);
                let (least, most) = (least - pad, most + pad);
                let y_of = |value: f32| lines_top + 3.0 + (1.0 - ((value - least) / (most - least)).clamp(0.0, 1.0)) * (lines_h - 7.0);
                let mut run: Vec<Point> = Vec::new();
                let mut was: Option<(f32, u32)> = None;
                let draw = |run: &mut Vec<Point>| {
                    if run.len() > 1 {
                        if order == 0 {
                            let mut area = run.clone();
                            area.push(Point { x: run[run.len() - 1].x, y: pane_top + pane_h - 1.0 });
                            area.push(Point { x: run[0].x, y: pane_top + pane_h - 1.0 });
                            frame.fill_shape(&area, Fill::Solid(colour.alpha(if p.dark { 0.16 } else { 0.10 })));
                        }
                        frame.stroke(run, colour, if order == 0 { 2.0 } else { 1.5 });
                    } else if run.len() == 1 {
                        frame.fill_circle(colour, run[0], 1.5);
                    }
                    run.clear();
                };
                for (bucket, point) in summary.columns[*field as usize].iter().enumerate() {
                    let Some(column) = *point else { continue };
                    let (value, latest) = (column.mean, column.latest);
                    let second = bucket_at(bucket) + bucket_s as f32 / 2.0;
                    // (Joined where the seconds were not further apart than they were taken.)
                    if let Some((before, before_latest)) = was {
                        let interval = column.interval_ms as f32 / 1000.0;
                        if second - before > (bucket_s as f32).max(interval) * 1.5 + 1.0 && latest - before_latest > (interval * 1.5) as u32 + 1 {
                            draw(&mut run);
                        }
                    }
                    run.push(Point { x: x_of(second), y: y_of(value) });
                    was = Some((second, latest));
                }
                draw(&mut run);
            }
            if named_panes {
                frame.text(name, tiny, p.text2, plot_x + 6.0, frame.line_in(tiny, pane_top + 1.0, PANE_SAYS), plot_w / 2.0, Align::Start);
            }
        }
        if lines.is_empty() {
            let said = lang.pick("单击左侧的读数，将其曲线加入图中对比", "Click a reading on the left to compare its line here");
            centred(frame, said, small, p.text2, plot_x, frame.line_in(small, top, chart_h), plot_w);
        }
        // The limits' lanes: each named over its track, with how long each limit held the part back in the range (in its
        // colour, as on the track), the track filled where one did (each column with its strongest).
        let small_bold = body(12.0, 600.0);
        for (row, cpu) in lanes.iter().enumerate() {
            let lane = *cpu as usize ^ 1;
            let y = top + chart_h + LANE_ROOM + row as f32 * LANE_H;
            frame.text(if *cpu { lang.pick("CPU 限制", "CPU limit") } else { lang.pick("GPU 限制", "GPU limit") }, small_bold, p.text2, plot_x, frame.line_in(small_bold, y, LANE_LABEL), 120.0, Align::Start);
            let held: Vec<(Color, String)> = summary.held[lane].iter().filter_map(|(limit, seconds)| limit_colours(p, *limit).map(|(_, area)| (area, format!("{} {}", limit_said(Some(*limit), lang), lasted(*seconds, lang))))).collect();
            let said_x = plot_x + plot_w;
            if held.is_empty() {
                let said = if summary.read[lane] { lang.pick("未受限", "Not limited") } else { lang.pick("无读数", "Not read") };
                frame.text(said, small, p.text3, said_x - 200.0, frame.line_in(small, y, LANE_LABEL), 200.0, Align::End);
            } else {
                let widths: Vec<f32> = held.iter().map(|(_, said)| frame.measure(said, small) + 2.0).collect();
                let mut x = said_x - widths.iter().map(|w| 14.0 + w).sum::<f32>() - 14.0 * (held.len() - 1) as f32;
                for ((area, said), w) in held.iter().zip(&widths) {
                    fill(frame, *area, x, y + (LANE_LABEL - 8.0) / 2.0, 8.0, 8.0, 2.0);
                    frame.text(said, small, p.text2, x + 14.0, frame.line_in(small, y, LANE_LABEL), *w, Align::Start);
                    x += 14.0 + w + 14.0;
                }
            }
            let track = y + LANE_LABEL + 4.0;
            fill(frame, p.ground, plot_x, track, plot_w, LANE_TRACK, LANE_TRACK / 2.0);
            let column = &summary.limits[lane];
            let mut open: Option<(f32, Color)> = None;
            for bucket in 0..=column.len() {
                let colour = column.get(bucket).copied().flatten().and_then(|limit| limit_colours(p, limit)).map(|(_, area)| area);
                let x = x_of(bucket_at(bucket));
                if open.is_some_and(|(_, was)| Some(was) != colour) {
                    let (start, was) = open.take().unwrap();
                    fill(frame, was, start, track, (x - start).max(1.5), LANE_TRACK, 2.0);
                }
                if let (Some(colour), None) = (colour, open) {
                    open = Some((x, colour));
                }
            }
        }
        // The stops in the range: their gap, the line at each.
        for stop in &stops {
            let Some(last) = stop.last else { continue };
            let stopped = last + 1;
            if stopped < from || stopped > till {
                continue;
            }
            let back = stop.back.unwrap_or(till).clamp(stopped, till);
            let (x0, x1) = (x_of((stopped - from) as f32), x_of((back - from) as f32));
            frame.fill(theme.signal.alpha(0.08), x0, top, (x1 - x0).max(0.0), chart_h);
            // (Over the chart and across each lane's track, not over the lanes' words.)
            frame.stroke_dashed(&[Point { x: x0, y: top - 2.0 }, Point { x: x0, y: top + chart_h }], theme.signal, 1.5);
            for row in 0..lanes.len() {
                let track = top + chart_h + LANE_ROOM + row as f32 * LANE_H + LANE_LABEL + 4.0;
                frame.fill(theme.signal, x0 - 0.75, track - 2.0, 1.5, LANE_TRACK + 4.0);
            }
            frame.fill_circle(theme.signal, Point { x: x0, y: top - 2.0 }, 4.0);
        }
        // The second clicked, whose busiest programs are told under the chart.
        if let Some(picked) = self.picked.filter(|picked| (from..till).contains(picked)) {
            let x = x_of((picked - from) as f32 + 0.5);
            frame.fill(p.accent, x - 0.75, top, 1.5, chart_h);
            frame.fill_circle(p.accent, Point { x, y: top }, 3.5);
        }
        frame.unclip();
        // The drag, and the line under the pointer with what each line reads there.
        if let Some(pick) = self.pick {
            let (a, b) = (pick.from.min(pick.to), pick.from.max(pick.to));
            frame.fill(p.accent.alpha(0.12), plot_x + a * plot_w, top, (b - a) * plot_w, area_h);
        } else if let Some(second) = under {
            let line_x = x_of((second - from) as f32 + 0.5);
            frame.fill(p.text.alpha(0.45), line_x, top, 1.0, area_h);
            // (What the chart under the pointer reads there, beside its top.)
            let pointed = self.pointer.and_then(|(_, y)| rooms.iter().position(|&(pane_top, pane_h)| y < pane_top + pane_h + PANE_GAP)).unwrap_or(rooms.len() - 1);
            if let (Some(told), Some((_, fields))) = (told, panes.get(pointed)) {
                let top = rooms[pointed].0;
                let said: Vec<(Color, String)> = fields
                    .iter()
                    .map(|field| {
                        let (name, unit, decimals, per) = chart_of(*field, lang);
                        (colours[place_in_group(*field)], format!("{name} {} {unit}", told.get(*field).map_or("—".to_string(), |value| format!("{:.decimals$}", value / per))))
                    })
                    .collect();
                let w = said.iter().map(|(_, line)| frame.measure(line, small)).fold(frame.measure(&clock(told.at, true), tiny), f32::max) + 40.0;
                let h = 26.0 + said.len() as f32 * 18.0;
                let bx = if line_x + 12.0 + w > plot_x + plot_w { line_x - 12.0 - w } else { line_x + 12.0 };
                fill(frame, p.fly_stroke, bx - 1.0, top + 7.0, w + 2.0, h + 2.0, 7.0);
                fill(frame, p.fly, bx, top + 8.0, w, h, 6.0);
                frame.text(&clock(told.at, true), tiny, p.text2, bx + 10.0, frame.line_in(tiny, top + 12.0, 16.0), w - 20.0, Align::Start);
                for (at, (colour, line)) in said.iter().enumerate() {
                    let ly = top + 30.0 + at as f32 * 18.0;
                    fill(frame, *colour, bx + 10.0, ly + 4.0, 9.0, 9.0, 2.0);
                    frame.text(line, small, p.text, bx + 25.0, frame.line_in(small, ly, 17.0), w - 35.0, Align::Start);
                }
            }
        }
        // The time along the chart, the limits' colours, the ways to look closer.
        let axis_y = top + area_h + 4.0;
        let fine = span <= 3600;
        let end = if till > at { lang.pick("现在", "Now").to_string() } else { clock(till, fine) };
        frame.text(&clock(from, fine), small, p.text2, plot_x, frame.line_in(small, axis_y, 16.0), plot_w / 3.0, Align::Start);
        centred(frame, &clock(from + span / 2, fine), small, p.text2, plot_x + plot_w / 3.0, frame.line_in(small, axis_y, 16.0), plot_w / 3.0);
        frame.text(&end, small, p.text2, plot_x + plot_w * 2.0 / 3.0, frame.line_in(small, axis_y, 16.0), plot_w / 3.0, Align::End);
        });
        let strip_y = top + area_h + 4.0 + 16.0 + 6.0;
        // (Under the list, beside the day's strip.)
        let hints = [
            lang.pick("单击曲线查看当时最忙的程序，拖动可放大，双击回到最近 10 分钟", "Click the chart for the busiest programs, drag to zoom in"),
            lang.pick("拖动缩略条上的框可移动范围，拖动框的两边可改变范围", "Drag the box below the chart to move the range, its edges to resize it"),
        ];
        for (row, hint) in hints.iter().enumerate() {
            frame.text(hint, small, p.text3, cols.name - 20.0, frame.line_in(small, strip_y + 2.0 + row as f32 * 18.0, 16.0), table.w, Align::Start);
        }
        // (On the day's strip the lines laid over the chart, each in its colour, else the processor's use, faint.)
        let colours: Vec<Color> = looked.strip.iter().map(|line| colour_of(line.field).unwrap_or(p.text3)).collect();
        self.paint_strip(frame, p, theme, Rect { x: plot_x, y: strip_y, w: plot_w, h: STRIP_H }, &looked, &colours, at, part, self.boxed(at, self.now));
        self.looked = Some(looked);
    }

    /// The day's strip in `r`: the lines `looked` tells of (each in its colour of `colours`) drawn small over the whole
    /// day before `at` (sliding on by `part` of the next second), the time of day every six hours, a line at each stop,
    /// and the box over the range shown (`from`, till before `till`), the rest of the day dimmed.
    #[allow(clippy::too_many_arguments)]
    fn paint_strip(&mut self, frame: &Frame, p: &Palette, theme: &Theme, r: Rect, looked: &Looked, colours: &[Color], at: u32, part: f32, (from, till): (u32, u32)) {
        self.strip = r;
        fill(frame, p.ground, r.x, r.y, r.w, r.h, STRIP_RADIUS);
        let day_from = at + 1 - SECONDS;
        let x_of = |second: u32| r.x + ((second as f32 - day_from as f32) - part) / SECONDS as f32 * r.w;
        frame.clip(r.x, r.y, r.w, r.h);
        // (Each over its range in the day, lines of one unit over the range of them all, as on the chart.)
        let fields: Vec<Field> = looked.strip.iter().map(|line| line.field).collect();
        let ranges = shared_ranges(&fields, |field| looked.strip.iter().find(|line| line.field == field).filter(|line| line.least.is_finite()).map(|line| (line.least, line.most)));
        for ((line, colour), range) in looked.strip.iter().zip(colours).zip(ranges) {
            let Some((least, most)) = range else { continue };
            let colour = *colour;
            let spread = (most - least).max(1e-3);
            let y_of = |value: f32| r.y + r.h - 5.0 - (value - least) / spread * (r.h - 18.0);
            let mut run: Vec<Point> = Vec::new();
            for (at, mean) in line.means.iter().enumerate() {
                match mean {
                    Some(value) => run.push(Point { x: x_of((line.first + at as u32) * line.bucket_s + line.bucket_s / 2), y: y_of(*value) }),
                    None if run.len() > 1 => frame.stroke(&std::mem::take(&mut run), colour, 1.0),
                    None => run.clear(),
                }
            }
            if run.len() > 1 {
                frame.stroke(&run, colour, 1.0);
            }
        }
        // The time of day at each sixth hour (by this PC's clock, whatever its zone is off by).
        let tiny = body(10.0, 400.0);
        let start = local_time(day_from);
        let mut hour = day_from + 3600 - (start.wMinute as u32 * 60 + start.wSecond as u32);
        let mut of_day = (start.wHour as u32 + 1) % 24;
        while hour < at {
            let x = x_of(hour);
            if of_day % 6 == 0 && x > r.x + 4.0 && x < r.x + r.w - 40.0 {
                frame.text(&clock(hour, false), tiny, p.text3, x + 3.0, frame.line_in(tiny, r.y + 2.0, 14.0), 40.0, Align::Start);
            }
            hour += 3600;
            of_day = (of_day + 1) % 24;
        }
        for (stop, ..) in &looked.stops {
            let Some(last) = stop.last.filter(|last| *last + 1 >= day_from) else { continue };
            frame.fill(theme.signal, x_of(last + 1) - 0.75, r.y + 2.0, 1.5, r.h - 4.0);
        }
        // The box over the range shown, at least so wide that it is seen and held; the rest dimmed.
        let (a, b) = (x_of(from).max(r.x), x_of(till).min(r.x + r.w));
        let w = (b - a).max(6.0);
        let a = a.min(r.x + r.w - w);
        frame.fill(p.card.alpha(0.55), r.x, r.y, a - r.x, r.h);
        frame.fill(p.card.alpha(0.55), a + w, r.y, r.x + r.w - a - w, r.h);
        frame.unclip();
        fill(frame, p.accent.alpha(0.10), a, r.y, w, r.h, STRIP_RADIUS - 1.0);
        frame.stroke_rounded(Fill::Solid(p.accent), a + 0.75, r.y + 0.75, w - 1.5, r.h - 1.5, STRIP_RADIUS - 1.0, 1.5);
        // (Its ends' handles where it is wide enough for two: on a narrower box they would run into one.)
        if w >= 16.0 {
            fill(frame, p.accent, a - 1.0, r.y + r.h / 2.0 - 9.0, 4.0, 18.0, 2.0);
            fill(frame, p.accent, a + w - 3.0, r.y + r.h / 2.0 - 9.0, 4.0, 18.0, 2.0);
        }
    }

    /// The busiest programs' card in `r`, `rows` of them: those of the five seconds clicked on the chart (else the latest
    /// in the range shown), or over the range shown, as its switch chooses, each with what it used of the processor,
    /// memory, disk and graphics, it being `at`.
    #[allow(clippy::too_many_arguments)]
    fn paint_programs(&mut self, frame: &Frame, p: &Palette, r: Rect, at: u32, rows: usize) {
        let lang = self.lang;
        Self::card(frame, p, r);
        let inner = Rect { x: r.x + 18.0, y: r.y, w: r.w - 36.0, h: r.h };
        let (from, till) = self.bounds(at);
        // What is told: the moment's five seconds (the one clicked where it is in the range, else the latest kept in it),
        // or the range's (see `looked::look`), as last made.
        let (told, mut programs, any) = self.looked.as_ref().map_or((None, Vec::new(), false), |looked| (looked.moment, looked.programs.clone(), looked.moments));
        let title_font = body(14.0, 600.0);
        let font = body(13.0, 400.0);
        let tiny = body(11.0, 400.0);
        let title = lang.pick("最忙的程序", "Busiest programs");
        let title_w = frame.measure(title, title_font) + 2.0;
        frame.text(title, title_font, p.text, inner.x, frame.line_in(title_font, r.y + 12.0, 24.0), title_w, Align::Start);
        let when = if self.over_range {
            match lang {
                Lang::Zh => format!("{} – {} 的平均", moment(from, from, till, lang), moment(till, from, till, lang)),
                Lang::En => format!("Average, {} – {}", moment(from, from, till, lang), moment(till, from, till, lang)),
            }
        } else {
            match (told, self.picked.filter(|picked| (from..till).contains(picked))) {
                (Some(told), _) => match lang {
                    Lang::Zh => format!("{} 起 5 秒的平均", clock(told, true)),
                    Lang::En => format!("Average of the 5 seconds from {}", clock(told, true)),
                },
                (None, Some(picked)) => match lang {
                    Lang::Zh => format!("{} 没有记录", clock(picked, true)),
                    Lang::En => format!("Nothing recorded at {}", clock(picked, true)),
                },
                (None, None) => String::new(),
            }
        };
        frame.text(&when, font, p.text2, inner.x + title_w + 12.0, frame.line_in(font, r.y + 12.0, 24.0), inner.w / 2.0, Align::Start);
        // The switch between the moment and the range, as two segments.
        let labels = [(false, lang.pick("此刻", "Moment")), (true, lang.pick("所显示的范围", "Range shown"))];
        let widths: Vec<f32> = labels.iter().map(|(_, label)| frame.measure(label, font) + 24.0).collect();
        let whole = widths.iter().sum::<f32>() + 4.0;
        let (left, cy) = (inner.x + inner.w - whole, r.y + 24.0);
        controls::segments(frame, &p.window, left, cy, whole);
        let (to_x, to_w) = if self.over_range { (2.0 + widths[0], widths[1]) } else { (2.0, widths[0]) };
        let slide = (motion::STANDARD, motion::MOVE);
        let (thumb_x, thumb_w) = (self.way("programs x", to_x, slide), self.way("programs w", to_w, slide));
        controls::segment_chosen(frame, &p.window, left + thumb_x, cy, thumb_w);
        let mut x = left + 2.0;
        for ((over, label), w) in labels.iter().zip(&widths) {
            let b = Rect { x, y: cy - 14.0, w: *w, h: 28.0 };
            let chosen = self.over_range == *over;
            let lit = if chosen { 0.0 } else { self.button_look(Target::Programs(*over)).0 };
            controls::segment_lit(frame, &p.window, b.x, cy, b.w, lit);
            centred(frame, label, font, if chosen { p.text } else { p.text2.mix(p.text, lit) }, b.x, frame.line_in(font, b.y, b.h), b.w);
            self.spot(b, Target::Programs(*over));
            x += w;
        }
        // The table: each program's name, then what it used, right-aligned.
        let head_y = r.y + PROGRAMS_TOP;
        let right = inner.x + inner.w;
        let columns: [(&str, f32); 4] = [("CPU", 70.0), (lang.pick("内存", "Memory"), 90.0), (lang.pick("读写", "Disk"), 100.0), ("GPU", 70.0)];
        let mut column_x = Vec::new();
        let mut x = right;
        for (_, w) in columns.iter().rev() {
            x -= w;
            column_x.push(x);
        }
        column_x.reverse();
        // Each column's head: the table ordered by it as it is pressed, the one it is ordered by told by its mark.
        let (by, rising) = self.programs_by;
        let heads = std::iter::once((By::Name, lang.pick("程序", "Program"), inner.x, 120.0, false)).chain(By::COLUMNS.iter().zip(columns.iter().zip(&column_x)).map(|(by, ((said, w), x))| (*by, *said, *x, *w, true)));
        for (column, said, x, w, right) in heads {
            let chosen = column == by;
            let said_w = frame.measure(said, tiny);
            let mark = if chosen { 12.0 } else { 0.0 };
            let (text_x, mark_x) = if right { (x + w - said_w, x + w - said_w - mark) } else { (x, x + said_w + 2.0) };
            let spot = Rect { x: text_x.min(mark_x) - 6.0, y: head_y, w: said_w + mark + 12.0, h: PROGRAMS_HEAD };
            fill(frame, p.hover.alpha(self.button_look(Target::ProgramsBy(column)).0), spot.x, spot.y, spot.w, spot.h, 4.0);
            frame.text(said, tiny, if chosen { p.text } else { p.text3 }, text_x, frame.line_in(tiny, head_y, PROGRAMS_HEAD), said_w + 1.0, Align::Start);
            if chosen {
                frame.icon(if rising { Icon::ChevronUp } else { Icon::ChevronDown }, Point { x: mark_x + mark / 2.0, y: head_y + PROGRAMS_HEAD / 2.0 }, 10.0, p.text2);
            }
            self.spot(spot, Target::ProgramsBy(column));
        }
        by.order(&mut programs, rising);
        let rows_y = head_y + PROGRAMS_HEAD;
        if programs.is_empty() {
            let said = if !any { lang.pick("尚无记录。Glance 运行时会每 5 秒记录一次。", "Nothing recorded yet. Glance records every 5 seconds while it runs.") } else { lang.pick("此范围内没有记录。", "Nothing recorded in this range.") };
            frame.text(said, font, p.text2, inner.x, frame.line_in(font, rows_y, PROGRAMS_ROW), inner.w, Align::Start);
            return;
        }
        for (row, program) in programs.iter().take(rows).enumerate() {
            let y = rows_y + row as f32 * PROGRAMS_ROW;
            if row > 0 {
                frame.fill(p.rule, inner.x, y, inner.w, 1.0);
            }
            // Its program's picture, as File Explorer shows it (where it was found while it ran; nothing till it is made),
            // then its name. One with no program of its own on the disk (the system's own: System, Registry), a window's
            // mark, as Task Manager shows them.
            let side = 18.0;
            let picture_y = y + (PROGRAMS_ROW - side) / 2.0;
            match crate::busiest::path_of(&program.name) {
                Some(path) => {
                    if let Some(picture) = crate::station::thumbs::icon(std::path::Path::new(&path), crate::ui::view::APP_PIXELS) {
                        frame.picture(&picture, inner.x, picture_y, side, side, 0.0, 1.0);
                    }
                }
                None => frame.icon(Icon::AppWindow, Point { x: inner.x + side / 2.0, y: picture_y + side / 2.0 }, side - 2.0, p.text3),
            }
            let name_x = inner.x + side + 10.0;
            frame.text(&program.name, font, p.text, name_x, frame.line_in(font, y, PROGRAMS_ROW), column_x[0] - name_x - 12.0, Align::Start);
            let values = [format!("{:.1}%", program.cpu), bytes_said(program.mem as f64), format!("{}/s", bytes_said(program.io as f64)), program.gpu.map_or("—".to_string(), |gpu| format!("{gpu:.0}%"))];
            for ((value, (_, w)), x) in values.iter().zip(&columns).zip(&column_x) {
                frame.text(value, font, p.text, *x, frame.line_in(font, y, PROGRAMS_ROW), *w, Align::End);
            }
        }
    }

    /// The day's strip's box's ends (px), as it is drawn, it being `at`.
    fn box_ends(&self, at: u32) -> (f32, f32) {
        let (from, till) = self.bounds(at);
        let r = self.strip;
        let day_from = at + 1 - SECONDS;
        let x_of = |second: u32| r.x + (second as f32 - day_from as f32) / SECONDS as f32 * r.w;
        let (a, b) = (x_of(from).max(r.x), x_of(till).min(r.x + r.w));
        let w = (b - a).max(6.0);
        let a = a.min(r.x + r.w - w);
        (a, a + w)
    }

    fn over_strip(&self, x: f32, y: f32) -> bool {
        let r = self.strip;
        r.w > 0.0 && x >= r.x - STRIP_GRAB && x < r.x + r.w + STRIP_GRAB && y >= r.y && y < r.y + r.h
    }

    /// What the pointer would take hold of on the day's strip, at (`x`, `y`): an end of its box, the box, or the day
    /// about it (the box brought there).
    fn grip_at(&self, x: f32, y: f32, at: u32) -> Option<Option<Grip>> {
        if !self.over_strip(x, y) {
            return None;
        }
        let (a, b) = self.box_ends(at);
        Some(if (x - a).abs() < STRIP_GRAB && (x - a).abs() <= (x - b).abs() {
            Some(Grip::From)
        } else if (x - b).abs() < STRIP_GRAB {
            Some(Grip::Till)
        } else if x > a && x < b {
            Some(Grip::Whole)
        } else {
            None
        })
    }

    /// The pointer's shape on the page: a two-way arrow at an end of the day's strip's box, a hand over the strip.
    pub fn cursor(&self) -> Option<Cursor> {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        let grip = match self.held {
            Some(held) => Some(held.grip),
            None => self.grip_at(self.pointer?.0, self.pointer?.1, at)?,
        };
        Some(if matches!(grip, Some(Grip::From | Grip::Till)) { Cursor::Resize } else { Cursor::Hand })
    }

    /// The list's scroll thumb, as it is scrolled now: none where it all shows.
    fn thumb(&self) -> Option<Rect> {
        let list = self.list;
        if self.list_most <= 0.5 || list.h <= 0.0 {
            return None;
        }
        let whole = list.h + self.list_most;
        let h = (list.h * list.h / whole).max(24.0);
        let y = list.y + (self.scroll / self.list_most).clamp(0.0, 1.0) * (list.h - h);
        Some(Rect { x: list.x + list.w - 4.0, y, w: 4.0, h })
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        // (Told where it was as the keyboard was used: it has not moved since.)
        if self.pointer_was == Some((x, y)) {
            return;
        }
        self.pointer_was = None;
        self.keyboard = false;
        self.pointer = Some((x, y));
        // The strip's box held: moved, or an end of it, as far as the pointer went (within the day, and at least the
        // shortest range long).
        if let Some(held) = self.held {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
            let moved = ((x - held.x) / self.strip.w.max(1.0) * SECONDS as f32).round() as i64;
            self.look(View::of(dragged(held, moved, now), now));
        }
        // The list's thumb held: the list scrolled as far as it is dragged.
        if let (Some(held), Some(thumb)) = (self.thumb_held, self.thumb()) {
            self.scroll = ((y - held - self.list.y) / (self.list.h - thumb.h).max(1.0)).clamp(0.0, 1.0) * self.list_most;
            self.scroll_to = self.scroll;
        }
        if let Some(pick) = &mut self.pick {
            pick.to = ((x - self.plot.x) / self.plot.w).clamp(0.0, 1.0);
        }
        self.next_frame = Instant::now();
    }

    pub fn left(&mut self) {
        self.pointer = None;
        self.next_frame = Instant::now();
    }

    fn over_plot(&self, x: f32, y: f32) -> bool {
        x >= self.plot.x && x < self.plot.x + self.plot.w && y >= self.plot.y && y < self.plot.y + self.plot.h
    }

    pub fn pressed(&mut self, x: f32, y: f32, double: bool) {
        self.pointer = Some((x, y));
        self.next_frame = Instant::now();
        self.pointer_was = None;
        self.keyboard = false;
        self.focus.clear();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        if let Some(grip) = self.grip_at(x, y, now) {
            // (Pressed on the day beside the box: the box brought there, its middle under the pointer, and held.)
            let grip = grip.unwrap_or_else(|| {
                let (from, till) = self.bounds(now);
                let span = till - from;
                let day_from = now + 1 - SECONDS;
                let middle = day_from as f32 + ((x - self.strip.x) / self.strip.w).clamp(0.0, 1.0) * SECONDS as f32;
                let till = (middle as u32 + span / 2).clamp(day_from + span, now + 1);
                self.look(View::of((till - span, till), now));
                Grip::Whole
            });
            let (from, till) = self.bounds(now);
            self.held = Some(Held { grip, x, from, till });
            return;
        }
        if self.over_plot(x, y) {
            if double {
                self.turn(View::LAST);
                self.pick = None;
            } else {
                let at = ((x - self.plot.x) / self.plot.w).clamp(0.0, 1.0);
                self.pick = Some(Pick { from: at, to: at });
            }
            return;
        }
        self.pressed = self.hot();
        if self.pressed == Some(Target::Thumb) {
            self.thumb_held = self.thumb().map(|thumb| y - thumb.y);
        }
    }

    pub fn released(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
        self.next_frame = Instant::now();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        if self.held.take().is_some() {
            return;
        }
        if let Some(pick) = self.pick.take() {
            // (A press let go of where it was is no drag.)
            if (pick.to - pick.from).abs() * self.plot.w < 4.0 {
                // A click: the busiest programs of the second under it told.
                let (from, till) = self.bounds(now);
                self.picked = Some((from + (pick.to * (till - from) as f32) as u32).min(till - 1));
                self.over_range = false;
            } else {
                let (from, till) = self.bounds(now);
                let span = (till - from) as f32;
                let a = from + (pick.from.min(pick.to) * span).floor() as u32;
                let b = from + (pick.from.max(pick.to) * span).ceil() as u32;
                self.turn(View::of(widened(a, b, now), now));
            }
            return;
        }
        let pressed = self.pressed.take();
        if self.thumb_held.take().is_some() {
            return;
        }
        if pressed.is_none() || pressed != self.hot() {
            return;
        }
        self.act(pressed.unwrap(), now);
    }

    /// What `target` does as it is pressed, it being `now`.
    fn act(&mut self, target: Target, now: u32) {
        self.next_frame = Instant::now();
        match target {
            Target::Switch => self.flip = true,
            Target::Programs(over) => self.over_range = over,
            Target::ProgramsBy(by) => {
                let (was, rising) = self.programs_by;
                self.programs_by = (by, if was == by { !rising } else { by.rising_first() });
            }
            Target::Stop(last) => self.turn(View::before(last)),
            Target::Now => {
                let (from, till) = self.range_chosen().bounds(now);
                self.turn(View { from: 0, till: till - from, live: true });
            }
            Target::Row(field) => self.choose(field),
            Target::Thumb => {}
            // (The busiest programs of the middle of the range told, as a click there tells of them.)
            Target::Chart => {
                let (from, till) = self.bounds(now);
                self.picked = Some(from + (till - from) / 2);
                self.over_range = false;
            }
            Target::Pcs => self.menu = Some(std::iter::once(None).chain(crate::ui::disk::viewable().into_iter().map(|(pc, _)| Some(pc))).collect()),
            Target::Retry => {
                if let Some(remote) = self.remote.as_mut() {
                    remote.unread = None;
                    remote.asked = None;
                }
            }
            Target::ViewLocal => self.choose_pc(None),
        }
    }

    /// A reading's line laid over its group's chart, or taken off where it is.
    fn choose(&mut self, field: Field) {
        match self.lines.iter().position(|one| *one == field) {
            Some(at) => {
                self.lines.remove(at);
            }
            None => self.lines.push(field),
        }
        self.lines_changed = true;
    }

    /// The wheel turned `delta` over the charts: closer for each notch up, about the second under the pointer.
    /// (At (`x`, `y`): where the pointer is, though the keyboard was used since it moved.)
    pub fn wheel(&mut self, delta: i16, (x, y): (f32, f32)) {
        // (Over the list: the list scrolled, two rows a notch, the page once the list is at its end that way.)
        if x >= self.list.x && x < self.list.x + self.list.w && y >= self.list.y && y < self.list.y + self.list.h {
            let scroll = (self.scroll_to - delta as f32 / 120.0 * ROW_H * 2.0).clamp(0.0, self.list_most);
            if scroll != self.scroll_to {
                self.scroll_to = scroll;
                self.next_frame = Instant::now();
                return;
            }
            self.scroll_page(-delta as f32 / 120.0 * NOTCH);
            return;
        }
        if !self.over_plot(x, y) {
            // (Elsewhere: the page scrolled, where it is taller than the window.)
            self.scroll_page(-delta as f32 / 120.0 * NOTCH);
            return;
        }
        self.zoom(((x - self.plot.x) / self.plot.w).clamp(0.0, 1.0) as f64, delta as f64 / 120.0);
    }

    /// The page scrolled `by` as many DIPs down.
    fn scroll_page(&mut self, by: f32) {
        self.page_to = (self.page_to + by).clamp(0.0, self.page_most);
        self.next_frame = Instant::now();
    }

    /// The range made shorter by `notches` of the wheel (longer, less than none), about what is `share` of the way
    /// along it.
    fn zoom(&mut self, share: f64, notches: f64) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        let (from, till) = self.range_chosen().bounds(now);
        let span = (till - from) as f64;
        let about = from as f64 + share * span;
        let to_span = (span * 0.8f64.powf(notches)).clamp(SHORTEST as f64, SECONDS as f64);
        // (A range that follows the present goes on following it, made shorter or longer up to it: what is under the
        // pointer slides on in any case. One that does not, about what is under the pointer.)
        if self.range_chosen().live {
            self.look(View { from: 0, till: to_span.round() as u32, live: true });
            self.next_frame = Instant::now();
            return;
        }
        let a = (about - share * to_span).round().max(0.0) as u32;
        self.look(View::of(widened(a, a + to_span.round() as u32, now), now));
        self.next_frame = Instant::now();
    }

    /// Esc: back to the last ten minutes, where another range is shown (whether it was).
    pub fn escape(&mut self) -> bool {
        self.pick = None;
        self.held = None;
        if self.range_chosen() == View::LAST {
            return false;
        }
        self.turn(View::LAST);
        true
    }

    /// Shown with made-up `seconds` and what Windows is said to have logged, not what was kept (for pictures).
    #[cfg(test)]
    pub fn pretend(&mut self, seconds: Vec<Second>, restarts: Vec<Restart>, errors: Vec<HardwareError>, at: u32) {
        self.reading_log = None;
        self.turn += 1;
        self.seconds = seconds;
        self.logged = (restarts, errors);
        self.read_at = Some(Instant::now() + Duration::from_secs(3600));
        self.stops = stops_of(&self.seconds, &self.logged.0, &self.logged.1).into_iter().filter(|stop| stop.logged + SECONDS > at).collect();
        self.view = self.stops.iter().rev().find_map(|stop| stop.last).map_or(View::LAST, View::before);
        self.pick = None;
        self.chosen = false;
    }

    /// Made-up busiest programs, and the second clicked (for pictures).
    #[cfg(test)]
    pub fn pretend_programs(&mut self, moments: Vec<Moment>, picked: Option<u32>) {
        self.moments = moments;
        self.picked = picked;
        self.turn += 1;
    }

    /// The readings `fields` chosen in turn (for pictures).
    #[cfg(test)]
    pub fn pretend_chosen(&mut self, fields: &[Field]) {
        self.lines.clear();
        for field in fields {
            self.choose(*field);
        }
    }

    /// Shown as the paired PC `pc`'s (by its fingerprint, its name where it is not paired), as it answered: whether it
    /// records and what it showed of the range it is asked now (made of what this page pretends was kept), or why it
    /// did not answer; its picker's menu open or not (for pictures).
    #[cfg(test)]
    pub fn pretend_remote(&mut self, pc: &str, answer: Result<bool, Unread>, menu: bool, at: u32) {
        let (asks, _) = mpsc::channel();
        let ask = self.ask(at, chart_w(1180.0 - PAGE_X - 36.0));
        let looked = look(&self.seconds, &self.moments, &self.stops, &ask);
        self.pc = Some(pc.to_string());
        self.remote = Some(Remote { asks, newest: Arc::new(AtomicU64::new(0)), came: Arc::new(Mutex::new(None)), wanted: Arc::new(AtomicBool::new(false)), asked: Some((ask, Instant::now() + Duration::from_secs(3600))), waiting: false, recording: answer.ok(), unread: answer.err() });
        self.looked = Some(Looked { any: answer.is_ok() || looked.any, ..looked });
        if answer == Ok(false) {
            self.looked = self.looked.take().map(|looked| Looked { any: false, ..looked });
        }
        self.menu = menu.then(|| vec![None, Some(pc.to_string())]);
    }

    /// Scrolled to the page's foot, or its top (for pictures).
    #[cfg(test)]
    pub fn pretend_scrolled(&mut self, to_foot: bool) {
        self.page_to = if to_foot { 1e6 } else { 0.0 };
        self.page_scroll = self.page_to;
    }

    /// Zoomed to `view`, the pointer at (`x`, `y`) (for pictures).
    #[cfg(test)]
    pub fn pretend_looking(&mut self, view: Option<(u32, u32)>, pointer: Option<(f32, f32)>) {
        if let Some((from, till)) = view {
            self.view = View { from, till, live: false };
        }
        self.pointer = pointer;
    }

    pub fn pointer_lost(&mut self) {
        self.pick = None;
        self.held = None;
        self.pressed = None;
        self.thumb_held = None;
        self.next_frame = Instant::now();
    }
}

/// The range the day's strip's box `held` is taken to, the pointer `moved` by as many seconds since, it being `now`:
/// within the day, at least the shortest range long, moved whole as long as it was.
fn dragged(held: Held, moved: i64, now: u32) -> (u32, u32) {
    let (from, till) = (held.from as i64, held.till as i64);
    let (day_from, end) = ((now + 1 - SECONDS) as i64, now as i64 + 1);
    let shortest = SHORTEST as i64;
    let (from, till) = match held.grip {
        Grip::Whole => {
            let till = (till + moved).clamp(day_from + (till - from), end);
            (till - (held.till - held.from) as i64, till)
        }
        // (A range held that is not within the day any more, its other end brought into it first.)
        Grip::From => {
            let till = till.clamp(day_from + shortest, end);
            ((from + moved).clamp(day_from, till - shortest), till)
        }
        Grip::Till => {
            let from = from.clamp(day_from, end - shortest);
            (from, (till + moved).clamp(from + shortest, end))
        }
    };
    (from as u32, till as u32)
}

/// The pointer's shape wanted over the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cursor {
    Hand,
    /// A two-way arrow, left and right.
    Resize,
}

/// `bytes` told in the unit that suits it (as the panel tells sizes: KB, MB, GB, by 1024), a decimal where it is under
/// a hundred of more than a kilobyte.
fn bytes_said(bytes: f64) -> String {
    const K: f64 = 1024.0;
    if bytes >= K * K * K {
        format!("{:.1} GB", bytes / (K * K * K))
    } else if bytes >= 100.0 * K * K {
        format!("{:.0} MB", bytes / (K * K))
    } else if bytes >= K * K {
        format!("{:.1} MB", bytes / (K * K))
    } else {
        format!("{:.0} KB", bytes / K)
    }
}

/// How long `span` seconds are, as the row over the chart tells it.
fn span_said(span: u32, lang: Lang) -> String {
    let minutes = (span + 30) / 60;
    match (span, lang) {
        (..60, Lang::Zh) => format!("{span} 秒"),
        (..60, Lang::En) => format!("{span} sec"),
        (..3600, Lang::Zh) => format!("{minutes} 分钟"),
        (..3600, Lang::En) => format!("{minutes} min"),
        (_, Lang::Zh) if minutes % 60 == 0 => format!("{} 小时", minutes / 60),
        (_, Lang::En) if minutes % 60 == 0 => format!("{} hr", minutes / 60),
        (_, Lang::Zh) => format!("{} 小时 {} 分钟", minutes / 60, minutes % 60),
        (_, Lang::En) => format!("{} hr {} min", minutes / 60, minutes % 60),
    }
}

/// A row of the readings' list.
#[derive(Clone, Copy)]
enum Row {
    Group(&'static str),
    Reading(Field),
    /// The CPU's limits (else the card's).
    Limit(bool),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Group(_) => GROUP_H,
            _ => ROW_H,
        }
    }
}

/// Where the list's columns are: its names' left, and the left and width of each number's (now, least, mean, most),
/// the values right-aligned in theirs, the scroll thumb's room right of them.
struct Columns {
    name: f32,
    numbers: [(f32, f32); 4],
}

fn table_columns(table: Rect) -> Columns {
    let right = table.x + table.w - 14.0;
    let (stat_w, now_w) = (50.0, 96.0);
    let most = right - stat_w;
    let mean = most - stat_w - 6.0;
    let least = mean - stat_w - 6.0;
    let now = least - now_w - 6.0;
    Columns { name: table.x + 28.0, numbers: [(now, now_w), (least, stat_w), (mean, stat_w), (most, stat_w)] }
}

/// How long `seconds` lasted, as a limit's time is told: in seconds under a minute, minutes under an hour, else hours and
/// minutes.
fn lasted(seconds: u32, lang: Lang) -> String {
    match seconds {
        0..60 => format!("{seconds} {}", lang.pick("秒", "s")),
        60..3600 => format!("{} {}", seconds.saturating_add(30) / 60, lang.pick("分钟", "min")),
        _ => {
            let minutes = seconds.saturating_add(30) / 60;
            match minutes % 60 {
                0 => format!("{} {}", minutes / 60, lang.pick("小时", "h")),
                rest => format!("{} {} {rest} {}", minutes / 60, lang.pick("小时", "h"), lang.pick("分钟", "min")),
            }
        }
    }
}

/// How many colours the lines are drawn in: one for each reading of the largest group, and one over.
const COLOURS: usize = 8;

/// The lines' colours, each reading's by its place in its group (each group drawn on a chart of its own: see `panes`):
/// the window's accent, then seven of the disk organizer's coral, teal, green, purple, amber, blue and grey and a rose,
/// the one whose hue is nearest the accent's left out (the grey where the accent is as grey). A slate beside a blue
/// accent, and five colours gone round again from the sixth line, were not told apart.
fn line_colours(p: &Palette) -> [Color; COLOURS] {
    let rose = if p.dark { Color::hex(0xF08ABF, 1.0) } else { Color::hex(0xC94C8C, 1.0) };
    let others = [p.hue[2], p.hue[5], p.hue[6], p.hue[0], p.hue[4], rose, p.hue[1], p.hue[7]];
    let nearest = others.iter().enumerate().min_by(|(_, a), (_, b)| hue_apart(**a, p.accent).total_cmp(&hue_apart(**b, p.accent))).map_or(0, |(at, _)| at);
    let mut colours = [p.accent; COLOURS];
    for (place, colour) in others.iter().enumerate().filter(|(at, _)| *at != nearest).map(|(_, colour)| *colour).enumerate() {
        colours[place + 1] = colour;
    }
    colours
}

/// How far apart two colours' hues are, as a share of the way round (0 to 0.5), a grey's (no hue) as far from every
/// hue as the other's colour is strong, and nothing from another grey.
fn hue_apart(a: Color, b: Color) -> f32 {
    // (Its hue as a share of the way round, and how strong its colour is.)
    let hue = |c: Color| {
        let (most, least) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
        let chroma = most - least;
        let sixth = if chroma <= 1e-4 {
            0.0
        } else if most == c.r {
            ((c.g - c.b) / chroma).rem_euclid(6.0)
        } else if most == c.g {
            (c.b - c.r) / chroma + 2.0
        } else {
            (c.r - c.g) / chroma + 4.0
        };
        (sixth / 6.0, chroma)
    };
    let ((ha, ca), (hb, cb)) = (hue(a), hue(b));
    // (Below this a colour reads as grey.)
    const GREY: f32 = 0.12;
    match (ca < GREY, cb < GREY) {
        (true, true) => 0.0,
        (true, false) => cb.min(0.5),
        (false, true) => ca.min(0.5),
        (false, false) => {
            let apart = (ha - hb).abs();
            apart.min(1.0 - apart)
        }
    }
}

/// A limit's colour as words are written in it, and as its band is filled (the disk organizer's, as its kinds'
/// names and blocks are): none where nothing held the part back.
fn limit_colours(p: &Palette, limit: Limit) -> Option<(Color, Color)> {
    let at = match limit {
        Limit::Thermal => 4,
        Limit::Power => 0,
        Limit::Current => 7,
        Limit::Hardware => 8,
        Limit::Free => return None,
    };
    Some((p.hue[at], p.fill[at]))
}

fn limit_said(limit: Option<Limit>, lang: Lang) -> &'static str {
    match limit {
        Some(Limit::Thermal) => lang.pick("温度", "Heat"),
        Some(Limit::Power) => lang.pick("功耗", "Power"),
        Some(Limit::Current) => lang.pick("电流", "Current"),
        Some(Limit::Hardware) => lang.pick("主板", "Board"),
        Some(Limit::Free) => lang.pick("无", "None"),
        None => "—",
    }
}

/// The range from `a` till before `b`, at least `SHORTEST` long, within the day before `now`.
fn widened(a: u32, b: u32, now: u32) -> (u32, u32) {
    let span = (b.saturating_sub(a)).clamp(SHORTEST, SECONDS);
    let middle = a + b.saturating_sub(a) / 2;
    let earliest = now + 1 - SECONDS;
    let from = middle.saturating_sub(span / 2).max(earliest).min(now + 1 - span);
    (from, from + span)
}

/// `text` centred in the `w` from `x`.
fn centred(frame: &Frame, text: &str, font: Font, color: Color, x: f32, y: f32, w: f32) {
    let width = frame.measure(text, font).min(w);
    frame.text(text, font, color, x + (w - width) / 2.0, y, width + 1.0, Align::Start);
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The month, day, hour and minute of `at` (seconds since the Unix epoch) by this PC's clock.
fn local(at: u32) -> (u16, u16, u16, u16) {
    let time = local_time(at);
    (time.wMonth, time.wDay, time.wHour, time.wMinute)
}

fn local_time(at: u32) -> windows::Win32::Foundation::SYSTEMTIME {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = (at as u64 + 11_644_473_600) * 10_000_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let read = unsafe { FileTimeToSystemTime(&file, &mut utc).ok().and_then(|_| SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()) };
    if read.is_some() { local } else { utc }
}

/// `at`'s time of day by this PC's clock, its seconds where `seconds`.
fn clock(at: u32, seconds: bool) -> String {
    let time = local_time(at);
    if seconds { format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond) } else { format!("{:02}:{:02}", time.wHour, time.wMinute) }
}

/// `at`, one end of the range from `from` till `till`, as it is told: its date too where the two ends' differ.
fn moment(at: u32, from: u32, till: u32, lang: Lang) -> String {
    let (a, b) = (local_time(from), local_time(till));
    if (a.wMonth, a.wDay) == (b.wMonth, b.wDay) {
        return clock(at, true);
    }
    let (month, day, _, _) = local(at);
    match lang {
        Lang::Zh => format!("{month}月{day}日 {}", clock(at, false)),
        Lang::En => format!("{} {day}, {}", MONTHS[(month as usize).clamp(1, 12) - 1], clock(at, false)),
    }
}

/// A stop's title: when it was (`at`, its last second kept, or when it was logged where none was).
fn stop_title(at: u32, lang: Lang) -> String {
    let (month, day, hour, minute) = local(at);
    match lang {
        Lang::Zh => format!("{month}月{day}日 {hour:02}:{minute:02} 意外重启"),
        Lang::En => format!("Unexpected restart, {} {day}, {hour:02}:{minute:02}", MONTHS[(month as usize).clamp(1, 12) - 1]),
    }
}

/// What the card of the mark of `stopped` on the panel's charts tells (see `history::stopped`), as this page's card of
/// it does, a line for each thing.
pub(crate) fn stopped_told(stopped: &crate::history::Stopped, lang: Lang) -> Told {
    let logged = (stopped.restart.logged / 1000) as u32;
    let stop = Stop { logged, last: Some(stopped.last.at), back: None, bug_check: stopped.restart.bug_check, errors: stopped.errors.clone() };
    let (how, errors) = windows_logged(&stop, &looked::ErrorsTold::of(&stop.errors), lang);
    // (As a line begins: its first letter a capital.)
    let how = match lang {
        Lang::Zh => how,
        Lang::En => how[..1].to_uppercase() + &how[1..],
    };
    Told { title: stop_title(stopped.last.at, lang), how, errors, read: last_parts(&stopped.last, lang) }
}

/// What a stop's card tells: its title, how it stopped and the hardware errors about it as Windows logged them, and
/// each part's last readings before it.
pub(crate) struct Told {
    pub title: String,
    pub how: String,
    pub errors: Option<String>,
    pub read: Vec<String>,
}

/// What Windows logged of a stop: whether a bug check stopped it, the hardware errors about it (as `told`).
fn windows_said(stop: &Stop, told: &looked::ErrorsTold, lang: Lang) -> String {
    let (how, errors) = windows_logged(stop, told, lang);
    let lead = lang.pick("Windows 记录：", "Windows logged: ");
    match errors {
        Some(errors) => format!("{lead}{how}{}{errors}", lang.pick("，", ", ")),
        None => format!("{lead}{how}"),
    }
}

/// What Windows logged of a stop, apart: how it stopped (its blue screen's code, where it had one), and the hardware
/// errors it logged about it, where it did (as `told`: all of them, where a paired PC sent only some).
fn windows_logged(stop: &Stop, told: &looked::ErrorsTold, lang: Lang) -> (String, Option<String>) {
    let how = match stop.bug_check {
        Some(code) => format!("{}0x{code:08X}", lang.pick("蓝屏，停止代码 ", "blue screen, stop code ")),
        None => lang.pick("未正常关机，无蓝屏代码", "not shut down normally, no blue screen").to_string(),
    };
    let part_of = |part: Part| match part {
        Part::Processor => lang.pick("处理器", "processor"),
        Part::Memory => lang.pick("内存", "memory"),
        Part::Pcie => lang.pick("PCIe 设备", "PCIe device"),
        Part::Other => lang.pick("其他硬件", "other hardware"),
    };
    let errors = (told.count > 0).then(|| {
        let named = told.parts.iter().map(|part| part_of(*part)).collect::<Vec<_>>().join(lang.pick("、", ", "));
        let fatal = told.fatal;
        match lang {
            Lang::Zh => format!("前后 10 分钟内有 {} 条{}硬件错误（{named}）", told.count, if fatal { "包含致命错误的" } else { "" }),
            Lang::En => format!("{} hardware error{} within 10 min{} ({named})", told.count, if told.count == 1 { "" } else { "s" }, if fatal { ", one fatal" } else { "" }),
        }
    });
    (how, errors)
}

/// What was read last before a stop, of the CPU and the card: none, where Glance did not run then.
fn last_read(last: Option<&Second>, lang: Lang) -> String {
    let Some(second) = last else { return lang.pick("Glance 当时未在运行，没有读数", "Glance was not running then: no readings").to_string() };
    let parts = last_parts(second, lang);
    let lead = lang.pick("重启前最后一次读数：", "Last readings before it: ");
    if parts.is_empty() { format!("{lead}—") } else { format!("{lead}{}", parts.join(lang.pick("，", ", "))) }
}

/// The CPU's and the card's last readings in `second`, each its own: none of what was not read.
fn last_parts(second: &Second, lang: Lang) -> Vec<String> {
    let part = |label: &str, temp: Option<f32>, power: Option<f32>| -> Option<String> {
        let mut values = Vec::new();
        values.extend(temp.map(|t| format!("{t:.0} °C")));
        values.extend(power.map(|w| format!("{w:.0} W")));
        (!values.is_empty()).then(|| format!("{label} {}", values.join(" ")))
    };
    let mut parts: Vec<String> = Vec::new();
    parts.extend(part("CPU", second.get(Field::CpuTemp), second.get(Field::CpuPower)));
    // (The card's hot spot where it is read, named so: its warmest point, not its temperature.)
    let gpu = if second.get(Field::GpuHotSpot).is_some() { lang.pick("GPU 热点", "GPU hot spot") } else { "GPU" };
    parts.extend(part(gpu, second.get(Field::GpuHotSpot).or(second.get(Field::GpuTemp)), second.get(Field::GpuPower)));
    parts
}

#[cfg(test)]
mod tests {
    use super::looked::Summary;
    use super::*;
    use crate::history::FIELDS;

    fn second(at: u32) -> Second {
        Second { at, interval_ms: 1000, cpu_limit: None, gpu_limit: None, values: [Some(50.0); FIELDS] }
    }

    /// A range slides on with the day only where it stays where it was or follows the present by the time gone: one as
    /// long moved hours back, or a day gone back, is asked another way.
    #[test]
    fn a_range_slid_only_by_the_time_gone() {
        let now = 1_800_000_000;
        let was = LookAsk { from: now - 599, till: now + 1, bucket_s: 1, day_from: now + 1 - SECONDS, strip_s: 240, lines: vec![Field::CpuTemp], picked: None, over: false };
        let later = |gone: u32, moved: u32| LookAsk { from: was.from + moved, till: was.till + moved, day_from: was.day_from + gone, ..was.clone() };
        assert!(slid(&was, &was));
        assert!(slid(&was, &later(5, 5)), "following the present");
        assert!(slid(&was, &later(5, 0)), "where it was, the day on");
        assert!(!slid(&was, &later(5, 3)), "moved by other than the time gone");
        assert!(!slid(&was, &later(0, 3)), "moved with no time gone");
        let back = LookAsk { from: was.from - 4 * 3600, till: was.till - 4 * 3600, ..was.clone() };
        assert!(!slid(&was, &back), "as long, hours back");
        assert!(!slid(&later(5, 5), &was), "the day gone back");
        assert!(!slid(&was, &LookAsk { lines: vec![Field::GpuTemp], ..later(5, 5) }), "other lines");
        let past = LookAsk { from: was.from - 3600, till: was.till - 3600, ..was.clone() };
        let past_later = LookAsk { from: past.from + 5, till: past.till + 5, day_from: past.day_from + 5, ..past.clone() };
        assert!(slid(&past, &LookAsk { day_from: past.day_from + 5, ..past.clone() }), "of the past, where it was");
        assert!(!slid(&past, &past_later), "of the past, moved on by the time gone");
    }

    #[test]
    fn a_stop_is_told_with_the_last_second_kept_before_it_and_the_errors_about_it() {
        let seconds: Vec<Second> = (100..200).chain(400..500).chain(900..1000).map(second).collect();
        let restarts = [Restart { logged: 300_000, bug_check: None }, Restart { logged: 700_000, bug_check: Some(0x9C) }, Restart { logged: 850_000, bug_check: None }];
        let errors = [HardwareError { logged: 190_000, part: Part::Processor, fatal: false }, HardwareError { logged: 2_000_000, part: Part::Memory, fatal: false }];
        let stops = stops_of(&seconds, &restarts, &errors);
        assert_eq!(stops[0], Stop { logged: 300, last: Some(199), back: Some(400), bug_check: None, errors: vec![errors[0].clone()] });
        assert_eq!((stops[1].last, stops[1].back, stops[1].bug_check), (Some(499), Some(900), Some(0x9C)));
        // Nothing kept since the start before: Glance did not run before this stop.
        assert_eq!((stops[2].last, stops[2].back), (None, Some(900)));
    }

    #[test]
    fn a_range_zoomed_to_is_ten_seconds_at_least_and_within_the_day() {
        let now = 520_000;
        assert_eq!(widened(500_000, 500_002, now), (499_996, 500_006));
        // (A range of more than a day ago: the day's first seconds.)
        assert_eq!(widened(100, 400, now), (now + 1 - SECONDS, now + 301 - SECONDS));
        assert_eq!(widened(now - 5, now + 50, now), (now + 1 - 55, now + 1));
        assert_eq!(widened(0, now, now), (now + 1 - SECONDS, now + 1));
    }

    /// As a range moves on by a second, its columns hold the seconds they held: the line slides along, not drawn anew
    /// (its columns' means told of the same seconds), as a range of the same length does wherever it starts.
    #[test]
    fn the_strips_box_stays_in_the_day() {
        let now = 1_800_000_000;
        let held = |grip, from, till| Held { grip, x: 0.0, from, till };
        // Moved whole: as long as it was, not past now nor before the day.
        assert_eq!(dragged(held(Grip::Whole, now - 1000, now - 400), 300, now), (now - 700, now - 100));
        assert_eq!(dragged(held(Grip::Whole, now - 1000, now - 400), 5000, now), (now + 1 - 600, now + 1));
        assert_eq!(dragged(held(Grip::Whole, now - 1000, now - 400), -(SECONDS as i64), now), (now + 1 - SECONDS, now + 1 - SECONDS + 600));
        // An end: not past the other within the shortest range, nor out of the day.
        assert_eq!(dragged(held(Grip::From, now - 1000, now - 400), 2000, now), (now - 400 - SHORTEST, now - 400));
        assert_eq!(dragged(held(Grip::Till, now - 1000, now - 400), 9000, now), (now - 1000, now + 1));
        assert_eq!(dragged(held(Grip::From, now - 1000, now - 400), -(SECONDS as i64), now), (now + 1 - SECONDS, now - 400));
        // Taken to the present: following it.
        assert!(View::of(dragged(held(Grip::Whole, now - 1000, now - 400), 5000, now), now).live);
    }

    /// A range no longer within the day (one before a stop that has aged out) dragged by an end is brought into it,
    /// never past its other end.
    #[test]
    fn a_range_out_of_the_day_is_dragged_into_it() {
        let now = 1_800_000_000;
        let gone = Held { grip: Grip::From, x: 0.0, from: now - SECONDS - 900, till: now - SECONDS - 300 };
        for grip in [Grip::From, Grip::Till, Grip::Whole] {
            for moved in [-5000, 0, 5000] {
                let (from, till) = dragged(Held { grip, ..gone }, moved, now);
                assert!(from + SHORTEST <= till && from + 1 >= now + 1 - SECONDS && till <= now + 1, "{grip:?} {moved}: {from} {till}");
            }
        }
    }

    #[test]
    fn a_span_is_told_in_its_units() {
        assert_eq!(span_said(10, Lang::Zh), "10 秒");
        assert_eq!(span_said(600, Lang::Zh), "10 分钟");
        assert_eq!(span_said(3600, Lang::Zh), "1 小时");
        assert_eq!(span_said(5400, Lang::En), "1 hr 30 min");
        assert_eq!(span_said(SECONDS, Lang::Zh), "24 小时");
    }

    /// What is asked of the range from `from` till before `till`, in columns of `bucket_s` seconds.
    fn asked(from: u32, till: u32, bucket_s: u32) -> LookAsk {
        LookAsk { from, till, bucket_s, day_from: till.saturating_sub(SECONDS), strip_s: 120, lines: Vec::new(), picked: None, over: false }
    }

    #[test]
    fn a_range_moving_on_keeps_its_columns() {
        let seconds: Vec<Second> = (1_000..5_000).map(|at| Second { values: [Some((at % 17) as f32); FIELDS], ..second(at) }).collect();
        let of = |from: u32| {
            let shown: Vec<Second> = seconds.iter().filter(|second| second.at >= from && second.at < from + 3600).cloned().collect();
            Summary::of(None, &shown, &asked(from, from + 3600, 5))
        };
        let (a, b) = (of(1_200), of(1_201));
        assert_eq!((a.first, b.first), (240, 240));
        // (Every column but the first, which lost a second, and the last, which took one in.)
        let column = |summary: &Summary| summary.columns[Field::CpuTemp as usize].clone();
        assert_eq!(column(&a)[1..720], column(&b)[1..720]);
        let (a, b) = (of(1_204), of(1_205));
        assert_eq!(b.first, a.first + 1);
        assert_eq!(column(&a)[2..column(&a).len() - 1], column(&b)[1..column(&b).len() - 1]);
    }

    /// How long each limit held a part back in a range is told by each reading's interval, the strongest first, and
    /// a part whose limits were read but never held it back is told so.
    #[test]
    fn how_long_each_limit_held_a_part_back_is_told() {
        // (Read each second, but two seconds apart from 1100 to 1190, held back by heat then.)
        let mut seconds: Vec<Second> = (0..200).filter(|at| !(100..190).contains(at) || at % 2 == 0).map(|at| Second { cpu_limit: Some(Limit::Free), ..second(1_000 + at) }).collect();
        for second in &mut seconds[10..40] {
            second.cpu_limit = Some(Limit::Power);
        }
        for second in seconds.iter_mut().filter(|second| (1_100..1_190).contains(&second.at)) {
            second.cpu_limit = Some(Limit::Thermal);
            second.interval_ms = 2000;
        }
        let summary = Summary::of(None, &seconds, &asked(1_000, 1_200, 1));
        assert_eq!(summary.held[0], vec![(Limit::Thermal, 90), (Limit::Power, 30)]);
        assert_eq!((summary.read, summary.held[1].clone()), ([true, false], Vec::new()));
        let summary = Summary::of(seconds[..50].last(), &seconds[50..90], &asked(1_050, 1_090, 1));
        assert!(summary.read[0] && summary.held[0].is_empty());
        assert_eq!([lasted(45, Lang::Zh), lasted(150, Lang::Zh), lasted(3600, Lang::En), lasted(5000, Lang::Zh)], ["45 秒", "3 分钟", "1 h", "1 小时 23 分钟"]);
    }

    /// A range zoomed to that reaches the present follows it, as long as it was; one that does not stays where it is.
    #[test]
    fn a_range_zoomed_to_the_present_follows_it() {
        let now = 520_000;
        let mut viewer_view = View::of((now - 599, now + 1), now);
        assert!(viewer_view.live);
        viewer_view.till -= 1;
        assert!(View::of((viewer_view.from, viewer_view.till), now).live, "within the second being read");
        assert!(!View::of((now - 900, now - 300), now).live);
    }

    /// The wheel over a chart that follows the present makes its range shorter or longer up to the present, following it
    /// still, wherever the pointer is (zoomed about the pointer, it ended seconds before the present and stood still);
    /// over one that does not, about the pointer, as it was.
    #[test]
    fn the_wheel_keeps_a_range_that_follows_the_present_following_it() {
        let mut viewer = Viewer::new(HWND::default(), false, Lang::Zh, &[]);
        viewer.plot = Rect { x: 0.0, y: 0.0, w: 600.0, h: 300.0 };
        viewer.wheel(120, (420.0, 150.0));
        assert!(viewer.view.live);
        assert_eq!(viewer.view.till - viewer.view.from, 480);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
        let (from, till) = (now - 3600, now - 3000);
        viewer.view = View { from, till, live: false };
        viewer.wheel(120, (420.0, 150.0));
        assert!(!viewer.view.live);
        assert!(viewer.view.from > from && viewer.view.till < till, "{:?}", viewer.view);
    }

    /// The lines chosen are drawn on a chart for each group they are of, in the list's groups' order whatever order they
    /// were chosen in, each in the colour of its place in its group (the first of each in the accent): one group's
    /// lines, one chart, all the room. Kept in the settings in the order chosen.
    #[test]
    fn each_group_chosen_has_a_chart_and_each_reading_its_colour() {
        let mut viewer = Viewer::new(HWND::default(), false, Lang::Zh, &[]);
        for field in [Field::NetUp, Field::CpuPower, Field::GpuTemp, Field::CpuTemp] {
            viewer.choose(field);
        }
        let panes = panes(&viewer.lines, Lang::Zh);
        assert_eq!(panes, [("CPU", vec![Field::CpuTemp, Field::CpuPower]), ("GPU", vec![Field::GpuTemp]), ("其他", vec![Field::NetUp])]);
        assert_eq!([Field::CpuTemp, Field::GpuTemp, Field::MemoryLoad].map(place_in_group), [0; 3]);
        assert_eq!([Field::CpuPower, Field::NetUp, Field::GpuFan].map(place_in_group), [1, 4, 6]);
        assert!(GROUPS.iter().all(|(.., fields)| fields.len() <= COLOURS), "no colour twice on a chart");
        viewer.choose(Field::CpuPower);
        assert_eq!(viewer.take_lines().unwrap(), [Field::NetUp, Field::GpuTemp, Field::CpuTemp].map(|field| field.key().to_string()));
        let rooms = pane_rooms(100.0, 300.0, 3);
        assert_eq!(rooms.len(), 3);
        assert!((rooms[2].0 + rooms[2].1 - 400.0).abs() < 1e-3 && (rooms[1].0 - rooms[0].0 - rooms[0].1 - PANE_GAP).abs() < 1e-3);
        assert_eq!(pane_rooms(100.0, 300.0, 1), [(100.0, 300.0)]);
    }

    /// The eight colours are told apart whatever the window's accent: no two within 20 degrees of hue of each other (the
    /// nearest, as Windows' accents go, 22 to 26 degrees apart: a blue's and a teal's, an orange accent's and the
    /// amber's), the grey's from a grey accent left out (a slate beside a blue accent was not told apart).
    #[test]
    fn the_lines_colours_are_told_apart_from_the_accent() {
        for dark in [false, true] {
            for accent in [0x0078D4, 0x107C10, 0x8764B8, 0xCA5010, 0xE81123, 0x038387, 0x767676] {
                let mut palette = Palette::new(dark);
                palette.accent = Color::hex(accent, 1.0);
                let colours = line_colours(&palette);
                for (at, a) in colours.iter().enumerate() {
                    for b in &colours[at + 1..] {
                        assert!(hue_apart(*a, *b) * 360.0 >= 20.0, "{accent:06X} dark {dark}: {a:?} and {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn what_windows_logged_is_said_with_its_parts() {
        let stop = Stop { logged: 0, last: None, back: None, bug_check: None, errors: vec![HardwareError { logged: 0, part: Part::Processor, fatal: false }; 3] };
        let told = |stop: &Stop| looked::ErrorsTold::of(&stop.errors);
        assert_eq!(windows_said(&stop, &told(&stop), Lang::Zh), "Windows 记录：未正常关机，无蓝屏代码，前后 10 分钟内有 3 条硬件错误（处理器）");
        let stop = Stop { bug_check: Some(0x124), errors: Vec::new(), ..stop };
        assert_eq!(windows_said(&stop, &told(&stop), Lang::En), "Windows logged: blue screen, stop code 0x00000124");
        let stop = Stop { errors: vec![HardwareError { logged: 0, part: Part::Memory, fatal: true }], ..stop };
        assert_eq!(windows_logged(&stop, &told(&stop), Lang::En), ("blue screen, stop code 0x00000124".to_string(), Some("1 hardware error within 10 min, one fatal (memory)".to_string())));
    }
}
