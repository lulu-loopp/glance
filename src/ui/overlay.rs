//! The overlay: a few readings floating over the screen on a pane of frosted
//! glass, as a card (the frame rate large, the rest in tiles) or a strip.
//! What it shows and how it is drawn; its window is the panel thread's (see
//! `crate::overlay`), its frosting the window's (the screen behind, blurred).
//! The glass is tinted dark or light, as little as keeps every word of it
//! legible over what is behind (see `glass`).

use serde::{Deserialize, Serialize};

use super::canvas::{Align, Canvas, Color, Family, Fill, Font, Point};
use super::prefs::ModuleEntry;
use super::text::{self, Lang};
use crate::reading::{GameSample, GpuInfo, Sample, StaticInfo};

/// What the overlay can show, group by group (a group is one reading, a
/// tile on the card), in the order it shows them unless they are moved: a
/// group's id, and its items, each with whether it is shown by default. The
/// first item chosen of a group is its main figure; the rest follow it.
/// The drives' group has an item for each drive that tells its temperature
/// (see `DRIVE`), each shown unless turned off.
pub const GROUPS: [(&str, &[(&str, bool)]); 11] = [
    ("frames", &[("fps", true), ("low", true), ("frametime", false)]),
    ("cpu", &[("cpu", true), ("cpu_temp", true), ("cpu_power", false)]),
    ("gpu", &[("gpu", true), ("gpu_temp", true), ("gpu_power", false)]),
    ("memory", &[("memory", true), ("memory_percent", false)]),
    ("vram", &[("vram", true), ("vram_percent", false)]),
    ("drives", &[]),
    ("network", &[("down", true), ("up", true)]),
    ("battery", &[("battery", true), ("battery_power", true)]),
    ("mic", &[("mic", true)]),
    ("clock", &[("time", true)]),
    ("played", &[("played", true)]),
];

/// What a drive's item in the drives' group is named: this, and the drive's
/// number (as Windows numbers its disks).
pub const DRIVE: &str = "drive:";

/// The item of drive `id` in the drives' group.
pub fn drive_item(id: u32) -> String {
    format!("{DRIVE}{id}")
}

/// The groups shown at first.
const GROUPS_ON: [&str; 3] = ["frames", "cpu", "gpu"];

/// A group's items.
fn group_items(id: &str) -> &'static [(&'static str, bool)] {
    GROUPS.iter().find(|(group, _)| *group == id).map_or(&[], |(_, items)| items)
}

/// The groups as they are at first: in order, the first few on.
pub fn default_groups() -> Vec<ModuleEntry> {
    GROUPS.iter().map(|(id, _)| ModuleEntry { id: id.to_string(), on: GROUPS_ON.contains(id), items: Default::default() }).collect()
}

/// Every group once, in the order `groups` has them, those it does not
/// (new ones) after them, off; none it names that the overlay no longer has.
pub fn complete(groups: &mut Vec<ModuleEntry>) {
    groups.retain(|entry| GROUPS.iter().any(|(id, _)| *id == entry.id));
    let mut seen = std::collections::HashSet::new();
    groups.retain(|entry| seen.insert(entry.id.clone()));
    for (id, _) in GROUPS {
        if !groups.iter().any(|entry| entry.id == id) {
            groups.push(ModuleEntry { id: id.to_string(), on: false, items: Default::default() });
        }
    }
}

/// The groups that the items chosen before there were groups (up to 0.2.1,
/// a list of names; "network" both directions) make: a group on if any of
/// its items was chosen, each item as it was.
pub fn carried_over(items: &[String]) -> Vec<ModuleEntry> {
    let chosen = |name: &str| items.iter().any(|item| item == name || (item == "network" && (name == "down" || name == "up")));
    let mut groups = default_groups();
    for (id, names) in GROUPS {
        let on = names.iter().any(|(name, _)| chosen(name));
        if let Some(entry) = groups.iter_mut().find(|entry| entry.id == id) {
            entry.on = on;
        }
        if on {
            for (name, _) in names {
                set_item(&mut groups, id, name, chosen(name));
            }
        }
    }
    groups
}

/// Whether item `name` of group `id` is shown by default: a drive's is.
fn shown_at_first(id: &str, name: &str) -> bool {
    name.starts_with(DRIVE) || group_items(id).iter().any(|(item, on)| *item == name && *on)
}

/// Whether group `id` shows item `name` (while it is on): as chosen, or as
/// it is by default.
pub fn shows(groups: &[ModuleEntry], id: &str, name: &str) -> bool {
    let chosen = groups.iter().find(|entry| entry.id == id).and_then(|entry| entry.items.get(name).copied());
    chosen.unwrap_or_else(|| shown_at_first(id, name))
}

/// Group `id` to show item `name`, or not; only what differs from the
/// default is kept.
pub fn set_item(groups: &mut [ModuleEntry], id: &str, name: &str, on: bool) {
    let default = shown_at_first(id, name);
    if let Some(entry) = groups.iter_mut().find(|entry| entry.id == id) {
        if on == default {
            entry.items.remove(name);
        } else {
            entry.items.insert(name.to_string(), on);
        }
    }
}

/// The items `groups` show, group by group in their order: those chosen of
/// each group that is on; of the drives' group, those of `drives` (by
/// number, the drives that have told their temperature).
pub fn chosen(groups: &[ModuleEntry], drives: &[u32]) -> Vec<String> {
    groups
        .iter()
        .filter(|entry| entry.on)
        .flat_map(|entry| {
            let names: Vec<String> = match entry.id.as_str() {
                "drives" => drives.iter().map(|&id| drive_item(id)).collect(),
                id => group_items(id).iter().map(|(name, _)| name.to_string()).collect(),
            };
            names.into_iter().filter(|name| shows(groups, &entry.id, name))
        })
        .collect()
}

/// The group item `name` is of.
fn group_of(name: &str) -> Option<&'static str> {
    if name.starts_with(DRIVE) {
        return Some("drives");
    }
    GROUPS.iter().find(|(_, items)| items.iter().any(|(item, _)| *item == name)).map(|(id, _)| *id)
}

/// The room around the glass its shadow falls in (DIPs).
pub const MARGIN: f32 = 12.0;

/// How the readings are laid out on the glass.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// A card: the frame rate large, with its recent course beside it, and
    /// the rest in tiles two by two.
    #[default]
    Card,
    /// One row, for the top or bottom of the screen.
    Strip,
}

/// How the readings are laid out: as a card, or a strip in so many rows
/// (more where they would be wider than `width`, DIPs: their screen).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub layout: Layout,
    pub rows: usize,
    pub width: f32,
}

/// The rows a strip can have.
pub const ROWS: [usize; 3] = [1, 2, 3];

/// The glass's tint: dark, for light words, or light, for dark ones.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Dark,
    Light,
}

/// How the glass is tinted: in which tone, and how opaque the tint is (the
/// rest is the blurred screen behind).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Glass {
    pub tone: Tone,
    pub opacity: f32,
    /// How much of the glass there is: 1, all of it; 0, none (its tint,
    /// rim, tiles and shadow gone, the words alone over the screen).
    pub presence: f32,
    /// What was seen around it, from its darkest to its brightest: the relative luminance (0–1) a tenth of it is
    /// darker than, two tenths, and so on to nine (unseen, spread evenly from black to white). What its words are read
    /// over, through as much of the glass as there is (see `words`).
    pub behind: [f32; 9],
}

impl Glass {
    /// Whether `other` is drawn as this is: the same tint, as opaque, as much of it (what was seen behind them aside,
    /// which only chooses their words' colours: see `words_kept`).
    pub fn drawn_alike(&self, other: &Glass) -> bool {
        (self.tone, self.opacity, self.presence) == (other.tone, other.opacity, other.presence)
    }
}

/// The colours of a tone.
struct Palette {
    /// The tint.
    tint: u32,
    /// Figures, and the words that name them.
    ink: Color,
    second: Color,
    /// A reading to heed (a muted microphone).
    hot: Color,
    /// A tile on the glass.
    tile: Color,
    /// The glass's rim: bright where light catches it at the top, fainter
    /// down its sides.
    rim: (Color, Color),
    /// Its shadows: a wide soft one and a tight one under its edge (colour,
    /// blur, drop).
    shadows: [(Color, f32, f32); 2],
    /// What each kind of reading is marked with.
    marks: [Color; 8],
}

const DARK: Palette = Palette {
    tint: 0x1E2229,
    ink: Color::hex(0xFFFFFF, 1.0),
    second: Color::hex(0xFFFFFF, 0.66),
    hot: Color::hex(0xFFB0A6, 1.0),
    tile: Color::hex(0xFFFFFF, 0.07),
    rim: (Color::hex(0xFFFFFF, 0.30), Color::hex(0xFFFFFF, 0.10)),
    shadows: [(Color::hex(0x000000, 0.30), 5.0, 3.0), (Color::hex(0x000000, 0.22), 1.0, 1.0)],
    marks: [
        Color::hex(0x8BE08F, 1.0),
        Color::hex(0x6FB6FF, 1.0),
        Color::hex(0xFFB35C, 1.0),
        Color::hex(0xC99BFF, 1.0),
        Color::hex(0x6FE0D2, 1.0),
        Color::hex(0xC8CDD5, 1.0),
        Color::hex(0xF2D478, 1.0),
        Color::hex(0xB5E853, 1.0),
    ],
};

const LIGHT: Palette = Palette {
    tint: 0xF4F6F9,
    ink: Color::hex(0x10141A, 1.0),
    second: Color::hex(0x10141A, 0.66),
    hot: Color::hex(0xB3261E, 1.0),
    tile: Color::hex(0x10141A, 0.05),
    rim: (Color::hex(0xFFFFFF, 0.90), Color::hex(0xFFFFFF, 0.40)),
    shadows: [(Color::hex(0x000000, 0.18), 5.0, 3.0), (Color::hex(0x000000, 0.12), 1.0, 1.0)],
    marks: [
        Color::hex(0x1F9A3A, 1.0),
        Color::hex(0x1668D6, 1.0),
        Color::hex(0xD36A00, 1.0),
        Color::hex(0x8240D8, 1.0),
        Color::hex(0x0F8577, 1.0),
        Color::hex(0x5A6270, 1.0),
        Color::hex(0x8F6B00, 1.0),
        Color::hex(0x4F7F00, 1.0),
    ],
};

impl Tone {
    fn palette(self) -> &'static Palette {
        match self {
            Tone::Dark => &DARK,
            Tone::Light => &LIGHT,
        }
    }
}

/// The glass while it is dragged: deep blue, whatever is behind.
const DRAGGED: Glass = Glass { tone: Tone::Dark, opacity: 0.9, presence: 1.0, behind: UNSEEN };
/// What is behind taken as unseen: anything from black to white.
const UNSEEN: [f32; 9] = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0];
const DRAGGED_TINT: u32 = 0x1D4F91;

/// The contrast every word on the glass keeps over what is behind (WCAG's
/// for ordinary text).
const LEGIBLE: f32 = 4.5;
/// The least tint the glass has, legible or not: enough to read as glass.
const LEAST: f32 = 0.3;
/// How much less tint the other tone has to need to be taken: the glass
/// does not flip between tones over a picture between the two.
const SWITCH: f32 = 0.1;
/// The share of what is behind taken as its brightest and its darkest: a
/// few stray pixels do not decide the tint.
const EXTREME: f32 = 0.1;
/// The share of what is behind taken as the strokes of what is drawn there (a page's words, a terminal's), its
/// darkest and its brightest: fewer than the extremes, more than a few stray pixels.
const DETAIL: f32 = 0.03;
/// The most contrast those strokes keep through the glass (WCAG's ratio, as words have): faint beside its own words,
/// so that what is written behind it does not read through them.
const FAINT: f32 = 2.0;
/// How opaque the glow about its words and marks is where there is none of the glass (see `paint`).
const HALO: f32 = 0.95;

// The kinds of reading, by the mark each has.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Frames,
    Cpu,
    Gpu,
    Memory,
    Network,
    Mic,
    Clock,
    Battery,
}

impl Kind {
    fn mark(self, palette: &Palette) -> Color {
        palette.marks[self as usize]
    }
}

/// How a part of a reading can be written: as a whole (where it follows the
/// main figure), and as a figure and its unit (where it is the main one),
/// each in the widest forms it takes, so that the glass is as wide as those
/// and holds still as values change. The system font's digits are all as
/// wide: the widest form is the most digits a unit is shown with.
struct Form {
    whole: &'static [&'static str],
    split: &'static [(&'static str, &'static str)],
}

const PERCENT: Form = Form { whole: &["100%"], split: &[("100", "%")] };
const CELSIUS: Form = Form { whole: &["100 °C"], split: &[("100", "°C")] };
const WATTS: Form = Form { whole: &["999 W"], split: &[("999", "W")] };
const FRAMES_A_SECOND: Form = Form { whole: &["999"], split: &[("999", "")] };
const LOW: Form = Form { whole: &["1% 999"], split: &[("1% 999", "")] };
const FRAME_TIME: Form = Form { whole: &["999.9 ms"], split: &[("999.9", "ms")] };
const SIZE: Form = Form { whole: &["999.9 GB", "999 MB"], split: &[("999.9", "GB"), ("999", "MB")] };
const RATE: Form = Form {
    whole: &["999 B/s", "99.9 KB/s", "999 KB/s", "99.9 MB/s", "999 MB/s", "99.9 GB/s"],
    split: &[("999", "B/s"), ("99.9", "KB/s"), ("999", "KB/s"), ("99.9", "MB/s"), ("999", "MB/s"), ("99.9", "GB/s")],
};
const TIME: Form = Form { whole: &["00:00"], split: &[("00:00", "")] };
const PLAYED: Form = Form { whole: &["00:00:00"], split: &[("00:00:00", "")] };
const TIME_OF_TWELVE: Form = Form { whole: &["12:00 PM", "12:00 下午"], split: &[("12:00", "PM"), ("12:00", "下午")] };
const MIC_ZH: Form = Form { whole: &["已静音", "开启"], split: &[("已静音", ""), ("开启", "")] };
const MIC_EN: Form = Form { whole: &["Muted", "On"], split: &[("Muted", ""), ("On", "")] };
/// Between the parts that follow the main figure.
const SEPARATOR: &str = " · ";

/// A part of a reading as it reads now: whole, and as figure and unit.
struct Part {
    whole: String,
    figure: String,
    unit: String,
    form: &'static Form,
}

/// A part read as `whole`, its unit what follows its last figure.
fn part(whole: String, form: &'static Form) -> Part {
    let figures = whole.trim_end_matches(|c: char| !(c.is_ascii_digit() || c == '—')).len();
    let (figure, unit) = whole.split_at(figures);
    let (figure, unit) = if form.split.iter().all(|(_, unit)| unit.is_empty()) { (whole.as_str(), "") } else { (figure.trim_end(), unit.trim_start()) };
    Part { figure: figure.to_string(), unit: unit.to_string(), whole: whole.clone(), form }
}

/// One reading of the overlay: what it is, its name, its main figure and
/// unit, the rest of it after them, and whether it is to be heeded.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    kind: Kind,
    pub name: String,
    pub figure: String,
    pub unit: String,
    pub rest: String,
    pub hot: bool,
    /// The main figure is a word ("On"), not figures: set in the words' face.
    word: bool,
    /// The widest forms of the main figure and unit, and of each part of the rest.
    widest: (&'static [(&'static str, &'static str)], Vec<&'static [&'static str]>),
}

/// A reading of the parts that are read, the first the main one; none if
/// none is.
fn reading(kind: Kind, name: &str, parts: Vec<Option<Part>>) -> Option<Reading> {
    let mut parts = parts.into_iter().flatten();
    let first = parts.next()?;
    let rest: Vec<Part> = parts.collect();
    Some(Reading {
        kind,
        name: name.to_string(),
        figure: first.figure,
        unit: first.unit,
        rest: rest.iter().map(|part| part.whole.as_str()).collect::<Vec<_>>().join(SEPARATOR),
        hot: false,
        word: false,
        widest: (first.form.split, rest.iter().map(|part| part.form.whole).collect()),
    })
}

/// The GPU the overlay shows the readings of (its place in `s`): the one the game uses; with none, the busiest discrete
/// GPU awake (what games and other heavy work run on, where the processor's own draws the desktop), else the busiest.
fn shown_gpu(s: &Sample, info: &StaticInfo, game: Option<&GameSample>) -> Option<usize> {
    let busiest = |at: &mut dyn Iterator<Item = usize>| at.max_by(|&a, &b| s.gpus[a].usage.unwrap_or(0.0).total_cmp(&s.gpus[b].usage.unwrap_or(0.0)));
    // (One not read now, gone since Glance started, is none.)
    let discrete = |at: &usize| !s.gpus[*at].asleep && s.gpus[*at].usage.is_some() && info.gpus.get(*at).is_some_and(|gpu| !gpu.integrated);
    game.and_then(|game| game.gpu_index)
        .filter(|&at| at < s.gpus.len())
        .or_else(|| busiest(&mut (0..s.gpus.len()).filter(discrete)))
        .or_else(|| busiest(&mut (0..s.gpus.len())))
}

/// What the overlay shows of sample `s` (of the machine `info` tells), reading by reading: the `items` chosen that are
/// read, a group's together, the groups in the order the items have them. A game's readings are `game`'s while one is
/// `playing`, "—" otherwise or while it presents no frames for a moment (it lost the front to a menu, it loads), so
/// that they hold their place.
pub fn readings(s: &Sample, info: &StaticInfo, game: Option<&GameSample>, playing: bool, items: &[impl AsRef<str>], lang: Lang) -> Vec<Reading> {
    let on = |name: &str| items.iter().any(|item| item.as_ref() == name);
    let celsius = |t: f32| format!("{t:.0} °C");
    let watts = |w: f32| format!("{w:.0} W");
    // Of `total`, the share `used` is.
    let share = |used: u64, total: u64| (total > 0).then(|| text::percent(used as f32 / total as f32 * 100.0));
    let gpu_at = shown_gpu(s, info, game);
    let gpu = gpu_at.map(|i| &s.gpus[i]);
    // (Its memory as the panel tells it: see `GpuInfo::memory`.)
    let gpu_info = gpu_at.and_then(|i| info.gpus.get(i));
    let vram_total = gpu_info.map_or(0, GpuInfo::memory);
    let vram_used = gpu.and_then(|g| match gpu_info {
        Some(card) => card.memory_used(g),
        None => g.mem_used,
    });
    let cpu_sensors = s.cpu_sensors.as_ref();
    let rate = |rate: Option<f64>| rate.map(|rate| text::rate(rate, false));
    let chosen = |name: &str, value: Option<String>, form: &'static Form| on(name).then_some(value).flatten().map(|value| part(value, form));
    let game = game.filter(|_| playing);
    let group = |id: &str| -> Vec<Option<Reading>> {
        match id {
            "frames" => vec![reading(
                Kind::Frames,
                lang.pick("帧率", "FPS"),
                vec![
                    chosen("fps", Some(game.and_then(|game| game.fps).map_or("—".into(), |fps| format!("{fps:.0}"))), &FRAMES_A_SECOND),
                    // No 1% low yet is no part, as for any reading not yet read.
                    chosen("low", Some(game.and_then(|game| game.low).map_or("1% —".into(), |low| format!("1% {low:.0}"))), &LOW),
                    chosen("frametime", Some(game.and_then(|game| game.longest_ms).map_or("— ms".into(), |ms| format!("{ms:.1} ms"))), &FRAME_TIME),
                ],
            )],
            "cpu" => vec![reading(
                Kind::Cpu,
                "CPU",
                vec![
                    chosen("cpu", s.cpu.map(text::percent), &PERCENT),
                    chosen("cpu_temp", cpu_sensors.and_then(|c| c.temp).map(celsius), &CELSIUS),
                    chosen("cpu_power", cpu_sensors.and_then(|c| c.power).map(watts), &WATTS),
                ],
            )],
            "gpu" => vec![reading(
                Kind::Gpu,
                "GPU",
                vec![
                    chosen("gpu", gpu.and_then(|g| g.usage).map(text::percent), &PERCENT),
                    chosen("gpu_temp", gpu.and_then(|g| g.temp).map(celsius), &CELSIUS),
                    chosen("gpu_power", gpu.and_then(|g| g.power).map(watts), &WATTS),
                ],
            )],
            "memory" => vec![reading(
                Kind::Memory,
                lang.pick("内存", "RAM"),
                vec![chosen("memory", Some(text::size(s.memory.used)), &SIZE), chosen("memory_percent", share(s.memory.used, info.mem_total), &PERCENT)],
            )],
            "vram" => vec![reading(
                Kind::Memory,
                lang.pick("显存", "VRAM"),
                vec![chosen("vram", vram_used.map(text::size), &SIZE), chosen("vram_percent", vram_used.and_then(|used| share(used, vram_total)), &PERCENT)],
            )],
            // Each drive chosen a reading of its own, numbered as Windows numbers it where there is more than one.
            "drives" => {
                let several = s.drive_temps.len() > 1;
                s.drive_temps
                    .iter()
                    .filter(|drive| on(&drive_item(drive.id)))
                    .map(|drive| {
                        let name = if several { format!("{} {}", lang.pick("磁盘", "Disk"), drive.id) } else { lang.pick("磁盘", "Disk").to_string() };
                        reading(Kind::Memory, &name, vec![Some(part(celsius(drive.celsius), &CELSIUS))])
                    })
                    .collect()
            }
            // Each way a reading of its own: neither is the other's detail.
            "network" => vec![
                reading(Kind::Network, lang.pick("下载", "Down"), vec![chosen("down", rate(s.net_down), &RATE)]),
                reading(Kind::Network, lang.pick("上传", "Up"), vec![chosen("up", rate(s.net_up), &RATE)]),
            ],
            // The battery's charge, then what goes into it (marked so) or out of it: on battery power, what the
            // whole machine draws.
            "battery" => vec![s.battery.as_ref().and_then(|battery| {
                let power = battery.watts.map(|w| if w >= 0.5 { format!("+{w:.0} W") } else { format!("{:.0} W", w.abs()) });
                reading(Kind::Battery, lang.pick("电池", "Battery"), vec![chosen("battery", Some(battery.percent.to_string() + "%"), &PERCENT), chosen("battery_power", power, &WATTS)])
            })],
            // The time of day, as the sample has it: a game played over the whole screen hides the taskbar's.
            "clock" => {
                let twelve = text::twelve_hours();
                let (figure, half) = text::Local::at(s.t).time(twelve, lang);
                let written = if half.is_empty() { figure } else { format!("{figure} {half}") };
                vec![reading(Kind::Clock, lang.pick("时间", "Time"), vec![chosen("time", Some(written), if twelve { &TIME_OF_TWELVE } else { &TIME })])]
            }
            // How long the game has been played, to the second ("—" with none played).
            "played" => vec![reading(Kind::Clock, lang.pick("时长", "Played"), vec![chosen("played", Some(game.map_or("—".into(), |game| text::played(game.playing_s))), &PLAYED)])],
            _ => vec![s.mic_muted.filter(|_| on("mic")).and_then(|muted| {
                let value = if muted { lang.pick("已静音", "Muted") } else { lang.pick("开启", "On") };
                let form = if lang == Lang::Zh { &MIC_ZH } else { &MIC_EN };
                reading(Kind::Mic, lang.pick("麦克风", "Mic"), vec![Some(part(value.to_string(), form))]).map(|r| Reading { hot: muted, word: true, ..r })
            })],
        }
    };
    let mut groups: Vec<&str> = Vec::new();
    for id in items.iter().filter_map(|item| group_of(item.as_ref())) {
        if !groups.contains(&id) {
            groups.push(id);
        }
    }
    groups.into_iter().flat_map(group).flatten().collect()
}

/// The frame rates of the game played, from `history` (oldest first), for
/// the card's chart: as many of the latest samples as it holds, `None` where
/// no game presented frames.
pub fn frames<'a>(history: impl DoubleEndedIterator<Item = &'a Sample>, playing: bool) -> Vec<Option<f32>> {
    if !playing {
        return Vec::new();
    }
    // The game played last's alone: another's before it is not its own (drawn on, it ran into this one's line).
    let latest: Vec<&Sample> = history.rev().take(CHART).collect();
    let pid = latest.iter().find_map(|s| s.game.as_ref()).map(|game| game.pid);
    let mut frames: Vec<Option<f32>> = latest.iter().map(|s| s.game.as_ref().filter(|game| Some(game.pid) == pid).and_then(|game| game.fps)).collect();
    frames.reverse();
    frames
}

/// What the overlay would show of sample `s` over a game: its game's
/// readings, or with none running, an example game's, for the settings'
/// preview.
pub fn preview(s: &Sample, info: &StaticInfo, items: &[impl AsRef<str>], lang: Lang) -> Vec<Reading> {
    let example = GameSample {
        name: String::new(),
        program: String::new(),
        pid: 0,
        fps: Some(144.0),
        low: Some(118.0),
        longest_ms: Some(8.4),
        refresh_hz: Some(144),
        screen: None,
        gpu_index: None,
        cpu: None,
        gpu: None,
        mem: None,
        vram: None,
        gpu_limit: None,
        playing_s: 47 * 60 + 12,
        by_hand: false,
    };
    readings(s, info, Some(s.game.as_ref().unwrap_or(&example)), true, items, lang)
}

/// An example of the frame rate's course, for the preview.
pub fn preview_frames() -> Vec<Option<f32>> {
    (0..CHART).map(|i| Some(144.0 - 6.0 * ((i as f32) * 0.7).sin().abs() - if i % 17 == 9 { 20.0 } else { 0.0 })).collect()
}

/// How many samples of the frame rate the card charts.
const CHART: usize = 60;

// The card's and the strip's measures (DIPs).
const PAD: f32 = 14.0;
const GAP: f32 = 8.0;
const CARD_RADIUS: f32 = 18.0;
const TILE_PAD: (f32, f32) = (11.0, 8.0);
const TILE_RADIUS: f32 = 10.0;
/// The least a tile is wide, and the frame rate's chart.
const TILE_LEAST: f32 = 84.0;
const CHART_LEAST: f32 = 72.0;
const STRIP_PAD: (f32, f32) = (16.0, 10.0);
/// Between a strip's rows, and its corners when it has more than one.
const STRIP_LEADING: f32 = 6.0;
const STRIP_RADIUS: f32 = 14.0;
/// Between a strip's readings, either side of the rule between them.
const STRIP_GAP: f32 = 12.0;
/// A mark's diameter and the room after it.
const MARK: f32 = 6.0;
const MARK_GAP: f32 = 5.0;
/// Between a figure and its unit, and the figure and the rest.
const UNIT_GAP: f32 = 3.0;
const REST_GAP: f32 = 7.0;
/// Between the lines of a tile (name, figure, rest).
const LEADING: f32 = 2.0;

const NAME: Font = Font::new(Family::Segoe, 12.0, 500.0);
const UNIT: Font = Font::new(Family::Segoe, 12.0, 500.0);
const REST: Font = Font::new(Family::Segoe, 12.0, 400.0);
const HERO: Font = Font::new(Family::SegoeDisplay, 40.0, 600.0);
const FIGURE: Font = Font::new(Family::SegoeDisplay, 22.0, 600.0);
const STRIP_FIGURE: Font = Font::new(Family::SegoeDisplay, 18.0, 600.0);
/// A word in place of figures (a Chinese face has no semibold; its bold is
/// the figures' weight).
const HERO_WORD: Font = Font::new(Family::Segoe, 28.0, 700.0);
const WORD: Font = Font::new(Family::Segoe, 17.0, 700.0);
const STRIP_WORD: Font = Font::new(Family::Segoe, 15.0, 700.0);

/// What the overlay measures text with: widths, and a face's line box
/// (ascent and descent).
pub struct Metrics<'a> {
    pub width: &'a dyn Fn(&str, Font) -> f32,
    pub line: &'a dyn Fn(Font) -> (f32, f32),
}

/// The colour a piece of text takes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ink {
    Main,
    Second,
    Hot,
}

/// What the glass carries, placed (DIPs from the glass's corner).
enum Piece {
    Tile { x: f32, y: f32, width: f32, height: f32 },
    Mark { kind: Kind, x: f32, y: f32 },
    /// Text by its baseline.
    Text { text: String, font: Font, ink: Ink, x: f32, baseline: f32 },
    Rule { x: f32, y: f32, height: f32 },
    Chart { x: f32, y: f32, width: f32, height: f32 },
}

/// The glass's size and corners, and what is on it.
struct Arranged {
    size: (f32, f32),
    radius: f32,
    pieces: Vec<Piece>,
}

/// The fonts a reading is set in at a size: main figure, unit, rest.
fn faces(reading: &Reading, figure: Font, word: Font) -> (Font, Font, Font) {
    (if reading.word { word } else { figure }, UNIT, REST)
}

/// How wide a reading's main figure and unit can be, and its rest.
fn widest(reading: &Reading, figure: Font, m: &Metrics) -> (f32, f32) {
    let (figure, unit, rest) = faces(reading, figure, figure);
    let main = |f: &str, u: &str| (m.width)(f, figure) + if u.is_empty() { 0.0 } else { UNIT_GAP + (m.width)(u, unit) };
    let now = main(&reading.figure, &reading.unit);
    let main = reading.widest.0.iter().map(|(f, u)| main(f, u)).fold(now, f32::max);
    let parts: f32 = reading.widest.1.iter().map(|forms| forms.iter().map(|form| (m.width)(form, rest)).fold(0.0, f32::max)).sum();
    let rest = (parts + reading.widest.1.len().saturating_sub(1) as f32 * (m.width)(SEPARATOR, rest)).max((m.width)(&reading.rest, rest));
    (main, rest)
}

/// Lays `readings` out as `shape` has them, at `px` physical pixels a DIP:
/// every line on a whole pixel.
fn arrange(readings: &[Reading], shape: Shape, m: &Metrics, px: f32) -> Arranged {
    let Shape { layout, rows, width } = shape;
    let snap = |v: f32| (v * px).round() / px;
    let up = |v: f32| (v * px).ceil() / px;
    let height = |font: Font| {
        let (ascent, descent) = (m.line)(font);
        (ascent, ascent + descent)
    };
    match layout {
        Layout::Card => {
            let mut pieces = Vec::new();
            let (hero, tiles): (Vec<&Reading>, Vec<&Reading>) = readings.iter().partition(|r| r.kind == Kind::Frames);
            let hero = hero.first().copied();
            // The tiles' width: the widest of their contents.
            let name_width = |r: &Reading| MARK + MARK_GAP + (m.width)(&r.name, NAME);
            let tile_inner = tiles
                .iter()
                .map(|r| {
                    let (main, rest) = widest(r, if r.word { WORD } else { FIGURE }, m);
                    name_width(r).max(main).max(rest)
                })
                .fold(0.0, f32::max);
            let tile_width = up((tile_inner + 2.0 * TILE_PAD.0).max(TILE_LEAST));
            let columns = tiles.len().min(2);
            let hero_inner = hero.map(|r| {
                let (main, rest) = widest(r, if r.word { HERO_WORD } else { HERO }, m);
                up(name_width(r).max(main).max(rest))
            });
            let inner = (columns as f32 * tile_width + columns.saturating_sub(1) as f32 * GAP).max(hero_inner.map_or(0.0, |w| w + GAP + CHART_LEAST));
            let tile_width = if columns == 2 { snap((inner - GAP) / 2.0) } else { inner };
            let (name_ascent, name_height) = height(NAME);
            let (rest_ascent, rest_height) = height(REST);
            let mut y = PAD;
            if let Some(r) = hero {
                let figure = if r.word { HERO_WORD } else { HERO };
                let (figure_ascent, figure_height) = height(figure);
                let name_base = snap(y + name_ascent);
                pieces.push(Piece::Mark { kind: r.kind, x: PAD, y: name_base - name_ascent / 2.0 - 1.0 });
                pieces.push(Piece::Text { text: r.name.clone(), font: NAME, ink: Ink::Second, x: PAD + MARK + MARK_GAP, baseline: name_base });
                let figure_base = snap(y + name_height + LEADING + figure_ascent);
                let figure_width = (m.width)(&r.figure, figure);
                pieces.push(Piece::Text { text: r.figure.clone(), font: figure, ink: if r.hot { Ink::Hot } else { Ink::Main }, x: PAD, baseline: figure_base });
                if !r.unit.is_empty() {
                    pieces.push(Piece::Text { text: r.unit.clone(), font: UNIT, ink: Ink::Second, x: snap(PAD + figure_width + UNIT_GAP), baseline: figure_base });
                }
                let mut bottom = y + name_height + LEADING + figure_height;
                if !r.rest.is_empty() {
                    let rest_base = snap(bottom + LEADING + rest_ascent);
                    pieces.push(Piece::Text { text: r.rest.clone(), font: REST, ink: Ink::Second, x: PAD, baseline: rest_base });
                    bottom += LEADING + rest_height;
                }
                let chart_x = PAD + hero_inner.unwrap() + GAP;
                pieces.push(Piece::Chart { x: chart_x, y: snap(y + name_height / 2.0), width: PAD + inner - chart_x, height: snap(bottom - y - name_height / 2.0) });
                y = up(bottom);
                if !tiles.is_empty() {
                    y += GAP + 4.0;
                }
            }
            if !tiles.is_empty() {
                let (figure_ascent, figure_height) = height(FIGURE);
                let rests = tiles.iter().any(|r| !r.rest.is_empty());
                let tile_height = up(2.0 * TILE_PAD.1 + name_height + LEADING + figure_height + if rests { LEADING + rest_height } else { 0.0 });
                for (i, r) in tiles.iter().enumerate() {
                    let (row, column) = (i / 2, i % 2);
                    // An odd last tile spans the row.
                    let alone = columns == 2 && i == tiles.len() - 1 && column == 0;
                    let x = PAD + column as f32 * (tile_width + GAP);
                    let top = y + row as f32 * (tile_height + GAP);
                    let width = if alone { inner } else { tile_width };
                    pieces.push(Piece::Tile { x, y: top, width, height: tile_height });
                    let (cx, cy) = (x + TILE_PAD.0, top + TILE_PAD.1);
                    let name_base = snap(cy + name_ascent);
                    pieces.push(Piece::Mark { kind: r.kind, x: cx, y: name_base - name_ascent / 2.0 - 1.0 });
                    pieces.push(Piece::Text { text: r.name.clone(), font: NAME, ink: Ink::Second, x: cx + MARK + MARK_GAP, baseline: name_base });
                    // A word sits on the figures' baseline.
                    let figure = if r.word { WORD } else { FIGURE };
                    let figure_base = snap(cy + name_height + LEADING + figure_ascent);
                    pieces.push(Piece::Text { text: r.figure.clone(), font: figure, ink: if r.hot { Ink::Hot } else { Ink::Main }, x: cx, baseline: figure_base });
                    if !r.unit.is_empty() {
                        let after = (m.width)(&r.figure, figure);
                        pieces.push(Piece::Text { text: r.unit.clone(), font: UNIT, ink: Ink::Second, x: snap(cx + after + UNIT_GAP), baseline: figure_base });
                    }
                    if !r.rest.is_empty() {
                        let rest_base = snap(cy + name_height + LEADING + figure_height + LEADING + rest_ascent);
                        pieces.push(Piece::Text { text: r.rest.clone(), font: REST, ink: Ink::Second, x: cx, baseline: rest_base });
                    }
                }
                let rows = tiles.len().div_ceil(2);
                y += rows as f32 * tile_height + (rows - 1) as f32 * GAP;
            }
            Arranged { size: (up(2.0 * PAD + inner), up(y + PAD)), radius: CARD_RADIUS, pieces }
        }
        // In as many rows as asked, or more where so many do not fit.
        Layout::Strip => (rows.max(1)..=readings.len().max(1))
            .map(|rows| strip(readings, rows, m, px))
            .find(|strip| strip.size.0 <= width)
            .unwrap_or_else(|| strip(readings, readings.len().max(1), m, px)),
    }
}

/// Lays `readings` out as a strip in `rows` rows (fewer if there are fewer
/// readings), filled in turn, each as long as it needs (the last may be
/// shorter); a column's readings' parts aligned.
fn strip(readings: &[Reading], rows: usize, m: &Metrics, px: f32) -> Arranged {
    let snap = |v: f32| (v * px).round() / px;
    let up = |v: f32| (v * px).ceil() / px;
    let height = |font: Font| {
        let (ascent, descent) = (m.line)(font);
        (ascent, ascent + descent)
    };
    let rows = rows.clamp(1, readings.len().max(1));
    let across = readings.len().div_ceil(rows).max(1);
    let rows = readings.len().div_ceil(across).max(1);
    let (figure_ascent, figure_height) = height(STRIP_FIGURE);
    let (name_ascent, _) = height(NAME);
    let pitch = up(figure_height + STRIP_LEADING);
    let glass_height = up(2.0 * STRIP_PAD.1 + figure_height + (rows - 1) as f32 * pitch);
    // Each column's widest name, figure and rest.
    let mut columns = vec![(0.0f32, 0.0f32, 0.0f32); across];
    for (i, r) in readings.iter().enumerate() {
        let (main, rest) = widest(r, if r.word { STRIP_WORD } else { STRIP_FIGURE }, m);
        let column = &mut columns[i % across];
        *column = (column.0.max((m.width)(&r.name, NAME)), column.1.max(main), column.2.max(if r.rest.is_empty() { 0.0 } else { rest }));
    }
    let mut pieces = Vec::new();
    let mut x = STRIP_PAD.0;
    for (c, &(name, main, rest)) in columns.iter().enumerate() {
        if c > 0 {
            x += STRIP_GAP;
            let inset = up(STRIP_PAD.1 + figure_height * 0.2);
            pieces.push(Piece::Rule { x: snap(x), y: inset, height: glass_height - 2.0 * inset });
            x += STRIP_GAP;
        }
        for (row, r) in readings.iter().skip(c).step_by(across).enumerate() {
            let baseline = snap(STRIP_PAD.1 + row as f32 * pitch + figure_ascent);
            pieces.push(Piece::Mark { kind: r.kind, x, y: baseline - name_ascent / 2.0 - 1.0 });
            pieces.push(Piece::Text { text: r.name.clone(), font: NAME, ink: Ink::Second, x: snap(x + MARK + MARK_GAP), baseline });
            let at = x + MARK + MARK_GAP + name + REST_GAP;
            let figure = if r.word { STRIP_WORD } else { STRIP_FIGURE };
            pieces.push(Piece::Text { text: r.figure.clone(), font: figure, ink: if r.hot { Ink::Hot } else { Ink::Main }, x: snap(at), baseline });
            if !r.unit.is_empty() {
                let after = (m.width)(&r.figure, figure);
                pieces.push(Piece::Text { text: r.unit.clone(), font: UNIT, ink: Ink::Second, x: snap(at + after + UNIT_GAP), baseline });
            }
            if !r.rest.is_empty() {
                pieces.push(Piece::Text { text: r.rest.clone(), font: REST, ink: Ink::Second, x: snap(at + main + REST_GAP), baseline });
            }
        }
        x += MARK + MARK_GAP + name + REST_GAP + main + if rest > 0.0 { REST_GAP + rest } else { 0.0 };
    }
    // One row is a pill; more, a card's corners.
    let radius = if rows == 1 { glass_height / 2.0 } else { STRIP_RADIUS };
    Arranged { size: (up(x + STRIP_PAD.0), glass_height), radius, pieces }
}

/// How large the glass is for `readings` laid out as `shape` has them
/// (DIPs), at `px` physical pixels a DIP: as wide as their values can be,
/// not as they are now. The overlay's window is `MARGIN` larger every way.
pub fn size(readings: &[Reading], shape: Shape, px: f32, m: &Metrics) -> (f32, f32) {
    arrange(readings, shape, m, px).size
}

/// The glass's corner radius (DIPs).
pub fn radius(readings: &[Reading], shape: Shape, px: f32, m: &Metrics) -> f32 {
    arrange(readings, shape, m, px).radius
}

/// Draws the shadow the glass for `readings` casts, the glass's corner at
/// the canvas's: outside the glass only, `MARGIN` around it at most.
pub fn shadow(frame: &dyn Canvas, readings: &[Reading], shape: Shape, glass: Glass, dragged: bool, px: f32) {
    let m = Metrics { width: &|text, font| frame.measure(text, font), line: &|font| frame.baseline(font) };
    let arranged = arrange(readings, shape, &m, px);
    let (palette, presence) = if dragged { (DRAGGED.tone.palette(), DRAGGED.presence) } else { (glass.tone.palette(), glass.presence) };
    let (width, height) = arranged.size;
    for (color, blur, drop) in palette.shadows {
        frame.shadow(color.alpha(presence), 0.0, 0.0, width, height, arranged.radius, blur, drop);
    }
}

/// A reading said over the glass while it is being set (how clear it is
/// made): `name`, `figure` and `unit` written as the overlay's own readings
/// are, in the middle of glass `size` large (DIPs), on a plate of the
/// glass's tint, near opaque, under its rim.
pub fn say(frame: &dyn Canvas, (name, figure, unit): (&str, &str, &str), size: (f32, f32), glass: Glass) {
    let palette = glass.tone.palette();
    let parts = [(name, NAME, palette.second, 6.0), (figure, STRIP_FIGURE, palette.ink, 3.0), (unit, UNIT, palette.second, 0.0)];
    let width: f32 = parts.iter().map(|(text, font, _, after)| frame.measure(text, *font) + after).sum();
    let (ascent, descent) = frame.baseline(STRIP_FIGURE);
    let (w, h) = ((width + 28.0).min(size.0), (ascent + descent + 8.0).min(size.1));
    let (x, y) = ((size.0 - w) / 2.0, (size.1 - h) / 2.0);
    frame.fill_rounded(Color::hex(palette.tint, 0.92), x, y, w, h, h / 2.0);
    let rim = Fill::Down { top: y, from: palette.rim.0, bottom: y + h, to: palette.rim.1 };
    frame.stroke_rounded(rim, x, y, w, h, h / 2.0, 1.0);
    // On one baseline, the figure's.
    let baseline = y + (h - ascent - descent) / 2.0 + ascent;
    let mut at = x + (w - width) / 2.0;
    for (text, font, ink, after) in parts {
        let wide = frame.measure(text, font);
        frame.text(text, font, ink, at, baseline - frame.baseline(font).0, wide + 1.0, Align::Start);
        at += wide + after;
    }
}

/// How the overlay is in hand: not, or dragged.
#[derive(Clone, Copy, PartialEq)]
pub enum Hand {
    Free,
    Dragged,
}

/// Draws the glass for `readings` from the canvas's corner: its tint (over
/// the screen behind, blurred, which the window draws), rim, and the
/// readings on it, their words and marks in `words`' colours (see `words_kept`),
/// at `px` physical pixels a DIP; dragged, in the colour
/// that says it is being moved. Its shadow is drawn apart (see `shadow`). Its words, marks and chart outlined as its
/// glass is made clear where `outline` (see `halo`).
#[allow(clippy::too_many_arguments)]
pub fn paint(frame: &dyn Canvas, readings: &[Reading], frames: &[Option<f32>], shape: Shape, glass: Glass, words: Tone, outline: bool, hand: Hand, px: f32) {
    let dragged = hand == Hand::Dragged;
    let m = Metrics { width: &|text, font| frame.measure(text, font), line: &|font| frame.baseline(font) };
    let arranged = arrange(readings, shape, &m, px);
    let (glass, tint) = if dragged { (DRAGGED, DRAGGED_TINT) } else { (glass, glass.tone.palette().tint) };
    let words = if dragged { DRAGGED.tone } else { words };
    let (palette, written) = (glass.tone.palette(), words.palette());
    let (width, height) = arranged.size;
    let (x0, y0, radius) = (0.0, 0.0, arranged.radius);
    frame.fill_rounded(Color::hex(tint, glass.opacity * glass.presence), x0, y0, width, height, radius);
    let ink = |ink: Ink| match ink {
        Ink::Main => written.ink,
        Ink::Second => written.second,
        Ink::Hot => written.hot,
    };
    // The glass's own pieces, then what is written on it, ringed by a glow as the glass is not there (see `halo`).
    for piece in &arranged.pieces {
        match *piece {
            Piece::Tile { x, y, width, height } => frame.fill_rounded(palette.tile.alpha(glass.presence), x0 + x, y0 + y, width, height, TILE_RADIUS),
            Piece::Rule { x, y, height } => frame.fill(palette.rim.1.alpha(glass.presence), x0 + x, y0 + y, 1.0 / px, height),
            _ => {}
        }
    }
    let ringed = if outline { halo(glass, words) } else { None };
    if let Some(halo) = ringed {
        frame.ring(halo);
    }
    for piece in &arranged.pieces {
        match *piece {
            Piece::Mark { kind, x, y } => frame.fill_circle(kind.mark(written), Point { x: x0 + x + MARK / 2.0, y: y0 + y }, MARK / 2.0),
            Piece::Text { ref text, font, ink: color, x, baseline } => {
                let (ascent, _) = frame.baseline(font);
                frame.text(text, font, ink(color), x0 + x, y0 + baseline - ascent, frame.measure(text, font) + 1.0, Align::Start);
            }
            Piece::Chart { x, y, width, height } => chart(frame, frames, Kind::Frames.mark(written), x0 + x, y0 + y, width, height, px),
            Piece::Tile { .. } | Piece::Rule { .. } => {}
        }
    }
    if ringed.is_some() {
        frame.unring();
    }
    // The rim: one pixel inside the glass's edge, lit from above.
    let line = 1.0 / px;
    let rim = Fill::Down { top: y0, from: palette.rim.0.alpha(glass.presence), bottom: y0 + height, to: palette.rim.1.alpha(glass.presence) };
    frame.stroke_rounded(rim, x0, y0, width, height, radius, line);
}

/// The frame rate's recent course, in `color`, filling the box at (`x`,
/// `y`): its range from a little under its least to its most, the latest on
/// the right; gaps where no frames came.
#[allow(clippy::too_many_arguments)]
fn chart(frame: &dyn Canvas, frames: &[Option<f32>], color: Color, x: f32, y: f32, width: f32, height: f32, px: f32) {
    let read: Vec<f32> = frames.iter().flatten().copied().collect();
    if read.len() < 2 {
        return;
    }
    let most = read.iter().copied().fold(f32::MIN, f32::max);
    let least = read.iter().copied().fold(f32::MAX, f32::min);
    // At least a tenth of the most as range: a steady rate draws near flat.
    let span = (most - least).max(most * 0.1).max(1.0);
    let low = most - span * 1.1;
    let step = width / (CHART - 1) as f32;
    let start = CHART.saturating_sub(frames.len());
    let line = 1.5;
    let at = |i: usize, fps: f32| Point { x: x + (start + i) as f32 * step, y: y + line + (1.0 - (fps - low) / (most - low)) * (height - 2.0 * line) };
    // Each unbroken run of samples, drawn alone.
    let mut run: Vec<Point> = Vec::new();
    let flush = |run: &mut Vec<Point>| {
        if run.len() >= 2 {
            let mut area = run.clone();
            area.push(Point { x: run.last().unwrap().x, y: y + height });
            area.push(Point { x: run[0].x, y: y + height });
            frame.fill_shape(&area, Fill::Down { top: y, from: color.alpha(0.28), bottom: y + height, to: color.alpha(0.0) });
            frame.stroke(run, color, line);
        }
        run.clear();
    };
    for (i, fps) in frames.iter().enumerate() {
        match fps {
            Some(fps) => run.push(at(i, *fps)),
            None => flush(&mut run),
        }
    }
    let last = run.last().copied();
    flush(&mut run);
    if let Some(point) = last {
        frame.fill_circle(color, point, (2.5 * px).round() / px);
    }
}

/// Relative luminance (0 black, 1 white) of an sRGB colour channel set,
/// as WCAG measures it.
pub fn luminance(r: f32, g: f32, b: f32) -> f32 {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// The sRGB grey of relative luminance `l`.
fn grey(l: f32) -> f32 {
    if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// The contrast of text in `color` on `ground`'s glass, its tint drawn at `tint` (opacity), on a tile drawn at `tile`
/// (opacity, 0 none), over a grey of luminance `behind`. Blended as the desktop blends them, in sRGB values; compared
/// as WCAG compares.
fn contrast(color: Color, ground: Tone, tint: f32, tile: f32, behind: f32) -> f32 {
    let palette = ground.palette();
    let glass = Color::hex(palette.tint, 1.0);
    let over = |top: f32, alpha: f32, under: f32| alpha * top + (1.0 - alpha) * under;
    let back = grey(behind);
    let mut under = (over(glass.r, tint, back), over(glass.g, tint, back), over(glass.b, tint, back));
    let t = palette.tile;
    under = (over(t.r, tile, under.0), over(t.g, tile, under.1), over(t.b, tile, under.2));
    let text = (over(color.r, color.a, under.0), over(color.g, color.a, under.1), over(color.b, color.a, under.2));
    let (a, b) = (luminance(under.0, under.1, under.2), luminance(text.0, text.1, text.2));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The least contrast `words`' colours of words keep on `glass` as it is drawn (its tint and tiles as much as there
/// is of it), on a tile or not, over a grey of luminance `behind`.
fn least_contrast(words: Tone, glass: Glass, behind: f32) -> f32 {
    let palette = words.palette();
    let (tint, tile) = (glass.opacity * glass.presence, glass.tone.palette().tile.a * glass.presence);
    let mut least = f32::INFINITY;
    for color in [palette.ink, palette.second, palette.hot] {
        for tile in [0.0, tile] {
            least = least.min(contrast(color, glass.tone, tint, tile, behind));
        }
    }
    least
}

/// How many tenths of what is behind `glass` (see `Glass::behind`) `words`' colours of words keep WCAG's contrast
/// over, through the glass as it is drawn.
fn legible_over(words: Tone, glass: Glass) -> usize {
    glass.behind.iter().filter(|&&behind| least_contrast(words, glass, behind) >= LEGIBLE).count()
}

/// The least tint `tone`'s glass needs for every colour of words on it to
/// keep WCAG's contrast over a grey of luminance `behind`; wholly opaque if
/// even that is not enough.
fn least_tint(tone: Tone, behind: f32) -> f32 {
    (0..=100)
        .map(|i| i as f32 / 100.0)
        .find(|&opacity| least_contrast(tone, Glass { tone, opacity, presence: 1.0, behind: [behind; 9] }, behind) >= LEGIBLE)
        .unwrap_or(1.0)
        .max(LEAST)
}

/// The least tint `tone`'s glass needs for the strokes of what is drawn behind it, from luminance `darkest` to
/// `brightest`, to keep no more than a faint contrast through it (see `FAINT`): a page of words behind it taken out of
/// its own words' way, an even screen left as it is.
fn quiet_tint(tone: Tone, darkest: f32, brightest: f32) -> f32 {
    let glass = Color::hex(tone.palette().tint, 1.0);
    let through = |opacity: f32, behind: f32| {
        let over = |top: f32| opacity * top + (1.0 - opacity) * grey(behind);
        luminance(over(glass.r), over(glass.g), over(glass.b))
    };
    (0..=100)
        .map(|i| i as f32 / 100.0)
        .find(|&opacity| {
            let (a, b) = (through(opacity, darkest), through(opacity, brightest));
            (a.max(b) + 0.05) / (a.min(b) + 0.05) <= FAINT
        })
        .unwrap_or(1.0)
}

/// The tone whose colours `glass`'s words are written in: its own, where they keep WCAG's contrast on it as it is
/// drawn over all of what is behind it; else the one whose keep it over more of what is behind (the other's, where
/// the glass is made clearer than its words need: dark words over a white page, light glass or dark, and light words
/// over a dark terminal for all its white words), the one keeping more of it over the middle of what is behind where
/// both keep it over as much.
pub fn words(glass: Glass) -> Tone {
    let other = match glass.tone {
        Tone::Dark => Tone::Light,
        Tone::Light => Tone::Dark,
    };
    let (own, theirs) = (legible_over(glass.tone, glass), legible_over(other, glass));
    let middle = glass.behind[4];
    let closer = least_contrast(other, glass, middle) > least_contrast(glass.tone, glass, middle);
    if own < glass.behind.len() && (theirs > own || (theirs == own && closer)) {
        other
    } else {
        glass.tone
    }
}

/// The colours `glass`'s words are written in, looked at again (see `words`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Words {
    pub tone: Tone,
    /// Whether the other tone's would have been chosen at this look.
    pub doubted: bool,
}

/// The colours `glass`'s words are written in after `before`: as `words` chooses them the first time; then the same,
/// unless the other's are chosen two looks in a row, as the glass's tint clears (what is behind changed, not something
/// moving about the middle of it, which turned them light and dark look by look), or at once where they are legible
/// over none of what is behind (a white page come up under light words).
pub fn words_kept(glass: Glass, before: Option<Words>) -> Words {
    let best = words(glass);
    match before {
        Some(before) if before.tone != best && !before.doubted && legible_over(before.tone, glass) > 0 => Words { tone: before.tone, doubted: true },
        _ => Words { tone: best, doubted: false },
    }
}

/// The glow about `glass`'s words and marks, written in `words`' colours: of the other tone's ink, as opaque as the
/// glass is not there (see `HALO`), what the glass did of keeping them apart from what is behind done by it.
fn halo(glass: Glass, words: Tone) -> Option<Color> {
    let ring = match words {
        Tone::Dark => Color::hex(0x000000, 1.0),
        Tone::Light => Color::hex(0xFFFFFF, 1.0),
    };
    let strength = HALO * (1.0 - glass.presence);
    (strength > 0.0).then(|| ring.alpha(strength))
}

/// The tone the glass is held to by the panel's theme `pref` (light or dark as chosen, or as the system's apps are);
/// none, where it follows what is behind it.
pub fn held_to(pref: crate::ui::prefs::ThemePref) -> Option<Tone> {
    use crate::ui::prefs::ThemePref;
    match pref {
        ThemePref::Light => Some(Tone::Light),
        ThemePref::Dark => Some(Tone::Dark),
        ThemePref::System => Some(if crate::os::apps_dark() { Tone::Dark } else { Tone::Light }),
        ThemePref::Backdrop => None,
    }
}

/// How the glass is tinted over a screen of `behind`'s luminances (0–1,
/// any order; none: not seen, taken as anything from black to white),
/// following `before`, how it was and the tint the look before needed: in the tone `chosen`, else in the tone that
/// needs less tint to keep its words legible over the brightest of what is behind (dark glass) or the darkest (light
/// glass), switching only for a clear gain; as little tint as that, and as the look before needed too (it darkens at
/// once, for the words' sake, and clears as soon as two looks in a row see it may: what is behind changed, not a
/// flash that came and went). With the tint this look needed, for the next.
pub fn glass(behind: &mut [f32], before: Option<(Glass, f32)>, chosen: Option<Tone>) -> (Glass, f32) {
    let (tenths, strokes) = if behind.is_empty() {
        (UNSEEN, (0.0, 1.0))
    } else {
        behind.sort_by(f32::total_cmp);
        let at = |share: f32| behind[((behind.len() - 1) as f32 * share).round() as usize];
        (std::array::from_fn(|i| at((i + 1) as f32 / 10.0)), (at(DETAIL), at(1.0 - DETAIL)))
    };
    let (darkest, brightest) = (at_share(&tenths, EXTREME), at_share(&tenths, 1.0 - EXTREME));
    let quiet = |tone: Tone| quiet_tint(tone, strokes.0, strokes.1);
    let dark = least_tint(Tone::Dark, brightest).max(quiet(Tone::Dark));
    let light = least_tint(Tone::Light, darkest).max(quiet(Tone::Light));
    let tone = match (chosen, before.map(|(glass, _)| glass.tone)) {
        (Some(tone), _) => tone,
        (None, Some(Tone::Dark)) if light + SWITCH >= dark => Tone::Dark,
        (None, Some(Tone::Light)) if dark + SWITCH >= light => Tone::Light,
        _ if dark <= light => Tone::Dark,
        _ => Tone::Light,
    };
    let needed = if tone == Tone::Dark { dark } else { light };
    let opacity = match before {
        Some((before, needed_before)) if before.tone == tone => needed.max(needed_before),
        _ => needed,
    };
    (Glass { tone, opacity, presence: 1.0, behind: tenths }, needed)
}

/// Of the tenths of what is behind (see `Glass::behind`), the one at `share` of it (0.1 the first, 0.9 the last).
fn at_share(tenths: &[f32; 9], share: f32) -> f32 {
    tenths[((share * 10.0).round() as usize).clamp(1, 9) - 1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::{MemorySample, SystemSample};

    #[test]
    fn as_little_tint_as_keeps_the_words_legible() {
        for tone in [Tone::Dark, Tone::Light] {
            for behind in [0.0, 0.05, 0.2, 0.5, 1.0] {
                let opacity = least_tint(tone, behind);
                let palette = tone.palette();
                let holds = |opacity: f32| {
                    [palette.ink, palette.second, palette.hot].iter().all(|&c| [0.0, palette.tile.a].iter().all(|&tile| contrast(c, tone, opacity, tile, behind) >= LEGIBLE))
                };
                // Every colour holds its contrast at that tint (or the tint
                // is wholly opaque); a step clearer, one does not, unless
                // the least glass is already more.
                assert!(holds(opacity) || opacity == 1.0, "{tone:?} {behind} {opacity}");
                assert!(opacity == LEAST || !holds(opacity - 0.01), "{tone:?} {behind} {opacity}");
            }
        }
        // Dark glass over a dark game is clear; light glass over a white page.
        assert_eq!(least_tint(Tone::Dark, 0.02), LEAST);
        assert_eq!(least_tint(Tone::Light, 1.0), LEAST);
    }

    #[test]
    fn the_tone_follows_what_is_behind_without_flipping() {
        let dark_scene = || vec![0.02; 100];
        let white_page = || vec![1.0; 100];
        let first = glass(&mut dark_scene(), None, None);
        assert_eq!(first.0.tone, Tone::Dark);
        let page = glass(&mut white_page(), Some(first), None).0;
        assert_eq!(page.tone, Tone::Light);
        // A few bright pixels do not decide it.
        let mut specks = dark_scene();
        specks[..2].fill(1.0);
        assert_eq!(glass(&mut specks, Some(first), None).0, first.0);
        // Darkening at once; clearing once two looks in a row see it may: a flash for one look does not pump it.
        let (bright, dark) = (least_tint(Tone::Dark, 0.25), least_tint(Tone::Dark, 0.02));
        assert!(bright > dark);
        let mut look = glass(&mut dark_scene(), None, None);
        let mut tints = Vec::new();
        for scene in [0.25, 0.02, 0.02, 0.25, 0.25, 0.02, 0.02] {
            look = glass(&mut vec![scene; 100], Some(look), None);
            assert_eq!(look.0.tone, Tone::Dark);
            tints.push(look.0.opacity);
        }
        assert_eq!(tints, vec![bright, bright, dark, bright, bright, bright, dark]);
        // Unseen, the tint is enough for anything.
        let unseen = glass(&mut [], None, None).0;
        assert!(unseen.opacity >= least_tint(unseen.tone, if unseen.tone == Tone::Dark { 1.0 } else { 0.0 }));
    }

    /// However clear the glass is made, its words are written in the colours legible over more of what is behind it,
    /// its own while they are legible over all of it, and ringed by a glow as the glass is not there: a report's
    /// overlay made wholly clear over a white page wrote its words white, for the dark glass no longer there, and one
    /// over a dark terminal wrote them dark, for the terminal's few white words. Over even greys, a white page with a
    /// dark bar along it, a terminal, in the tone the theme holds it to or as it follows what is behind, at every
    /// clarity.
    #[test]
    fn its_words_stay_legible_however_clear_its_glass() {
        let (mut page, mut terminal) = (vec![1.0; 100], vec![0.9; 100]);
        page[..30].fill(0.01);
        terminal[..85].fill(0.01);
        let mut scenes = vec![page.clone(), terminal.clone()];
        scenes.extend([0.0, 0.02, 0.1, 0.3, 0.6, 1.0].map(|grey| vec![grey; 100]));
        let other = |tone: Tone| if tone == Tone::Dark { Tone::Light } else { Tone::Dark };
        for chosen in [None, Some(Tone::Dark), Some(Tone::Light)] {
            for scene in &scenes {
                let looked = glass(&mut scene.clone(), None, chosen).0;
                for tenth in 0..=10 {
                    let glass = Glass { presence: tenth as f32 / 10.0, ..looked };
                    let written = words(glass);
                    let said = format!("{chosen:?} behind {:?} presence {}", glass.behind, glass.presence);
                    assert!(legible_over(written, glass) >= legible_over(other(written), glass), "{said}: {written:?} words legible over less");
                    if legible_over(glass.tone, glass) == glass.behind.len() {
                        assert_eq!(written, glass.tone, "{said}");
                    }
                    // Ringed in the other colour as the glass is not there.
                    let ring = halo(glass, written);
                    assert_eq!(ring.map(|ring| ring.a), (glass.presence < 1.0).then_some(HALO * (1.0 - glass.presence)), "{said}");
                    assert!(ring.is_none_or(|ring| (ring.r > 0.5) == (written == Tone::Light)), "{said}");
                }
                // All of the glass there, its own words, legible where its tint can make them so.
                let whole = Glass { presence: 1.0, ..looked };
                assert_eq!(words(whole), whole.tone, "{chosen:?} {:?}", whole.behind);
            }
        }
        // The reports': with no glass, dark words over a white page, light words over a dark terminal, in either tone.
        for tone in [Tone::Dark, Tone::Light] {
            let clear = Glass { presence: 0.0, ..glass(&mut vec![1.0; 100], None, Some(tone)).0 };
            assert_eq!(words(clear), Tone::Light);
            assert_eq!(legible_over(Tone::Light, clear), clear.behind.len());
            let clear = Glass { presence: 0.0, ..glass(&mut terminal.clone(), None, Some(tone)).0 };
            assert_eq!(words(clear), Tone::Dark, "{tone:?}");
        }
    }

    /// Glass looked at again over another scene is drawn alike where its tint, opacity and presence are the same (it
    /// was drawn again at every look a game's scene changed, nothing on it changed: a review), and not where one is not.
    #[test]
    fn glass_over_another_scene_is_drawn_alike() {
        let (a, b) = (glass(&mut vec![0.02; 100], None, Some(Tone::Dark)).0, glass(&mut vec![0.03; 100], None, Some(Tone::Dark)).0);
        assert_ne!(a, b);
        assert!(a.drawn_alike(&b));
        assert!(!a.drawn_alike(&Glass { opacity: a.opacity + 0.1, ..a }));
        assert!(!a.drawn_alike(&Glass { presence: 0.5, ..a }));
        assert!(!a.drawn_alike(&Glass { tone: Tone::Light, ..a }));
    }

    /// Its words keep their colours while what is behind it moves about the middle, the colours of either keeping them
    /// legible over about as much of it (a review: a clear overlay over a game half dark and half bright turned its
    /// words light and dark look by look), and change once what is behind has changed for good (a white page come up).
    #[test]
    fn its_words_do_not_flip_as_what_is_behind_moves_about_the_middle() {
        let scene = |dark: usize| {
            let mut behind = vec![0.95; 100];
            behind[..dark].fill(0.02);
            behind
        };
        for chosen in [Some(Tone::Dark), Some(Tone::Light), None] {
            let (mut before, mut kept, mut written, mut plain) = (None, None, Vec::new(), Vec::new());
            for look in 0..40 {
                let dark = [40, 60][look % 2];
                let looked = glass(&mut scene(dark), before, chosen);
                before = Some(looked);
                let clear = Glass { presence: 0.0, ..looked.0 };
                plain.push(words(clear));
                let now = words_kept(clear, kept);
                kept = Some(now);
                written.push(now.tone);
            }
            let turns = |tones: &[Tone]| tones.windows(2).filter(|pair| pair[0] != pair[1]).count();
            assert!(turns(&plain) > 1, "{chosen:?}: the scenes do not move it about the middle");
            assert_eq!(turns(&written), 0, "{chosen:?}: {written:?}");
            // A white page come up under light words: dark words, at once. A terminal under dark words: light ones.
            let light = Words { tone: Tone::Dark, doubted: false };
            let page = Glass { presence: 0.0, ..glass(&mut vec![1.0; 100], before, chosen).0 };
            assert_eq!(words_kept(page, Some(light)).tone, Tone::Light, "{chosen:?}");
            let terminal = Glass { presence: 0.0, ..glass(&mut vec![0.01; 100], before, chosen).0 };
            assert_eq!(words_kept(terminal, Some(Words { tone: Tone::Light, doubted: false })).tone, Tone::Dark, "{chosen:?}");
            // A screen mostly bright come up under light words, legible over its dark part: dark words at the second look.
            let bright = Glass { presence: 0.0, ..glass(&mut scene(20), before, chosen).0 };
            let first = words_kept(bright, Some(light));
            assert_eq!((first.tone, words_kept(bright, Some(first)).tone), (Tone::Dark, Tone::Light), "{chosen:?}");
        }
    }

    /// What is written behind the glass is taken out of its words' way: the glass over a terminal's white words on
    /// black, or a page's black words on white, is tinted till those strokes keep no more than a faint contrast through
    /// it; over an even screen, as little as its words need, as before.
    #[test]
    fn its_glass_quiets_what_is_written_behind_it() {
        let through = |glass: Glass, behind: f32| {
            let tint = Color::hex(glass.tone.palette().tint, 1.0);
            let over = |top: f32| glass.opacity * top + (1.0 - glass.opacity) * grey(behind);
            luminance(over(tint.r), over(tint.g), over(tint.b))
        };
        let faint = |glass: Glass, dark: f32, bright: f32| {
            let (a, b) = (through(glass, dark), through(glass, bright));
            (a.max(b) + 0.05) / (a.min(b) + 0.05) <= FAINT + 1e-3
        };
        let (mut terminal, mut page) = (vec![0.01; 100], vec![1.0; 100]);
        terminal[..8].fill(0.9);
        page[..8].fill(0.01);
        for tone in [Tone::Dark, Tone::Light] {
            for (scene, even) in [(&terminal, 0.01), (&page, 1.0)] {
                let busy = glass(&mut scene.clone(), None, Some(tone)).0;
                let plain = glass(&mut vec![even; 100], None, Some(tone)).0;
                assert!(faint(busy, 0.01, if even < 0.5 { 0.9 } else { 1.0 }) || busy.opacity == 1.0, "{tone:?} {:?}", busy.opacity);
                assert!(busy.opacity >= plain.opacity, "{tone:?} {} {}", busy.opacity, plain.opacity);
                assert_eq!(plain.opacity, least_tint(tone, even));
            }
        }
        // Where its words alone need little of it: dark glass over a terminal, light glass over a page.
        assert!(glass(&mut terminal.clone(), None, Some(Tone::Dark)).0.opacity > least_tint(Tone::Dark, 0.01));
        assert!(glass(&mut page.clone(), None, Some(Tone::Light)).0.opacity > least_tint(Tone::Light, 1.0));
        // A stray pixel or two do not.
        let mut specks = vec![0.01; 100];
        specks[..2].fill(1.0);
        assert_eq!(glass(&mut specks, None, Some(Tone::Dark)).0.opacity, least_tint(Tone::Dark, 0.01));
    }

    /// The glass takes the tone the panel's theme holds it to, whatever is behind it, as tinted as its words need
    /// there; following what is behind, as before. Turned from one to the other, at once.
    #[test]
    fn its_glass_takes_the_tone_the_theme_chose() {
        use crate::ui::prefs::ThemePref;
        let (page, scene) = (|| vec![1.0; 100], || vec![0.02; 100]);
        let dark = glass(&mut page(), None, Some(Tone::Dark)).0;
        assert_eq!((dark.tone, dark.opacity), (Tone::Dark, least_tint(Tone::Dark, 1.0)));
        assert!(legible_over(Tone::Dark, dark) == dark.behind.len() || dark.opacity == 1.0);
        let light = glass(&mut scene(), None, Some(Tone::Light)).0;
        assert_eq!((light.tone, light.opacity), (Tone::Light, least_tint(Tone::Light, 0.02)));
        assert!(legible_over(Tone::Light, light) == light.behind.len() || light.opacity == 1.0);
        // Following what is behind, a page is light glass; held dark, the same page is dark glass at once.
        let followed = glass(&mut page(), None, None);
        assert_eq!(followed.0.tone, Tone::Light);
        let held = glass(&mut page(), Some(followed), Some(Tone::Dark));
        assert_eq!((held.0.tone, held.0.opacity), (Tone::Dark, least_tint(Tone::Dark, 1.0)));
        assert_eq!(held_to(ThemePref::Light), Some(Tone::Light));
        assert_eq!(held_to(ThemePref::Dark), Some(Tone::Dark));
        assert_eq!(held_to(ThemePref::Backdrop), None);
        assert_eq!(held_to(ThemePref::System), Some(if crate::os::apps_dark() { Tone::Dark } else { Tone::Light }));
    }

    fn sample(game: bool) -> Sample {
        Sample {
            t: 0,
            cpu: Some(40.0),
            threads: Vec::new(),
            ghz: None,
            kinds_ghz: Vec::new(),
            cpu_utility: None,
            threads_ghz: Vec::new(),
            memory: MemorySample { used: 8 << 30, committed: 0, commit_limit: 0, cached: 0 },
            gpus: Vec::new(),
            net_down: None,
            net_up: None,
            net_total_down: 0,
            net_total_up: 0,
            ping_ms: None,
            ping_loss: None,
            network: None,
            disk_read: None,
            disk_write: None,
            drive_rates: Vec::new(),
            disk_active: None,
            volumes: Vec::new(),
            processes: Vec::new(),
            processes_t: 0,
            system: SystemSample { uptime_s: 0, processes: 0, threads: 0, handles: 0 },
            battery: None,
            cpu_sensors: None,
            board: None,
            drive_temps: Vec::new(),
            dimm_temps: Vec::new(),
            mic_muted: Some(true),
            game: game.then(|| GameSample {
                name: "Game".into(),
                program: "game".into(),
                pid: 1,
                fps: Some(143.6),
                low: None,
                longest_ms: Some(9.26),
                refresh_hz: Some(144),
                screen: None,
                gpu_index: None,
                cpu: None,
                gpu: None,
                mem: None,
                vram: None,
                gpu_limit: None,
                playing_s: 0,
                by_hand: false,
            }),
            wsl: None,
            docker: None,
            ports: None,
            devices: Vec::new(),
        }
    }

    fn items<'a>(names: &[&'a str]) -> Vec<&'a str> {
        names.to_vec()
    }

    fn info() -> StaticInfo {
        crate::ui::view::tests::info()
    }

    /// Counts the outlines begun on it (see `Canvas::ring`), drawing nothing.
    #[derive(Default)]
    struct Outlines(std::cell::Cell<usize>);
    impl Canvas for Outlines {
        fn text(&self, _: &str, _: Font, _: Color, _: f32, _: f32, _: f32, _: crate::ui::canvas::Align) {}
        fn markdown(&self, _: &str, _: Font, _: crate::ui::canvas::Inks, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
            0.0
        }
        fn measure(&self, text: &str, _: Font) -> f32 {
            text.len() as f32 * 6.0
        }
        fn baseline(&self, _: Font) -> (f32, f32) {
            (10.0, 2.0)
        }
        fn ink(&self, _: &str, _: Font) -> (f32, f32) {
            (2.0, 10.0)
        }
        fn clip(&self, _: f32, _: f32, _: f32, _: f32) {}
        fn unclip(&self) {}
        fn fill(&self, _: Color, _: f32, _: f32, _: f32, _: f32) {}
        fn fill_rounded(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn fill_circle(&self, _: Color, _: crate::ui::canvas::Point, _: f32) {}
        fn stroke(&self, _: &[crate::ui::canvas::Point], _: Color, _: f32) {}
        fn stroke_dashed(&self, _: &[crate::ui::canvas::Point], _: Color, _: f32) {}
        fn fill_shape(&self, _: &[crate::ui::canvas::Point], _: crate::ui::canvas::Fill) {}
        fn stroke_rounded(&self, _: crate::ui::canvas::Fill, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn shadow(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn frosted(&self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {}
        fn arc(&self, _: crate::ui::canvas::Point, _: f32, _: f32, _: f32, _: Color, _: f32) {}
        fn icon(&self, _: crate::ui::icons::Icon, _: crate::ui::canvas::Point, _: f32, _: Color) {}
        fn mark(&self, _: crate::ui::marks::Mark, _: crate::ui::canvas::Point, _: f32, _: Color, _: f32) {}
        fn picture_within(&self, _: &crate::ui::canvas::Picture, _: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {}
        fn on_pixels(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
            (x, y, w, h)
        }
        fn ring(&self, _: Color) {
            self.0.set(self.0.get() + 1);
        }
    }

    /// The GPU it shows: the game's; with none, the busiest discrete GPU awake, even where the processor's own is busier
    /// (it draws the desktop), else the busiest (a laptop's discrete GPU asleep, or none).
    #[test]
    fn it_shows_the_game_s_gpu_else_a_discrete_one_awake() {
        use crate::reading::{GpuInfo, GpuSample};
        let mut info = info();
        let card = info.gpus[0].clone();
        info.gpus = vec![GpuInfo { integrated: true, ..card.clone() }, GpuInfo { integrated: false, ..card }];
        let mut s = sample(false);
        s.gpus = vec![GpuSample { usage: Some(30.0), ..Default::default() }, GpuSample { usage: Some(2.0), ..Default::default() }];
        assert_eq!(shown_gpu(&s, &info, None), Some(1));
        s.gpus[1].asleep = true;
        assert_eq!(shown_gpu(&s, &info, None), Some(0));
        let game = GameSample { gpu_index: Some(0), ..sample(true).game.unwrap() };
        s.gpus[1].asleep = false;
        assert_eq!(shown_gpu(&s, &info, Some(&game)), Some(0));
        s.gpus[1] = GpuSample::default();
        assert_eq!(shown_gpu(&s, &info, None), Some(0), "the discrete one gone");
        info.gpus[1].integrated = true;
        s.gpus[1].usage = Some(2.0);
        assert_eq!(shown_gpu(&s, &info, None), Some(0), "the busiest, none discrete");
    }

    /// With its glass made clear, its words are outlined where the outline is on (as it is unless turned off), and
    /// not where it is turned off: over the same glass, the same words, in the same colours.
    #[test]
    fn its_words_are_outlined_unless_the_outline_is_turned_off() {
        let mut s = sample(true);
        s.cpu = Some(49.0);
        let readings = readings(&s, &info(), s.game.as_ref(), false, &items(&["frames", "cpu", "gpu"]), Lang::Zh);
        let shape = Shape { layout: Layout::Strip, rows: 1, width: f32::INFINITY };
        let clear = Glass { tone: Tone::Dark, opacity: 0.6, presence: 0.0, behind: UNSEEN };
        let outlines = |outline: bool| {
            let canvas = Outlines::default();
            paint(&canvas, &readings, &[], shape, clear, words(clear), outline, Hand::Free, 1.0);
            canvas.0.get()
        };
        assert_eq!(outlines(true), 1);
        assert_eq!(outlines(false), 0);
        assert!(crate::settings::OverlaySettings::default().outline);
    }

    /// The overlay, its buttons and a slider's knob come out the same, pixel for pixel, wherever in the compositor's
    /// atlas their surface is handed a region (its place there, in DIPs, rarely exact): no part of them moves by a
    /// pixel, nor apart from another, as the frames go (the overlay's words shook, and its buttons' rings moved off
    /// their plates). Drawn at each of a few hundred places, at the scales screens are set to.
    #[test]
    #[cfg(feature = "studio")]
    fn it_is_drawn_the_same_wherever_in_the_atlas() {
        let _device = crate::ui::gfx::held().unwrap();
        use crate::ui::canvas::{Color, Point};
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let mut s = sample(true);
        s.cpu = Some(49.0);
        let readings = readings(&s, &info(), s.game.as_ref(), false, &items(&["frames", "cpu", "gpu"]), Lang::Zh);
        let shape = Shape { layout: Layout::Strip, rows: 1, width: f32::INFINITY };
        let glass = Glass { tone: Tone::Dark, opacity: 0.6, presence: 1.0, behind: UNSEEN };
        let (w, h) = (240u32, 64u32);
        for scale in [1.0f32, 1.25, 1.5, 1.75] {
            let drawn = |offset: i32| -> Vec<u8> {
                gfx.draw_in_atlas((w, h), (offset, offset), scale, |frame| {
                    paint(frame, &readings, &[], shape, glass, words(glass), true, Hand::Free, scale);
                    for (place, button) in crate::ui::buttons::ALL.iter().enumerate() {
                        crate::ui::buttons::paint(frame, Point { x: 14.0 + place as f32 * 31.0, y: 47.0 }, *button, if place == 1 { 1.0 } else { 0.0 }, 0.0, true, Color::hex(0xFFFFFF, 0.3), 1.0);
                    }
                    crate::ui::thumb::draw(frame, Point { x: 200.0 + 1.0 / 3.0, y: 47.5 }, 8.0, 1.2, Color::hex(0x454545, 1.0), Color::hex(0xFFFFFF, 0.09), Color::hex(0x4CC2FF, 1.0));
                })
                .expect("drawn")
            };
            let first = drawn(0);
            for offset in 1..300 {
                let other = drawn(offset);
                let (at, worst) = first.iter().zip(&other).map(|(a, b)| a.abs_diff(*b)).enumerate().max_by_key(|(_, d)| *d).unwrap();
                let (x, y) = ((at / 4) % w as usize, at / 4 / w as usize);
                assert_eq!(worst, 0, "at {scale}, drawn {offset} px further into the atlas, the pixel at {x}, {y} differs by {worst}");
            }
        }
    }

    fn plain(readings: Vec<Reading>) -> Vec<(String, String, String, String)> {
        readings.into_iter().map(|r| (r.name, r.figure, r.unit, r.rest)).collect()
    }

    #[test]
    fn shows_the_items_chosen_that_are_read() {
        let chosen = items(&["fps", "low", "frametime", "cpu", "cpu_temp", "gpu", "memory"]);
        let s = sample(true);
        let s4 = |a: &str, b: &str, c: &str, d: &str| (a.to_string(), b.to_string(), c.to_string(), d.to_string());
        // Unread readings left out, not shown as gaps (no CPU heat, no
        // GPU); but a game's 1% low keeps its place, a dash till it is known.
        assert_eq!(
            plain(readings(&s, &info(), s.game.as_ref(), true, &chosen, Lang::Zh)),
            [s4("帧率", "144", "", "1% — · 9.3 ms"), s4("CPU", "40", "%", ""), s4("内存", "8.0", "GB", "")]
        );
        // Without a game, the frame rate is a dash, in its place.
        let s = sample(false);
        assert_eq!(
            plain(readings(&s, &info(), None, false, &items(&["fps", "low", "cpu"]), Lang::En)),
            [s4("FPS", "—", "", "1% —"), s4("CPU", "40", "%", "")]
        );
        // The battery: its charge, then what goes in (marked so) or out.
        let mut s = sample(false);
        s.battery = Some(crate::reading::BatterySample { percent: 76, charging: false, plugged: false, seconds_left: None, watts: Some(-14.6), health: None });
        assert_eq!(plain(readings(&s, &info(), None, false, &items(&["battery", "battery_power"]), Lang::Zh)), [s4("电池", "76", "%", "15 W")]);
        s.battery = Some(crate::reading::BatterySample { percent: 40, charging: true, plugged: true, seconds_left: None, watts: Some(30.2), health: None });
        assert_eq!(plain(readings(&s, &info(), None, false, &items(&["battery", "battery_power"]), Lang::En)), [s4("Battery", "40", "%", "+30 W")]);
        // None, nothing of it.
        s.battery = None;
        assert!(readings(&s, &info(), None, false, &items(&["battery", "battery_power"]), Lang::En).is_empty());
        let s = sample(false);
        // A muted microphone, to be heeded.
        let mic = readings(&s, &info(), None, false, &items(&["mic"]), Lang::En);
        assert_eq!((mic[0].figure.as_str(), mic[0].hot), ("Muted", true));
        // The time of day: hours and minutes, of a 24-hour clock.
        let time = readings(&s, &info(), None, false, &items(&["time"]), Lang::En);
        let figure = time[0].figure.as_bytes();
        assert_eq!((time[0].name.as_str(), figure.len(), figure[2]), ("Time", 5, b':'));
        assert!([0, 1, 3, 4].iter().all(|at| figure[*at].is_ascii_digit()) && time[0].unit.is_empty());
        // Network: each way a reading of its own.
        let mut s = sample(false);
        s.net_down = Some(2048.0);
        s.net_up = Some(10.0);
        let net = readings(&s, &info(), None, false, &items(&["down", "up"]), Lang::En);
        assert_eq!(plain(net), [s4("Down", "2.0", "KB/s", ""), s4("Up", "10", "B/s", "")]);
        // In the order of the items' groups.
        let moved = readings(&s, &info(), None, false, &items(&["memory", "cpu"]), Lang::En);
        assert_eq!(moved.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["RAM", "CPU"]);
    }

    /// Memory and video memory as a share of what the machine has, alone or after what is used; none where the
    /// machine does not say how much it has.
    #[test]
    fn tells_memory_as_a_share() {
        let s4 = |a: &str, b: &str, c: &str, d: &str| (a.to_string(), b.to_string(), c.to_string(), d.to_string());
        let mut s = sample(false);
        s.gpus = vec![crate::reading::GpuSample { mem_used: Some(256 << 20), ..Default::default() }];
        // 2 GB of the test machine's 4 GB, and 256 MB of its card's 1 GB.
        s.memory.used = 2 << 30;
        assert_eq!(plain(readings(&s, &info(), None, false, &items(&["memory", "memory_percent"]), Lang::En)), [s4("RAM", "2.0", "GB", "50%")]);
        assert_eq!(plain(readings(&s, &info(), None, false, &items(&["memory_percent", "vram_percent"]), Lang::Zh)), [s4("内存", "50", "%", ""), s4("显存", "25", "%", "")]);
        let none = StaticInfo { mem_total: 0, gpus: Vec::new(), ..info() };
        assert!(readings(&s, &none, None, false, &items(&["memory_percent", "vram_percent"]), Lang::En).is_empty());
        // (Of a GPU built into the processor, the system's memory it takes too, of all it may: see `GpuInfo::memory`.)
        let mut built_in = info();
        built_in.gpus[0] = GpuInfo { mem_total: 128 << 20, shared_total: 896 << 20, integrated: true, ..built_in.gpus[0].clone() };
        s.gpus = vec![crate::reading::GpuSample { mem_used: Some(0), shared_used: Some(256 << 20), ..Default::default() }];
        assert_eq!(plain(readings(&s, &built_in, None, false, &items(&["vram", "vram_percent"]), Lang::En)), [s4("VRAM", "256", "MB", "25%")]);
    }

    /// Each drive chosen that tells its temperature a reading of its own, numbered as Windows numbers its disks where
    /// there is more than one; one turned off left out. Every drive is shown at first.
    #[test]
    fn shows_each_drive_chosen_by_its_number() {
        use crate::reading::DriveTemperature;
        let s4 = |a: &str, b: &str, c: &str, d: &str| (a.to_string(), b.to_string(), c.to_string(), d.to_string());
        let mut s = sample(false);
        s.drive_temps = vec![DriveTemperature { id: 0, name: "NVMe".into(), celsius: 41.4 }, DriveTemperature { id: 2, name: "SATA".into(), celsius: 35.0 }];
        let mut groups = default_groups();
        groups.iter_mut().filter(|entry| entry.id != "drives").for_each(|entry| entry.on = false);
        groups.iter_mut().find(|entry| entry.id == "drives").unwrap().on = true;
        let shown = |groups: &[ModuleEntry], s: &Sample| plain(readings(s, &info(), None, false, &chosen(groups, &[0, 2]), Lang::Zh));
        assert_eq!(shown(&groups, &s), [s4("磁盘 0", "41", "°C", ""), s4("磁盘 2", "35", "°C", "")]);
        set_item(&mut groups, "drives", &drive_item(2), false);
        assert_eq!(chosen(&groups, &[0, 2]), ["drive:0"]);
        assert_eq!(shown(&groups, &s), [s4("磁盘 0", "41", "°C", "")]);
        // A machine with one drive: not numbered.
        s.drive_temps.truncate(1);
        assert_eq!(plain(readings(&s, &info(), None, false, &items(&["drive:0"]), Lang::En)), [s4("Disk", "41", "°C", "")]);
    }

    /// The time the game has been played, to the second, its hours always written; a dash with none played.
    #[test]
    fn tells_the_time_played_to_the_second() {
        assert_eq!([0, 47 * 60 + 12, 2 * 3600 + 3 * 60 + 4, 12 * 3600 + 34].map(text::played), ["00:00:00", "00:47:12", "02:03:04", "12:00:34"]);
        let mut s = sample(true);
        s.game.as_mut().unwrap().playing_s = 47 * 60 + 12;
        let played = readings(&s, &info(), s.game.as_ref(), true, &items(&["played"]), Lang::En);
        assert_eq!((played[0].name.as_str(), played[0].figure.as_str()), ("Played", "00:47:12"));
        let s = sample(false);
        assert_eq!(readings(&s, &info(), None, false, &items(&["played"]), Lang::Zh)[0].figure, "—");
    }

    #[test]
    fn the_glass_holds_still_as_values_change() {
        // A character a unit wide; lines 10 units tall.
        let width = |text: &str, _: Font| text.chars().count() as f32;
        let line = |_: Font| (8.0, 2.0);
        let m = Metrics { width: &width, line: &line };
        let mut s = sample(false);
        let few = readings(&s, &info(), None, false, &items(&["cpu", "memory"]), Lang::En);
        s.cpu = Some(100.0);
        s.memory.used = 999 << 30;
        let many = readings(&s, &info(), None, false, &items(&["cpu", "memory"]), Lang::En);
        let card = Shape { layout: Layout::Card, rows: 1, width: f32::INFINITY };
        let strip = |rows| Shape { layout: Layout::Strip, rows, width: f32::INFINITY };
        for shape in [card, strip(1), strip(2)] {
            assert_eq!(size(&few, shape, 1.0, &m), size(&many, shape, 1.0, &m));
            // Whole pixels at 150%.
            let (w, h) = size(&few, shape, 1.5, &m);
            assert_eq!(((w * 1.5).fract(), (h * 1.5).fract()), (0.0, 0.0));
        }
        // The strip is one line; the card stacks.
        assert!(size(&few, strip(1), 1.0, &m).1 < size(&few, card, 1.0, &m).1);
        // In two rows, a strip is narrower and taller; never more rows than
        // readings.
        let (one, two) = (size(&few, strip(1), 1.0, &m), size(&few, strip(2), 1.0, &m));
        assert!(two.0 < one.0 && two.1 > one.1);
        assert_eq!(size(&few, strip(3), 1.0, &m), two);
        // Too wide for its screen in one row, in two.
        assert_eq!(size(&few, Shape { width: one.0 - 1.0, ..strip(1) }, 1.0, &m), two);
    }

    #[test]
    fn groups_show_their_items_in_their_order() {
        let mut groups = default_groups();
        assert_eq!(chosen(&groups, &[]), ["fps", "low", "cpu", "cpu_temp", "gpu", "gpu_temp"]);
        // Moved, switched, and an item chosen.
        groups.swap(0, 1);
        groups[2].on = false;
        set_item(&mut groups, "cpu", "cpu_power", true);
        assert_eq!(chosen(&groups, &[]), ["cpu", "cpu_temp", "cpu_power", "fps", "low"]);
        // Only what differs from the default is kept.
        set_item(&mut groups, "cpu", "cpu_power", false);
        assert!(groups[0].items.is_empty());
        // The choices of 0.2.1 and before carried over.
        let old = ["fps", "cpu", "network", "mic"].map(String::from);
        assert_eq!(chosen(&carried_over(&old), &[]), ["fps", "cpu", "down", "up", "mic"]);
        // Every group once, known ones only.
        let mut odd = vec![ModuleEntry { id: "mic".into(), on: true, items: Default::default() }, ModuleEntry { id: "gone".into(), on: true, items: Default::default() }];
        complete(&mut odd);
        assert_eq!(odd.len(), GROUPS.len());
        assert_eq!((odd[0].id.as_str(), odd[0].on, odd[1].on), ("mic", true, false));
    }

    #[test]
    fn charts_the_latest_frame_rates() {
        let mut history: Vec<Sample> = (0..70).map(|_| sample(true)).collect();
        history[69].game = None;
        let frames = frames(history.iter(), true);
        assert_eq!(frames.len(), CHART);
        assert_eq!((frames[0], frames[CHART - 1]), (Some(143.6), None));
        assert!(super::frames(history.iter(), false).is_empty());
    }
}
