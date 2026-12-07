//! The history page of the settings window (see `settings_window`, `Page::History`): the readings kept of the last day
//! (see `crate::history`) as charts one under another, each component's in its skin's colour, what held the processors
//! back as lanes under them; above them each start after a stop Windows logged, with what it logged of it and what was
//! read last before it. A range is chosen by its buttons, or dragged over the charts to be looked at closer (down to
//! ten seconds), the wheel turned over them to zoom about the pointer; a double-click shows the range chosen again.

use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::disk::map::Rect;
use crate::history::{Field, HardwareError, Limit, Part, Restart, Second, SECONDS};
use crate::ui::canvas::{Align, Canvas, Color, Family, Fill, Font, Point};
use crate::ui::disk::{button, fill, Palette};
use crate::ui::gfx::Frame;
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
/// The room of a chart's value and unit, right of its name.
const VALUE_W: f32 = 76.0;
/// How tall a chart is at least and at most, and a limit's lane.
const TRACK_LEAST: f32 = 34.0;
const TRACK_MOST: f32 = 60.0;
const LANE_H: f32 = 24.0;
/// The shortest range looked at.
const SHORTEST: u32 = 10;
/// How long before a stop the range before it shows.
const BEFORE: u32 = 600;
/// How far around a stop the hardware errors Windows logged are told with it.
const ERRORS_AROUND: u32 = 600;
/// How often what was kept since is read while the page shows.
const READ_EVERY: Duration = Duration::from_secs(1);

fn body(size: f32, weight: f32) -> Font {
    Font::new(Family::Segoe, size, weight)
}

/// The charts, in the order they are shown as the room allows: the CPU's and the card's first.
const CHARTS: [Field; 19] = [
    Field::CpuTemp,
    Field::CpuPower,
    Field::CpuGhz,
    Field::CpuLoad,
    Field::GpuTemp,
    Field::GpuHotSpot,
    Field::GpuPower,
    Field::GpuMhz,
    Field::CpuFan,
    Field::GpuLoad,
    Field::GpuMemoryTemp,
    Field::GpuFan,
    Field::MemoryLoad,
    Field::BoardTemp,
    Field::DriveTemp,
    Field::NetDown,
    Field::NetUp,
    Field::DiskRead,
    Field::DiskWrite,
];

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
        Field::GpuTemp => (lang.pick("显卡温度", "GPU temperature"), "°C", 0),
        Field::GpuHotSpot => (lang.pick("显卡热点", "GPU hot spot"), "°C", 0),
        Field::GpuMemoryTemp => (lang.pick("显存温度", "GPU memory"), "°C", 0),
        Field::GpuPower => (lang.pick("显卡功耗", "GPU power"), "W", 0),
        Field::GpuMhz => (lang.pick("显卡频率", "GPU clock"), "MHz", 0),
        Field::GpuLoad => (lang.pick("显卡占用", "GPU load"), "%", 0),
        Field::GpuFan => (lang.pick("显卡风扇", "GPU fan"), "RPM", 0),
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

/// The least and most a chart's values are drawn between, of the values `seen` in the range: a temperature from 20 °C
/// to 100 °C at least, a load from none to all, the rest from none to a tenth over the most seen.
fn scale_of(field: Field, seen: Option<(f32, f32)>) -> (f32, f32) {
    let (least, most) = seen.unwrap_or((0.0, 1.0));
    match field {
        Field::CpuLoad | Field::GpuLoad | Field::MemoryLoad => (0.0, 100.0),
        Field::CpuTemp | Field::GpuTemp | Field::GpuHotSpot | Field::GpuMemoryTemp | Field::BoardTemp | Field::DriveTemp => (least.min(20.0), most.max(100.0)),
        _ => (0.0, (most * 1.1).max(1.0)),
    }
}

/// A start after a stop, as the page tells it: when Windows logged it (seconds since the Unix epoch), the last second
/// kept before it (none: Glance did not run then), the first after, its bug check, the hardware errors logged about it.
#[derive(Clone, Debug, PartialEq)]
struct Stop {
    logged: u32,
    last: Option<u32>,
    back: Option<u32>,
    bug_check: Option<u32>,
    errors: Vec<HardwareError>,
}

/// The stops `restarts` tell of (oldest first), each with the seconds kept about it (`seconds`, in order) and the
/// `errors` logged near it: the last second kept before each is after the start before it.
fn stops_of(seconds: &[Second], restarts: &[Restart], errors: &[HardwareError]) -> Vec<Stop> {
    let mut stops = Vec::new();
    let mut since = 0u32;
    for restart in restarts {
        let logged = (restart.logged / 1000) as u32;
        let before = seconds.partition_point(|second| second.at < logged);
        let last = before.checked_sub(1).map(|at| seconds[at].at).filter(|at| *at >= since);
        let back = seconds.get(before).map(|second| second.at);
        let from = last.unwrap_or(logged).saturating_sub(ERRORS_AROUND);
        let near = errors.iter().filter(|error| ((error.logged / 1000) as u32) >= from && ((error.logged / 1000) as u32) <= logged + ERRORS_AROUND).cloned().collect();
        stops.push(Stop { logged, last, back, bug_check: restart.bug_check, errors: near });
        since = logged;
    }
    stops
}

/// What range of the day is looked at, as its buttons choose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Range {
    /// The ten minutes before the stop of this second (its last kept).
    Before(u32),
    Hour,
    Six,
    Day,
}

/// What the pointer may be over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Switch,
    Range(Range),
    Stop(u32),
    Reset,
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
    read_at: Option<Instant>,
    /// What Windows logged, read on a thread of its own as the page opens.
    reading_log: Option<JoinHandle<(Vec<Restart>, Vec<HardwareError>)>>,
    logged: (Vec<Restart>, Vec<HardwareError>),
    stops: Vec<Stop>,
    range: Range,
    /// The range zoomed to, seconds since the Unix epoch (from, till before): none, the range chosen.
    view: Option<(u32, u32)>,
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
}

impl Viewer {
    pub fn new(hwnd: HWND, dark: bool, lang: Lang) -> Viewer {
        let mut viewer = Viewer {
            hwnd,
            lang,
            palette: Palette::new(dark),
            next_frame: Instant::now(),
            seconds: Vec::new(),
            read_at: None,
            reading_log: None,
            logged: (Vec::new(), Vec::new()),
            stops: Vec::new(),
            range: Range::Hour,
            view: None,
            pointer: None,
            pick: None,
            pressed: None,
            targets: Vec::new(),
            plot: Rect::default(),
            flip: false,
            chosen: false,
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
            let from = if self.read_at.is_none() { at.saturating_sub(SECONDS) } else { self.seconds.last().map_or(at.saturating_sub(SECONDS), |last| last.at + 1) };
            if self.read_at.is_none() {
                self.seconds.clear();
            }
            let more = crate::history::read(from, at + 1);
            changed |= !more.is_empty() || self.read_at.is_none();
            self.seconds.extend(more);
            let gone = self.seconds.partition_point(|second| second.at < at.saturating_sub(SECONDS));
            self.seconds.drain(..gone);
            self.read_at = Some(now);
        }
        if self.reading_log.as_ref().is_some_and(|reading| reading.is_finished()) {
            self.logged = self.reading_log.take().unwrap().join().unwrap_or_default();
            changed = true;
        }
        if changed {
            self.stops = stops_of(&self.seconds, &self.logged.0, &self.logged.1).into_iter().filter(|stop| stop.logged + SECONDS > at).collect();
            // Till a range is chosen: before the latest stop that has readings, else the last hour.
            if !self.chosen {
                self.range = self.stops.iter().rev().find_map(|stop| stop.last).map_or(Range::Hour, Range::Before);
            }
        }
    }

    /// The range looked at (seconds since the Unix epoch, from, till before), it being `at` now.
    fn bounds(&self, at: u32) -> (u32, u32) {
        if let Some(view) = self.view {
            return view;
        }
        match self.range {
            Range::Before(last) => (last + 1 - BEFORE, last + 1),
            Range::Hour => (at + 1 - 3600, at + 1),
            Range::Six => (at + 1 - 6 * 3600, at + 1),
            Range::Day => (at + 1 - SECONDS, at + 1),
        }
    }

    /// Drawn on `frame` as it is now, the recording `on` or not, in the colours of `theme` (the skin chosen): whether
    /// anything moves still.
    pub fn draw(&mut self, frame: &Frame, now: Instant, on: bool, theme: &Theme) -> bool {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        self.read(now, at);
        self.targets.clear();
        let p = self.palette.clone();
        let lang = self.lang;
        let (width, height) = self.client();
        let page_w = (width - PAGE_X - 36.0).max(480.0);
        let hot = self.hot();
        let title_font = Font::new(Family::SegoeDisplay, 28.0, 600.0);
        frame.text(lang.pick("历史记录", "History"), title_font, p.text, PAGE_X, frame.line_in(title_font, TITLE_Y, 44.0), page_w, Align::Start);
        let mut y = CARDS_Y;
        self.paint_switch(frame, &p, Rect { x: PAGE_X, y, w: page_w, h: SWITCH_H }, on, hot);
        y += SWITCH_H + GAP;
        for stop in self.stops.clone().iter().rev().take(STOPS_SHOWN) {
            self.paint_stop(frame, &p, theme, Rect { x: PAGE_X, y, w: page_w, h: STOP_H }, stop, hot);
            y += STOP_H + GAP;
        }
        let card = Rect { x: PAGE_X, y, w: page_w, h: (height - y - 28.0).max(200.0) };
        self.paint_charts(frame, &p, theme, card, at, on, hot);
        // (Next as what was kept is read again, sooner as the pointer moves: see `moved`.)
        self.next_frame = now + if self.reading_log.is_some() { Duration::from_millis(100) } else { READ_EVERY };
        false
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
                "每秒记录一次温度、功耗、频率、占用、风扇转速以及网络和磁盘速率，保留最近 24 小时，约占 8 MB，仅保存在本机",
                "Records temperatures, power, clocks, load, fan speeds, and network and disk rates every second for the last 24 hours, about 8 MB, kept on this PC only",
            ),
            note,
            p.text2,
            r.x + 18.0,
            frame.line_in(note, r.y + 36.0, 18.0),
            r.w - 120.0,
            Align::Start,
        );
        // Windows 11's switch: 40 by 20, its knob 12 (14 under the pointer).
        let s = Rect { x: r.x + r.w - 18.0 - 40.0, y: r.y + (r.h - 20.0) / 2.0, w: 40.0, h: 20.0 };
        let lit = hot == Some(Target::Switch);
        let knob = if lit { 7.0 } else { 6.0 };
        if on {
            fill(frame, p.accent, s.x, s.y, s.w, s.h, 10.0);
            frame.fill_circle(p.on_accent, Point { x: s.x + s.w - 10.0, y: s.y + 10.0 }, knob);
        } else {
            frame.stroke_rounded(Fill::Solid(p.text2), s.x + 0.5, s.y + 0.5, s.w - 1.0, s.h - 1.0, 9.5, 1.0);
            frame.fill_circle(p.text2, Point { x: s.x + 10.0, y: s.y + 10.0 }, knob);
        }
        self.spot(Rect { x: s.x - 8.0, y: r.y, w: s.w + 16.0, h: r.h }, Target::Switch);
    }

    fn paint_stop(&mut self, frame: &Frame, p: &Palette, theme: &Theme, r: Rect, stop: &Stop, hot: Option<Target>) {
        let lang = self.lang;
        Self::card(frame, p, r);
        frame.fill_circle(theme.signal, Point { x: r.x + 22.0, y: r.y + 23.0 }, 4.0);
        let font = body(14.0, 400.0);
        let note = body(12.0, 400.0);
        let words_w = r.w - 44.0 - 160.0;
        let (month, day, hour, minute) = local(stop.last.unwrap_or(stop.logged));
        let title = match lang {
            Lang::Zh => format!("{month}月{day}日 {hour:02}:{minute:02} 意外重启"),
            Lang::En => format!("Unexpected restart, {} {day}, {hour:02}:{minute:02}", MONTHS[(month as usize).clamp(1, 12) - 1]),
        };
        frame.text(&title, font, p.text, r.x + 36.0, frame.line_in(font, r.y + 13.0, 20.0), words_w, Align::Start);
        frame.text(&windows_said(stop, lang), note, p.text2, r.x + 36.0, frame.line_in(note, r.y + 34.0, 17.0), words_w, Align::Start);
        let last = stop.last.and_then(|last| self.seconds.binary_search_by_key(&last, |second| second.at).ok()).map(|at| &self.seconds[at]);
        frame.text(&last_read(last, lang), note, p.text2, r.x + 36.0, frame.line_in(note, r.y + 51.0, 17.0), words_w, Align::Start);
        // Its range's button, where something was kept before it.
        if let Some(last) = stop.last {
            let label = lang.pick("查看重启前", "Show before restart");
            let label_font = body(13.0, 400.0);
            let w = frame.measure(label, label_font) + 28.0;
            let b = Rect { x: r.x + r.w - 18.0 - w, y: r.y + (r.h - 32.0) / 2.0, w, h: 32.0 };
            let shown = self.range == Range::Before(last) && self.view.is_none();
            let lit = if hot == Some(Target::Stop(last)) { 1.0 } else { 0.0 };
            button(frame, p, b, 4.0, if shown { 1.0 } else { 0.0 }, 1.0, lit);
            centred(frame, label, label_font, if shown { p.on_accent } else { p.text }, b.x, frame.line_in(label_font, b.y, b.h), b.w);
            self.spot(b, Target::Stop(last));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_charts(&mut self, frame: &Frame, p: &Palette, theme: &Theme, r: Rect, at: u32, on: bool, hot: Option<Target>) {
        let lang = self.lang;
        Self::card(frame, p, r);
        let inner = Rect { x: r.x + 18.0, y: r.y + 14.0, w: r.w - 36.0, h: r.h - 26.0 };
        // The ranges' buttons.
        let font = body(13.0, 400.0);
        let mut ranges: Vec<(Range, &str)> = Vec::new();
        if let Some(last) = self.stops.iter().rev().find_map(|stop| stop.last) {
            ranges.push((Range::Before(last), lang.pick("重启前 10 分钟", "10 min before restart")));
        }
        ranges.extend([(Range::Hour, lang.pick("1 小时", "1 hour")), (Range::Six, lang.pick("6 小时", "6 hours")), (Range::Day, lang.pick("24 小时", "24 hours"))]);
        let widths: Vec<f32> = ranges.iter().map(|(_, label)| frame.measure(label, font) + 24.0).collect();
        let bar = Rect { x: inner.x, y: inner.y, w: widths.iter().sum::<f32>() + 4.0 * (ranges.len() as f32 + 1.0), h: 32.0 };
        fill(frame, p.ground, bar.x, bar.y, bar.w, bar.h, 6.0);
        let mut x = bar.x + 4.0;
        for ((range, label), w) in ranges.iter().zip(&widths) {
            let b = Rect { x, y: bar.y + 3.0, w: *w, h: bar.h - 6.0 };
            let chosen = self.view.is_none() && match (self.range, *range) {
                (Range::Before(_), Range::Before(_)) => self.stops.iter().rev().find_map(|stop| stop.last).is_some_and(|last| self.range == Range::Before(last)),
                (a, b) => a == b,
            };
            if chosen {
                fill(frame, p.card_stroke, b.x - 0.5, b.y - 0.5, b.w + 1.0, b.h + 1.0, 4.5);
                fill(frame, p.fly, b.x, b.y, b.w, b.h, 4.0);
            } else if hot == Some(Target::Range(*range)) {
                fill(frame, p.hover, b.x, b.y, b.w, b.h, 4.0);
            }
            centred(frame, label, font, p.text, b.x, frame.line_in(font, b.y, b.h), b.w);
            self.spot(b, Target::Range(*range));
            x += w + 4.0;
        }
        let (from, till) = self.bounds(at);
        let span = (till - from).max(1);
        // The range zoomed to, and the way back.
        let mut right_x = inner.x + inner.w;
        if self.view.is_some() {
            let label = lang.pick("还原", "Reset");
            let w = frame.measure(label, font) + 24.0;
            let b = Rect { x: bar.x + bar.w + 14.0 + 0.0, y: bar.y, w, h: bar.h };
            let said = format!("{} {} {}", moment(from, from, till, lang), lang.pick("至", "to"), moment(till, from, till, lang));
            let said_w = frame.measure(&said, font) + 4.0;
            frame.text(&said, font, p.text, b.x, frame.line_in(font, b.y, b.h), said_w, Align::Start);
            let b = Rect { x: b.x + said_w + 10.0, ..b };
            button(frame, p, b, 4.0, 0.0, 1.0, if hot == Some(Target::Reset) { 1.0 } else { 0.0 });
            centred(frame, label, font, p.text, b.x, frame.line_in(font, b.y, b.h), b.w);
            self.spot(b, Target::Reset);
        }
        // The second the values are told of: under the pointer, else the range's last.
        // The names' column as wide as its widest name (the charts' and the lanes'), its values after it.
        let small = body(12.0, 400.0);
        let widest = CHARTS.iter().map(|field| chart_of(*field, lang).0).chain([lang.pick("CPU 限制", "CPU limit"), lang.pick("显卡限制", "GPU limit")]).map(|name| frame.measure(name, small)).fold(0.0f32, f32::max);
        let names_w = 14.0 + widest + 12.0 + VALUE_W;
        let plot_x = inner.x + names_w + 16.0;
        let plot_w = (inner.x + inner.w - plot_x).max(60.0);
        let under = self.pointer.filter(|(x, y)| self.pick.is_none() && *x >= plot_x && *x < plot_x + plot_w && *y >= self.plot.y && *y < self.plot.y + self.plot.h).map(|(x, _)| from + (((x - plot_x) / plot_w) * span as f32) as u32);
        let first = self.seconds.partition_point(|second| second.at < from);
        let last = self.seconds.partition_point(|second| second.at < till);
        let shown = &self.seconds[first..last];
        let told = match under {
            Some(second) => shown[..shown.partition_point(|s| s.at <= second)].last(),
            None => shown.last(),
        };
        let told_at = under.or(told.map(|second| second.at));
        if let Some(second) = told_at {
            let said = clock(second, true);
            let w = frame.measure(&said, font) + 2.0;
            right_x -= w;
            frame.text(&said, font, p.text2, right_x, frame.line_in(font, bar.y, bar.h), w, Align::Start);
        }
        // The charts with something kept of the day, as many as there is room for, and the limits' lanes kept.
        let lanes: Vec<(bool, &str)> = [(true, lang.pick("CPU 限制", "CPU limit")), (false, lang.pick("显卡限制", "GPU limit"))]
            .into_iter()
            .filter(|(cpu, _)| self.seconds.iter().any(|second| if *cpu { second.cpu_limit.is_some() } else { second.gpu_limit.is_some() }))
            .collect();
        let top = bar.y + bar.h + 14.0;
        let foot = 18.0 + if lanes.is_empty() { 0.0 } else { 22.0 } + 20.0;
        let room = (inner.y + inner.h - foot - top - lanes.len() as f32 * LANE_H).max(0.0);
        let kept: Vec<Field> = CHARTS.into_iter().filter(|field| self.seconds.iter().any(|second| second.get(*field).is_some())).collect();
        let count = ((room / TRACK_LEAST).floor() as usize).min(kept.len());
        let track_h = if count == 0 { TRACK_LEAST } else { (room / count as f32).min(TRACK_MOST) };
        let plot_h = track_h * count as f32 + LANE_H * lanes.len() as f32;
        self.plot = Rect { x: plot_x, y: top, w: plot_w, h: plot_h };
        if !on && self.seconds.is_empty() || kept.is_empty() {
            let said = if on { lang.pick("尚无记录。Glance 运行时会每秒记录一次。", "Nothing recorded yet. Glance records every second while it runs.") } else { lang.pick("记录已关闭。", "Recording is off.") };
            frame.text(said, body(13.0, 400.0), p.text2, inner.x, frame.line_in(body(13.0, 400.0), top + 8.0, 20.0), inner.w, Align::Start);
            return;
        }
        // (Seconds told from the range's first: as many since 1970 are more than an `f32` holds to the second.)
        let x_of = |since: f32| plot_x + since / span as f32 * plot_w;
        let buckets = (plot_w.floor() as u32).clamp(1, span);
        let cpu = theme.ink("cpu").trace;
        let gpu = theme.ink("gpu").trace;
        for (row, field) in kept[..count].iter().enumerate() {
            let y = top + row as f32 * track_h;
            let color = match field {
                Field::CpuTemp | Field::CpuPower | Field::CpuGhz | Field::CpuLoad => cpu,
                Field::GpuTemp | Field::GpuHotSpot | Field::GpuMemoryTemp | Field::GpuPower | Field::GpuMhz | Field::GpuLoad | Field::GpuFan => gpu,
                _ => p.text2,
            };
            let (name, unit, decimals, per) = chart_of(*field, lang);
            let small = body(12.0, 400.0);
            let value_font = body(15.0, 600.0);
            frame.fill(color, inner.x, y + track_h / 2.0 - 1.0, 8.0, 2.0);
            frame.text(name, small, p.text2, inner.x + 14.0, frame.line_in(small, y, track_h), widest + 2.0, Align::Start);
            let value = told.and_then(|second| second.get(*field)).map_or("—".to_string(), |value| format!("{:.decimals$}", value / per));
            let unit_w = frame.measure(unit, small) + 2.0;
            frame.text(unit, small, p.text3, inner.x + names_w - unit_w, frame.line_in(small, y, track_h), unit_w, Align::Start);
            frame.text(&value, value_font, p.text, inner.x + names_w - unit_w - 64.0 - 3.0, frame.line_in(value_font, y, track_h), 64.0, Align::End);
            frame.fill(p.rule, plot_x, y + track_h - 1.0, plot_w, 1.0);
            // Each bucket's mean, joined where the seconds were not further apart than they were taken.
            let mut points: Vec<(f32, f32, u32)> = Vec::new();
            let mut seen: Option<(f32, f32)> = None;
            let mut next = 0usize;
            for bucket in 0..buckets {
                let (a, b) = (from + (bucket as u64 * span as u64 / buckets as u64) as u32, from + ((bucket as u64 + 1) * span as u64 / buckets as u64) as u32);
                let (mut sum, mut n, mut latest) = (0.0f32, 0u32, 0u32);
                while next < shown.len() && shown[next].at < b {
                    if shown[next].at >= a {
                        if let Some(value) = shown[next].get(*field) {
                            sum += value;
                            n += 1;
                            latest = shown[next].at;
                            seen = Some(seen.map_or((value, value), |(least, most)| (least.min(value), most.max(value))));
                        }
                    }
                    next += 1;
                }
                if n > 0 {
                    points.push(((a - from) as f32 + (b - a) as f32 / 2.0, sum / n as f32, latest));
                }
            }
            let (least, most) = scale_of(*field, seen);
            let y_of = |value: f32| y + 3.0 + (1.0 - ((value - least) / (most - least)).clamp(0.0, 1.0)) * (track_h - 7.0);
            let bucket_s = span as f32 / buckets as f32;
            let mut run: Vec<Point> = Vec::new();
            let mut was: Option<(f32, u32)> = None;
            let draw = |run: &mut Vec<Point>| {
                if run.len() > 1 {
                    let mut area = run.clone();
                    area.push(Point { x: run[run.len() - 1].x, y: y + track_h - 1.0 });
                    area.push(Point { x: run[0].x, y: y + track_h - 1.0 });
                    frame.fill_shape(&area, Fill::Solid(color.alpha(0.08)));
                    frame.stroke(run, color, 1.5);
                } else if run.len() == 1 {
                    frame.fill_circle(color, run[0], 1.5);
                }
                run.clear();
            };
            for (second, value, latest) in points {
                if let Some((before, before_latest)) = was {
                    let interval = shown.iter().rev().find(|s| s.at <= latest).map_or(1.0, |s| s.interval_ms as f32 / 1000.0);
                    if second - before > bucket_s.max(interval) * 1.5 + 1.0 && latest - before_latest > (interval * 1.5) as u32 + 1 {
                        draw(&mut run);
                    }
                }
                run.push(Point { x: x_of(second), y: y_of(value) });
                was = Some((second, latest));
            }
            draw(&mut run);
        }
        // The limits' lanes: each bucket's strongest limit.
        // (Colours of their own, not the skin's: a skin of one ink would draw them alike.)
        let (heat, power) = if p.dark { (Color::hex(0xFF9F0A, 1.0), Color::hex(0xC77DFF, 1.0)) } else { (Color::hex(0xE8890C, 1.0), Color::hex(0xA64FD6, 1.0)) };
        let limit_color = |limit: Limit| match limit {
            Limit::Thermal => Some(heat),
            Limit::Power => Some(power),
            Limit::Current => Some(p.text2),
            Limit::Hardware => Some(p.text3),
            Limit::Free => None,
        };
        let strength = |limit: Limit| match limit {
            Limit::Thermal => 4,
            Limit::Current => 3,
            Limit::Power => 2,
            Limit::Hardware => 1,
            Limit::Free => 0,
        };
        for (row, (is_cpu, name)) in lanes.iter().enumerate() {
            let y = top + count as f32 * track_h + row as f32 * LANE_H;
            let small = body(12.0, 400.0);
            frame.text(name, small, p.text2, inner.x + 14.0, frame.line_in(small, y, LANE_H), widest + 2.0, Align::Start);
            let of = |second: &Second| if *is_cpu { second.cpu_limit } else { second.gpu_limit };
            let now_limit = told.and_then(of);
            let said = match now_limit {
                Some(Limit::Thermal) => lang.pick("温度", "Heat"),
                Some(Limit::Power) => lang.pick("功耗", "Power"),
                Some(Limit::Current) => lang.pick("电流", "Current"),
                Some(Limit::Hardware) => lang.pick("主板", "Board"),
                Some(Limit::Free) => lang.pick("无", "None"),
                None => "—",
            };
            let said_font = body(12.0, 600.0);
            frame.text(said, said_font, now_limit.and_then(limit_color).unwrap_or(p.text2), inner.x + names_w - 64.0, frame.line_in(said_font, y, LANE_H), 64.0, Align::End);
            frame.fill(p.rule, plot_x, y + LANE_H - 1.0, plot_w, 1.0);
            let mut next = 0usize;
            let mut open: Option<(f32, Color)> = None;
            let bucket_w = plot_w / buckets as f32;
            for bucket in 0..=buckets {
                let mut strongest: Option<Limit> = None;
                if bucket < buckets {
                    let b = from + ((bucket as u64 + 1) * span as u64 / buckets as u64) as u32;
                    while next < shown.len() && shown[next].at < b {
                        if let Some(limit) = of(&shown[next]) {
                            if strongest.is_none_or(|was| strength(limit) > strength(was)) {
                                strongest = Some(limit);
                            }
                        }
                        next += 1;
                    }
                }
                let color = strongest.and_then(limit_color);
                let x = plot_x + bucket as f32 * bucket_w;
                if open.is_some_and(|(_, was)| Some(was) != color) {
                    let (start, was) = open.take().unwrap();
                    fill(frame, was, start, y + 6.0, (x - start).max(1.5), LANE_H - 12.0, 2.0);
                }
                if let (Some(color), None) = (color, open) {
                    open = Some((x, color));
                }
            }
        }
        // The stops in the range: their gap, the line at each.
        for stop in &self.stops {
            let Some(last) = stop.last else { continue };
            let stopped = last + 1;
            if stopped < from || stopped > till {
                continue;
            }
            let back = stop.back.unwrap_or(till).min(till);
            let (x0, x1) = (x_of((stopped - from) as f32), x_of((back - from) as f32));
            frame.fill(theme.signal.alpha(0.08), x0, top, (x1 - x0).max(0.0), plot_h);
            frame.stroke_dashed(&[Point { x: x0, y: top - 2.0 }, Point { x: x0, y: top + plot_h }], theme.signal, 1.5);
            frame.fill_circle(theme.signal, Point { x: x0, y: top - 2.0 }, 4.0);
        }
        // The drag, and the line under the pointer.
        if let Some(pick) = self.pick {
            let (a, b) = (pick.from.min(pick.to), pick.from.max(pick.to));
            frame.fill(p.text.alpha(0.07), plot_x + a * plot_w, top, (b - a) * plot_w, plot_h);
        } else if let Some(second) = under {
            frame.fill(p.text.alpha(0.45), x_of((second - from) as f32 + 0.5), top, 1.0, plot_h);
        }
        // The time along the charts, the limits' colours, the way to zoom.
        let small = body(12.0, 400.0);
        let axis_y = top + plot_h + 4.0;
        let fine = span <= 3600;
        let end = if till > at { lang.pick("现在", "Now").to_string() } else { clock(till, fine) };
        frame.text(&clock(from, fine), small, p.text2, plot_x, frame.line_in(small, axis_y, 16.0), plot_w / 3.0, Align::Start);
        centred(frame, &clock(from + span / 2, fine), small, p.text2, plot_x + plot_w / 3.0, frame.line_in(small, axis_y, 16.0), plot_w / 3.0);
        frame.text(&end, small, p.text2, plot_x + plot_w * 2.0 / 3.0, frame.line_in(small, axis_y, 16.0), plot_w / 3.0, Align::End);
        let mut x = plot_x;
        let legend_y = axis_y + 22.0;
        // (Each limit the lanes show, by its colour.)
        let seen = |limit: Limit| self.seconds.iter().any(|second| lanes.iter().any(|(cpu, _)| (if *cpu { second.cpu_limit } else { second.gpu_limit }) == Some(limit)));
        let legend: Vec<(Color, &str)> = [
            (Limit::Thermal, heat, lang.pick("受温度限制", "Thermal limit")),
            (Limit::Power, power, lang.pick("受功耗限制", "Power limit")),
            (Limit::Current, p.text2, lang.pick("受电流或电压限制", "Current or voltage limit")),
            (Limit::Hardware, p.text3, lang.pick("主板降频", "Board slowdown")),
        ]
        .into_iter()
        .filter(|(limit, _, _)| seen(*limit))
        .map(|(_, color, said)| (color, said))
        .collect();
        {
            for (color, said) in legend {
                fill(frame, color, x, legend_y + 3.0, 14.0, 10.0, 2.0);
                let w = frame.measure(said, small) + 2.0;
                frame.text(said, small, p.text2, x + 20.0, frame.line_in(small, legend_y, 16.0), w, Align::Start);
                x += 20.0 + w + 16.0;
            }
        }
        let hint = lang.pick("在曲线上拖动可放大，双击还原", "Drag over the charts to zoom in, double-click to reset");
        let hint_w = frame.measure(hint, small) + 2.0;
        frame.text(hint, small, p.text3, plot_x + plot_w - hint_w, frame.line_in(small, if lanes.is_empty() { legend_y - 22.0 + 20.0 } else { legend_y }, 16.0), hint_w, Align::Start);
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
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
        if self.over_plot(x, y) {
            if double {
                self.view = None;
                self.pick = None;
            } else {
                let at = ((x - self.plot.x) / self.plot.w).clamp(0.0, 1.0);
                self.pick = Some(Pick { from: at, to: at });
            }
            return;
        }
        self.pressed = self.hot();
    }

    pub fn released(&mut self, x: f32, y: f32) {
        self.pointer = Some((x, y));
        self.next_frame = Instant::now();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        if let Some(pick) = self.pick.take() {
            // (A press let go of where it was is no drag.)
            if (pick.to - pick.from).abs() * self.plot.w >= 4.0 {
                let (from, till) = self.bounds(now);
                let span = (till - from) as f32;
                let a = from + (pick.from.min(pick.to) * span).floor() as u32;
                let b = from + (pick.from.max(pick.to) * span).ceil() as u32;
                self.view = Some(widened(a, b, now));
            }
            return;
        }
        let pressed = self.pressed.take();
        if pressed.is_none() || pressed != self.hot() {
            return;
        }
        match pressed.unwrap() {
            Target::Switch => self.flip = true,
            Target::Range(range) => {
                self.range = range;
                self.view = None;
                self.chosen = true;
            }
            Target::Stop(last) => {
                self.range = Range::Before(last);
                self.view = None;
                self.chosen = true;
            }
            Target::Reset => self.view = None,
        }
    }

    /// The wheel turned `delta` over the charts: closer for each notch up, about the second under the pointer.
    pub fn wheel(&mut self, delta: i16) {
        let Some((x, y)) = self.pointer.filter(|(x, y)| self.over_plot(*x, *y)) else { return };
        let _ = y;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        let (from, till) = self.bounds(now);
        let span = (till - from) as f64;
        let share = ((x - self.plot.x) / self.plot.w).clamp(0.0, 1.0) as f64;
        let about = from as f64 + share * span;
        let to_span = (span * 0.8f64.powf(delta as f64 / 120.0)).clamp(SHORTEST as f64, SECONDS as f64);
        let a = (about - share * to_span).round().max(0.0) as u32;
        self.view = Some(widened(a, a + to_span.round() as u32, now));
        self.next_frame = Instant::now();
    }

    /// Esc: the range zoomed to let go of, where one is (whether it was).
    pub fn escape(&mut self) -> bool {
        self.pick = None;
        self.view.take().is_some()
    }

    /// Shown with made-up `seconds` and what Windows is said to have logged, not what was kept (for pictures).
    #[cfg(test)]
    pub fn pretend(&mut self, seconds: Vec<Second>, restarts: Vec<Restart>, errors: Vec<HardwareError>, at: u32) {
        self.reading_log = None;
        self.seconds = seconds;
        self.logged = (restarts, errors);
        self.read_at = Some(Instant::now() + Duration::from_secs(3600));
        self.stops = stops_of(&self.seconds, &self.logged.0, &self.logged.1).into_iter().filter(|stop| stop.logged + SECONDS > at).collect();
        self.range = self.stops.iter().rev().find_map(|stop| stop.last).map_or(Range::Hour, Range::Before);
        self.view = None;
        self.pick = None;
        self.chosen = false;
    }

    /// Zoomed to `view`, the pointer at (`x`, `y`) (for pictures).
    #[cfg(test)]
    pub fn pretend_looking(&mut self, view: Option<(u32, u32)>, pointer: Option<(f32, f32)>) {
        self.view = view;
        self.pointer = pointer;
    }

    pub fn pointer_lost(&mut self) {
        self.pick = None;
        self.pressed = None;
        self.next_frame = Instant::now();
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

/// What Windows logged of a stop: whether a bug check stopped it, the hardware errors about it.
fn windows_said(stop: &Stop, lang: Lang) -> String {
    let mut said = match stop.bug_check {
        Some(code) => format!("{}0x{code:08X}", lang.pick("Windows 记录：蓝屏，停止代码 ", "Windows logged a blue screen, stop code ")),
        None => lang.pick("Windows 记录：未正常关机，无蓝屏代码", "Windows logged a stop without shutting down, no blue screen").to_string(),
    };
    let part_of = |part: Part| match part {
        Part::Processor => lang.pick("处理器", "processor"),
        Part::Memory => lang.pick("内存", "memory"),
        Part::Pcie => lang.pick("PCIe 设备", "PCIe device"),
        Part::Other => lang.pick("其他硬件", "other hardware"),
    };
    let mut parts: Vec<Part> = Vec::new();
    for error in &stop.errors {
        if !parts.contains(&error.part) {
            parts.push(error.part);
        }
    }
    if !stop.errors.is_empty() {
        let named = parts.iter().map(|part| part_of(*part)).collect::<Vec<_>>().join(lang.pick("、", ", "));
        let fatal = stop.errors.iter().any(|error| error.fatal);
        said += &match lang {
            Lang::Zh => format!("，前后 10 分钟内有 {} 条{}硬件错误（{named}）", stop.errors.len(), if fatal { "包含致命错误的" } else { "" }),
            Lang::En => format!(", {} hardware error{} within 10 minutes{} ({named})", stop.errors.len(), if stop.errors.len() == 1 { "" } else { "s" }, if fatal { ", one fatal" } else { "" }),
        };
    }
    said
}

/// What was read last before a stop, of the CPU and the card: none, where Glance did not run then.
fn last_read(last: Option<&Second>, lang: Lang) -> String {
    let Some(second) = last else { return lang.pick("Glance 当时未在运行，没有读数", "Glance was not running then: no readings").to_string() };
    let mut parts: Vec<String> = Vec::new();
    let part = |label: &str, temp: Option<f32>, power: Option<f32>| -> Option<String> {
        let mut values = Vec::new();
        values.extend(temp.map(|t| format!("{t:.0} °C")));
        values.extend(power.map(|w| format!("{w:.0} W")));
        (!values.is_empty()).then(|| format!("{label} {}", values.join(" ")))
    };
    parts.extend(part("CPU", second.get(Field::CpuTemp), second.get(Field::CpuPower)));
    // (The card's hot spot where it is read, named so: its warmest point, not its temperature.)
    let gpu = if second.get(Field::GpuHotSpot).is_some() { lang.pick("显卡热点", "GPU hot spot") } else { lang.pick("显卡", "GPU") };
    parts.extend(part(gpu, second.get(Field::GpuHotSpot).or(second.get(Field::GpuTemp)), second.get(Field::GpuPower)));
    let lead = lang.pick("重启前最后一次读数：", "Last readings before it: ");
    if parts.is_empty() { format!("{lead}—") } else { format!("{lead}{}", parts.join(lang.pick("，", ", "))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::FIELDS;

    fn second(at: u32) -> Second {
        Second { at, interval_ms: 1000, cpu_limit: None, gpu_limit: None, values: [Some(50.0); FIELDS] }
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

    #[test]
    fn what_windows_logged_is_said_with_its_parts() {
        let stop = Stop { logged: 0, last: None, back: None, bug_check: None, errors: vec![HardwareError { logged: 0, part: Part::Processor, fatal: false }; 3] };
        assert_eq!(windows_said(&stop, Lang::Zh), "Windows 记录：未正常关机，无蓝屏代码，前后 10 分钟内有 3 条硬件错误（处理器）");
        let stop = Stop { bug_check: Some(0x124), errors: Vec::new(), ..stop };
        assert_eq!(windows_said(&stop, Lang::En), "Windows logged a blue screen, stop code 0x00000124");
    }
}
