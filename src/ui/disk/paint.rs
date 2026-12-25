//! The disk organizer drawn, as a page of the settings window (right of its pages' list): its title with the PC picker
//! and the drive's use, the drives as its tabs, the map and its legend, the lists beside it, the place what is to go is
//! gathered in under them (a paired PC's: that it is viewed), and what is over them (a block's tag, a card, a menu, a
//! word said), as the mockup draws them.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::time::Instant;

use windows::Win32::Graphics::Direct2D::{D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_PARAMETERS1, D2D1_ROUNDED_RECT};
use windows_numerics::Matrix3x2;

use super::*;
use crate::disk::{Role, AGES};
use crate::ui::canvas::{fitted_middle, Align, Canvas, Color, Family, Fill, Font, Point};
use crate::ui::gfx::{rect, Frame};
use crate::ui::icons::Icon;

/// Where the page begins, as the settings' pages do (their list's width and the page's margin), and its rows from the
/// top: the title (the drive's use at its right), the drives' tabs, the way to the folder shown with the filters, the
/// cards.
pub(super) const PAGE_X: f32 = 236.0;
const TITLE_Y: f32 = 28.0;
const TABS_Y: f32 = 80.0;
const TABS_ROW: f32 = 48.0;
const TOOLS_Y: f32 = 136.0;
const CARDS_Y: f32 = 180.0;
pub(super) const SIDE_W: f32 = 272.0;
pub(super) const ROW_H: f32 = 44.0;
/// A row of the lists by type and by time: taller, its share of the largest under it.
const PICK_ROW_H: f32 = 50.0;
const TABS_H: f32 = 44.0;
const SUM_H: f32 = 28.0;
const CARD_RADIUS: f32 = 8.0;
const CHIP_H: f32 = 24.0;
const BUTTON_H: f32 = 32.0;
const PLATE_W: f32 = 320.0;
const TAG_W: f32 = 280.0;
/// How much of a block (or a piece of one) not lit is gone, dimmed wholly; how dimmed a ground is then (its words a
/// half as much as that).
const DIMS: f32 = 0.65;
const GROUND_DIM: f32 = 0.5;
/// A change of the drive's use its words count to (bytes): less is told at once.
const HALF_GB: f64 = (1u64 << 29) as f64;

fn body(size: f32, weight: f32) -> Font {
    Font::new(Family::Segoe, size, weight)
}

fn display(size: f32, weight: f32) -> Font {
    Font::new(Family::SegoeDisplay, size, weight)
}

/// Where the window's parts are, for its size.
#[derive(Clone, Copy, Debug)]
pub(super) struct Geo {
    pub width: f32,
    pub height: f32,
    pub page_w: f32,
    pub card: Rect,
    pub side: Rect,
    pub foot: Rect,
}

pub(super) fn geo(width: f32, height: f32) -> Geo {
    let page_w = (width - PAGE_X - 36.0).max(480.0);
    let card_h = (height - CARDS_Y - 96.0).max(220.0);
    Geo {
        width,
        height,
        page_w,
        card: Rect { x: PAGE_X, y: CARDS_Y, w: page_w - SIDE_W - 16.0, h: card_h },
        side: Rect { x: PAGE_X + page_w - SIDE_W, y: CARDS_Y, w: SIDE_W, h: card_h },
        foot: Rect { x: PAGE_X, y: height - 84.0, w: page_w, h: 56.0 },
    }
}

/// What the side list shows of its rows: where they start, how tall they may be.
pub(super) fn list_area(side: Rect) -> Rect {
    Rect { x: side.x + 6.0, y: side.y + TABS_H + SUM_H, w: side.w - 12.0, h: side.h - TABS_H - SUM_H - 6.0 }
}

/// How tall a row of the list `tab` is.
pub(super) fn row_height(tab: Tab) -> f32 {
    match tab {
        Tab::Largest => ROW_H,
        Tab::Types | Tab::Ages => PICK_ROW_H,
    }
}

/// The tools on the block under the pointer (its place in the layout): its plus (or the button telling of it, a
/// system item's), where it is; its button freeing it to the cloud; the room they take at a ground's name line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BlockTools {
    pub at: usize,
    pub add: Option<(Rect, Icon)>,
    pub release: Option<Rect>,
    pub room: f32,
}

pub(super) fn kind_name(kind: Kind, lang: Lang) -> &'static str {
    match kind {
        Kind::Video => lang.pick("视频", "Videos"),
        Kind::Picture => lang.pick("图片", "Pictures"),
        Kind::Music => lang.pick("音乐", "Music"),
        Kind::Document => lang.pick("文档", "Documents"),
        Kind::Archive => lang.pick("压缩包", "Archives"),
        Kind::Program => lang.pick("程序", "Programs"),
        Kind::Game => lang.pick("游戏", "Games"),
        Kind::System => lang.pick("系统", "System"),
        Kind::Other => lang.pick("其他", "Other"),
    }
}

pub(super) fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Video => Icon::Film,
        Kind::Picture => Icon::Image,
        Kind::Music => Icon::Music,
        Kind::Document => Icon::FileText,
        Kind::Archive => Icon::Archive,
        Kind::Program => Icon::AppWindow,
        Kind::Game => Icon::Game,
        Kind::System => Icon::Settings,
        Kind::Other => Icon::File,
    }
}

pub(super) fn age_name(age: usize, lang: Lang) -> &'static str {
    const ZH: [&str; AGES] = ["一周内", "一个月内", "半年内", "一年内", "三年内", "三年以上"];
    const EN: [&str; AGES] = ["Past week", "Past month", "Past six months", "Past year", "Past three years", "Over three years"];
    match lang {
        Lang::Zh => ZH[age],
        Lang::En => EN[age],
    }
}

/// What the organizer tells of a block (or of what a press or a drag is on): its name and path, its size, what it is,
/// and the reason it may not be gathered to go (none: it may).
#[derive(Clone, Debug)]
pub(super) struct About {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
    pub cloud: u64,
    pub written: i64,
    pub kind: Kind,
    pub folder: bool,
    pub what: Option<What>,
    pub info: Option<Info>,
    pub onedrive: bool,
    /// A block of several small things: the folder they are in (its path), and whether it is the one shown.
    pub many_in: Option<(PathBuf, bool)>,
    pub why_not: Option<String>,
    /// Whether it is what a paired PC does not show (see `Shown::shut`).
    pub shut: bool,
}

/// What is past where a folder is shown from (see `Ask`), `count` things, `files` where each is a file.
fn within_name(count: u64, files: bool, lang: Lang) -> String {
    match (lang, files) {
        (Lang::Zh, true) => format!("其余 {} 个文件", count_text(count)),
        (Lang::Zh, false) => format!("其余 {} 项", count_text(count)),
        (Lang::En, true) => format!("{} more files", count_text(count)),
        (Lang::En, false) => format!("{} more items", count_text(count)),
    }
}

impl Organizer {
    /// What a block of `shown` (its item `item`) is.
    pub(super) fn about(&self, shown: &Shown, item: &Item) -> About {
        let lang = self.lang;
        let tree = &shown.tree;
        let held = item.held(tree);
        let (node, many) = match item {
            Item::Node(node) => (*node, false),
            Item::Many { folder, .. } => (*folder, true),
        };
        let path = shown.paths[node].clone();
        let what = (!many).then_some(tree.nodes[node].what);
        let info = if many { None } else { shown.infos[node] };
        let (count, only_files) = item.count(tree);
        let name = if many {
            if item.bound().is_some() {
                within_name(count, only_files, lang)
            } else if only_files {
                format!("{} {}", count_text(count), lang.pick("个小文件", "small files"))
            } else {
                format!("{} {}", count_text(count), lang.pick("个小项目", "small items"))
            }
        } else {
            match (info, what) {
                (Some(Info::Unlisted), _) => lang.pick("其他系统数据", "Other system data").into(),
                (Some(Info::Bin), _) => lang.pick("回收站", "Recycle Bin").into(),
                (_, Some(What::Rest)) => {
                    let node = &tree.nodes[node];
                    if node.only_files { format!("{} {}", count_text(node.items), lang.pick("个小文件", "small files")) } else { format!("{} {}", count_text(node.items), lang.pick("个小项目", "small items")) }
                }
                _ => tree.nodes[node].name.clone(),
            }
        };
        let folder = matches!(what, Some(What::Folder(_)));
        let onedrive = !many && shown.onedrive[node];
        let many_in = many.then(|| (path.clone(), node == 0 && item.bound().is_none()));
        let why_not = self.why_not(shown, node, many, what, info, &path, held.guarded);
        let shut = !many && shown.shut[node];
        About { name, path, bytes: held.bytes, files: held.files, cloud: held.cloud, written: held.written, kind: held.kind(), folder, what, info, onedrive, many_in, why_not, shut }
    }

    fn why_not(&self, shown: &Shown, node: usize, many: bool, what: Option<What>, info: Option<Info>, path: &Path, guarded: bool) -> Option<String> {
        let lang = self.lang;
        if many {
            return Some(lang.pick("若干小项目的合计，请单击查看其中各项", "Several small items combined. Click to see each").into());
        }
        let said = |zh: &str, en: &str| Some(lang.pick(zh, en).to_string());
        match (what, info) {
            (_, Some(Info::Unlisted)) => return said("系统项目，不可删除", "System item, can't be deleted"),
            (_, Some(Info::Bin)) => return said("回收站请使用「清空回收站」", "Use Empty Recycle Bin instead"),
            (Some(What::Rest), _) => return said("若干小文件的合计，请选择其所在的文件夹", "Several small files combined. Choose their folder"),
            _ => {}
        }
        if shown.binned[node] {
            return said("已在回收站中", "Already in the Recycle Bin");
        }
        match what {
            Some(What::File { system: true }) => return said("系统项目，不可删除", "System item, can't be deleted"),
            Some(What::Folder(Role::Kept | Role::System | Role::Unread)) => return said("系统文件夹，不可删除", "System folder, can't be deleted"),
            Some(What::Folder(_)) if guarded => return said("其中含有系统项目，不可整体删除", "Contains system items, can't be deleted as a whole"),
            _ => {}
        }
        if self.gathered.iter().chain(&self.going).any(|gathered| gathered.path == path) || self.pending.as_ref().is_some_and(|pending| pending.items.iter().any(|item| item.path == path)) {
            return said("已在待清理中", "Already queued");
        }
        if let Some(holder) = self.gathered.iter().find(|gathered| gathered.folder && path.starts_with(&gathered.path)) {
            return Some(match lang {
                Lang::Zh => format!("已包含在待清理的「{}」中", holder.name),
                Lang::En => format!("Already in “{}”, queued", holder.name),
            });
        }
        None
    }

    /// Whether a block's item is lit by what lights the map (`light`, peeked at or chosen) and the filter.
    fn lit(&self, shown: &Shown, item: &Item, light: Option<&Light>) -> bool {
        let tree = &shown.tree;
        let node_lit = |at: usize| -> bool {
            let node = &tree.nodes[at];
            match node.what {
                What::Unlisted => false,
                What::File { system } => {
                    (!self.filter.on() || self.filter.passes(node.held.bytes, node.held.written, system, shown.old_before)) && light.is_none_or(|light| light.lights(&node.folded, node.kind(), node.held.written, shown.at))
                }
                What::Folder(_) | What::Rest => match light {
                    // A kind alone (or one peeked at in the legend) lights what is mostly of it.
                    Some(Light::Kind(kind)) if !self.filter.on() || self.peek.is_some() => node.kind() == *kind && (!self.filter.on() || self.lit_place(shown, at, light)),
                    _ => self.lit_place(shown, at, light),
                },
            }
        };
        match item {
            Item::Node(at) => node_lit(*at),
            Item::Many { members, .. } => members.iter().any(|&member| node_lit(member)),
        }
    }

    /// Whether the folder (or the rest) at `at` holds a file lit by `light` that passes the filter: read with the
    /// lists, for what lights the map (or for a type's row or a time's peeked at, apart from it).
    fn lit_place(&self, shown: &Shown, at: usize, light: Option<&Light>) -> bool {
        let node = &shown.tree.nodes[at];
        let rest = node.what == What::Rest;
        let peeked = match light {
            Some(Light::Extension(extension)) if light != self.light.as_ref() => Some(shown.detail.by_extension.get(extension)),
            Some(Light::Age(age)) if light != self.light.as_ref() => Some(shown.detail.by_age.get(*age)),
            _ => None,
        };
        match peeked {
            Some(lit) => lit.is_some_and(|lit| if rest { lit.rests.contains(&node.place) } else { lit.folders.contains(&node.place) }),
            None if rest => shown.detail.lit_rests.contains(&node.place),
            None => shown.detail.lit_folders.contains(&node.place),
        }
    }

    /// Whether the file or folder at `path` is gathered to go, or in a folder that is (or is about to go).
    fn gathered_at(&self, path: &Path) -> bool {
        let pending = self.pending.iter().flat_map(|pending| pending.items.iter());
        self.gathered.iter().chain(pending).chain(&self.going).any(|gathered| path == gathered.path || (gathered.folder && under(path, &gathered.path)))
    }

    /// The spot under the pointer as last drawn.
    pub(super) fn hot(&self) -> Option<Target> {
        let (x, y) = self.pointer?;
        self.targets.iter().rev().find(|(at, _)| at.contains(x, y)).map(|(_, target)| target.clone())
    }

    fn spot(&mut self, at: Rect, target: Target) {
        self.targets.push((at, target));
    }

    /// How far the look `look` of `target` has faded to `on` (0 to 1), over `lasts` seconds on CSS's own ease, as the
    /// mockup's transitions do: kept from frame to frame while the spot is drawn. A spot's look under the pointer comes
    /// up from none; whether it is on is as it is where the spot is first drawn.
    fn fade(&mut self, target: &Target, look: Look, on: bool, lasts: f32) -> f32 {
        let to = if on { 1.0 } else { 0.0 };
        if crate::ui::motion::reduced() {
            return to as f32;
        }
        let now = self.now;
        match self.fades.iter_mut().find(|(spot, of, _, _)| spot == target && *of == look) {
            Some((_, _, tween, seen)) => {
                *seen = true;
                tween.go(to, now);
                self.fading |= tween.moving(now);
                tween.at(now) as f32
            }
            None if look == Look::On => {
                self.fades.push((target.clone(), look, Tween::new(to, lasts, MOVE), true));
                to as f32
            }
            None if on => {
                let mut tween = Tween::new(0.0, lasts, MOVE);
                tween.go(1.0, now);
                self.fades.push((target.clone(), look, tween, true));
                self.fading = true;
                0.0
            }
            None => 0.0,
        }
    }

    /// Everything drawn; whether anything moves still.
    pub(super) fn paint(&mut self, frame: &Frame, now: Instant, dt: f32) -> bool {
        let palette = self.palette.clone();
        let (width, height) = self.client();
        let g = geo(width, height);
        let hot = self.hot();
        self.now = now;
        self.fading = false;
        for fade in &mut self.fades {
            fade.3 = false;
        }
        // The legend's kind under the pointer lights the map while it is there, as a type's row or a time's does.
        self.peek = match &hot {
            Some(Target::Legend(kind)) => Some(Light::Kind(*kind)),
            Some(Target::TypeRow(extension)) => Some(Light::Extension(extension.clone())),
            Some(Target::AgeRow(age)) => Some(Light::Age(*age)),
            _ => None,
        };
        self.targets.clear();
        let mut moving = self.paint_head(frame, &palette, g, now);
        // What is shown gives way to its being read (a drive turned to before it is read), and comes back as it is.
        let to = if self.waiting() { 1.0 } else { 0.0 };
        let step = dt / super::FADE.as_secs_f32();
        self.reading = if to > self.reading { (self.reading + step).min(to) } else { (self.reading - step).max(to) };
        moving |= self.reading != to;
        if !crate::search::on() && !self.viewing() {
            self.paint_index_off(frame, &palette, g, &hot);
            moving |= self.paint_over(frame, &palette, g, now, &hot);
        } else if self.root.is_empty() {
            self.paint_no_drive(frame, &palette, g, &hot);
            moving |= self.paint_over(frame, &palette, g, now, &hot);
        } else {
            moving |= self.paint_drives(frame, &palette, g, now, &hot);
            self.paint_tools(frame, &palette, g, &hot);
            moving |= self.paint_map_card(frame, &palette, g, now, dt, &hot);
            moving |= self.paint_side(frame, &palette, g, dt, &hot);
            moving |= self.paint_foot(frame, &palette, g, now, &hot);
            moving |= self.paint_over(frame, &palette, g, now, &hot);
        }
        // (The looks of spots no longer drawn let go of.)
        self.fades.retain(|fade| fade.3);
        moving || self.fading
    }

    fn paint_no_drive(&mut self, frame: &Frame, p: &Palette, g: Geo, hot: &Option<Target>) {
        let lang = self.lang;
        // (A paired PC's: that it did not answer, that its drives are asked for, or that it has none to show.)
        if self.viewing() {
            let page = Rect { x: PAGE_X, y: TABS_Y, w: g.page_w, h: g.height - TABS_Y - 40.0 };
            if let Some(why) = self.unread {
                self.paint_unread(frame, p, page, why, hot);
                return;
            }
            let middle = frame.line_in(body(13.0, 400.0), page.y, page.h);
            let words = if self.pc_told { lang.pick("没有可以显示的磁盘", "No drives to show") } else { lang.pick("正在查找磁盘…", "Finding drives…") };
            centred(frame, words, body(13.0, 400.0), p.text2, page.x, middle, page.w);
            return;
        }
        let top = g.height / 2.0 - 30.0;
        frame.icon(Icon::Disk, Point { x: PAGE_X + g.page_w / 2.0, y: top }, 28.0, p.text3);
        // (Search's drives not found yet, as Glance has just started: they are looked for, and shown as they come.)
        if !crate::search::drives_found() {
            centred(frame, lang.pick("正在查找磁盘…", "Finding drives…"), body(13.0, 400.0), p.text2, PAGE_X, top + 28.0, g.page_w);
            return;
        }
        centred(frame, lang.pick("没有可以显示的磁盘", "No drives to show"), body(16.0, 600.0), p.text, PAGE_X, top + 28.0, g.page_w);
        centred(frame, lang.pick("未找到本机可读取的本地磁盘。", "No readable local drives found on this PC."), body(13.0, 400.0), p.text2, PAGE_X, top + 56.0, g.page_w);
    }

    /// The page's title, as the settings' pages have theirs, and at its right the use of the drive shown: its words
    /// counting to a change of half a GB or more, its meter's parts sliding to theirs. Whether they move still.
    fn paint_head(&mut self, frame: &Frame, p: &Palette, g: Geo, now: Instant) -> bool {
        let lang = self.lang;
        let title_font = display(28.0, 600.0);
        let title = lang.pick("磁盘整理", "Disk Organizer");
        frame.text(title, title_font, p.text, PAGE_X, frame.line_in(title_font, TITLE_Y, 44.0), g.page_w - 300.0, Align::Start);
        // The PC picker beside it, while a paired PC may be shown: the PC shown, its menu the PCs.
        if self.viewing() || !viewable().is_empty() {
            let hot = self.hot();
            let font = body(14.0, 400.0);
            let name = if self.viewing() { self.pc_name() } else { lang.pick("本机", "This PC").to_string() };
            let name_w = frame.measure(&name, font).min(180.0);
            let r = Rect { x: PAGE_X + frame.measure(title, title_font) + 16.0, y: TITLE_Y + 6.0, w: 12.0 + 16.0 + 8.0 + name_w + 8.0 + 12.0 + 10.0, h: BUTTON_H };
            let target = Target::Pcs;
            let lit = self.fade(&target, Look::Hot, hot == Some(target.clone()), HOVER);
            button(frame, p, r, 6.0, 0.0, 1.08, lit);
            frame.icon(Icon::Monitor, Point { x: r.x + 12.0 + 8.0, y: r.y + r.h / 2.0 }, 16.0, p.text2);
            frame.text(&name, font, p.text, r.x + 12.0 + 16.0 + 8.0, frame.line_in(font, r.y, r.h), name_w + 2.0, Align::Start);
            frame.icon(Icon::ChevronDown, Point { x: r.x + r.w - 10.0 - 6.0, y: r.y + r.h / 2.0 }, 12.0, p.text2);
            self.spot(r, target);
        }
        // (A drive whose size is not read yet: its use is told as it is.)
        let Some(drive) = self.drives.iter().find(|drive| drive.root.eq_ignore_ascii_case(&self.root) && drive.total > 0).cloned() else { return false };
        let used = drive.total.saturating_sub(drive.free);
        let bin = self.shown.as_ref().filter(|shown| shown.root == drive.root).map_or(0, |shown| shown.bin.0);
        let pick: u64 = self.gathered.iter().map(|item| item.bytes).sum::<u64>() + self.pending.as_ref().map_or(0, |pending| pending.items.iter().map(|item| item.bytes).sum());
        // The meter's parts: what is used but for the Recycle Bin (what is gathered at its end), the Recycle Bin's.
        let parts = [used.saturating_sub(bin), pick, bin];
        if self.meter_of != drive.root || crate::ui::motion::reduced() {
            self.meter_of = drive.root.clone();
            self.used_told.set(used as f64);
            for (tween, part) in self.meter.iter_mut().zip(parts) {
                tween.set(part as f64);
            }
        } else {
            if (used as f64 - self.used_told.to).abs() < HALF_GB {
                self.used_told.set(used as f64);
            } else {
                self.used_told.go(used as f64, now);
            }
            for (tween, part) in self.meter.iter_mut().zip(parts) {
                tween.go(part as f64, now);
            }
        }
        let moving = self.used_told.moving(now) || self.meter.iter().any(|tween| tween.moving(now));
        let told = self.used_told.at(now).max(0.0) as u64;
        let block_w = 500.0f32.min(g.page_w - 320.0).max(240.0);
        let right = PAGE_X + g.page_w;
        let mut runs: Vec<(String, bool)> = vec![(lang.pick("已用 ", "Used ").into(), false), (size_text(told, lang), true), (format!("{}{}{}{}", lang.pick("，共 ", ", of "), size_text(drive.total, lang), lang.pick("，可用 ", ", free "), size_text(drive.total.saturating_sub(told), lang)), false)];
        if bin > 0 {
            runs.push((format!("{}{}", lang.pick("，回收站 ", ", Recycle Bin "), size_text(bin, lang)), false));
        }
        if pick > 0 {
            runs.push((format!("{}{}", lang.pick("，待清理 ", ", queued "), size_text(pick, lang)), false));
        }
        let font = |bold: bool| body(12.0, if bold { 600.0 } else { 400.0 });
        let widths: Vec<f32> = runs.iter().map(|(text, bold)| frame.measure(text, font(*bold))).collect();
        let mut x = right - widths.iter().sum::<f32>();
        let y = frame.line_in(font(false), 30.0, 18.0);
        for ((text, bold), w) in runs.iter().zip(&widths) {
            frame.text(text, font(*bold), if *bold { p.text } else { p.text2 }, x, y, w + 2.0, Align::Start);
            x += w;
        }
        // The meter: what is used, what is gathered striped at its end, the Recycle Bin's striped after it.
        let bar = Rect { x: right - block_w, y: 56.0, w: block_w, h: 6.0 };
        fill(frame, p.meter, bar.x, bar.y, bar.w, bar.h, 3.0);
        if drive.total > 0 {
            let of = |bytes: f64| (bytes / drive.total as f64).clamp(0.0, 1.0) as f32 * bar.w;
            let [own, gathered, binned] = self.meter.map(|tween| tween.at(now));
            let used_w = of(own);
            let pick_w = of(gathered).min(used_w);
            let bin_w = of(binned).min(bar.w - used_w);
            within(frame, bar, 3.0, 1.0, || {
                fill(frame, p.accent, bar.x, bar.y, used_w, bar.h, 0.0);
                if pick_w > 0.0 {
                    let r = Rect { x: bar.x + used_w - pick_w, w: pick_w, ..bar };
                    let _clip = frame.clipped(r.x, r.y, r.w, r.h);
                    fill(frame, p.meter, r.x, r.y, r.w, r.h, 0.0);
                    stripes(frame, r, p.accent);
                }
                if bin_w > 0.0 {
                    let r = Rect { x: bar.x + used_w, w: bin_w, ..bar };
                    let _clip = frame.clipped(r.x, r.y, r.w, r.h);
                    stripes(frame, r, p.text3);
                }
            });
        }
        moving
    }

    /// The drives, a tab each, as the settings' own tabs are: the one shown marked under its middle by a short bar in
    /// the accent (going to it as it is chosen), a drive nearly out of space by a dot after its name (told of under the
    /// pointer). Those that do not fit in a menu, the one shown never among them. Whether the mark moves still.
    fn paint_drives(&mut self, frame: &Frame, p: &Palette, g: Geo, now: Instant, hot: &Option<Target>) -> bool {
        const BETWEEN: f32 = 28.0;
        const DOT: f32 = 12.0;
        const MORE: f32 = 32.0;
        let font = |shown: bool| body(14.0, if shown { 600.0 } else { 400.0 });
        let drives = self.drives.clone();
        let chosen = drives.iter().position(|drive| drive.root.eq_ignore_ascii_case(&self.root));
        let names: Vec<String> = drives.iter().map(|drive| format!("{} ({}:)", drive.label, drive.letter())).collect();
        // (Each as wide as it is shown, bold: none moves as another is chosen.)
        let widths: Vec<f32> = names.iter().zip(&drives).map(|(name, drive)| frame.measure(name, font(true)) + if drive.low() { DOT } else { 0.0 }).collect();
        let room = g.page_w;
        let mut shown: Vec<usize> = (0..drives.len()).collect();
        let taken = |shown: &[usize], more: bool| shown.iter().map(|&at| widths[at] + BETWEEN).sum::<f32>() + if more { MORE } else { 0.0 };
        while shown.len() > 1 && taken(&shown, shown.len() < drives.len()) > room {
            // (The last that is not the one shown goes into the menu.)
            let Some(last) = shown.iter().rposition(|&at| Some(at) != chosen) else { break };
            shown.remove(last);
        }
        let hidden: Vec<usize> = (0..drives.len()).filter(|at| !shown.contains(at)).collect();
        let h = TABS_ROW - 8.0;
        let cy = TABS_Y + h / 2.0;
        let mut x = PAGE_X;
        let mut middle = None;
        for &at in &shown {
            let is_shown = Some(at) == chosen;
            let target = Target::Drive(at);
            let r = Rect { x: x - 12.0, y: TABS_Y, w: widths[at] + 24.0, h };
            let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()) && !is_shown, HOVER);
            if lit > 0.0 {
                fill(frame, p.hover.alpha(lit), r.x, r.y + 4.0, r.w, r.h - 8.0, 6.0);
            }
            let f = font(is_shown);
            let name_w = frame.measure(&names[at], f);
            frame.text(&names[at], f, if is_shown { p.text } else { p.text2 }, x, frame.line_in(f, TABS_Y, h), name_w + 4.0, Align::Start);
            if drives[at].low() {
                frame.fill_circle(p.signal, Point { x: x + name_w + DOT / 2.0 + 2.0, y: cy }, 3.0);
            }
            if is_shown {
                middle = Some(x + name_w / 2.0);
            }
            self.spot(r, target);
            x += widths[at] + BETWEEN;
        }
        if !hidden.is_empty() {
            let r = Rect { x: x - 12.0, y: TABS_Y + 4.0, w: MORE, h: h - 8.0 };
            let target = Target::DriveMore(hidden.clone());
            let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
            if lit > 0.0 {
                fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, 6.0);
            }
            frame.icon(Icon::Ellipsis, Point { x: r.x + r.w / 2.0, y: cy }, 16.0, p.text2);
            // (A drive among them nearly out of space: its dot on the button too.)
            if hidden.iter().any(|&at| drives[at].low()) {
                frame.fill_circle(p.signal, Point { x: r.x + r.w - 6.0, y: r.y + 6.0 }, 3.0);
            }
            self.spot(r, target);
        }
        // The mark goes to the drive chosen, as the settings' own tabs' does.
        let Some(middle) = middle else { return false };
        let mark = self.drive_mark.get_or_insert_with(|| Mark::new(middle));
        mark.go(middle, now);
        let (from, to) = mark.at(now);
        fill(frame, p.accent, from, TABS_Y + h - 2.0 - 3.0, to - from, 3.0, 1.5);
        mark.moving(now)
    }

    /// Back, the path to the folder shown, and the filters.
    fn paint_tools(&mut self, frame: &Frame, p: &Palette, g: Geo, hot: &Option<Target>) {
        let lang = self.lang;
        let top = TOOLS_Y;
        let right = PAGE_X + g.page_w;
        // The filters from the right: each pressed while its own filter is on (the preset's two by it too).
        let preset = self.filter.old && self.filter.least == 1 << 30;
        let mut buttons: Vec<(Target, Icon, String, bool, bool)> = vec![
            (Target::FilterOld, Icon::Clock, lang.pick("超过一年未修改", "Not modified in a year").into(), self.filter.old, false),
            (Target::FilterSize, Icon::BySize, least_text(self.filter.least, lang), self.filter.least > 0, true),
            (Target::FilterPreset, Icon::Archive, lang.pick("大且旧的文件", "Large and old files").into(), preset, false),
        ];
        // (A drive not read has nothing to filter. One on no disk read as asked may be read no more: its button first.)
        let drive = self.drives.iter().find(|drive| drive.root.eq_ignore_ascii_case(&self.root)).cloned();
        let not_read = drive.as_ref().is_some_and(|drive| drive.read == crate::disk::act::Read::Not);
        if drive.as_ref().is_some_and(|drive| drive.added() && drive.read != crate::disk::act::Read::Not) {
            buttons.insert(0, (Target::StopReading, Icon::CircleStop, lang.pick("停止读取此盘", "Stop reading this drive").into(), false, false));
        }
        let font = body(13.0, 400.0);
        let mut x = right;
        let mut placed = Vec::new();
        for (target, icon, label, on, menu) in buttons.iter().rev() {
            let w = 11.0 + 14.0 + 8.0 + frame.measure(label, font) + if *menu { 8.0 + 12.0 } else { 0.0 } + 11.0;
            x -= w;
            placed.push((Rect { x, y: top, w, h: BUTTON_H }, target.clone(), *icon, label.clone(), *on, *menu));
            x -= 8.0;
        }
        let tools_left = x;
        for (r, target, icon, label, on, menu) in placed.into_iter().rev() {
            let usable = !(not_read && matches!(target, Target::FilterOld | Target::FilterSize | Target::FilterPreset));
            let lit = self.fade(&target, Look::Hot, usable && *hot == Some(target.clone()), HOVER);
            let pressed = self.fade(&target, Look::On, on, QUICK);
            let _faint = if usable { None } else { faint(frame, 0.4) };
            button(frame, p, r, 6.0, pressed, 1.06, lit);
            let ink = p.text.mix(p.on_accent, pressed);
            frame.icon(icon, Point { x: r.x + 11.0 + 7.0, y: r.y + r.h / 2.0 }, 14.0, ink);
            frame.text(&label, font, ink, r.x + 11.0 + 14.0 + 8.0, frame.line_in(font, r.y, r.h), r.w, Align::Start);
            if menu {
                frame.icon(Icon::ChevronDown, Point { x: r.x + r.w - 11.0 - 6.0, y: r.y + r.h / 2.0 }, 12.0, p.text2.mix(p.on_accent, pressed));
            }
            if usable {
                self.spot(r, target);
            }
        }
        // Back (faint where there is no folder above), then the path.
        let back = Rect { x: PAGE_X, y: top, w: 32.0, h: 32.0 };
        let can_go_up = !self.at_root();
        let usable = self.fade(&Target::Back, Look::On, can_go_up, STANDARD);
        let lit = self.fade(&Target::Back, Look::Hot, can_go_up && *hot == Some(Target::Back), HOVER);
        if lit > 0.0 {
            fill(frame, p.hover.alpha(lit), back.x, back.y, back.w, back.h, 6.0);
        }
        frame.icon(Icon::ArrowLeft, Point { x: back.x + 16.0, y: back.y + 16.0 }, 16.0, p.text.alpha(0.36 + 0.64 * usable));
        if can_go_up {
            self.spot(back, Target::Back);
        }
        let Some(shown) = self.shown.clone() else { return };
        // The folders down to the one shown, then each way taken into what was too small to draw in it.
        let crumbs: Vec<(String, Step)> = if self.waiting() {
            vec![(self.root.trim_end_matches('\\').to_string(), Step { path: PathBuf::from(&self.root), within: 0 })]
        } else {
            let folders = shown.crumbs.iter().map(|(name, path)| (name.clone(), Step { path: path.clone(), within: 0 }));
            let within = shown.within.iter().enumerate().map(|(at, &(count, files))| (within_name(count, files, self.lang), Step { path: shown.focus.clone(), within: at + 1 }));
            folders.chain(within).collect()
        };
        let room = tools_left - 16.0 - (back.x + back.w + 8.0);
        let crumb_font = |last: bool| body(14.0, if last { 600.0 } else { 400.0 });
        let width_of = |at: usize| -> f32 {
            let last = at + 1 == crumbs.len();
            (frame.measure(&crumbs[at].0, crumb_font(last)) + 12.0).min(if last { 340.0 } else { 150.0 })
        };
        const SEPARATOR: f32 = 16.0;
        const MORE: f32 = 32.0;
        // The drive, then the folders nearest the one shown, as many as fit at their whole width: those between go
        // under a button listing them (nearest first), as Explorer's address bar does. Only the folder shown is cut
        // short, where even the drive, the button and it do not fit.
        let count = crumbs.len();
        let taken = |hidden: usize| -> f32 {
            let more = if hidden > 0 { SEPARATOR + MORE } else { 0.0 };
            width_of(0) + more + (1 + hidden..count).map(|at| SEPARATOR + width_of(at)).sum::<f32>()
        };
        let mut hidden = 0;
        while taken(hidden) > room && hidden + 2 < count {
            hidden += 1;
        }
        let over = (taken(hidden) - room).max(0.0);
        let shown_at: Vec<usize> = std::iter::once(0).chain(1 + hidden..count).collect();
        let width_shown = |at: usize| if at + 1 == count { (width_of(at) - over).max(28.0) } else { width_of(at) };
        let mut x = back.x + back.w + 8.0;
        for (n, &at) in shown_at.iter().enumerate() {
            let last = at + 1 == count;
            let w = width_shown(at);
            let r = Rect { x, y: top, w, h: 32.0 };
            let target = Target::Crumb(crumbs[at].1.clone());
            let lit = self.fade(&target, Look::Hot, !last && *hot == Some(target.clone()), HOVER);
            if lit > 0.0 {
                fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, 6.0);
            }
            let font = crumb_font(last);
            frame.text(&fitted_middle(frame, &crumbs[at].0, font, r.w - 12.0), font, if last { p.text } else { p.text2.mix(p.text, lit) }, r.x + 6.0, frame.line_in(font, r.y, r.h), r.w - 12.0, Align::Start);
            if !last {
                self.spot(r, target);
            }
            x += w;
            if n + 1 < shown_at.len() {
                frame.icon(Icon::ChevronRight, Point { x: x + SEPARATOR / 2.0, y: top + 16.0 }, 12.0, p.text3);
                x += SEPARATOR;
            }
            // (After the drive, the button listing those between.)
            if at == 0 && hidden > 0 {
                let between: Vec<(String, Step)> = crumbs[1..1 + hidden].iter().rev().cloned().collect();
                let r = Rect { x, y: top, w: MORE, h: 32.0 };
                let target = Target::CrumbMore(between);
                let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
                if lit > 0.0 {
                    fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, 6.0);
                }
                frame.icon(Icon::Ellipsis, Point { x: r.x + 16.0, y: r.y + 16.0 }, 16.0, p.text2.mix(p.text, lit));
                self.spot(r, target);
                x += MORE;
                frame.icon(Icon::ChevronRight, Point { x: x + SEPARATOR / 2.0, y: top + 16.0 }, 12.0, p.text3);
                x += SEPARATOR;
            }
        }
    }

    /// The map's card: the map, and its legend under it (each kind a button, pressed where it lights the map). Whether
    /// it moves still.
    fn paint_map_card(&mut self, frame: &Frame, p: &Palette, g: Geo, now: Instant, dt: f32, hot: &Option<Target>) -> bool {
        let lang = self.lang;
        card(frame, p, g.card);
        // (A paired PC that did not answer: why, in the card.)
        if let Some(why) = self.unread.filter(|_| self.viewing()) {
            self.paint_unread(frame, p, g.card, why, hot);
            self.map_at = Rect::default();
            self.hover = None;
            return false;
        }
        let drive = self.drives.iter().find(|drive| drive.root.eq_ignore_ascii_case(&self.root)).cloned();
        if let Some(drive) = drive.as_ref().filter(|drive| drive.read == crate::disk::act::Read::Not) {
            self.paint_not_read(frame, p, g, drive, hot);
            self.map_at = Rect::default();
            self.hover = None;
            return false;
        }
        let gone = MOVE.at(self.reading);
        if gone > 0.0 {
            let _faint = faint(frame, gone);
            // (Its files being found: how many so far, or that it does not answer, as a server on the network may not.)
            let reading = drive.as_ref().and_then(|drive| match drive.read {
                crate::disk::act::Read::Reading { found, stalled } if self.listing => Some((found, stalled)),
                _ => None,
            });
            let title_font = body(15.0, 600.0);
            let words_font = body(13.0, 400.0);
            let reading_words = lang.pick("正在读取此盘的文件…", "Reading this drive's files…").to_string();
            let lines: Vec<(String, Font, Color)> = match reading {
                Some((found, true)) => vec![
                    (lang.pick("此盘无响应", "This drive is not responding").into(), title_font, p.text),
                    (
                        match lang {
                            Lang::Zh => format!("已读取 {} 个文件，此盘恢复应答后将继续读取", count_text(found)),
                            Lang::En => format!("{} files read. Reading continues once the drive responds", count_text(found)),
                        },
                        words_font,
                        p.text2,
                    ),
                ],
                Some((found, false)) => vec![
                    (reading_words, words_font, p.text2),
                    (
                        match lang {
                            Lang::Zh => format!("已读取 {} 个文件", count_text(found)),
                            Lang::En => format!("{} files read", count_text(found)),
                        },
                        words_font,
                        p.text2,
                    ),
                ],
                None if self.listing => vec![(reading_words, words_font, p.text2)],
                None => vec![(lang.pick("正在读取…", "Reading…").into(), words_font, p.text2)],
            };
            let tall = lines.len() as f32 * 22.0;
            let mut y = g.card.y + (g.card.h - tall) / 2.0;
            for (words, font, color) in &lines {
                centred(frame, words, *font, *color, g.card.x, frame.line_in(*font, y, 22.0), g.card.w);
                y += 22.0;
            }
        }
        let Some(shown) = self.shown.clone().filter(|_| gone < 1.0) else {
            self.map_at = Rect::default();
            self.hover = None;
            return false;
        };
        // (What was shown of the drive before, fading out: nothing of it to be pressed or pointed at.)
        let spots = self.targets.len();
        let faded = faint(frame, 1.0 - gone);
        let moving = self.paint_map_shown(frame, p, g, now, dt, hot, shown);
        drop(faded);
        if self.waiting() {
            self.targets.truncate(spots);
            self.map_at = Rect::default();
            self.hover = None;
        }
        moving
    }

    /// Why the paired PC shown did not answer (as a PC's page in the panel tells it), in `area`'s middle: asked again, or
    /// this PC shown.
    fn paint_unread(&mut self, frame: &Frame, p: &Palette, area: Rect, why: crate::pcs::disk::Unread, hot: &Option<Target>) {
        let lang = self.lang;
        let said = unread_said(why, &self.pc_name(), lang);
        let title_font = body(15.0, 600.0);
        let font = body(13.0, 400.0);
        let tall = 28.0 + 12.0 + 22.0 + 20.0 + BUTTON_H;
        let mut y = area.y + ((area.h - tall) / 2.0).max(12.0);
        let middle = area.x + area.w / 2.0;
        frame.icon(Icon::Monitor, Point { x: middle, y: y + 14.0 }, 28.0, p.text2);
        y += 28.0 + 12.0;
        centred(frame, &said, title_font, p.text, area.x, frame.line_in(title_font, y, 22.0), area.w);
        y += 22.0 + 20.0;
        let buttons = [(lang.pick("重试", "Retry"), Target::Retry, true), (lang.pick("查看本机", "View this PC"), Target::ViewLocal, false)];
        let widths: Vec<f32> = buttons.iter().map(|(label, ..)| frame.measure(label, font) + 32.0).collect();
        let mut x = middle - (widths.iter().sum::<f32>() + 8.0) / 2.0;
        for ((label, target, primary), w) in buttons.into_iter().zip(widths) {
            let r = Rect { x, y, w, h: BUTTON_H };
            let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
            button(frame, p, r, 6.0, if primary { 1.0 } else { 0.0 }, 1.08, lit);
            centred(frame, label, font, if primary { p.on_accent } else { p.text }, r.x, frame.line_in(font, r.y, r.h), r.w);
            self.spot(r, target);
            x += w + 8.0;
        }
    }

    /// The page with the file index off (see `search::on`), which it reads every drive's files from: what it takes, and
    /// turning it on.
    fn paint_index_off(&mut self, frame: &Frame, p: &Palette, g: Geo, hot: &Option<Target>) {
        let lang = self.lang;
        let card_at = Rect { x: PAGE_X, y: g.card.y, w: g.page_w, h: g.card.h };
        let words = lang.pick(
            "磁盘整理通过文件索引读取各硬盘的文件。开启后，Glance 将在后台为本机硬盘建立索引，首次需要几分钟。",
            "Disk Organizer reads each drive's files through the file index. When it's on, Glance indexes this PC's drives in the background. The first indexing takes a few minutes.",
        );
        let ask = (Icon::Disk, lang.pick("文件索引已关闭", "File index is off"), words, lang.pick("开启文件索引", "Turn on file index"));
        self.paint_ask(frame, p, card_at, ask, Target::IndexOn, hot);
    }

    /// The map card of a drive on no disk of this PC's not read (see `act::Read::Not`): what it is, that reading it takes
    /// a while and is done again, and its reading asked.
    fn paint_not_read(&mut self, frame: &Frame, p: &Palette, g: Geo, drive: &crate::disk::act::Drive, hot: &Option<Target>) {
        let lang = self.lang;
        let (icon, title) = match drive.backing {
            crate::drives::Backing::Network => (Icon::Globe, lang.pick("此盘位于网络上", "This drive is on the network")),
            _ => (Icon::Server, lang.pick("此盘不在本机硬盘上", "This drive isn't on this PC's disks")),
        };
        let words = lang.pick(
            "读取此盘的全部文件需要较长时间。读取后，此盘的文件可在搜索和磁盘整理中找到，Glance 每次启动时和每隔一小时都会重新读取一次。",
            "Reading all of this drive's files takes a while. Once read, its files can be found in search and Disk Organizer, and Glance reads it again each time it starts and every hour.",
        );
        self.paint_ask(frame, p, g.card, (icon, title, words, lang.pick("读取此盘", "Read this drive")), Target::ReadDrive, hot);
    }

    /// In the middle of `card`, as one block: an icon, a title, words (their lines as even as they can be) and a button
    /// that asks for `target` (`ask`: the icon, the title, the words and the button's label).
    fn paint_ask(&mut self, frame: &Frame, p: &Palette, card: Rect, ask: (Icon, &str, &str, &str), target: Target, hot: &Option<Target>) {
        let (icon, title, words, label) = ask;
        let title_font = body(15.0, 600.0);
        let words_font = body(13.0, 400.0);
        const LINE: f32 = 21.0;
        // (Its lines as even as they can be: as narrow as the words go in no more lines, none left nearly empty.)
        let widest = (card.w - 48.0).min(400.0);
        let count = frame.gfx.wrapped_lines(words, words_font, widest).len();
        let (mut fits, mut over) = (widest, widest / 2.0);
        while fits - over > 1.0 {
            let middle = (fits + over) / 2.0;
            if frame.gfx.wrapped_lines(words, words_font, middle).len() <= count { fits = middle } else { over = middle }
        }
        let lines = frame.gfx.wrapped_lines(words, words_font, fits);
        let button_w = frame.measure(label, words_font) + 32.0;
        // Icon, title, words and button, as one block in the card's middle.
        let tall = 28.0 + 12.0 + 22.0 + 8.0 + lines.len() as f32 * LINE + 16.0 + BUTTON_H;
        let mut y = card.y + ((card.h - tall) / 2.0).max(12.0);
        let middle = card.x + card.w / 2.0;
        frame.icon(icon, Point { x: middle, y: y + 14.0 }, 28.0, p.text2);
        y += 28.0 + 12.0;
        centred(frame, title, title_font, p.text, card.x, frame.line_in(title_font, y, 22.0), card.w);
        y += 22.0 + 8.0;
        for line in &lines {
            centred(frame, line, words_font, p.text2, card.x, frame.line_in(words_font, y, LINE), card.w);
            y += LINE;
        }
        y += 16.0;
        let r = Rect { x: middle - button_w / 2.0, y, w: button_w, h: BUTTON_H };
        let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
        button(frame, p, r, 6.0, 1.0, 1.08, lit);
        centred(frame, label, words_font, p.on_accent, r.x, frame.line_in(words_font, r.y, r.h), r.w);
        self.spot(r, target);
    }

    /// The map card's map and legend, of what is shown (see `paint_map_card`).
    #[allow(clippy::too_many_arguments)]
    fn paint_map_shown(&mut self, frame: &Frame, p: &Palette, g: Geo, now: Instant, dt: f32, hot: &Option<Target>, shown: Rc<Shown>) -> bool {
        let lang = self.lang;
        // The legend: each kind the folder shown holds, the largest first, in as many lines as it takes.
        let root = &shown.tree.nodes[0].held;
        let mut kinds: Vec<(Kind, u64)> = crate::disk::KINDS.iter().map(|&kind| (kind, root.kinds[kind.at()])).filter(|(_, bytes)| *bytes > 0).collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1));
        let chip_font = body(12.0, 400.0);
        let legend_x = g.card.x + 6.0;
        let legend_w = g.card.w - 12.0;
        let mut lines: Vec<Vec<(Kind, String, String, f32)>> = vec![Vec::new()];
        let mut line_w = 0.0;
        for (kind, bytes) in kinds {
            let name = kind_name(kind, lang).to_string();
            let value = size_text(bytes, lang);
            let w = 8.0 + 10.0 + 6.0 + frame.measure(&name, chip_font) + 6.0 + frame.measure(&value, chip_font) + 8.0;
            if line_w + w > legend_w && !lines.last().unwrap().is_empty() {
                lines.push(Vec::new());
                line_w = 0.0;
            }
            line_w += w + 2.0;
            lines.last_mut().unwrap().push((kind, name, value, w));
        }
        let legend_h = lines.len() as f32 * CHIP_H + (lines.len() as f32 - 1.0) * 4.0;
        let map = Rect { x: g.card.x + 12.0, y: g.card.y + 12.0, w: g.card.w - 24.0, h: (g.card.h - 12.0 - 8.0 - legend_h - 8.0).max(40.0) };
        let lighting = self.peek.clone().or(self.light.clone());
        let mut y = map.y + map.h + 8.0;
        for line in lines {
            let mut x = legend_x;
            for (kind, name, value, w) in line {
                let r = Rect { x, y, w, h: CHIP_H };
                let target = Target::Legend(kind);
                let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
                let pressed = self.fade(&target, Look::On, self.light == Some(Light::Kind(kind)), QUICK);
                button(frame, p, r, 4.0, pressed, 1.0, lit);
                let swatch = Rect { x: r.x + 8.0, y: r.y + 7.0, w: 10.0, h: 10.0 };
                fill(frame, p.fill[kind.at()], swatch.x, swatch.y, swatch.w, swatch.h, 3.0);
                if pressed < 1.0 {
                    stroke_inside(frame, swatch, 3.0, Color::hex(0, 0.1 * (1.0 - pressed)));
                }
                if pressed > 0.0 {
                    Canvas::stroke_rounded(frame, Fill::Solid(p.on_accent.alpha(pressed)), swatch.x - 1.0, swatch.y - 1.0, swatch.w + 2.0, swatch.h + 2.0, 4.0, 1.0);
                }
                let name_w = frame.measure(&name, chip_font);
                let line_y = frame.line_in(chip_font, r.y, r.h);
                frame.text(&name, chip_font, p.text.mix(p.on_accent, pressed), r.x + 24.0, line_y, name_w + 2.0, Align::Start);
                frame.text(&value, chip_font, p.text2.mix(p.on_accent, pressed), r.x + 24.0 + name_w + 6.0, line_y, r.w, Align::Start);
                self.spot(r, target);
                x += w + 2.0;
            }
            y += CHIP_H + 4.0;
        }
        // Laid out anew for a map of another size (at once: a window being sized is not a change of what it shows).
        if (map.w - self.laid_size.0).abs() > 0.5 || (map.h - self.laid_size.1).abs() > 0.5 {
            let area_before = self.laid_size.0 * self.laid_size.1;
            self.laid_size = (map.w, map.h);
            self.relay(None);
            if area_before > 0.0 && ((map.w * map.h) / area_before - 1.0).abs() > 0.25 {
                self.ask();
            }
        }
        self.map_at = map;
        self.spot(map, Target::Map);
        // The tools on the block under the pointer (while the map is still and nothing is dragged), and the room they
        // take at a ground's name.
        let tools = match (self.hover, &self.drag, &self.anim) {
            (Some(at), None, None) => self.block_tools(frame, map, at),
            _ => None,
        };
        let moving = self.paint_map(frame, p, map, now, dt, lighting.as_ref(), hot);
        self.paint_block_tools(frame, p, now, tools.as_ref(), hot) || moving
    }

    /// The map's blocks, as they are now (moving, if they do): a block becoming a folder's ground going in (or a ground
    /// a block going out) crossing from the one look to the other; each block, and each piece of one, dimmed as the
    /// filters and what lights the map say (eased), a ground's words with it; what is gathered striped. Once the map
    /// is still, the file chosen outlined, and the block under the pointer (or the file whose row is). Whether anything
    /// moves still.
    #[allow(clippy::too_many_arguments)]
    fn paint_map(&mut self, frame: &Frame, p: &Palette, map: Rect, now: Instant, dt: f32, lighting: Option<&Light>, hot: &Option<Target>) -> bool {
        let lang = self.lang;
        let blocks = self.now_rects(now);
        let animating = self.anim.as_ref().is_some_and(|anim| now < anim.began + anim.lasts);
        if !animating {
            self.anim = None;
        }
        let radius = crate::disk::map::RADIUS;
        let lights = self.filter.on() || lighting.is_some();
        // (Dimmed and lit as colours change: nineteen parts in twenty of the way in a hover's time; with motion reduced,
        // at once.)
        let k = if crate::ui::motion::reduced() { 1.0 } else { 1.0 - (-dt * 3.0 / HOVER).exp() };
        let mut dims_moving = false;
        frame.clip(map.x - 2.0, map.y - 2.0, map.w + 4.0, map.h + 4.0);
        let hover_key = self.hover.and_then(|at| self.laid.get(at)).map(|placed| placed.key).filter(|_| !animating);
        let any_gathered = !self.gathered.is_empty() || !self.going.is_empty() || self.pending.is_some();
        // The tools up on a block (coming or going), how far they are seen: a ground's size gives way to its plus.
        let tools_up = self.tools_shown.as_ref().and_then(|shown| self.laid.get(shown.what.at).map(|placed| (placed.key, shown.shown(now, STANDARD, ENTER), shown.what)));
        for seen in blocks {
            let Seen { placed, at, alpha, ground, was } = seen;
            let r = Rect { x: map.x + at.x, y: map.y + at.y, w: at.w, h: at.h };
            if r.w < 0.5 || r.h < 0.5 || alpha <= 0.01 {
                continue;
            }
            // How it looks as a block: itself, or (a ground now, going in) what it was before.
            let block = if placed.block.group { was.as_ref().filter(|was| !was.block.group).unwrap_or(&placed) } else { &placed };
            let shown = &block.shown;
            let tree = &shown.tree;
            let item = &block.block.item;
            let kind = item.kind(tree);
            let dim_to = if !lights {
                0.0
            } else if ground > 0.5 {
                GROUND_DIM
            } else if self.lit(shown, item, lighting) {
                0.0
            } else {
                1.0
            };
            let dim = eased(&mut self.dims, placed.key, dim_to, k, &mut dims_moving);
            let pieces = &block.block.pieces;
            let mut piece_dims = Vec::with_capacity(pieces.len());
            for piece in pieces {
                let to = if lights && !self.lit(shown, &piece.item, lighting) { 1.0 } else { 0.0 };
                piece_dims.push(eased(&mut self.dims, piece_key(shown, item, &piece.item), to, k, &mut dims_moving));
            }
            // (Lit as the pointer comes onto it, from unlit; going out as it leaves.)
            self.hots.entry(placed.key).or_insert(0.0);
            let hot = eased(&mut self.hots, placed.key, if hover_key == Some(placed.key) { 1.0 } else { 0.0 }, k, &mut dims_moving);
            let as_block = alpha * (1.0 - ground);
            if as_block > 0.01 {
                let about = self.about(shown, item);
                let gathered = !matches!(about.what, Some(What::Unlisted)) && about.many_in.is_none() && self.gathered_at(&about.path);
                let piece_rect = |at: &Rect| Rect { x: r.x + at.x * r.w, y: r.y + at.y * r.h, w: at.w * r.w, h: at.h * r.h };
                // What is gathered among its pieces (the block not gathered whole): striped as the block would be, each
                // folder split into pieces outlined with all it holds, as deep as it is.
                let (mut marked, mut outlined): (Vec<Rect>, Vec<Rect>) = (Vec::new(), Vec::new());
                if any_gathered && !gathered {
                    let mut taken: Vec<&Path> = Vec::new();
                    let mut mark = |item: &Item, at: &Rect, fold: bool| {
                        let Item::Node(node) = item else { return };
                        let path = shown.paths[*node].as_path();
                        if taken.iter().any(|top| under(path, top)) || !self.gathered_at(path) {
                            return;
                        }
                        taken.push(path);
                        marked.push(piece_rect(at));
                        if fold {
                            outlined.push(piece_rect(at));
                        }
                    };
                    for fold in &block.block.folds {
                        mark(&fold.item, &fold.at, true);
                    }
                    for piece in pieces {
                        mark(&piece.item, &piece.at, false);
                    }
                }
                let seen_as = 1.0 - dim * DIMS;
                within(frame, r, radius, as_block, || {
                    if pieces.is_empty() {
                        fill(frame, p.fill[kind.at()].mix(p.fill_hot[kind.at()], hot).alpha(seen_as), r.x, r.y, r.w, r.h, 0.0);
                    } else {
                        fill(frame, p.ring, r.x, r.y, r.w, r.h, 0.0);
                        for (piece, piece_dim) in pieces.iter().zip(&piece_dims) {
                            let pr = piece_rect(&piece.at);
                            fill(frame, p.fill[piece.item.kind(tree).at()].alpha(1.0 - piece_dim * DIMS), pr.x, pr.y, pr.w, pr.h, 0.0);
                        }
                        if hot > 0.0 {
                            fill(frame, p.hover.alpha(hot), r.x, r.y, r.w, r.h, 0.0);
                        }
                    }
                    if gathered {
                        stripes(frame, r, p.stripe);
                    }
                    for at in &marked {
                        let _clip = frame.clipped(at.x, at.y, at.w, at.h);
                        stripes(frame, *at, p.stripe);
                    }
                    // Its name and size, where there is room.
                    if r.w >= 36.0 && r.h >= 18.0 {
                        let name_font = body(12.0, 600.0);
                        let size = size_text(about.bytes, lang);
                        if r.h >= 42.0 && r.w >= 56.0 {
                            frame.text(&fitted_middle(frame, &about.name, name_font, r.w - 14.0), name_font, p.text.alpha(seen_as), r.x + 8.0, r.y + 6.0, r.w - 14.0, Align::Start);
                            frame.text(&size, body(12.0, 400.0), p.text2.alpha(seen_as), r.x + 8.0, r.y + 22.0, r.w - 14.0, Align::Start);
                        } else {
                            frame.text(&fitted_middle(frame, &about.name, name_font, r.w - 10.0), name_font, p.text.alpha(seen_as), r.x + 6.0, frame.line_in(name_font, r.y, r.h), r.w - 10.0, Align::Start);
                        }
                    }
                });
                if gathered {
                    frame.stroke_rounded_dashed(p.text2.alpha(as_block), r.x, r.y, r.w, r.h, radius, 1.0);
                }
                for at in &outlined {
                    frame.stroke_rounded_dashed(p.text.alpha(as_block * seen_as * 0.7), at.x, at.y, at.w, at.h, 0.0, 1.0);
                }
            }
            let as_ground = alpha * ground;
            if as_ground > 0.01 {
                // A ground: its name above what it holds, its size at the right where there is room (and the tools are
                // not up), quiet under the pointer.
                let about = self.about(&placed.shown, &placed.block.item);
                fill(frame, p.ground.alpha(as_ground), r.x, r.y, r.w, r.h, radius);
                if hot > 0.0 {
                    fill(frame, p.hover.alpha(as_ground * hot), r.x, r.y, r.w, r.h, radius);
                }
                if r.h >= 20.0 && r.w >= 40.0 {
                    let font = body(12.0, 600.0);
                    let size_font = body(12.0, 400.0);
                    let size = size_text(about.bytes, lang);
                    let size_w = frame.measure(&size, size_font);
                    let room = r.w - 16.0;
                    let (tools_seen, keep, plus) = match tools_up {
                        Some((key, seen, tools)) if key == placed.key => (seen, tools.room, tools.add.is_some()),
                        _ => (0.0, 0.0, false),
                    };
                    let show_size = room - size_w - 8.0 > 40.0;
                    let size_seen = if plus { 1.0 - tools_seen } else { 1.0 };
                    let name_w = if show_size && size_seen > 0.0 { room - size_w - 8.0 } else { room };
                    let name_w = if tools_seen > 0.0 { name_w.min(room - keep) } else { name_w };
                    let seen_as = as_ground * (1.0 - dim * 0.5);
                    let y = frame.line_in(font, r.y, crate::disk::map::LABEL);
                    frame.text(&fitted_middle(frame, &about.name, font, name_w), font, p.text.alpha(seen_as), r.x + 8.0, y, name_w, Align::Start);
                    if show_size && size_seen > 0.0 {
                        frame.text(&size, size_font, p.text2.alpha(seen_as * size_seen), r.x + 8.0, y, room, Align::End);
                    }
                }
                if !matches!(about.what, Some(What::Unlisted)) && self.gathered_at(&about.path) {
                    within(frame, r, radius, as_ground, || stripes(frame, r, p.stripe));
                    frame.stroke_rounded_dashed(p.text2.alpha(as_ground), r.x, r.y, r.w, r.h, radius, 1.0);
                }
            }
        }
        // Once still: the file chosen, ringed in the accent; the block under the pointer (not a ground), or the file
        // whose row is under it, outlined.
        if !animating {
            let at_map = |e: Rect| Rect { x: map.x + e.x, y: map.y + e.y, ..e };
            let chosen = self.chosen.clone();
            if let Some((e, piece)) = chosen.as_deref().and_then(|path| self.exact_rect(path)) {
                outline(frame, at_map(e), piece, p.accent, 2.0, Some(p.ring));
            }
            let hovered = match self.hover.and_then(|at| self.laid.get(at)) {
                Some(placed) => (!placed.block.group).then(|| (placed.block.at, false, self.about(&placed.shown, &placed.block.item).path)),
                None => match hot {
                    Some(Target::Row(at) | Target::RowAdd(at) | Target::RowRelease(at)) if self.tab == Tab::Largest => {
                        let path = self.shown.as_ref().and_then(|shown| shown.detail.rows.get(*at)).map(|row| row.path.clone());
                        path.and_then(|path| self.exact_rect(&path).map(|(e, piece)| (e, piece, path)))
                    }
                    _ => None,
                },
            };
            if let Some((e, piece, path)) = hovered {
                if chosen.as_ref() != Some(&path) {
                    outline(frame, at_map(e), piece, p.edge, 1.5, None);
                }
            }
        }
        frame.unclip();
        // A folder holding nothing that takes room: told so where its map would be.
        if !animating && self.laid.is_empty() && self.shown.is_some() {
            centred(frame, lang.pick("这个文件夹没有占用空间的内容", "Nothing in this folder uses space"), body(13.0, 400.0), p.text3, map.x, map.y + map.h / 2.0 - 10.0, map.w);
        }
        // (What is dimmed no longer drawn is let go of.)
        if !animating {
            let mut keys: std::collections::HashSet<Key> = std::collections::HashSet::new();
            for placed in &self.laid {
                keys.insert(placed.key);
                keys.extend(placed.block.pieces.iter().map(|piece| piece_key(&placed.shown, &placed.block.item, &piece.item)));
            }
            self.dims.retain(|key, _| keys.contains(key));
            self.hots.retain(|key, hot| keys.contains(key) && *hot > 0.0);
        }
        animating || dims_moving
    }

    /// The tools of the block at `at` (its place in the layout) on the map at `map`, as the mockup places them: at its
    /// top right (on a ground's name line), the plus (or, a system item, the button telling of it) where the block is
    /// wide enough, freeing it to the cloud beside it where its words fit.
    fn block_tools(&self, frame: &Frame, map: Rect, at: usize) -> Option<BlockTools> {
        // (A paired PC's blocks: none, nothing of them changes here.)
        if self.viewing() {
            return None;
        }
        let placed = self.laid.get(at)?;
        let about = self.about(&placed.shown, &placed.block.item);
        let b = placed.block.at;
        let e = Rect { x: map.x + b.x, y: map.y + b.y, w: b.w, h: b.h };
        let group = placed.block.group;
        let label = crate::disk::map::LABEL;
        if e.h < if group { label } else { 30.0 } {
            return None;
        }
        let info_like = about.info.is_some() || matches!(about.what, Some(What::File { system: true }));
        let can = if info_like {
            Some(Icon::Info)
        } else if about.why_not.is_none() {
            Some(Icon::Add)
        } else {
            None
        };
        let top = e.y + if group { (label - 24.0) / 2.0 } else { 4.0 };
        let fits = can.is_some() && e.w >= 48.0;
        let mut right = e.x + e.w - 4.0;
        if fits {
            right -= 28.0;
        }
        let mut room = 0.0;
        let mut release = None;
        let releasable = about.onedrive && about.bytes > 0 && matches!(about.what, Some(What::File { system: false } | What::Folder(Role::Plain)));
        if releasable {
            let w = release_width(frame, self.lang);
            if e.w >= w + if can.is_some() { 40.0 } else { 12.0 } {
                release = Some(Rect { x: right - w, y: top, w, h: 24.0 });
                room = w + 4.0;
            }
        }
        let add = match can {
            Some(icon) if fits => {
                room += 28.0;
                Some((Rect { x: e.x + e.w - 28.0, y: top, w: 24.0, h: 24.0 }, icon))
            }
            _ => None,
        };
        (add.is_some() || release.is_some()).then_some(BlockTools { at, add, release, room })
    }

    /// The tools of the block under the pointer, popping up as they come (and not again as the pointer goes from one
    /// block to the next), and going as they came. Whether they move still.
    fn paint_block_tools(&mut self, frame: &Frame, p: &Palette, now: Instant, tools: Option<&BlockTools>, hot: &Option<Target>) -> bool {
        let moving = keep(&mut self.tools_shown, tools, |_, _| true, now, STANDARD);
        let Some(shown) = self.tools_shown.clone() else { return moving };
        let opacity = shown.shown(now, STANDARD, ENTER);
        let scale = 0.8 + 0.2 * opacity;
        let live = shown.went.is_none();
        let tools = shown.what;
        if let Some(r) = tools.release {
            let label = self.lang.pick("释放空间", "Free up space");
            self.paint_tool(frame, p, r, Icon::Cloud, Some(label), Target::ReleaseTool(tools.at), (opacity, scale, live), hot);
        }
        if let Some((r, icon)) = tools.add {
            self.paint_tool(frame, p, r, icon, None, Target::AddTool(tools.at), (opacity, scale, live), hot);
        }
        moving
    }

    /// A tool on a block: a flyout's button, the accent's under the pointer; seen as much as `opacity` says, `scale`
    /// times as large, pressable where `live`.
    #[allow(clippy::too_many_arguments)]
    fn paint_tool(&mut self, frame: &Frame, p: &Palette, r: Rect, icon: Icon, label: Option<&str>, target: Target, (opacity, scale, live): (f32, f32, bool), hot: &Option<Target>) {
        let lit = live && *hot == Some(target.clone());
        {
            let _faint = faint(frame, opacity);
            let _moved = shifted(frame, 0.0, 0.0, Some((r.x + r.w / 2.0, r.y + r.h / 2.0, scale)));
            frame.shadow(Color::hex(0, 0.16), r.x, r.y, r.w, r.h, 4.0, 3.0, 2.0);
            fill(frame, if lit { p.accent } else { p.fly }, r.x, r.y, r.w, r.h, 4.0);
            Canvas::stroke_rounded(frame, Fill::Solid(p.fly_stroke), r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 5.0, 1.0);
            let ink = if lit { p.on_accent } else { p.text };
            match label {
                None => frame.icon(icon, Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 }, 14.0, ink),
                Some(label) => {
                    frame.icon(icon, Point { x: r.x + 6.0 + 7.0, y: r.y + r.h / 2.0 }, 14.0, ink);
                    let font = body(12.0, 400.0);
                    frame.text(label, font, ink, r.x + 6.0 + 14.0 + 6.0, frame.line_in(font, r.y, r.h), r.w, Align::Start);
                }
            }
        }
        if live {
            self.spot(r, target);
        }
    }

    /// The row of the list shown that is the file under the pointer on the map (or its type, or its time).
    fn row_of_hovered(&self, shown: &Shown) -> Option<usize> {
        if self.drag.is_some() || self.anim.is_some() {
            return None;
        }
        let placed = self.laid.get(self.hover?)?;
        let Item::Node(at) = placed.block.item else { return None };
        let node = &placed.shown.tree.nodes[at];
        if !matches!(node.what, What::File { .. }) {
            return None;
        }
        match self.tab {
            Tab::Largest => shown.detail.rows.iter().position(|row| row.path == placed.shown.paths[at]),
            Tab::Types => shown.detail.extensions.iter().position(|listed| listed.extension == crate::disk::extension_of(&node.folded)),
            Tab::Ages => Some(crate::disk::age_of(node.held.written, shown.at)),
        }
    }

    /// How many rows the list shown has.
    pub(super) fn list_count(&self) -> usize {
        self.shown.as_ref().map_or(0, |shown| match self.tab {
            Tab::Largest => shown.detail.rows.len(),
            Tab::Types => shown.detail.extensions.len(),
            Tab::Ages => AGES,
        })
    }

    /// The list's scroll thumb, in the list's `area` (its rows `count`), as it is scrolled now; and how far the list
    /// scrolls. None where it all fits.
    pub(super) fn thumb(&self, area: Rect, count: usize) -> Option<(Rect, f32)> {
        let whole = count as f32 * row_height(self.tab);
        let most = whole - area.h;
        if most <= 0.5 {
            return None;
        }
        let h = (area.h * area.h / whole).max(24.0);
        let y = area.y + (self.scroll / most).clamp(0.0, 1.0) * (area.h - h);
        Some((Rect { x: area.x + area.w + 1.0, y, w: 4.0, h }, most))
    }

    /// The lists beside the map: the largest files (each with its tools under the pointer), the files by type and by
    /// time (each lighting the map under the pointer, pressed to light it); the row of the file under the pointer on
    /// the map lit too. Whether they move still.
    fn paint_side(&mut self, frame: &Frame, p: &Palette, g: Geo, dt: f32, hot: &Option<Target>) -> bool {
        let lang = self.lang;
        let now = self.now;
        let side = g.side;
        card(frame, p, side);
        let mut moving = false;
        // The tabs, the mark under the one shown sliding to it.
        let tabs = [(Tab::Largest, lang.pick("最大的文件", "Largest files")), (Tab::Types, lang.pick("按类型", "By type")), (Tab::Ages, lang.pick("按时间", "By date"))];
        let font = body(13.0, 600.0);
        let mut x = side.x + 8.0;
        let mut mark_to = None;
        for (tab, label) in tabs {
            let w = frame.measure(label, font) + 24.0;
            let r = Rect { x, y: side.y + 6.0, w, h: TABS_H - 12.0 };
            let target = Target::Tab(tab);
            let on = self.tab == tab;
            let lit = self.fade(&target, Look::Hot, !on && *hot == Some(target.clone()), HOVER);
            if lit > 0.0 {
                fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, 6.0);
            }
            frame.text(label, font, if on { p.text } else { p.text2 }, r.x + 12.0, frame.line_in(font, r.y, r.h), w, Align::Start);
            if on {
                mark_to = Some(r.x + r.w / 2.0);
            }
            self.spot(r, target);
            x += w + 2.0;
        }
        if let Some(middle) = mark_to {
            let mark = self.tab_mark.get_or_insert_with(|| Mark::new(middle));
            mark.go(middle, now);
            moving |= mark.moving(now);
            let (from, to) = mark.at(now);
            fill(frame, p.accent, from, side.y + TABS_H - 5.0, to - from, 3.0, 1.5);
        }
        let gone = MOVE.at(self.reading);
        let Some(shown) = self.shown.clone().filter(|_| gone < 1.0) else { return moving };
        let spots = self.targets.len();
        let faded = faint(frame, 1.0 - gone);
        moving |= self.paint_list(frame, p, side, dt, hot, shown);
        drop(faded);
        if self.waiting() {
            self.targets.truncate(spots);
        }
        moving
    }

    /// The list's sum line and rows, of what is shown (see `paint_side`).
    fn paint_list(&mut self, frame: &Frame, p: &Palette, side: Rect, dt: f32, hot: &Option<Target>, shown: Rc<Shown>) -> bool {
        let lang = self.lang;
        let mut moving = false;
        let detail = &shown.detail;
        // The sum line, and gathering all that passes where the list is filtered or lit.
        let sum_font = body(12.0, 400.0);
        let sum_y = frame.line_in(sum_font, side.y + TABS_H, SUM_H);
        let sum = match self.tab {
            Tab::Largest => match lang {
                Lang::Zh => format!("{} 个文件，共 {}", count_text(detail.passing.0), size_text(detail.passing.1, lang)),
                Lang::En => format!("{} files, {}", count_text(detail.passing.0), size_text(detail.passing.1, lang)),
            },
            Tab::Types => match lang {
                Lang::Zh => format!("{} 种扩展名", detail.extensions.len()),
                Lang::En => format!("{} extensions", detail.extensions.len()),
            },
            Tab::Ages => lang.pick("按最后修改的时间", "By date modified").into(),
        };
        let mut sum_right = side.x + side.w - 16.0;
        let addable = detail.rows.iter().any(|row| !self.gathered_at(&row.path));
        if self.tab == Tab::Largest && (self.filter.on() || self.light.is_some()) && addable && !self.viewing() {
            // (All that passes, where all of it is listed: else those listed, the largest, as many as they are.)
            let listed = detail.rows.len();
            let label = if detail.passing.0 > listed as u64 {
                match lang {
                    Lang::Zh => format!("加入前 {listed} 个"),
                    Lang::En => format!("Queue top {listed}"),
                }
            } else {
                lang.pick("全部加入", "Queue all").to_string()
            };
            let label = label.as_str();
            let link_font = body(13.0, 400.0);
            let content = 12.0 + 4.0 + frame.measure(label, link_font);
            let r = Rect { x: side.x + side.w - 16.0 - content - 4.0, y: side.y + TABS_H + 3.0, w: content + 8.0, h: SUM_H - 6.0 };
            let lit = self.fade(&Target::AddAll, Look::Hot, *hot == Some(Target::AddAll), HOVER);
            if lit > 0.0 {
                fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, 4.0);
            }
            frame.icon(Icon::Add, Point { x: r.x + 4.0 + 6.0, y: r.y + r.h / 2.0 }, 12.0, p.accent);
            frame.text(label, link_font, p.accent, r.x + 4.0 + 16.0, frame.line_in(link_font, r.y, r.h), content, Align::Start);
            self.spot(r, Target::AddAll);
            sum_right = r.x - 8.0;
        }
        frame.text(&sum, sum_font, p.text2, side.x + 16.0, sum_y, sum_right - side.x - 16.0, Align::Start);
        let area = list_area(side);
        let row_h = row_height(self.tab);
        let count = self.list_count();
        let most_scroll = (count as f32 * row_h - area.h).max(0.0);
        self.scroll_to = self.scroll_to.clamp(0.0, most_scroll);
        // (As every list scrolls: see `panel::SCROLL_EASE`; with motion reduced, there at once.)
        let k = if crate::ui::motion::reduced() { 1.0 } else { 1.0 - (-dt / crate::panel::SCROLL_EASE).exp() };
        self.scroll += (self.scroll_to - self.scroll) * k;
        if (self.scroll_to - self.scroll).abs() > 0.3 {
            moving = true;
        } else {
            self.scroll = self.scroll_to;
        }
        if count == 0 {
            let none = if self.filter.on() || self.light.is_some() { lang.pick("没有符合条件的文件", "No matching files") } else { lang.pick("这个文件夹没有文件", "No files in this folder") };
            centred(frame, none, body(13.0, 400.0), p.text3, area.x, area.y + 40.0, area.w);
            return moving;
        }
        let from_map = self.row_of_hovered(&shown);
        frame.clip(area.x, area.y, area.w, area.h);
        let first = (self.scroll / row_h).floor().max(0.0) as usize;
        let last = (((self.scroll + area.h) / row_h).ceil() as usize).min(count);
        let name_font = body(13.0, 400.0);
        let sub_font = body(12.0, 400.0);
        let biggest = match self.tab {
            Tab::Largest => 1,
            Tab::Types => detail.extensions.first().map_or(1, |extension| extension.bytes),
            Tab::Ages => detail.ages.iter().map(|age| age.1).max().unwrap_or(1),
        }
        .max(1);
        for at in first..last {
            let r = Rect { x: area.x, y: area.y + at as f32 * row_h - self.scroll, w: area.w, h: row_h };
            // Each row: what it is, its icon and colour, its name and what is under it, its size, whether it is chosen
            // (or lights the map), whether nothing is in it; a file's tools (gathered, freed to the cloud).
            let (target, icon, hue, name, sub, bytes, on, empty, add, release) = match self.tab {
                Tab::Largest => {
                    let row = &detail.rows[at];
                    let gathered = self.gathered_at(&row.path);
                    let sub = if gathered { lang.pick("已在待清理中", "Already queued").to_string() } else { row.path.parent().map(|parent| parent.to_string_lossy().into_owned()).unwrap_or_default() };
                    let release = self.in_onedrive(&row.path) && row.bytes > 0;
                    (Target::Row(at), kind_icon(row.kind), p.hue[row.kind.at()], row.name.clone(), sub, row.bytes, self.chosen.as_ref() == Some(&row.path), false, !gathered && !self.viewing(), release)
                }
                Tab::Types => {
                    let extension = &detail.extensions[at];
                    let name = if extension.extension.is_empty() { lang.pick("其他扩展名", "Other extensions").to_string() } else { format!(".{}", extension.extension) };
                    let sub = match lang {
                        Lang::Zh => format!("{} · {} 个文件", kind_name(extension.kind, lang), count_text(extension.files)),
                        Lang::En => format!("{} · {} files", kind_name(extension.kind, lang), count_text(extension.files)),
                    };
                    (Target::TypeRow(extension.extension.clone()), kind_icon(extension.kind), p.hue[extension.kind.at()], name, sub, extension.bytes, self.light == Some(Light::Extension(extension.extension.clone())), false, false, false)
                }
                Tab::Ages => {
                    let (files, bytes) = detail.ages[at];
                    let sub = match lang {
                        Lang::Zh => format!("{} 个文件", count_text(files)),
                        Lang::En => format!("{} files", count_text(files)),
                    };
                    (Target::AgeRow(at), Icon::Clock, p.text2, age_name(at, lang).to_string(), sub, bytes, self.light == Some(Light::Age(at)), files == 0, false, false)
                }
            };
            let row_hot = *hot == Some(target.clone()) || matches!(hot, Some(Target::RowAdd(n) | Target::RowRelease(n)) if *n == at && self.tab == Tab::Largest);
            let lit = self.fade(&target, Look::Hot, row_hot || from_map == Some(at), HOVER);
            let has_tools = add || release;
            let tools = if has_tools { self.fade(&target, Look::Tools, row_hot, HOVER) } else { 0.0 };
            let add_r = Rect { x: r.x + r.w - 8.0 - 24.0, y: r.y + 10.0, w: 24.0, h: 24.0 };
            let release_r = Rect { x: if add { r.x + r.w - 36.0 - 24.0 } else { add_r.x }, ..add_r };
            {
                let _faint = faint(frame, if empty { 0.45 } else { 1.0 });
                if on {
                    fill(frame, p.chosen, r.x, r.y, r.w, r.h, 6.0);
                    fill(frame, p.accent, r.x, r.y + 14.0, 3.0, r.h - 28.0, 1.5);
                } else if lit > 0.0 {
                    fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, 6.0);
                }
                frame.icon(icon, Point { x: r.x + 10.0 + 7.0, y: r.y + r.h / 2.0 }, 14.0, hue);
                let size = size_text(bytes, lang);
                let size_w = frame.measure(&size, sub_font) + 2.0;
                let size_right = r.x + r.w - 10.0;
                let size_seen = 1.0 - tools;
                if size_seen > 0.0 {
                    frame.text(&size, sub_font, p.text2.alpha(size_seen), size_right - size_w, frame.line_in(sub_font, r.y, r.h), size_w, Align::End);
                }
                let text_x = r.x + 36.0;
                let text_right = size_right - size_w - 12.0;
                let top = r.y + (r.h - 34.0) / 2.0;
                frame.text(&fitted_middle(frame, &name, name_font, text_right - text_x), name_font, p.text, text_x, top, text_right - text_x, Align::Start);
                frame.text(&fitted_middle(frame, &sub, sub_font, text_right - text_x), sub_font, p.text2, text_x, top + 18.0, text_right - text_x, Align::Start);
                // A type's or a time's share of the largest.
                if self.tab != Tab::Largest {
                    let track = Rect { x: r.x + 34.0, y: r.y + r.h - 3.0 - 2.0, w: r.w - 34.0 - 10.0, h: 2.0 };
                    fill(frame, p.rule, track.x, track.y, track.w, track.h, 1.0);
                    fill(frame, p.accent.alpha(0.7), track.x, track.y, track.w * (bytes as f64 / biggest as f64) as f32, track.h, 1.0);
                }
                if tools > 0.0 {
                    let _faint = faint(frame, tools);
                    if release {
                        row_button(frame, p, release_r, Icon::Cloud, *hot == Some(Target::RowRelease(at)));
                    }
                    if add {
                        row_button(frame, p, add_r, Icon::Add, *hot == Some(Target::RowAdd(at)));
                    }
                }
            }
            self.spot(Rect { x: r.x, y: r.y.max(area.y), w: r.w, h: (r.y + r.h).min(area.y + area.h) - r.y.max(area.y) }, target);
            // (The tools found before their row: where they are whole in the list.)
            if row_hot {
                let inside = |t: &Rect| t.y >= area.y - 1.0 && t.y + t.h <= area.y + area.h + 1.0;
                if release && inside(&release_r) {
                    self.spot(release_r, Target::RowRelease(at));
                }
                if add && inside(&add_r) {
                    self.spot(add_r, Target::RowAdd(at));
                }
            }
        }
        frame.unclip();
        // A thin scroll thumb, as the mockup's list has (held and dragged to scroll).
        if let Some((thumb, _)) = self.thumb(area, count) {
            let held = matches!(self.press, Some(Press { on: Pressed::Thumb(_), .. }));
            let lit = self.fade(&Target::Thumb, Look::Hot, held || *hot == Some(Target::Thumb), HOVER);
            fill(frame, p.rule.mix(p.text3, lit), thumb.x, thumb.y, thumb.w, thumb.h, 2.0);
            self.spot(Rect { x: thumb.x - 2.0, w: thumb.w + 4.0, ..thumb }, Target::Thumb);
        }
        moving
    }

    /// Whether `path` is in one of this PC's OneDrive folders (none of a paired PC's).
    pub(super) fn in_onedrive(&self, path: &Path) -> bool {
        !self.viewing() && self.clouds.iter().any(|cloud| path.starts_with(cloud))
    }

    /// Whether (`x`, `y`) is over the foot, where what is dragged may be let go of (as far as 8 DIPs above it).
    pub(super) fn over_foot(&self, x: f32, y: f32) -> bool {
        let foot = self.foot_at;
        x >= foot.x && x <= foot.x + foot.w && y >= foot.y - 8.0 && y <= foot.y + foot.h
    }

    /// What the foot shows, told by a sum of it (see `foot_seen`).
    fn foot_sum(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut sum = std::collections::hash_map::DefaultHasher::new();
        for item in &self.gathered {
            item.path.hash(&mut sum);
        }
        self.pending.as_ref().map(|pending| pending.items.len()).hash(&mut sum);
        self.going.len().hash(&mut sum);
        self.went.as_ref().map(|went| (went.count, went.bytes)).hash(&mut sum);
        sum.finish()
    }

    /// The place what is to go is gathered in, as the mockup's collector: what it holds as chips (as many as fit, the
    /// rest in a menu), how much it frees, its buttons; its going, undoable, a ring draining; that it went; or, holding
    /// nothing, where to drag things. Drawn anew, it comes up from faint; something that may go held over it marks it
    /// ready. Whether it moves still.
    fn paint_foot(&mut self, frame: &Frame, p: &Palette, g: Geo, now: Instant, hot: &Option<Target>) -> bool {
        let lang = self.lang;
        let foot = g.foot;
        self.foot_at = foot;
        self.spot(foot, Target::Foot);
        if self.viewing() {
            self.paint_view_foot(frame, p, foot, hot);
            return false;
        }
        let seen = self.foot_sum();
        if seen != self.foot_seen.0 {
            self.foot_seen = (seen, now);
        }
        let since = now.saturating_duration_since(self.foot_seen.1).as_secs_f32();
        let flash = if crate::ui::motion::reduced() { 1.0 } else { 0.3 + 0.7 * MOVE.at(since / STANDARD) };
        let moving = flash < 1.0;
        let ready_now = self.drag.as_ref().is_some_and(|drag| drag.why_not.is_none() && self.pending.is_none() && self.over_foot(drag.at.0, drag.at.1));
        let ready = self.fade(&Target::Foot, Look::Hot, ready_now, HOVER);
        let _faint = faint(frame, flash);
        let title_font = body(13.0, 400.0);
        let sub_font = body(12.0, 400.0);
        let words_x = foot.x + 16.0 + 20.0 + 12.0;
        let title_y = frame.line_in(title_font, foot.y + 11.0, 18.0);
        let sub_y = frame.line_in(sub_font, foot.y + 29.0, 16.0);
        let mark = Point { x: foot.x + 16.0 + 10.0, y: foot.y + foot.h / 2.0 };
        let empty = self.pending.is_none() && self.gathered.is_empty() && self.going.is_empty() && self.went.is_none();
        if empty {
            fill(frame, p.chosen.alpha(ready), foot.x, foot.y, foot.w, foot.h, CARD_RADIUS);
            if ready < 1.0 {
                frame.stroke_rounded_dashed(p.text3.alpha(1.0 - ready), foot.x, foot.y, foot.w, foot.h, CARD_RADIUS, 1.0);
            }
            if ready > 0.0 {
                Canvas::stroke_rounded(frame, Fill::Solid(p.accent.alpha(ready)), foot.x, foot.y, foot.w, foot.h, CARD_RADIUS, 2.0);
            }
            frame.icon(Icon::Inbox, mark, 18.0, p.text2.mix(p.accent, ready));
            let middle = frame.line_in(title_font, foot.y, foot.h);
            frame.text(lang.pick("拖入文件或文件夹，集中移至回收站", "Drag files or folders here to move them to the Recycle Bin together"), title_font, p.text, words_x, middle, foot.w - 64.0, Align::Start);
            return moving;
        }
        card(frame, p, foot);
        if ready > 0.0 {
            fill(frame, p.chosen.alpha(ready), foot.x, foot.y, foot.w, foot.h, CARD_RADIUS);
            Canvas::stroke_rounded(frame, Fill::Solid(p.accent.alpha(ready)), foot.x, foot.y, foot.w, foot.h, CARD_RADIUS, 2.0);
        }
        let right = foot.x + foot.w - 12.0;
        let top = foot.y + 12.0;
        if let Some(pending) = self.pending.clone() {
            // About to go: the button undoing it, what goes, its time to be undone draining from the ring's top, the
            // seconds left in it, and what goes as it was gathered (faint: no way out of it now).
            let undo = self.foot_button(frame, p, right, top, Some(Icon::Undo), lang.pick("撤销", "Undo"), Target::Undo, false, hot);
            let bytes: u64 = pending.items.iter().map(|item| item.bytes).sum();
            let title = lang.pick("即将移至回收站", "About to move to the Recycle Bin");
            let sub = match lang {
                Lang::Zh => format!("{} 项，共 {}", pending.items.len(), size_text(bytes, lang)),
                Lang::En => format!("{} items, {}", pending.items.len(), size_text(bytes, lang)),
            };
            let words_w = frame.measure(title, title_font).max(frame.measure(&sub, sub_font)) + 2.0;
            let words_at = undo.x - 12.0 - words_w;
            frame.text(title, title_font, p.text, words_at, title_y, words_w, Align::Start);
            frame.text(&sub, sub_font, p.text2, words_at, sub_y, words_w, Align::Start);
            let left = (UNDO_FOR.as_secs_f32() - now.saturating_duration_since(pending.since).as_secs_f32()).max(0.0);
            let centre = Point { x: words_at - 12.0 - 14.0, y: foot.y + foot.h / 2.0 };
            frame.arc(centre, 11.0, 0.0, TAU, p.rule, 2.5);
            frame.arc(centre, 11.0, 0.0, TAU * left / UNDO_FOR.as_secs_f32(), p.accent, 2.5);
            let number = body(12.0, 600.0);
            centred(frame, &format!("{}", left.ceil() as u32), number, p.text, centre.x - 14.0, frame.line_in(number, centre.y - 10.0, 20.0), 28.0);
            self.paint_chips(frame, p, &pending.items, (foot.x + 16.0, centre.x - 14.0 - 12.0), top, false, hot);
            return true;
        }
        if self.gathered.is_empty() && !self.going.is_empty() {
            // Going now: the shell moves it.
            let bytes: u64 = self.going.iter().map(|item| item.bytes).sum();
            frame.icon(Icon::Trash, mark, 18.0, p.text2);
            frame.text(lang.pick("正在移至回收站", "Moving to the Recycle Bin"), title_font, p.text, words_x, title_y, foot.w - 64.0, Align::Start);
            let sub = match lang {
                Lang::Zh => format!("{} 项，共 {}", self.going.len(), size_text(bytes, lang)),
                Lang::En => format!("{} items, {}", self.going.len(), size_text(bytes, lang)),
            };
            frame.text(&sub, sub_font, p.text2, words_x, sub_y, foot.w - 64.0, Align::Start);
            return moving;
        }
        if self.gathered.is_empty() {
            if let Some(went) = self.went.as_ref().map(|went| (went.count, went.bytes)) {
                let button = self.foot_button(frame, p, right, top, Some(Icon::Trash), lang.pick("清空回收站", "Empty Recycle Bin"), Target::EmptyNow, false, hot);
                frame.icon(Icon::CircleCheck, mark, 18.0, p.accent);
                let title = match lang {
                    Lang::Zh => format!("已移至回收站：{} 项，{}", went.0, size_text(went.1, lang)),
                    Lang::En => format!("Moved to the Recycle Bin: {} items, {}", went.0, size_text(went.1, lang)),
                };
                frame.text(&title, title_font, p.text, words_x, title_y, button.x - 12.0 - words_x, Align::Start);
                frame.text(lang.pick("回收站仍在这个盘上，清空后才释放空间", "Empty the Recycle Bin to free this space"), sub_font, p.text2, words_x, sub_y, button.x - 12.0 - words_x, Align::Start);
                return moving;
            }
        }
        // What is gathered: its chips, how much it frees, all of it out, its going.
        let commit = self.foot_button(frame, p, right, top, None, lang.pick("移至回收站", "Move to Recycle Bin"), Target::Commit, true, hot);
        let clear = self.foot_button(frame, p, commit.x - 12.0, top, None, lang.pick("全部移出", "Remove all"), Target::UngatherAll, false, hot);
        let bytes: u64 = self.gathered.iter().map(|item| item.bytes).sum();
        let frees = format!("{} {}", lang.pick("将释放", "Frees"), size_text(bytes, lang));
        let later = lang.pick("清空回收站后生效", "after emptying the Recycle Bin");
        let total_font = body(14.0, 600.0);
        let total_w = frame.measure(&frees, total_font).max(frame.measure(later, sub_font)) + 2.0;
        let total_x = clear.x - 12.0 - total_w;
        frame.text(&frees, total_font, p.text, total_x, frame.line_in(total_font, foot.y + 11.0, 18.0), total_w, Align::End);
        frame.text(later, sub_font, p.text2, total_x, sub_y, total_w, Align::End);
        let items = self.gathered.clone();
        self.paint_chips(frame, p, &items, (foot.x + 16.0, total_x - 12.0), top, true, hot);
        moving
    }

    /// The foot of a paired PC's drives: that they are viewed and are cleaned up on that PC alone, or how the fetch
    /// started last goes (stopped from there).
    fn paint_view_foot(&mut self, frame: &Frame, p: &Palette, foot: Rect, hot: &Option<Target>) {
        use crate::pcs::seek::{State, Unfetched};
        let lang = self.lang;
        card(frame, p, foot);
        let title_font = body(13.0, 400.0);
        let sub_font = body(12.0, 400.0);
        let words_x = foot.x + 16.0 + 20.0 + 12.0;
        frame.icon(Icon::Eye, Point { x: foot.x + 16.0 + 10.0, y: foot.y + foot.h / 2.0 }, 18.0, p.text2);
        let name = self.pc_name();
        let title = match lang {
            Lang::Zh => format!("正在查看 {name} 的磁盘"),
            Lang::En => format!("Viewing the drives of {name}"),
        };
        let hint = lang.pick("清理只能在那台电脑上进行。右键文件可以取回到中转站或复制路径。", "Cleanup can only be done on that PC. Right-click a file to fetch it to Station or copy its path.").to_string();
        let fetch = self.fetching.as_ref().and_then(|(job, fetched, _)| crate::pcs::seek::all().into_iter().find(|fetch| fetch.job == *job).map(|fetch| (fetch, fetched.clone())));
        let mut right = foot.x + foot.w - 12.0;
        let sub = match fetch {
            Some((fetch, fetched)) => match fetch.state {
                State::Listing | State::Asking { .. } | State::Coming { .. } | State::Came { item: None, .. } => {
                    if !matches!(fetch.state, State::Came { .. }) {
                        let stop = self.foot_button(frame, p, right, foot.y + 12.0, None, lang.pick("停止取回", "Stop fetching"), Target::StopFetch, false, hot);
                        right = stop.x - 12.0;
                    }
                    let done = match fetch.state {
                        State::Coming { done, of } if of > 0 => format!(" {}%", done.min(of) * 100 / of),
                        _ => String::new(),
                    };
                    match lang {
                        Lang::Zh => format!("正在取回「{fetched}」{done}"),
                        Lang::En => format!("Fetching “{fetched}”{done}"),
                    }
                }
                State::Came { skipped, .. } => crate::ui::find::fetched_said(skipped, lang),
                State::Failed(Unfetched::Stopped) => hint,
                State::Failed(why) => {
                    let alias = crate::pcs::listed().iter().find(|paired| paired.fingerprint.eq_ignore_ascii_case(&fetch.pc)).map_or_else(|| fetch.pc.clone(), |paired| paired.alias.clone());
                    crate::ui::find::unfetched_said(why, &alias, lang)
                }
            },
            None => hint,
        };
        frame.text(&title, title_font, p.text, words_x, frame.line_in(title_font, foot.y + 11.0, 18.0), right - words_x, Align::Start);
        frame.text(&sub, sub_font, p.text2, words_x, frame.line_in(sub_font, foot.y + 29.0, 16.0), right - words_x, Align::Start);
    }

    /// A button of the foot's (Windows 11's, the accent's where `primary`) ending at `right`: as wide as its words (and
    /// icon), 96 DIPs at the least.
    #[allow(clippy::too_many_arguments)]
    fn foot_button(&mut self, frame: &Frame, p: &Palette, right: f32, y: f32, icon: Option<Icon>, label: &str, target: Target, primary: bool, hot: &Option<Target>) -> Rect {
        let font = body(14.0, 400.0);
        let content = icon.map_or(0.0, |_| 14.0 + 8.0) + frame.measure(label, font);
        let w = (content + 24.0).max(96.0);
        let r = Rect { x: right - w, y, w, h: BUTTON_H };
        let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
        button(frame, p, r, 6.0, if primary { 1.0 } else { 0.0 }, 1.08, lit);
        let ink = if primary { p.on_accent } else { p.text };
        let mut x = r.x + (w - content) / 2.0;
        if let Some(icon) = icon {
            frame.icon(icon, Point { x: x + 7.0, y: r.y + r.h / 2.0 }, 14.0, ink);
            x += 14.0 + 8.0;
        }
        frame.text(label, font, ink, x, frame.line_in(font, r.y, r.h), content + 2.0, Align::Start);
        self.spot(r, target);
        r
    }

    /// The chips of what is gathered (or about to go, faint and with no way out, where not `live`) from `left` to
    /// `right` at `y`: as many as fit whole, the rest under one more that lists them.
    #[allow(clippy::too_many_arguments)]
    fn paint_chips(&mut self, frame: &Frame, p: &Palette, items: &[Gathered], (left, right): (f32, f32), y: f32, live: bool, hot: &Option<Target>) {
        let lang = self.lang;
        let name_font = body(13.0, 400.0);
        let size_font = body(12.0, 400.0);
        let more_label = |count: usize| match lang {
            Lang::Zh => format!("另外 {} 项", count),
            Lang::En => format!("{} more", count),
        };
        let more_w = |count: usize| 12.0 + frame.measure(&more_label(count), name_font) + 12.0;
        // Each chip's name's width and its own (230 DIPs at the most, its name cut to fit).
        let widths: Vec<(f32, f32)> = items
            .iter()
            .map(|item| {
                let tail = if live { 8.0 + 24.0 + 4.0 } else { 8.0 + 6.0 + 4.0 };
                let fixed = 10.0 + 14.0 + 8.0 + 8.0 + frame.measure(&size_text(item.bytes, lang), size_font) + tail;
                let name_w = frame.measure(&item.name, name_font).min(230.0 - fixed).max(0.0);
                (name_w, fixed + name_w)
            })
            .collect();
        let taken = |count: usize| widths[..count].iter().map(|w| w.1).sum::<f32>() + 6.0 * count.saturating_sub(1) as f32;
        let mut shown = items.len();
        if taken(shown) > right - left {
            while shown > 0 && taken(shown) + if shown > 0 { 6.0 } else { 0.0 } + more_w(items.len() - shown) > right - left {
                shown -= 1;
            }
        }
        let mut x = left;
        for (at, item) in items.iter().enumerate().take(shown) {
            let (name_w, w) = widths[at];
            let r = Rect { x, y, w, h: 32.0 };
            {
                let _faint = faint(frame, if live { 1.0 } else { 0.55 });
                fill(frame, p.control, r.x, r.y, r.w, r.h, 6.0);
                frame.icon(if item.folder { Icon::Folder } else { kind_icon(item.kind) }, Point { x: r.x + 10.0 + 7.0, y: r.y + 16.0 }, 14.0, p.text2);
                frame.text(&fitted_middle(frame, &item.name, name_font, name_w), name_font, p.text, r.x + 32.0, frame.line_in(name_font, r.y, r.h), name_w, Align::Start);
                let size = size_text(item.bytes, lang);
                frame.text(&size, size_font, p.text2, r.x + 32.0 + name_w + 8.0, frame.line_in(size_font, r.y, r.h), frame.measure(&size, size_font) + 2.0, Align::Start);
            }
            if live {
                let close = Rect { x: r.x + r.w - 4.0 - 24.0, y: r.y + 4.0, w: 24.0, h: 24.0 };
                let target = Target::Ungather(at);
                let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
                if lit > 0.0 {
                    fill(frame, p.hover.alpha(lit), close.x, close.y, close.w, close.h, 4.0);
                }
                frame.icon(Icon::Close, Point { x: close.x + 12.0, y: close.y + 12.0 }, 12.0, p.text2.mix(p.text, lit));
                self.spot(close, target);
            }
            x += w + 6.0;
        }
        let reopen = std::mem::take(&mut self.reopen_gathered);
        if shown < items.len() {
            let hidden: Vec<usize> = (shown..items.len()).collect();
            let r = Rect { x, y, w: more_w(hidden.len()), h: 32.0 };
            let label = more_label(hidden.len());
            if live {
                let target = Target::GatheredMore(hidden.clone());
                let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
                fill(frame, p.control.mix(p.rule, lit), r.x, r.y, r.w, r.h, 6.0);
                frame.text(&label, name_font, p.text, r.x + 12.0, frame.line_in(name_font, r.y, r.h), r.w, Align::Start);
                self.spot(r, target);
                // (One taken out of its menu: the menu again, of those not shown now.)
                if reopen {
                    self.menu = Some(Menu { of: MenuOf::Gathered(hidden), under: r, above: true });
                }
            } else {
                let _faint = faint(frame, 0.55);
                fill(frame, p.control, r.x, r.y, r.w, r.h, 6.0);
                frame.text(&label, name_font, p.text, r.x + 12.0, frame.line_in(name_font, r.y, r.h), r.w, Align::Start);
            }
        }
    }

    /// What is dragged, as its ghost tells it.
    fn ghost_of(&self, drag: &Drag) -> Option<Ghost> {
        let about = drag.about.clone();
        let icon = if drag.why_not.is_some() {
            Icon::Lock
        } else if about.folder {
            Icon::Folder
        } else {
            kind_icon(about.kind)
        };
        Some(Ghost { icon, name: about.name, size: size_text(about.bytes, self.lang), why_not: drag.why_not.clone(), at: drag.at })
    }

    /// What is over the window, each coming and going as the mockup's do: what is dragged, by the pointer; a block's
    /// tag (or a drive's); a card, rising into place; a menu, dropping into it; a word said. Whether any moves still.
    fn paint_over(&mut self, frame: &Frame, p: &Palette, g: Geo, now: Instant, hot: &Option<Target>) -> bool {
        let mut moving = false;
        let ghost = self.drag.as_ref().and_then(|drag| self.ghost_of(drag));
        moving |= keep(&mut self.ghost, ghost.as_ref(), |_, _| true, now, STANDARD);
        if let Some(shown) = self.ghost.clone() {
            let came = shown.shown(now, STANDARD, ENTER);
            paint_ghost(frame, p, &shown.what, came, 0.92 + 0.08 * came);
        }
        // A block's tag, while the map is still, nothing is held, and no card or menu is up.
        let quiet = self.drag.is_none() && self.plate.is_none() && self.menu.is_none() && self.press.is_none() && self.anim.is_none();
        let tag = self.hover.filter(|_| quiet && matches!(hot, Some(Target::Map | Target::AddTool(_) | Target::ReleaseTool(_)))).zip(self.pointer);
        moving |= keep(&mut self.tag_shown, tag.as_ref(), |_, _| true, now, QUICK);
        if let Some(shown) = self.tag_shown.clone() {
            let _faint = faint(frame, shown.shown(now, QUICK, MOVE));
            self.paint_tag(frame, p, g, shown.what.0, shown.what.1);
        }
        // A drive's, nearly out of space, under its tab.
        let drive_tag = match hot {
            Some(Target::Drive(at)) if quiet && self.drives.get(*at).is_some_and(|drive| drive.low()) => Some(*at),
            _ => None,
        };
        moving |= keep(&mut self.drive_tag, drive_tag.as_ref(), |_, _| true, now, QUICK);
        if let Some(shown) = self.drive_tag.clone() {
            let _faint = faint(frame, shown.shown(now, QUICK, MOVE));
            self.paint_drive_tag(frame, p, shown.what);
        }
        moving |= keep(&mut self.plate_shown, self.plate.as_ref(), |_, _| true, now, STANDARD);
        if let Some(shown) = self.plate_shown.clone() {
            let _faint = faint(frame, shown.shown(now, STANDARD, ENTER));
            let _moved = shifted(frame, 0.0, 6.0 * (1.0 - shown.shown(now, STANDARD, ENTER)), None);
            self.paint_plate(frame, p, g, &shown.what, shown.went.is_none(), hot);
        }
        moving |= keep(&mut self.menu_shown, self.menu.as_ref(), |_, _| true, now, STANDARD);
        if let Some(shown) = self.menu_shown.clone() {
            let came = shown.shown(now, STANDARD, ENTER);
            let _faint = faint(frame, came);
            let _moved = shifted(frame, 0.0, -6.0 * (1.0 - came), None);
            self.paint_menu(frame, p, g, &shown.what, shown.went.is_none(), hot);
        }
        moving |= keep(&mut self.said_shown, self.said.as_ref(), |_, _| true, now, STANDARD);
        if let Some(shown) = self.said_shown.clone() {
            let _faint = faint(frame, shown.shown(now, STANDARD, ENTER));
            let _moved = shifted(frame, 0.0, 8.0 * (1.0 - shown.shown(now, STANDARD, ENTER)), None);
            let said = &shown.what;
            let font = body(13.0, 400.0);
            let w = 12.0 + 16.0 + 10.0 + frame.measure(&said.words, font) + 16.0;
            let r = Rect { x: PAGE_X + (g.page_w - w) / 2.0, y: g.height - 96.0 - 40.0, w, h: 40.0 };
            flyout(frame, p, r);
            frame.icon(said.icon, Point { x: r.x + 12.0 + 8.0, y: r.y + r.h / 2.0 }, 16.0, p.accent);
            frame.text(&said.words, font, p.text, r.x + 12.0 + 16.0 + 10.0, frame.line_in(font, r.y, r.h), r.w - 38.0, Align::Start);
        }
        moving
    }

    /// The tag of a drive nearly out of space (its place among the drives), under its tab.
    fn paint_drive_tag(&mut self, frame: &Frame, p: &Palette, at: usize) {
        let lang = self.lang;
        let Some(drive) = self.drives.get(at) else { return };
        let (title, sub) = match lang {
            Lang::Zh => (format!("{}: 可用空间不足", drive.letter()), format!("仅余 {}，约为总容量的 {:.0}%", size_text(drive.free, lang), drive.free as f64 * 100.0 / drive.total.max(1) as f64)),
            Lang::En => (format!("{}: running out of space", drive.letter()), format!("Only {} free, about {:.0}% of it", size_text(drive.free, lang), drive.free as f64 * 100.0 / drive.total.max(1) as f64)),
        };
        let under = self.target_rect(&Target::Drive(at));
        let r = Rect { x: under.x, y: under.y + under.h, w: 240.0, h: 52.0 };
        flyout(frame, p, r);
        frame.text(&title, body(13.0, 600.0), p.text, r.x + 12.0, r.y + 8.0, r.w - 24.0, Align::Start);
        frame.text(&sub, body(12.0, 400.0), p.text2, r.x + 12.0, r.y + 28.0, r.w - 24.0, Align::Start);
    }

    /// The tag of the block at `at` (its place in the layout): what it is, and what can be done with it.
    fn paint_tag(&mut self, frame: &Frame, p: &Palette, g: Geo, at: usize, (x, y): (f32, f32)) {
        let lang = self.lang;
        let viewing = self.viewing();
        let Some(placed) = self.laid.get(at).cloned() else { return };
        let about = self.about(&placed.shown, &placed.block.item);
        let label_font = body(12.0, 400.0);
        let mut lines: Vec<(String, Font, Color)> = Vec::new();
        let unlisted = about.info == Some(Info::Unlisted);
        if !unlisted && about.many_in.is_none() && !matches!(about.what, Some(What::Rest)) {
            lines.push((about.path.to_string_lossy().into_owned(), label_font, p.text3));
        }
        let mut facts: Vec<(String, String)> = vec![(lang.pick("大小", "Size").into(), size_text(about.bytes, lang))];
        // (What a paired PC does not show: its size alone.)
        if (about.folder && !about.shut) || about.many_in.is_some() || matches!(about.what, Some(What::Rest)) {
            facts.push((lang.pick("文件数", "Files").into(), count_text(about.files)));
        }
        if !unlisted && about.written > 0 {
            facts.push((lang.pick("修改时间", "Modified").into(), date_text(about.written, lang)));
        }
        let mut notes: Vec<(String, Color)> = Vec::new();
        if about.many_in.is_some() || matches!(about.what, Some(What::Rest)) {
            notes.push((lang.pick("各项太小，图上画不出，合为一块", "Too small to draw one by one, shown as one block").into(), p.text2));
        }
        if about.shut {
            let words = if about.folder { lang.pick("其他电脑无法查看此文件夹中的内容", "Other PCs can't view what's in this folder") } else { lang.pick("其他电脑无法取回此文件", "Other PCs can't fetch this file") };
            notes.push((words.into(), p.text2));
        }
        if about.cloud > 0 {
            let uses = if viewing { lang.pick("，不占用那台电脑的空间", " is cloud-only and uses no space on that PC") } else { lang.pick("，不占用本机空间", " is cloud-only and uses no space here") };
            notes.push((format!("{}{}{}", lang.pick("云端另有 ", "Another "), size_text(about.cloud, lang), uses), p.text2));
        }
        // (Of a paired PC's, nothing of what may be done here: it is done on that PC.)
        let releasable = !viewing && about.onedrive && about.bytes > 0 && matches!(about.what, Some(What::File { system: false } | What::Folder(Role::Plain)));
        if releasable {
            notes.push((lang.pick("可以释放空间，文件只保留在 OneDrive 中", "Space can be freed by keeping the files in OneDrive only").into(), p.text2));
        }
        let info_like = about.info.is_some() || matches!(about.what, Some(What::File { system: true }));
        if let Some(why) = about.why_not.as_ref().filter(|_| !viewing) {
            if !info_like && about.many_in.is_none() {
                notes.push((why.clone(), p.text3));
            }
        }
        let hint = if about.shut {
            ""
        } else if info_like {
            lang.pick("单击查看说明", "Click for details")
        } else if let Some((_, focus)) = &about.many_in {
            if *focus { lang.pick("可以在右侧列表中逐个选择", "Select them one by one in the list") } else { lang.pick("单击查看其中各项", "Click to see each") }
        } else if about.folder && viewing {
            lang.pick("单击进入", "Click to open")
        } else if about.folder {
            lang.pick("单击进入，双击在文件资源管理器中显示", "Click to open, double-click to show in File Explorer")
        } else if matches!(about.what, Some(What::Rest)) || viewing {
            ""
        } else {
            lang.pick("双击在文件资源管理器中显示", "Double-click to show in File Explorer")
        };
        let inner = TAG_W - 24.0;
        let note_font = body(12.0, 400.0);
        let mut tall = 12.0 + 20.0;
        tall += lines.len() as f32 * 18.0;
        tall += 6.0 + facts.len() as f32 * 18.0;
        let note_heights: Vec<f32> = notes.iter().map(|(note, _)| frame.gfx.wrapped_height(note, note_font, inner)).collect();
        tall += note_heights.iter().map(|h| h + 4.0).sum::<f32>();
        if !hint.is_empty() {
            tall += 6.0 + 18.0;
        }
        tall += 10.0;
        let mut r = Rect { x: x + 14.0, y: y + 20.0, w: TAG_W, h: tall };
        if r.x + r.w > g.width - 8.0 {
            r.x = x - 14.0 - r.w;
        }
        if r.y + r.h > g.height - 8.0 {
            r.y = y - 12.0 - r.h;
        }
        r.x = r.x.clamp(8.0, (g.width - 8.0 - r.w).max(8.0));
        r.y = r.y.clamp(8.0, (g.height - 8.0 - r.h).max(8.0));
        flyout(frame, p, r);
        let mut at_y = r.y + 10.0;
        frame.text(&fitted_middle(frame, &about.name, body(13.0, 600.0), inner), body(13.0, 600.0), p.text, r.x + 12.0, at_y, inner, Align::Start);
        at_y += 22.0;
        for (line, font, color) in &lines {
            frame.text(&fitted_middle(frame, line, *font, inner), *font, *color, r.x + 12.0, at_y, inner, Align::Start);
            at_y += 18.0;
        }
        at_y += 6.0;
        for (label, value) in &facts {
            frame.text(label, label_font, p.text3, r.x + 12.0, at_y, 72.0, Align::Start);
            frame.text(value, label_font, p.text, r.x + 84.0, at_y, inner - 72.0, Align::Start);
            at_y += 18.0;
        }
        for ((note, color), h) in notes.iter().zip(&note_heights) {
            at_y += 4.0;
            frame.text_wrapped(note, note_font, *color, r.x + 12.0, at_y, inner);
            at_y += h;
        }
        if !hint.is_empty() {
            at_y += 6.0;
            frame.text(hint, label_font, p.text3, r.x + 12.0, at_y, inner, Align::Start);
        }
    }

    /// A card over the window (its buttons and links pressable where `live`: not as it goes).
    fn paint_plate(&mut self, frame: &Frame, p: &Palette, g: Geo, plate: &Plate, live: bool, hot: &Option<Target>) {
        let lang = self.lang;
        let none = None;
        let hot = if live { hot } else { &none };
        let inner = PLATE_W - 32.0;
        let body_font = body(13.0, 400.0);
        // Its title, its words, its links, its buttons.
        let (title, words, command, links, buttons): (String, String, Option<&str>, Vec<(String, PlateAct)>, Vec<(String, PlateAct, bool)>) = match &plate.of {
            PlateOf::System { info, name, bytes, files, .. } => match info {
                Some(Info::Pagefile) => (
                    lang.pick("页面文件", "Page file").into(),
                    lang.pick("Windows 在内存不足时使用的空间，大小通常由系统自动管理。可以在虚拟内存设置中调整它的大小或位置。", "Space Windows uses when memory runs low, usually managed by the system. You can change its size or drive in the virtual memory settings.").into(),
                    None,
                    vec![(lang.pick("调整虚拟内存", "Adjust virtual memory").into(), PlateAct::Open(crate::disk::act::Page::Performance))],
                    vec![],
                ),
                Some(Info::Hiberfil) => (
                    lang.pick("休眠文件", "Hibernation file").into(),
                    lang.pick("休眠和快速启动用它保存内存中的内容，大小约为内存的四成。关闭休眠后，Windows 会删除这个文件。", "Hibernation and fast startup save what is in memory here. It is about two-fifths the size of memory. Turning off hibernation deletes it.").into(),
                    None,
                    vec![(lang.pick("关闭休眠", "Turn hibernation off").into(), PlateAct::Hibernation)],
                    vec![],
                ),
                Some(Info::Restore) => (
                    lang.pick("系统还原点", "Restore points").into(),
                    lang.pick("系统还原点和卷影副本占用的空间。可以在系统保护设置中减少它的最大用量，或删除此盘的还原点。", "Space used by restore points and shadow copies. Lower their maximum size or delete this drive's restore points in System Protection.").into(),
                    None,
                    vec![(lang.pick("管理还原点", "Manage restore points").into(), PlateAct::Open(crate::disk::act::Page::Protection))],
                    vec![],
                ),
                Some(Info::ComponentStore) => (
                    lang.pick("组件存储", "Component store").into(),
                    lang.pick("Windows 组件的存储（WinSxS）。其中许多文件与 Windows 文件夹其他位置的文件共用同一份数据，这里每处都计入一次，所以显示的大小大于它实际占用的空间。可以在“存储”设置的清理建议中清理。", "Where Windows stores its components (WinSxS). Many of these files share data with files elsewhere in the Windows folder and are counted at each place, so it appears larger than the space it really uses. You can clean it up in Storage's cleanup recommendations.").into(),
                    None,
                    vec![(lang.pick("打开存储设置", "Open Storage settings").into(), PlateAct::Open(crate::disk::act::Page::Storage))],
                    vec![],
                ),
                Some(Info::Unlisted) => (
                    lang.pick("其他系统数据", "Other system data").into(),
                    lang.pick("文件系统自身的数据（如主文件表和日志），以及无法读取的项目所占的空间，不对应任何单独的文件。", "The file system's own data (such as the master file table and log) and items that can't be read. Not a single file.").into(),
                    None,
                    vec![],
                    vec![],
                ),
                Some(Info::Bin) => (
                    lang.pick("回收站", "Recycle Bin").into(),
                    match lang {
                        Lang::Zh => format!("此盘的回收站中有 {} 个文件，共 {}。清空后才会释放这些空间。", count_text(*files), size_text(*bytes, lang)),
                        Lang::En => format!("This drive's Recycle Bin holds {} files, {}. Empty it to free the space.", count_text(*files), size_text(*bytes, lang)),
                    },
                    None,
                    vec![],
                    vec![(lang.pick("查看内容", "Show contents").into(), PlateAct::OpenBin, false), (lang.pick("清空回收站", "Empty Recycle Bin").into(), PlateAct::AskEmpty, true)],
                ),
                None => (name.clone(), lang.pick("系统使用的文件，不可删除。", "A system file, can't be deleted.").into(), None, vec![], vec![]),
            },
            PlateOf::Hibernation { .. } => (
                lang.pick("关闭休眠", "Turn hibernation off").into(),
                lang.pick("在以管理员身份打开的终端中运行下面的命令，即可关闭休眠并删除休眠文件。快速启动也会随之关闭。", "Run the command below in a terminal opened as administrator to turn off hibernation and delete its file. Fast startup turns off too.").into(),
                Some("powercfg /hibernate off"),
                vec![],
                vec![(lang.pick("打开电源选项", "Open Power Options").into(), PlateAct::Open(crate::disk::act::Page::PowerButtons), false), (lang.pick("复制命令", "Copy command").into(), PlateAct::CopyCommand, true)],
            ),
            PlateOf::Empty => {
                let (bytes, files) = self.shown.as_ref().map_or((0, 0), |shown| shown.bin);
                (
                    lang.pick("清空回收站", "Empty Recycle Bin").into(),
                    match lang {
                        Lang::Zh => format!("将永久删除此盘回收站中的 {} 个文件，共 {}。此操作无法撤销。", count_text(files), size_text(bytes, lang)),
                        Lang::En => format!("The {} files in this drive's Recycle Bin, {}, will be permanently deleted. This can't be undone.", count_text(files), size_text(bytes, lang)),
                    },
                    None,
                    vec![],
                    vec![(lang.pick("取消", "Cancel").into(), PlateAct::Close, false), (lang.pick("清空", "Empty").into(), PlateAct::Empty, true)],
                )
            }
            PlateOf::Shut { name, file } => (
                name.clone(),
                if *file { lang.pick("其他电脑无法取回此文件。", "Other PCs can't fetch this file.") } else { lang.pick("其他电脑无法查看此文件夹中的内容。", "Other PCs can't view what's in this folder.") }.into(),
                None,
                vec![],
                vec![],
            ),
        };
        // (A paired PC's system item: told of, nothing done of it here.)
        let (links, buttons) = if self.viewing() { (Vec::new(), Vec::new()) } else { (links, buttons) };
        let words_h = frame.gfx.wrapped_height(&words, body_font, inner);
        let mut tall = 16.0 + 24.0 + 8.0 + words_h;
        if command.is_some() {
            tall += 12.0 + 32.0;
        }
        tall += links.len() as f32 * 28.0 + if links.is_empty() { 0.0 } else { 8.0 };
        if !buttons.is_empty() {
            tall += 16.0 + BUTTON_H;
        }
        tall += 16.0;
        let (px, py) = plate.at;
        let mut r = Rect { x: px, y: if plate.above { py - tall } else { py }, w: PLATE_W, h: tall };
        r.x = r.x.clamp(8.0, g.width - 8.0 - r.w);
        r.y = r.y.clamp(8.0, (g.height - 8.0 - r.h).max(8.0));
        flyout(frame, p, r);
        if live {
            self.spot(r, Target::Over);
        }
        let mut y = r.y + 16.0;
        frame.text(&title, body(16.0, 600.0), p.text, r.x + 16.0, y, inner - 28.0, Align::Start);
        let close = Rect { x: r.x + r.w - 12.0 - 24.0, y: r.y + 12.0, w: 24.0, h: 24.0 };
        let close_target = Target::PlateAct(PlateAct::Close);
        if *hot == Some(close_target.clone()) {
            fill(frame, p.hover, close.x, close.y, close.w, close.h, 4.0);
        }
        frame.icon(Icon::Close, Point { x: close.x + 12.0, y: close.y + 12.0 }, 14.0, p.text2);
        if live {
            self.spot(close, close_target);
        }
        y += 24.0 + 8.0;
        frame.text_wrapped(&words, body_font, p.text2, r.x + 16.0, y, inner);
        y += words_h;
        if let Some(command) = command {
            y += 12.0;
            fill(frame, p.control, r.x + 16.0, y, inner, 32.0, 4.0);
            let mono = Font::new(Family::Mono, 13.0, 400.0);
            frame.text(command, mono, p.text, r.x + 28.0, frame.line_in(mono, y, 32.0), inner - 24.0, Align::Start);
            y += 32.0;
        }
        if !links.is_empty() {
            y += 8.0;
        }
        for (label, act) in links {
            let target = Target::PlateAct(act);
            let w = frame.measure(&label, body_font) + 20.0;
            let lr = Rect { x: r.x + 16.0, y, w, h: 28.0 };
            let ink = if *hot == Some(target.clone()) { p.accent.alpha(0.8) } else { p.accent };
            frame.text(&label, body_font, ink, lr.x, frame.line_in(body_font, lr.y, lr.h), w, Align::Start);
            // (A page of Windows' opens; hibernation's turning off is told of in a card of its own.)
            let icon = if act == PlateAct::Hibernation { Icon::ChevronRight } else { Icon::ExternalLink };
            frame.icon(icon, Point { x: lr.x + w - 8.0, y: lr.y + 14.0 }, 12.0, ink);
            if live {
                self.spot(lr, target);
            }
            y += 28.0;
        }
        if !buttons.is_empty() {
            y += 16.0;
            let mut x = r.x + r.w - 16.0;
            for (label, act, primary) in buttons.into_iter().rev() {
                let w = frame.measure(&label, body_font) + 24.0;
                x -= w;
                let br = Rect { x, y, w, h: BUTTON_H };
                let target = Target::PlateAct(act);
                let lit = self.fade(&target, Look::Hot, *hot == Some(target.clone()), HOVER);
                button(frame, p, br, 6.0, if primary { 1.0 } else { 0.0 }, 1.08, lit);
                centred(frame, &label, body_font, if primary { p.on_accent } else { p.text }, br.x, frame.line_in(body_font, br.y, br.h), br.w);
                if live {
                    self.spot(br, target);
                }
                x -= 8.0;
            }
        }
    }

    /// A menu over the window (its items pressable where `live`: not as it goes).
    fn paint_menu(&mut self, frame: &Frame, p: &Palette, g: Geo, menu: &Menu, live: bool, hot: &Option<Target>) {
        let lang = self.lang;
        let none = None;
        let hot = if live { hot } else { &none };
        let font = menu_font();
        let items: Vec<MenuItem> = match &menu.of {
            MenuOf::Sizes => [0u64, 100 << 20, 1 << 30, 10 << 30]
                .into_iter()
                .map(|least| {
                    let label = least_text(least, lang);
                    (None, label, None, Target::MenuSize(least), self.filter.least == least)
                })
                .collect(),
            MenuOf::Crumbs(crumbs) => crumbs.iter().map(|(name, step)| (Some(if step.within > 0 { Icon::LayoutGrid } else { Icon::Folder }), name.clone(), None, Target::MenuCrumb(step.clone()), false)).collect(),
            MenuOf::Drives(hidden) => hidden
                .iter()
                .filter_map(|&at| self.drives.get(at).map(|drive| (Some(Icon::Disk), format!("{} ({}:)", drive.label, drive.letter()), drive.low().then(|| lang.pick("空间不足", "Low on space").to_string()), Target::MenuDrive(at), false)))
                .collect(),
            MenuOf::Gathered(hidden) => hidden
                .iter()
                .filter_map(|&at| self.gathered.get(at).map(|item| (Some(if item.folder { Icon::Folder } else { kind_icon(item.kind) }), item.name.clone(), Some(size_text(item.bytes, lang)), Target::MenuUngather(at), false)))
                .collect(),
            MenuOf::Pcs(pcs) => {
                let named = viewable();
                pcs.iter()
                    .map(|pc| {
                        let name = match pc {
                            None => lang.pick("本机", "This PC").to_string(),
                            Some(pc) => named.iter().find(|(of, _)| of == pc).map_or_else(|| pc.clone(), |(_, name)| name.clone()),
                        };
                        // (One not reached at its last hello said so, as search's scope says it.)
                        let reached = pc.as_deref().is_none_or(|pc| crate::pcs::machine(pc, |machine| crate::pcs::reached(Some(machine))).unwrap_or(true));
                        let detail = (!reached).then(|| lang.pick("未连接", "Not connected").to_string());
                        (Some(Icon::Monitor), name, detail, Target::MenuPc(pc.clone()), *pc == self.pc)
                    })
                    .collect()
            }
            MenuOf::Item(item) => {
                let mut items = Vec::new();
                if item.file && item.own {
                    items.push((Some(Icon::Lock), lang.pick("查看占用", "What's using this file").to_string(), None, Target::MenuInUse, false));
                } else if item.file && !item.shut {
                    items.push((Some(Icon::Download), lang.pick("取回到中转站", "Fetch to Station").to_string(), None, Target::MenuFetch, false));
                }
                items.push((Some(Icon::Clipboard), lang.pick("复制路径", "Copy path").to_string(), None, Target::MenuCopyPath, false));
                items
            }
        };
        let gathered = matches!(menu.of, MenuOf::Gathered(_));
        let laid = menu_laid(frame, &items, gathered, menu.under.w);
        let w = laid.w;
        // (No taller than the window, nor than the room on its side of what it opens from, but a few rows: more than
        // that are scrolled to.)
        let all = items.len() as f32 * 32.0;
        let room = if menu.above { menu.under.y - 4.0 - 8.0 } else { g.height - 8.0 - (menu.under.y + menu.under.h + 4.0) };
        let tall = (all + 8.0).min(room.max(5.0 * 32.0 + 8.0)).min(g.height - 16.0);
        let most = (all - (tall - 8.0)).max(0.0);
        self.menu_scroll = self.menu_scroll.min(most);
        let scroll = self.menu_scroll;
        let mut r = Rect { x: menu.under.x, y: if menu.above { menu.under.y - 4.0 - tall } else { menu.under.y + menu.under.h + 4.0 }, w, h: tall };
        r.x = r.x.clamp(8.0, g.width - 8.0 - r.w);
        r.y = r.y.clamp(8.0, (g.height - 8.0 - r.h).max(8.0));
        flyout(frame, p, r);
        if live {
            self.spot(r, Target::Over);
            self.menu_at = r;
        }
        let inside = Rect { x: r.x, y: r.y + 4.0, w: r.w, h: r.h - 8.0 };
        if most > 0.0 {
            let h = (inside.h * inside.h / all).max(24.0);
            let y = inside.y + (inside.h - h) * scroll / most;
            fill(frame, p.rule.mix(p.text3, 0.5), r.x + r.w - 5.0, y, 2.0, h, 1.0);
        }
        let _clip = frame.clipped(inside.x, inside.y, inside.w, inside.h);
        for (n, ((icon, label, size, target, on), (label_x, label_w))) in items.into_iter().zip(laid.labels).enumerate() {
            let ir = Rect { x: r.x + 4.0, y: inside.y + n as f32 * 32.0 - scroll, w: r.w - 8.0, h: 32.0 };
            if ir.y + ir.h <= inside.y || ir.y >= inside.y + inside.h {
                continue;
            }
            if *hot == Some(target.clone()) {
                fill(frame, p.hover, ir.x, ir.y, ir.w, ir.h, 4.0);
            }
            if on {
                fill(frame, p.accent, ir.x, ir.y + 9.0, 3.0, 14.0, 1.5);
            }
            // (The one chosen marked by the accent's bar alone, as a drop-down list marks it.)
            if let Some(icon) = icon {
                frame.icon(icon, Point { x: ir.x + 18.0, y: ir.y + 16.0 }, 14.0, p.text2);
            }
            if let Some(size) = &size {
                let size_w = frame.measure(size, menu_size_font()) + 2.0;
                let right = r.x + r.w - menu_trail(gathered);
                frame.text(size, menu_size_font(), p.text3, right - size_w, frame.line_in(menu_size_font(), ir.y, ir.h), size_w, Align::End);
            }
            frame.text(&label, font, p.text, r.x + label_x, frame.line_in(font, ir.y, ir.h), label_w, Align::Start);
            if gathered {
                frame.icon(Icon::Close, Point { x: ir.x + ir.w - 16.0, y: ir.y + 16.0 }, 12.0, p.text2);
            }
            if live {
                // (Its spot as much of it as is seen.)
                let top = ir.y.max(inside.y);
                let bottom = (ir.y + ir.h).min(inside.y + inside.h);
                self.spot(Rect { y: top, h: bottom - top, ..ir }, target);
            }
        }
    }
}

/// A menu item's words: its icon (none: none), its label, what it says at the right (a size, a state), what it is, and
/// whether it is the one chosen.
type MenuItem = (Option<Icon>, String, Option<String>, Target, bool);

/// A menu's labels' font, and what it says at the right's.
pub(super) fn menu_font() -> Font {
    body(13.0, 400.0)
}

pub(super) fn menu_size_font() -> Font {
    body(12.0, 400.0)
}

/// How far in from a menu's left its items' labels start: past the icon where there is one.
fn menu_lead(icon: bool) -> f32 {
    4.0 + if icon { 36.0 } else { 12.0 }
}

/// How far in from a menu's right its items' words end: before the cross that takes a gathered thing back.
fn menu_trail(gathered: bool) -> f32 {
    4.0 + if gathered { 30.0 } else { 12.0 }
}

/// A menu laid: its width, and for each item where its label starts (from the menu's left) and how wide it may be.
struct MenuLaid {
    w: f32,
    labels: Vec<(f32, f32)>,
}

/// `items` laid in a menu (`gathered`: the gathered things', each with its cross) at least `least` wide: as wide as
/// the widest item needs (a label at most 260 DIPs, what it says at the right beside it), each label given what is
/// left of the menu's width.
fn menu_laid(frame: &Frame, items: &[MenuItem], gathered: bool, least: f32) -> MenuLaid {
    let font = menu_font();
    let at_right = |size: &Option<String>| size.as_ref().map_or(0.0, |size| frame.measure(size, menu_size_font()) + 2.0 + 10.0);
    let widest = items.iter().map(|(icon, label, size, _, _)| menu_lead(icon.is_some()) + (frame.measure(label, font) + 2.0).min(260.0) + at_right(size) + menu_trail(gathered)).fold(0.0, f32::max);
    let w = widest.max(least).max(160.0);
    let labels = items.iter().map(|(icon, _, size, _, _)| (menu_lead(icon.is_some()), w - menu_lead(icon.is_some()) - at_right(size) - menu_trail(gathered))).collect();
    MenuLaid { w, labels }
}

/// Why the paired PC called `name` did not answer, as a PC's page in the panel says it (and that what it told could
/// not be read).
fn unread_said(why: crate::pcs::disk::Unread, name: &str, lang: Lang) -> String {
    use crate::pcs::disk::Unread;
    match (why, lang) {
        (Unread::NotReached | Unread::Late, Lang::Zh) => format!("无法连接 {name}"),
        (Unread::NotReached | Unread::Late, Lang::En) => format!("Can't reach {name}"),
        (Unread::Refused, Lang::Zh) => format!("{name} 不允许本机查看"),
        (Unread::Refused, Lang::En) => format!("{name} doesn't allow this PC to view it"),
        (Unread::NotRunning, Lang::Zh) => format!("{name} 上的 Glance 未运行"),
        (Unread::NotRunning, Lang::En) => format!("Glance isn't running on {name}"),
        (Unread::Elevated, Lang::Zh) => format!("{name} 上的 Glance 以管理员身份运行"),
        (Unread::Elevated, Lang::En) => format!("Glance is running as administrator on {name}"),
        (Unread::IndexOff, Lang::Zh) => format!("{name} 的文件索引已关闭"),
        (Unread::IndexOff, Lang::En) => format!("File index is off on {name}"),
        (Unread::TooLarge | Unread::Unreadable, Lang::Zh) => format!("无法读取 {name} 的磁盘"),
        (Unread::TooLarge | Unread::Unreadable, Lang::En) => format!("Can't read the drives of {name}"),
        (Unread::Old, Lang::Zh) => format!("{name} 的 Glance 版本较旧"),
        (Unread::Old, Lang::En) => format!("Glance on {name} is out of date"),
    }
}

/// `fill`, its box on whole pixels, its radius no more than half its sides.
pub(crate) fn fill(frame: &Frame, color: Color, x: f32, y: f32, w: f32, h: f32, radius: f32) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if radius <= 0.0 {
        Canvas::fill(frame, color, x, y, w, h);
    } else {
        Canvas::fill_rounded(frame, color, x, y, w, h, radius.min(w / 2.0).min(h / 2.0));
    }
}

/// The least size the files shown may be, as the size filter says it ("大于 1 GB"): its figure whole.
fn least_text(least: u64, lang: Lang) -> String {
    if least == 0 {
        return lang.pick("不限大小", "Any size").into();
    }
    let (value, unit) = if least >= 1 << 30 { (least >> 30, "GB") } else { (least >> 20, "MB") };
    format!("{} {value}\u{a0}{unit}", lang.pick("大于", "Over"))
}

/// `text` centred in the `w` from `x`.
fn centred(frame: &Frame, text: &str, font: Font, color: Color, x: f32, y: f32, w: f32) {
    let width = frame.measure(text, font).min(w);
    frame.text(text, font, color, x + (w - width) / 2.0, y, width + 2.0, Align::Start);
}

/// A one-DIP line inside the box.
fn stroke_inside(frame: &Frame, r: Rect, radius: f32, color: Color) {
    Canvas::stroke_rounded(frame, crate::ui::canvas::Fill::Solid(color), r.x, r.y, r.w, r.h, radius, 1.0);
}

/// A card (Windows 11's): filled, a hairline round it.
fn card(frame: &Frame, p: &Palette, r: Rect) {
    fill(frame, p.card, r.x, r.y, r.w, r.h, CARD_RADIUS);
    stroke_inside(frame, r, CARD_RADIUS, p.card_stroke);
}

/// A flyout (a tag, a card, a menu): its shadow, its fill, its hairline.
pub(crate) fn flyout(frame: &Frame, p: &Palette, r: Rect) {
    frame.shadow(Color::hex(0, if p.dark { 0.26 } else { 0.14 }), r.x, r.y, r.w, r.h, 8.0, 8.0, 4.0);
    fill(frame, p.fly, r.x, r.y, r.w, r.h, 8.0);
    stroke_inside(frame, r, 8.0, p.fly_stroke);
}

/// Windows 11's button, its corners rounded by `radius`: standard, or as much the accent's as `pressed` says (0 to 1),
/// as much under the pointer as `hover` says (the accent's then lifted `lift` times as bright).
pub(crate) fn button(frame: &Frame, p: &Palette, r: Rect, radius: f32, pressed: f32, lift: f32, hover: f32) {
    let accent = bright(p.accent, 1.0 + (lift - 1.0) * hover);
    fill(frame, p.button.mix(accent, pressed), r.x, r.y, r.w, r.h, radius);
    // (Under the pointer, a layer over it: a colour of its own would come out as the card under it does.)
    if pressed < 1.0 && hover > 0.0 {
        fill(frame, p.button_hover.alpha(hover * (1.0 - pressed)), r.x, r.y, r.w, r.h, radius);
    }
    if pressed < 1.0 {
        stroke_inside(frame, r, radius, p.button_stroke.alpha(1.0 - pressed));
        within(frame, r, radius, 1.0 - pressed, || fill(frame, p.button_edge, r.x, r.y + r.h - 1.0, r.w, 1.0, 0.0));
    }
}

/// A row's tool: a standard button, the accent's under the pointer.
fn row_button(frame: &Frame, p: &Palette, r: Rect, icon: Icon, hot: bool) {
    button(frame, p, r, 4.0, if hot { 1.0 } else { 0.0 }, 1.0, 0.0);
    frame.icon(icon, Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 }, 14.0, if hot { p.on_accent } else { p.text });
}

/// How wide a block's button freeing it to the cloud is: its icon and words.
fn release_width(frame: &Frame, lang: Lang) -> f32 {
    6.0 + 14.0 + 6.0 + frame.measure(lang.pick("释放空间", "Free up space"), body(12.0, 400.0)) + 8.0
}

/// `c` `k` times as bright, as CSS's brightness() makes it.
fn bright(c: Color, k: f32) -> Color {
    Color { r: (c.r * k).min(1.0), g: (c.g * k).min(1.0), b: (c.b * k).min(1.0), a: c.a }
}

/// What is drawn while it is held seen through as much as its opacity says (see `faint`).
struct Layer<'f>(&'f Frame<'f>);

impl Drop for Layer<'_> {
    fn drop(&mut self) {
        unsafe { self.0.dc.PopLayer() };
    }
}

/// What is drawn till what this gives is dropped seen through as much as `opacity` says (1: as it is).
fn faint<'f>(frame: &'f Frame<'f>, opacity: f32) -> Option<Layer<'f>> {
    if opacity >= 1.0 {
        return None;
    }
    let everything = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX };
    let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: everything, opacity: opacity.max(0.0), ..Default::default() };
    unsafe { frame.dc.PushLayer(&layer, None) };
    Some(Layer(frame))
}

/// What is drawn till what this gives is dropped put `dx`, `dy` further, and (with `scaled`) that many times as large
/// about its point.
fn shifted<'f, 'a>(frame: &'f Frame<'a>, dx: f32, dy: f32, scaled: Option<(f32, f32, f32)>) -> crate::ui::gfx::Moved<'f, 'a> {
    let mut about = Matrix3x2::translation(dx, dy);
    if let Some((x, y, scale)) = scaled {
        about = Matrix3x2::translation(-x, -y) * Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: 0.0, M32: 0.0 } * Matrix3x2::translation(x + dx, y + dy);
    }
    frame.moved(about)
}

/// An outline `width` DIPs wide round `e` (inside it), a block's corners or a piece's (all but square), a ring of
/// `inner` inside it; round a block too small for one, a circle about its middle.
fn outline(frame: &Frame, e: Rect, piece: bool, color: Color, width: f32, inner: Option<Color>) {
    let radius = crate::disk::map::RADIUS;
    if e.w < 8.0 || e.h < 8.0 {
        frame.arc(Point { x: e.x + e.w / 2.0, y: e.y + e.h / 2.0 }, 7.0, 0.0, TAU, color, width);
        return;
    }
    Canvas::stroke_rounded(frame, Fill::Solid(color), e.x, e.y, e.w, e.h, if piece { 1.0 } else { radius }, width);
    if let Some(inner) = inner {
        if e.w > 2.0 * width + 4.0 && e.h > 2.0 * width + 4.0 {
            Canvas::stroke_rounded(frame, Fill::Solid(inner), e.x + width, e.y + width, e.w - 2.0 * width, e.h - 2.0 * width, if piece { 0.0 } else { radius - width }, 1.0);
        }
    }
}

/// The dim of what is known as `key` eased toward `to` by `k` (where it had none, at it at once); whether it moves
/// still told in `moving`.
fn eased(dims: &mut HashMap<Key, f32>, key: Key, to: f32, k: f32, moving: &mut bool) -> f32 {
    let dim = dims.entry(key).or_insert(to);
    if (to - *dim).abs() > 0.004 {
        *dim += (to - *dim) * k;
        *moving = true;
    } else {
        *dim = to;
    }
    *dim
}

/// What is dragged, by the pointer (above it, to its right): its icon, its name and size, or the reason it may not
/// go; seen as much as `opacity` says, `scale` times as large.
fn paint_ghost(frame: &Frame, p: &Palette, ghost: &Ghost, opacity: f32, scale: f32) {
    let font = body(13.0, 400.0);
    let size_font = body(12.0, 400.0);
    let (words, size) = match &ghost.why_not {
        Some(why) => (why.as_str(), None),
        None => (ghost.name.as_str(), Some(ghost.size.as_str())),
    };
    let words_w = frame.measure(words, font).min(360.0);
    let size_w = size.map_or(0.0, |size| 8.0 + frame.measure(size, size_font));
    let r = Rect { x: ghost.at.0 + 14.0, y: ghost.at.1 - 40.0, w: 10.0 + 14.0 + 8.0 + words_w + size_w + 12.0, h: 32.0 };
    let _faint = faint(frame, opacity);
    let _moved = shifted(frame, 0.0, 0.0, Some((r.x + r.w / 2.0, r.y + r.h / 2.0, scale)));
    frame.shadow(Color::hex(0, 0.2), r.x, r.y, r.w, r.h, 6.0, 8.0, 8.0);
    fill(frame, p.fly, r.x, r.y, r.w, r.h, 6.0);
    Canvas::stroke_rounded(frame, Fill::Solid(p.fly_stroke), r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 7.0, 1.0);
    frame.icon(ghost.icon, Point { x: r.x + 10.0 + 7.0, y: r.y + r.h / 2.0 }, 14.0, p.text2);
    let ink = if ghost.why_not.is_some() { p.text2 } else { p.text };
    frame.text(words, font, ink, r.x + 32.0, frame.line_in(font, r.y, r.h), words_w + 2.0, Align::Start);
    if let Some(size) = size {
        frame.text(size, size_font, p.text2, r.x + 32.0 + words_w + 8.0, frame.line_in(size_font, r.y, r.h), size_w, Align::Start);
    }
}

/// Stripes across `r`, at 45°, every 6 DIPs (cut to what they are drawn within): on the same lines wherever they are
/// drawn, so stripes over pieces side by side run on from one into the next.
fn stripes(frame: &Frame, r: Rect, color: Color) {
    const EVERY: f32 = 6.0;
    // (Each line where x + y is a whole number of strides, from the corner at the top left to the one at the foot.)
    let mut k = ((r.x + r.y) / EVERY).floor() * EVERY;
    while k <= r.x + r.w + r.y + r.h {
        frame.stroke(&[Point { x: k - (r.y + r.h), y: r.y + r.h }, Point { x: k - r.y, y: r.y }], color, 1.5);
        k += EVERY;
    }
}

/// Whether `path` is `top` or in it (as written: both read from the same index, alike in case), by its text: as
/// quick as a comparison, for every piece of the map, each frame.
pub(super) fn under(path: &Path, top: &Path) -> bool {
    let (path, top) = (path.as_os_str().as_encoded_bytes(), top.as_os_str().as_encoded_bytes());
    path.starts_with(top) && (path.len() == top.len() || top.ends_with(b"\\") || path[top.len()] == b'\\')
}

/// `draw` drawn only within `r`, its corners rounded by `radius`, `opacity` of it.
pub(super) fn within(frame: &Frame, r: Rect, radius: f32, opacity: f32, draw: impl FnOnce()) {
    if r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    let (x, y, w, h) = frame.on_pixels(r.x, r.y, r.w, r.h);
    let radius = radius.min(w / 2.0).min(h / 2.0);
    let Ok(mask) = (unsafe { frame.gfx.factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: radius, radiusY: radius }) }) else { return };
    let layer = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect(x, y, w, h),
        geometricMask: std::mem::ManuallyDrop::new(windows::core::Interface::cast(&mask).ok()),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: opacity.clamp(0.0, 1.0),
        ..Default::default()
    };
    unsafe { frame.dc.PushLayer(&layer, None) };
    draw();
    unsafe { frame.dc.PopLayer() };
    drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
}
