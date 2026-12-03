//! The panel's content: each module as a lane of blocks, laid out in
//! columns, and drawn for a sample and the history before it.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::canvas::{Align, Canvas, Color, Fill, Font, Point};
use super::icons::Icon;
use super::prefs::{DevicesForm, Prefs, ProcessSort};
use super::seen::Seen;
use super::text::{self, Lang};
use super::theme::{Ink, Skin, Theme};
use crate::settings::ShelfView;
use crate::reading::{DeviceKind, DeviceSample, DeviceVia, GpuLimit, ProcessSample, Sample, StaticInfo};

pub mod ai;
pub mod calendar;
pub mod folders;
pub mod naming;
pub mod todo;
pub use todo::TodoHit;

/// A column's width (DIPs), whatever the skin.
pub const COLUMN_WIDTH: f32 = 356.0;
/// The label column of a lane, and the gap after it.
pub(crate) const LABEL: f32 = 96.0;
pub(crate) const LABEL_GAP: f32 = 12.0;
const HEAD: f32 = 17.0;
const HEAD_GAP: f32 = 8.0;
/// How far below its top a lane's head reaches (its title row, and the room under it), past its padding: what a lane is
/// taken by, to be torn off alone.
pub const HEAD_BAND: f32 = HEAD + HEAD_GAP;
const PLOT: f32 = 40.0;
const RATE_PLOT: f32 = 36.0;
/// Rate charts start this much further right, past the rates beside them.
const RATE_INDENT: f32 = 26.0;
const LINE: f32 = 16.0;
/// The sound and what plays: the room over each, and how tall what is pressed there is.
pub(crate) const MEDIA_GAP: f32 = 8.0;
pub(crate) const MEDIA_ROW: f32 = 24.0;
/// The sound's output named before its track (see `Block::Sound`): how far its plate reaches before the name, and how
/// large its arrow is.
const OUTPUT_PAD: f32 = 8.0;
const OUTPUT_ARROW: f32 = 13.0;

/// How far the lyrics have glid to the line sung now (0 just come to it, 1 there), and what they glide from: the line
/// sung before.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Glide {
    pub done: f32,
    pub was: String,
}

impl Hash for Glide {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.done.to_bits(), &self.was).hash(state);
    }
}

thread_local! {
    /// Whether a line sung was drawn on this thread still gliding into its place (see `gliding_drawn`).
    static GLIDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The notes stuck on the desktop written in where they are now, by their names (see `written_in_place`).
    static IN_PLACE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Where each thing on a station drawn on this thread lately has its face, by what it is pressed as (see `faces`).
    static FACES: std::cell::RefCell<Vec<(Hit, Rect)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Where each thing on a station drawn on this thread since this was last asked has its face (its picture's plate,
/// in the same room as the boxes it is pressed by), by what it is pressed as: the latest of each. (What comes to the
/// station from a device nearby is carried onto its face: see `ui::peek`.)
pub fn faces() -> Vec<(Hit, Rect)> {
    FACES.with(|faces| std::mem::take(&mut *faces.borrow_mut()))
}

/// The face of `hit` drawn at `face`.
fn face_drawn(hit: Hit, face: Rect) {
    FACES.with(|faces| {
        let mut faces = faces.borrow_mut();
        faces.retain(|(drawn, _)| *drawn != hit);
        faces.push((hit, face));
    });
}

/// The note `name` stuck on the desktop written in where it is (`written`), or no longer: while it is, its card is
/// drawn by what writes it (see `ui::note::Writing::paint`), not here, its words where they are written.
pub fn written_in_place(name: &str, written: bool) {
    IN_PLACE.with_borrow_mut(|names| {
        names.retain(|kept| kept != name);
        if written {
            names.push(name.to_string());
        }
    });
}

/// Whether what was drawn on this thread since this was last asked held a line sung still gliding into its place
/// (to be drawn again at the next frame): asked before a window draws (it forgets), and after. Only a window that
/// shows the line is drawn as often as it glides.
pub fn gliding_drawn() -> bool {
    GLIDING.with(|gliding| gliding.replace(false))
}

/// The glide to the line sung now, as far as it has gone (eased: quick, then settling).
fn glide_of(heard: Option<&crate::playing::Now>) -> Glide {
    use crate::playing::Sung;
    let Some(Sung::Lines { lines, now: Some(now), since }) = heard.and_then(|heard| heard.sung.as_ref()) else {
        return Glide { done: 1.0, ..Default::default() };
    };
    let t = (since.elapsed().as_secs_f32() / crate::playing::GLIDE.as_secs_f32()).min(1.0);
    let text = |at: Option<usize>| at.and_then(|at| lines.get(at)).map_or(String::new(), |line| line.text.clone());
    Glide { done: 1.0 - (1.0 - t).powi(3), was: text(now.checked_sub(1)) }
}

/// What is said of what plays (`heard`): its title (else its player's name, else that nothing plays), and under it
/// whether it plays, by whom and in which player.
/// The music, while what plays is it (a video playing meanwhile is not).
fn playing_music() -> Option<crate::playing::Now> {
    crate::playing::music().filter(|music| crate::playing::now().is_some_and(|now| now.title == music.title && now.app == music.app))
}

/// What of what plays the time's lane would show now: the sound's level, what plays, its track, its line sung (see
/// `Seen::note_playing`).
pub fn playing_rows() -> (bool, bool, bool, bool) {
    let Some(heard) = crate::playing::now() else { return (false, false, false, false) };
    let music = playing_music();
    (heard.volume.is_some(), true, heard.timeline.is_some(), music.is_some() && sung_now(music.as_ref(), Lang::En, false).is_some())
}

fn said_of(heard: &crate::playing::Now, lang: Lang) -> (String, String) {
    let nothing = heard.title.is_empty() && heard.app.is_empty();
    let title = match (heard.title.is_empty(), nothing) {
        (_, true) => lang.pick("没有正在播放的内容", "Nothing is playing").to_string(),
        (true, false) => heard.app.clone(),
        (false, _) => heard.title.clone(),
    };
    let state = if heard.playing { lang.pick("正在播放", "Playing") } else { lang.pick("已暂停", "Paused") };
    let about = if nothing { String::new() } else { [state, heard.artist.as_str(), if heard.title.is_empty() { "" } else { heard.app.as_str() }].into_iter().filter(|one| !one.is_empty()).collect::<Vec<_>>().join(" · ") };
    (title, about)
}

/// What the lyrics show for what plays now (`heard`): the line sung now and under it its translation (with
/// `translated`) or the next; else why there are none, and whether that is it (`said`); nothing where none were found.
fn sung_now(heard: Option<&crate::playing::Now>, lang: Lang, translated: bool) -> Option<(String, String, bool)> {
    use crate::playing::Sung;
    let said = |line: &str, under: &str| Some((line.to_string(), under.to_string(), true));
    let Some(sung) = heard.and_then(|heard| heard.sung.as_ref()) else {
        return said(lang.pick("没有正在播放的歌曲", "Nothing is playing"), "");
    };
    match sung {
        Sung::Untimed { netease: true } => said(lang.pick("网易云音乐没有提供播放进度", "NetEase Cloud Music doesn't report its position"), lang.pick("可在设置的“音乐”页安装网易云音乐歌词插件", "Install the NetEase Cloud Music lyrics plugin on the Music page of Settings")),
        Sung::Untimed { netease: false } => said(lang.pick("这个播放器没有提供播放进度", "This player doesn't report its position"), lang.pick("无法跟着播放显示歌词", "so lyrics can't follow along")),
        Sung::Asking => said(lang.pick("正在查找歌词…", "Finding lyrics…"), ""),
        Sung::Unknown => None,
        Sung::Instrumental => said(lang.pick("纯音乐", "Instrumental"), ""),
        Sung::Lines { lines, now, .. } => {
            let line = now.map_or(String::new(), |now| sung_line(&lines[now].text));
            let translation = now.and_then(|now| lines[now].translation.clone()).filter(|_| translated);
            let next = lines.get(now.map_or(0, |now| now + 1)).map(|line| line.text.clone()).unwrap_or_default();
            Some((line, translation.unwrap_or(next), false))
        }
    }
}

/// A line as it is shown: one with nothing sung (the music between lines), three dots.
fn sung_line(text: &str) -> String {
    if text.is_empty() { "· · ·".to_string() } else { text.to_string() }
}

const FACT_GAP: f32 = 3.0;
pub const TABLE_ROW: f32 = 22.0;
/// The most processes a lane past `Detail::Full` lists.
const COMPACT_PROCESSES: usize = 3;
/// The settings button in the bar.
const BUTTON: f32 = 32.0;
/// Between two of the bar's buttons, so that two lit side by side stay two.
const BUTTON_GAP: f32 = 4.0;
/// Rates below this full scale are drawn against it, so idle chatter stays low.
const MIN_RATE_SCALE: f64 = 10.0 * 1024.0;
/// The frame time chart's least full scale, in milliseconds.
const MIN_FRAME_SCALE: f64 = 10.0;

/// The name `label` of a row that opens something (drawn at `left`, `top`),
/// the pointer on it, marked as its skin marks what opens: chart paper
/// underlines it in ink, as a link on paper is; Windows 11 sets it in the
/// accent (by the caller), as its links are; glass, already lit along its
/// rims, leaves it bright and no more. And after it, a folder: what a press opens. The folder is
/// centred on the name's ink, not its line (a name of capitals and a colon
/// has no descender, and sits high in its line).
fn opens_marked(frame: &dyn Canvas, theme: &Theme, label: &str, left: f32, top: f32) {
    pressed_marked(frame, theme, label, left, top, Icon::Folder);
}

/// As `opens_marked`, `icon` after the label telling what a press does.
fn pressed_marked(frame: &dyn Canvas, theme: &Theme, label: &str, left: f32, top: f32, icon: Icon) {
    let font = theme.small;
    let (ink_top, ink_bottom) = frame.ink(label, font);
    let wide = frame.measure(label, font);
    match theme.skin {
        Skin::Paper => frame.fill(theme.text, left, top + ink_bottom + 1.5, wide, 1.0),
        Skin::Glass | Skin::Fluent => {}
    }
    let middle = top + (ink_top + ink_bottom) / 2.0;
    let ink = if theme.skin == Skin::Fluent { super::theme::accent(theme.dark) } else { theme.text2 };
    frame.icon(icon, Point { x: left + wide + 5.0 + 6.0, y: middle }, 12.0, ink);
}

/// One of the addresses the network module tells, as a press on its row copies it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Address {
    V4,
    V6,
    Gateway,
}

/// How long a row says its address was copied, a press on it having copied it.
pub const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1500);

/// The address copied last, and when (see `Address::copied`).
static COPIED: std::sync::Mutex<Option<(Address, std::time::Instant)>> = std::sync::Mutex::new(None);

/// How long a row's name gives way to its saying it was copied, and gives it back.
pub const COPIED_FADE: std::time::Duration = std::time::Duration::from_millis(240);
/// How often a row is drawn while it does.
const COPIED_FRAME: std::time::Duration = std::time::Duration::from_millis(16);
/// How far (DIPs) a row's name and the word saying it was copied rise as one gives way to the other.
const COPIED_RISE: f32 = 5.0;

/// When a row saying an address was copied is next drawn again, by every panel and widget telling it (none while none
/// says so): each frame while its name gives way or comes back, else as it begins to come back.
pub fn copied_due(now: std::time::Instant) -> Option<std::time::Instant> {
    let (_, at) = (*COPIED.lock().unwrap())?;
    let (end, back) = (at + COPIED_FOR, at + COPIED_FOR - COPIED_FADE);
    if now >= end {
        return None;
    }
    Some(if now < at + COPIED_FADE || now >= back { (now + COPIED_FRAME).min(end) } else { back })
}

impl Address {
    /// Copied at `now`: its rows say so for `COPIED_FOR`.
    pub fn noted_copied(self, now: std::time::Instant) {
        *COPIED.lock().unwrap() = Some((self, now));
    }

    /// How far its rows say it was copied at `now`, over their name (0 none, 255 whole): coming over it for
    /// `COPIED_FADE`, then held, then giving it back as `COPIED_FOR` ends (eased as it is drawn, see `Block::Facts`).
    pub fn said(self, now: std::time::Instant) -> u8 {
        let Some((copied, at)) = *COPIED.lock().unwrap() else { return 0 };
        let since = now.saturating_duration_since(at);
        if copied != self || since >= COPIED_FOR {
            return 0;
        }
        let fade = COPIED_FADE.as_secs_f32();
        let shown = (since.as_secs_f32() / fade).min((COPIED_FOR - since).as_secs_f32() / fade).min(1.0);
        (shown * 255.0).round() as u8
    }

    /// It, of the interface `network` (none where it has none).
    pub fn of(self, network: &crate::reading::NetworkInfo) -> Option<&str> {
        match self {
            Address::V4 => network.ipv4.as_deref(),
            Address::V6 => network.ipv6.as_deref(),
            Address::Gateway => network.gateway.as_deref(),
        }
    }
}

/// What a click or a wheel turn on the panel lands on.
#[derive(Clone, Copy, PartialEq, Hash, Debug)]
pub enum Hit {
    Settings,
    /// A PC's dot on the bar (see `Pcs`), by its place there: a press shows it.
    Pc(u8),
    /// The name of the PC shown on the bar (the panel's, or a widget's of all the readings): a press opens the list of
    /// them.
    PcName,
    /// The PC a widget showing another names in itself (see `paint_name_line`, `paint_pc_mark`): what keeps its readings
    /// said over it, or its whole name where it is shortened or marked alone. No press: such a widget is turned to
    /// another PC by the wheel or a swipe alone (as the owner asked on 2026-11-30).
    PcNamed,
    /// On a PC's page (see `PcStatus::page`): reaching it again, and turning back to this PC.
    PcRetry,
    PcHome,
    /// One of the network's addresses, a press copying it (see `Address`).
    Address(Address),
    /// The line of an AI provider's lane saying its key is not set: a press opens the settings where it is set (see
    /// `settings_window::open_at_ai_key`).
    #[cfg(windows)]
    AiKey(ai::Source),
    Pin,
    /// The music shown over the whole of its screen.
    Full,
    Sort(ProcessSort),
    /// A list scrolled through (the processes', the station's), and how far it scrolls (DIPs, as `f32::to_bits`).
    List(List, u32),
    /// A list's bar beside it (see `scroll_bar`), its thumb dragged along it: the list, how far it scrolls and how tall
    /// its room is (DIPs, as `f32::to_bits`, as the list is laid out: the bar may be drawn larger or smaller).
    Bar(List, u32, u32),
    /// A list turned through by pages (see `PAGE`), as far as it turns; and the way to its next page.
    Pages(List, u32),
    NextPage(List, u32),
    /// The AI component's sources turned round by the wheel, a source a page (see `ai::paint_strip`): how many pages
    /// they are, and whether the first is what every source spent today (see `ai::paint_one`). Past the last comes the
    /// first again, and before the first the last. Turned by the wheel and its dots alone, a press there the widget's
    /// (moved, sized) as ever.
    AiPages(u32, bool),
    /// One of the dots beside the AI component's sources turned round (see `AiPages`): a press turns them to its page.
    AiPage(u32),
    /// The overlay's switch.
    Overlay,
    /// The game button: the window in front taken for a game, or games turned off (see `presents::GameMode`).
    Game,
    /// A thread's cell in the CPU's grid: its clock and load shown while the
    /// pointer is on it.
    Thread(u16),
    /// What is followed (see `playing::Follow`) paused, played or skipped, or the sound muted; and the sound's
    /// track, pressed where along it the sound is to be.
    Media(crate::playing::Key, crate::playing::Follow),
    Volume,
    /// The output the sound plays on, named before its track: the outputs and the programs' sound opened beside, or
    /// closed (see `beside::Page::Sound`).
    Outputs,
    /// The sound's track standing up (over its key, in what plays): pressed and dragged up and down it.
    VolumeUp,
    /// The track of what is followed, pressed (and dragged along) where in it it is to play from.
    Seek(crate::playing::Follow),
    /// A drive's row in the storage lane: the drive opened, by its letter (not its place among the drives seen: a
    /// drive put in or taken out between the drawing and the press would move another into it).
    Drive(char),
    /// A folder's row under the drives, by its number (see `folders::number_of`): pressed, opened; its card shown beside
    /// the lane's window as the pointer rests there. Where a folder dragged may be dropped to be told of there: all the
    /// lane.
    Folder(u64),
    FoldersArea,
    /// A line of the lyrics turned to by the wheel (by its place among them): played from its start.
    Line(u16),
    /// A thing on the station, by its number (see `station::shelf::Item`); something copied lately, by its.
    Shelf(u64),
    Copied(u64),
    /// Part of what a thing on the station (or copied lately) holds together, shown under it as it is unfolded: by the
    /// thing's number and the part's place among them (see `station::shelf::What::parts`).
    Part(u64, usize),
    /// The count on what holds things together (a thing on the station, or copied lately, files come lately together):
    /// pressed, they are shown under it each its own, or no longer (see `station::run::Shown::unfolded`).
    Unfold(crate::station::Thing),
    /// A thing pinned, or not any more (the pin on its line or its card); the menu of its tags (the button beside that). The
    /// menu of a tag (the button on its choice over the page, while it is the one shown). What is pinned on a page, where
    /// it is listed first, folded away or shown.
    PinThing(crate::station::Thing),
    TagThing(crate::station::Thing),
    TagMore(u32),
    PinsHead(crate::settings::StationPage),
    /// A choice over a page of the station, how far along their row it is and how wide (DIPs, as `f32::to_bits`), where no
    /// press finds it (see `show_choice`).
    Choice(Tab, u32, u32),
    /// What a device nearby is sending, shown first on the station as it comes (see `nearby`).
    Receiving,
    /// A file come lately, by its number on its drive, or files come together, as the page's filter shows them (see
    /// `station::recent::Entry`).
    Recent(crate::station::recent::Entry),
    /// What is kept at hand, by its place (see `station::apps`); the place to add more; where something dragged may
    /// be dropped to be kept at hand.
    App(u64),
    /// While one kept at hand is held and dragged: the place among them the pointer is at (where it would go; these
    /// stand still as the others move to make room, so that what the pointer is over is not moved from under it).
    AppSlot(u16),
    AddApp,
    AppsArea,
    /// A note, by its place among them (see `notes::shown`): opened beside; a new note; the menu of how they show.
    Note(u64),
    /// A note's words where they are written in where they show (a note stuck on the desktop's, by its number: see
    /// `widget`): pressed, written in there.
    Words(u64),
    NewNote,
    /// The notes shown so (one of their views, chosen in their head).
    NotesShow(crate::settings::NotesView),
    /// One of the station's pages chosen (see `Tab`; Recent files', with which of them it shows); its menu (how what is
    /// on the page shows, and the rest).
    Tab(Tab),
    /// The station's pages as one, where their names do not fit side by side: its menu of them.
    StationPages,
    StationView,
    /// Where a station is: what is dragged there may be dropped on it (see `station::run::shows_at`).
    Station,
    /// A device nearby on a station's strip (by its key, see `station::send::key_of`), what is dragged off the station
    /// let go there to be sent to it, and a sending to it going on cancelled as it is pressed; the strip itself, over
    /// what is under it.
    SendTo(u64),
    Strip,
    /// The thing whose box was put just before it, its name shown shortened there (see `named`).
    Shortened,
    /// A name written in where it shows (see `ui::naming`): pressed, the caret put there.
    Naming,
    /// The thing whose box was put just before it, drawn there by its picture alone (its name shown nowhere by it: see
    /// `named_on_screen`).
    Pictured,
    /// The search box: search opened (see `ui::find`).
    Search,
    /// The to-dos' lane (see `todo`).
    Todo(TodoHit),
    /// The calendar's lane (see `calendar`).
    Calendar(calendar::CalendarHit),
    /// An AI source's head: its lane opened or closed (see `ai`).
    Ai(ai::Source),
    /// A spot of the AI component's dock (what every source spent today, a source's ring, the sessions at work): its
    /// card shown beside the dock as the pointer rests there (see `ai::paint_dock`).
    AiSlot(ai::Spot),
}

impl Hit {
    /// Whether a press on it does something of its own (and so moves nothing): the process list and the threads'
    /// cells only scroll and show, under the wheel and the pointer.
    pub fn takes_press(self) -> bool {
        !matches!(self, Hit::List(..) | Hit::Thread(_) | Hit::Station | Hit::AppsArea | Hit::FoldersArea | Hit::Shortened | Hit::Pictured | Hit::AppSlot(_) | Hit::Todo(TodoHit::Row(..)) | Hit::AiSlot(_) | Hit::AiPages(..) | Hit::Choice(..) | Hit::PcNamed)
    }

    /// Whether it is lit as the pointer is over it, in a panel and in a widget alike: all but a list's rows and its bar,
    /// which only scroll (a thread's cell told of over it, an AI source in the dock its card shown beside it).
    pub fn lights(self) -> bool {
        self.list().is_none()
    }

    /// Whether a card tells of it beside the window it is drawn in as the pointer rests on it (see `ui::hover_card`).
    pub fn carded(self) -> bool {
        matches!(self, Hit::AiSlot(_) | Hit::Folder(_) | Hit::Calendar(calendar::CalendarHit::Event(_) | calendar::CalendarHit::Problem | calendar::CalendarHit::Day(_)))
    }

    /// The track it is, where it is one dragged along.
    pub fn slider(self) -> Option<crate::playing::Slider> {
        match self {
            Hit::Volume | Hit::VolumeUp => Some(crate::playing::Slider::Volume),
            Hit::Seek(follow) => Some(crate::playing::Slider::Seek(follow)),
            _ => None,
        }
    }

    /// Whether it eases as the pointer comes over it and leaves (see `Scene::thumbs`): a slider's thumb, a note's strip
    /// in the deck (lifted from it).
    pub fn eases(self) -> bool {
        self.slider().is_some() || matches!(self, Hit::Note(_))
    }

    /// Where what is dropped on it goes, where something dragged may be dropped on it (where a page is chosen: that
    /// page, shown as it is dragged over; the menu of the pages, the station's).
    pub fn lands(self) -> Option<crate::station::run::Lands> {
        match self {
            Hit::Station => Some(crate::station::run::Lands::Station),
            Hit::AppsArea => Some(crate::station::run::Lands::Apps),
            Hit::FoldersArea => Some(crate::station::run::Lands::Folders),
            Hit::Tab(page) => Some(crate::station::run::Lands::Pages(page.page())),
            Hit::StationPages => Some(crate::station::run::Lands::Pages(Tab::default())),
            Hit::SendTo(key) => Some(crate::station::run::Lands::Device(key)),
            _ => None,
        }
    }

    /// Whether a press on it may drag what it is off (a thing on the station, copied lately, a file come lately: see
    /// `station::drag_off`).
    pub fn drags(self) -> bool {
        matches!(self, Hit::Shelf(_) | Hit::Copied(_) | Hit::Part(..) | Hit::Recent(_))
    }

    /// Whether it may be looked at larger (see `looked_at`): a thing on the station, one copied lately, part of what
    /// one holds together, a file come lately.
    pub fn looks(self) -> bool {
        matches!(self, Hit::Shelf(_) | Hit::Copied(_) | Hit::Part(..) | Hit::Recent(_))
    }

    /// What it is known by to the look at it (see `ui::look::Item::key`): the same thing, the same key.
    pub fn key(self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }

    /// Whether a press on it opens a menu (the station's head's buttons, a thing's tags', a tag's).
    pub fn opens_menu(self) -> bool {
        matches!(self, Hit::StationView | Hit::StationPages | Hit::TagThing(_) | Hit::TagMore(_) | Hit::PcName | Hit::Calendar(calendar::CalendarHit::Calendars))
    }

    /// The thing on the station's lane it is a button of, as a press on that finds it (`items`: what is on the station).
    pub fn button_of(self, items: &[crate::station::shelf::Item]) -> Option<Hit> {
        use crate::station::Thing;
        match self {
            Hit::PinThing(Thing::Item(id)) | Hit::TagThing(Thing::Item(id)) => items.iter().find(|item| item.id == id).map(|item| if item.copied { Hit::Copied(id) } else { Hit::Shelf(id) }),
            Hit::PinThing(Thing::Recent(entry)) | Hit::TagThing(Thing::Recent(entry)) => Some(Hit::Recent(entry)),
            Hit::PinThing(Thing::Part(id, at)) | Hit::TagThing(Thing::Part(id, at)) => Some(Hit::Part(id, at)),
            _ => None,
        }
    }

    /// The tag it is, where it is one (its choice over a page, or the button on that).
    pub fn tag(self) -> Option<u32> {
        match self {
            Hit::Tab(tab) => tab.tag(),
            Hit::TagMore(tag) => Some(tag),
            _ => None,
        }
    }

    /// Whether it is the sound's: its key, or its slider (the wheel over it turns the sound).
    pub fn of_sound(self) -> bool {
        matches!(self, Hit::Volume | Hit::VolumeUp | Hit::Media(crate::playing::Key::Mute, _))
    }

    /// Whether it is a track standing up (dragged along from its bottom).
    pub fn upright(self) -> bool {
        self == Hit::VolumeUp
    }

    /// The list it is, and how far it scrolls, for a hit on one or on its bar (the wheel over either scrolls it).
    pub fn list(self) -> Option<(List, f32)> {
        match self {
            Hit::List(list, bits) | Hit::Bar(list, bits, _) => Some((list, f32::from_bits(bits))),
            _ => None,
        }
    }

    /// The list turned through by pages it is, and how far it turns, for a hit on one.
    pub fn pages(self) -> Option<(List, f32)> {
        match self {
            Hit::Pages(list, bits) | Hit::NextPage(list, bits) => Some((list, f32::from_bits(bits))),
            _ => None,
        }
    }
}

/// A list a lane is scrolled through by the wheel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum List {
    Processes,
    /// What is on the station, what was copied lately, the files come lately, quick launch's rail, and the notes.
    Shelf,
    Copies,
    Recent,
    Apps,
    Notes,
    /// What the things of the station's page shown are sorted by (their row, turned across by the wheel).
    Choices,
    /// A note's words on its card stuck on the desktop, while it is not written in (written in, the box it is written
    /// in scrolls them).
    Words,
    /// The AI component's sources, in a widget too small for all of them, turned through a source a page (see
    /// `ai::paint_strip`).
    AiSources,
    /// The events of the calendar's day chosen, under its month.
    Events,
    /// The events of a day on its card, the pointer resting on its cell (see `calendar::DayCard`).
    DayCard,
}

/// How many lists there are.
const LISTS: usize = List::DayCard as usize + 1;

/// Which of its pages the station's lane shows: what is on it, what was copied lately, or the files come lately, each
/// those its filter takes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tab {
    Shelf(crate::station::shelf::Filter),
    Copies(crate::station::shelf::Filter),
    Recent(crate::station::recent::Filter),
}

impl Default for Tab {
    fn default() -> Tab {
        Tab::Shelf(Default::default())
    }
}

impl Tab {
    /// Which page it is (whatever its filter shows of it).
    pub fn page(self) -> Tab {
        match self {
            Tab::Shelf(_) => Tab::Shelf(Default::default()),
            Tab::Copies(_) => Tab::Copies(Default::default()),
            Tab::Recent(_) => Tab::Recent(Default::default()),
        }
    }

    /// Which page it is, as the settings tell the pages apart.
    pub fn station_page(self) -> crate::settings::StationPage {
        use crate::settings::StationPage;
        match self {
            Tab::Shelf(_) => StationPage::Shelf,
            Tab::Copies(_) => StationPage::Copies,
            Tab::Recent(_) => StationPage::Recent,
        }
    }

    /// The page, showing what is pinned on it; or what is of the tag `tag`.
    fn pinned(self) -> Tab {
        match self {
            Tab::Shelf(_) => Tab::Shelf(crate::station::shelf::Filter::Pinned),
            Tab::Copies(_) => Tab::Copies(crate::station::shelf::Filter::Pinned),
            Tab::Recent(_) => Tab::Recent(crate::station::recent::Filter::Pinned),
        }
    }

    pub fn tagged(self, tag: u32) -> Tab {
        match self {
            Tab::Shelf(_) => Tab::Shelf(crate::station::shelf::Filter::Tagged(tag)),
            Tab::Copies(_) => Tab::Copies(crate::station::shelf::Filter::Tagged(tag)),
            Tab::Recent(_) => Tab::Recent(crate::station::recent::Filter::Tagged(tag)),
        }
    }

    /// The tag whose things it shows, if one's.
    pub fn tag(self) -> Option<u32> {
        match self {
            Tab::Shelf(crate::station::shelf::Filter::Tagged(tag)) | Tab::Copies(crate::station::shelf::Filter::Tagged(tag)) | Tab::Recent(crate::station::recent::Filter::Tagged(tag)) => Some(tag),
            _ => None,
        }
    }

    /// Which of the page's things it shows, as a number, each filter's its own (all of them, 0).
    fn filter_number(self) -> u32 {
        match self {
            Tab::Shelf(filter) | Tab::Copies(filter) => filter.number(),
            Tab::Recent(filter) => filter.number(),
        }
    }

    /// The page shown where it is the one chosen: the station's, where it is one turned off; all of it, where what it was
    /// to show of it is no longer there (see `Filter::among`).
    pub fn there(self, shown: &crate::station::run::Shown) -> Tab {
        match self {
            Tab::Copies(_) if !shown.history => Tab::default(),
            Tab::Recent(_) if !crate::station::recent::on() => Tab::default(),
            Tab::Shelf(filter) => Tab::Shelf(filter.among(&shown.tags)),
            Tab::Copies(filter) => Tab::Copies(filter.among(&shown.tags)),
            Tab::Recent(filter) => Tab::Recent(filter.among(&shown.tags)),
        }
    }

    /// The page chosen again, with the filter it has while it is the one shown (`now`).
    pub fn again(self, now: Tab) -> Tab {
        if self.page() == now.page() { now } else { self.page() }
    }

    /// Which page it is, as a number (told in a message: see `station::run::SHOW_PAGE`), and the page a number is.
    pub fn number(self) -> usize {
        match self {
            Tab::Shelf(_) => 0,
            Tab::Copies(_) => 1,
            Tab::Recent(_) => 2,
        }
    }

    pub fn numbered(number: usize) -> Option<Tab> {
        [Tab::Shelf(Default::default()), Tab::Copies(Default::default()), Tab::Recent(Default::default())].get(number).copied()
    }
}

/// How far each list is scrolled (DIPs), and how far it is going (each frame a little nearer: see `ease`).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Scrolls {
    at: [f32; LISTS],
    to: [f32; LISTS],
    /// Where each list turned by pages is turned to, before it comes to a page (see `turn_pages`).
    turning: [f32; LISTS],
    /// What each shows (see `lists_show`), as it was scrolled for it.
    shows: [u32; LISTS],
    /// The part of a notch the wheel turned the sound by, kept toward the next (see `playing::wheel_sound`).
    pub sound_wheeled: i32,
}

impl Scrolls {
    /// How far `list` is scrolled.
    pub fn at(&self, list: List) -> f32 {
        self.at[list as usize]
    }

    /// `list` to be scrolled `by` more (DIPs), within `most`.
    pub fn turn(&mut self, list: List, by: f32, most: f32) {
        let to = &mut self.to[list as usize];
        *to = (*to + by).clamp(0.0, most);
    }

    /// `list`, turned through by pages `page` long, to be turned `by` more (DIPs), within `most`: to the page nearest
    /// where that comes to (half a page turned by a touchpad goes on to the next; turned less, it goes back).
    pub fn turn_pages(&mut self, list: List, by: f32, page: f32, most: f32) {
        let (to, turning) = (&mut self.to[list as usize], &mut self.turning[list as usize]);
        if (*turning - *to).abs() > page / 2.0 {
            *turning = *to;
        }
        *turning = (*turning + by).clamp(0.0, most);
        *to = ((*turning / page).round() * page).clamp(0.0, most);
    }

    /// `list`, turned round through pages `page` long (past the last, on to the first, and before the first, back to
    /// the last: see `fold`), to be turned `by` more (DIPs): to the page nearest where that comes to, as `turn_pages`.
    pub fn turn_round(&mut self, list: List, by: f32, page: f32) {
        let (to, turning) = (&mut self.to[list as usize], &mut self.turning[list as usize]);
        if (*turning - *to).abs() > page / 2.0 {
            *turning = *to;
        }
        *turning += by;
        *to = (*turning / page).round() * page;
    }

    /// `list`, turned round through all its pages in `round` (DIPs), kept within one turn of them: where it is, where
    /// it is going and where it is turned to, moved back or on together by whole turns, so that where it is going is
    /// within the first. (Drawn the same: a page comes again a turn on.)
    pub fn fold(&mut self, list: List, round: f32) {
        let list = list as usize;
        let by = (self.to[list] / round).floor() * round;
        if by != 0.0 {
            self.at[list] -= by;
            self.to[list] -= by;
            self.turning[list] -= by;
        }
    }

    /// How far `list` is going (see `at`: how far it is now, on its way there).
    pub fn to(&self, list: List) -> f32 {
        self.to[list as usize]
    }

    /// `list`, turned through by pages, turned to `at` (DIPs, within `most`): sliding there.
    pub fn to_page(&mut self, list: List, at: f32, most: f32) {
        let at = at.clamp(0.0, most);
        (self.to[list as usize], self.turning[list as usize]) = (at, at);
    }

    /// `list` at `at` (DIPs) at once: where what scrolled it last left it (a note's words, where the box they were
    /// written in left them).
    pub fn set(&mut self, list: List, at: f32) {
        let (at, list) = (at.max(0.0), list as usize);
        (self.at[list], self.to[list], self.turning[list]) = (at, at, at);
    }

    /// `list` held at `at` (DIPs, within `most`) by a hand, its pages swiped or its bar's thumb dragged: there at once.
    pub fn hold(&mut self, list: List, at: f32, most: f32) {
        let at = at.clamp(0.0, most);
        let list = list as usize;
        (self.at[list], self.to[list], self.turning[list]) = (at, at, at);
    }

    /// `list`, turned through by pages `page` long, let go by a hand swiping it: on to the page nearest where it is,
    /// or flicked (`lean`: forward above 0, back below), the next page that way.
    pub fn let_go_pages(&mut self, list: List, lean: f32, page: f32, most: f32) {
        let pages = self.at[list as usize] / page;
        let to = if lean > 0.0 {
            pages.floor() + 1.0
        } else if lean < 0.0 {
            pages.ceil() - 1.0
        } else {
            pages.round()
        };
        let to = (to * page).clamp(0.0, most);
        (self.to[list as usize], self.turning[list as usize]) = (to, to);
    }

    /// Each list `dt` seconds nearer where it is going (`ease`: the seconds it takes to come most of the way);
    /// whether one is still on its way.
    pub fn ease(&mut self, dt: f32, ease: f32) -> bool {
        let mut moving = false;
        for (at, to) in self.at.iter_mut().zip(self.to) {
            *at += (to - *at) * (1.0 - std::f32::consts::E.powf(-dt / ease));
            moving |= (to - *at).abs() > 0.05;
        }
        moving
    }

    /// Each list back at its top.
    pub fn reset(&mut self) {
        *self = Scrolls::default();
    }

    /// What each list shows now (see `lists_show`): one showing its things another way, or other things, back at its
    /// top (scrolled as far as it was for what it showed before, it would open part way down).
    pub fn follow(&mut self, shows: [u32; LISTS]) {
        for list in 0..shows.len() {
            if self.shows[list] != shows[list] {
                (self.at[list], self.to[list], self.turning[list]) = (0.0, 0.0, 0.0);
            }
        }
        self.shows = shows;
    }

    /// As each is scrolled, for what is drawn to tell one drawing from another.
    pub fn bits(&self) -> [u32; LISTS] {
        self.at.map(f32::to_bits)
    }
}

/// What each list shows, as far as one is scrolled for it alone (see `Scrolls::follow`): the station's things in their
/// view, under the filter chosen on `tab`, what was copied lately and the files come lately under theirs, the choices of
/// the page it is, the notes in their view.
pub fn lists_show(tab: Tab) -> [u32; LISTS] {
    use std::hash::{Hash, Hasher};
    let mut shows = [0; LISTS];
    let shown = crate::station::run::shown();
    let tab = tab.there(&shown);
    shows[List::Shelf as usize] = {
        let filter = if matches!(tab, Tab::Shelf(_)) { tab.filter_number() } else { 0 };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (shown.view as u32, filter).hash(&mut hasher);
        hasher.finish() as u32
    };
    shows[List::Copies as usize] = if let Tab::Copies(filter) = tab { filter.number() + 1 } else { 0 };
    shows[List::Recent as usize] = if let Tab::Recent(filter) = tab { filter.number() + 1 } else { 0 };
    shows[List::Choices as usize] = tab.number() as u32;
    shows[List::Notes as usize] = crate::notes::view() as u32;
    shows[List::Events as usize] = calendar::shown().1.number() as u32;
    shows
}

/// What of `hits` lies under (`x`, `y`) (DIPs, where they were drawn), in the order they were drawn.
pub fn under(hits: &[HitBox], (x, y): (f32, f32)) -> impl Iterator<Item = &HitBox> {
    hits.iter().filter(move |(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h)
}

/// The wheel turned `delta` (a notch is 120, turned toward the reader below 0) over what is `under` the pointer (a
/// thing on a list, then the list, its bar; or the sound's slider or key, the sound turned), or (`across`) the wheel
/// turned across: the pages there turned, a page a
/// notch (across, the way it turns), else the list there scrolled, `WHEEL_ROWS` rows a notch (one that lies across, a
/// page's choices, by either). Whether one was.
pub fn wheel(scrolls: &mut Scrolls, under: &[Hit], delta: i16, across: bool) -> bool {
    // Over the sound's slider or its key: the sound turned (see `playing::wheel_sound`).
    if !across && under.first().is_some_and(|hit| hit.of_sound()) {
        crate::playing::wheel_sound(&mut scrolls.sound_wheeled, delta);
        return true;
    }
    let notches = delta as f32 / 120.0;
    let down = -notches * crate::panel::WHEEL_ROWS * TABLE_ROW;
    // (The AI component's sources: turned round, past the last on to the first.)
    if under.iter().any(|hit| matches!(hit, Hit::AiPages(..))) {
        scrolls.turn_round(List::AiSources, if across { notches * PAGE } else { down }, PAGE);
        return true;
    }
    if let Some((list, most)) = under.iter().find_map(|hit| hit.pages()) {
        scrolls.turn_pages(list, if across { notches * PAGE } else { down }, PAGE, most);
        return true;
    }
    match under.iter().find_map(|hit| hit.list()) {
        Some((list, most)) if !across || list == List::Choices => {
            scrolls.turn(list, if across { -down } else { down }, most);
            true
        }
        _ => false,
    }
}

/// A list's bar's thumb in hand (see `Hit::Bar`), the bar where it was pressed (its top and how long the thumb runs
/// along it, as large as it was drawn): its list, how far that scrolls, and where on the thumb the hand holds it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Thumb {
    list: List,
    most: f32,
    top: f32,
    runs: f32,
    held: f32,
}

impl Thumb {
    /// `bar`, where a press found it (a list's bar, see `Hit::Bar`, and none for anything else), pressed at `y` with its
    /// list as `scrolls` has it: its thumb held where it is pressed on it, or, pressed on the bar above or below it, by
    /// its middle, moved there at once (see `scroll_at`).
    pub fn pressed((_, top, _, tall, hit): HitBox, y: f32, scrolls: &Scrolls) -> Option<Thumb> {
        let Hit::Bar(list, most, laid) = hit else { return None };
        let (most, laid) = (f32::from_bits(most), f32::from_bits(laid));
        let scale = tall / laid;
        let (down, long) = thumb_on(laid, scrolls.at(list).clamp(0.0, most), most);
        let (at, long) = (top + down * scale, long * scale);
        let held = if y >= at && y < at + long { y - at } else { long / 2.0 };
        Some(Thumb { list, most, top, runs: tall - long, held })
    }

    /// The list it scrolls, and how far that scrolls.
    pub fn list(&self) -> List {
        self.list
    }

    pub fn most(&self) -> f32 {
        self.most
    }

    /// How far its list is scrolled with the hand at `y` (where it was pressed): as far down all of it as the thumb is
    /// down the bar, the thumb held where it was taken.
    pub fn scroll_at(&self, y: f32) -> f32 {
        ((y - self.held - self.top) / self.runs * self.most).clamp(0.0, self.most)
    }
}

/// The choices over the page of the station shown, as they were last drawn (see `show_choice`): the one lit, and all of
/// them.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct ChoiceShown {
    lit: Option<Tab>,
    all: Vec<Tab>,
}

/// The room a choice brought into sight is kept from the ends of their row, where it fades.
const CHOICE_CLEAR: f32 = 24.0;

/// The choices over the page of the station shown, where they are more than fit in their row (as `hits` were last drawn):
/// turned to the one just lit (`tab`'s), or to a tag just made, or just come to the page. Whether they are turned now, to
/// be drawn on their way there.
pub fn show_choice(scrolls: &mut Scrolls, shown: &mut ChoiceShown, hits: &[HitBox], tab: Tab) -> bool {
    let row: Vec<(Tab, f32, f32)> = hits.iter().filter_map(|hit| if let Hit::Choice(tab, at, wide) = hit.4 { Some((tab, f32::from_bits(at), f32::from_bits(wide))) } else { None }).collect();
    let all: Vec<Tab> = row.iter().map(|choice| choice.0).collect();
    let was = std::mem::replace(shown, ChoiceShown { lit: Some(tab), all: all.clone() });
    // (A page turned to: its lit choice, whatever is there.)
    let same = was.all.first().is_some_and(|choice| choice.page() == tab.page());
    let come = all.iter().copied().rfind(|choice| same && choice.tag().is_some() && !was.all.contains(choice));
    let Some(wanted) = come.or_else(|| (was.lit != Some(tab)).then_some(tab)) else { return false };
    let Some((room, most)) = hits.iter().find_map(|hit| if let Hit::List(List::Choices, most) = hit.4 { Some((hit.2, f32::from_bits(most))) } else { None }) else { return false };
    let Some(&(_, at, wide)) = row.iter().find(|choice| choice.0 == wanted) else { return false };
    let to = scrolls.to(List::Choices);
    let turned = to.min(at - CHOICE_CLEAR).max(at + wide + CHOICE_CLEAR - room).clamp(0.0, most);
    scrolls.turn(List::Choices, turned - to, most);
    turned != to
}

/// Which note the notes turned through by pages show (see `keep_note`): its name and its place as last drawn, and the
/// note open beside them as last seen.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct NoteShown {
    kept: Option<(String, usize)>,
    writing: Option<String>,
}

/// The notes turned through by pages (`notes`, in their order: a workbench lane in a shape) kept on the note they show
/// as their order changes (a note written in comes first): the same note shown, where it is now, at once. A note
/// opened beside them (`writing`, by its name: a new one, once it is first kept) turned to, as it is opened.
pub fn keep_note(scrolls: &mut Scrolls, shown: &mut NoteShown, notes: &[crate::notes::Note], writing: Option<&str>) {
    let place = |name: &str| notes.iter().position(|note| note.name == name);
    let most = notes.len().saturating_sub(1) as f32 * PAGE;
    if shown.writing.as_deref() != writing {
        shown.writing = writing.map(str::to_string);
        if let Some(at) = writing.and_then(place) {
            scrolls.to_page(List::Notes, at as f32 * PAGE, most);
        }
    } else if let Some((name, at)) = &shown.kept {
        // (Its place holding another: the order changed, not the page turned, which is to another place.)
        if notes.get(*at).is_none_or(|note| note.name != *name) {
            if let Some(now) = place(name) {
                scrolls.hold(List::Notes, now as f32 * PAGE, most);
            }
        }
    }
    let at = ((scrolls.to(List::Notes) / PAGE).round().max(0.0) as usize).min(notes.len().saturating_sub(1));
    shown.kept = notes.get(at).map(|note| (note.name.clone(), at));
}

/// Which of the AI component's sources a widget too small for all of them shows first (see `keep_source`): its id and
/// its place as last kept.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct SourceShown {
    kept: Option<(String, usize)>,
}

impl SourceShown {
    /// The source `id` shown first, as a widget was kept (put where it is at its first frame).
    pub fn of(id: Option<String>) -> Self {
        SourceShown { kept: id.map(|id| (id, usize::MAX)) }
    }

    /// The source it shows first, by its id.
    pub fn id(&self) -> Option<&str> {
        self.kept.as_ref().map(|(id, _)| id.as_str())
    }
}

/// The AI component's pages turned round by the wheel (`pages`, their ids in their order: its sources, after what every
/// source spent today where that is a page of them, see `Hit::AiPages`) kept within a turn of them (see
/// `Scrolls::fold`), and on the page shown first as their order changes or as a widget kept on one is put back: the
/// same page shown, where it is now, at once; the first, where it is no longer shown. Whether the one shown first
/// changed.
pub fn keep_source(scrolls: &mut Scrolls, shown: &mut SourceShown, pages: &[String]) -> bool {
    let count = pages.len();
    if count == 0 {
        let changed = shown.kept.is_some();
        shown.kept = None;
        return changed;
    }
    scrolls.fold(List::AiSources, count as f32 * PAGE);
    if let Some((id, at)) = &shown.kept {
        // (Its place holding another: the order changed, or it was just put back, not the pages turned.)
        if pages.get(*at).is_none_or(|page| page != id) {
            let now = pages.iter().position(|page| page == id).unwrap_or(0);
            scrolls.hold(List::AiSources, now as f32 * PAGE, (count - 1) as f32 * PAGE);
        }
    }
    let at = (scrolls.to(List::AiSources) / PAGE).round() as usize % count;
    let kept = pages.get(at).map(|page| (page.clone(), at));
    let changed = kept.as_ref().map(|(id, _)| id) != shown.kept.as_ref().map(|(id, _)| id);
    shown.kept = kept;
    changed
}

/// Sliders' knobs all at rest (for what keeps none of its own).
pub static RESTING: super::thumb::Dots<Hit> = super::thumb::Dots::new();

/// A region of the panel and what lands on it, in DIPs from its corner. A press lands on the first region it is in, as
/// they were drawn: what is on a list is pushed before the list (and the room round it) it is on.
pub type HitBox = (f32, f32, f32, f32, Hit);

/// What the readings are drawn with: the moment, the data, and the choices.
pub struct Scene<'a> {
    pub info: &'a StaticInfo,
    pub prefs: &'a Prefs,
    pub theme: &'a Theme,
    pub lang: Lang,
    pub history: &'a [Arc<Sample>],
    /// What the machine has shown it can read: the rows and lanes there are.
    pub seen: &'a Seen,
    /// The pen's time: the chart runs a little behind the newest sample, so
    /// the next one has always arrived by the time it is drawn to.
    pub pen_ms: f64,
    /// How far each list is scrolled (see `Scrolls`).
    pub scrolls: Scrolls,
    /// The station's page shown (see `Tab`).
    pub tab: Tab,
    /// What the pointer is over.
    pub hover: Option<Hit>,
    /// The preview's shortcut said on what the pointer has rested on a moment that may be looked at larger (see
    /// `Hint`): that thing, how shown it is (0–1), and what is said.
    pub hint: Option<(Hit, f32, &'a str)>,
    /// Its sliders' knobs' dots, as they ease (see `thumb::Dots`).
    pub thumbs: &'a super::thumb::Dots<Hit>,
    /// The panel is pinned open.
    pub pinned: bool,
    /// The overlay is on.
    pub overlay: bool,
    /// The bar has its buttons: the panel's, not a widget's (a widget has
    /// its own, round it).
    pub buttons: bool,
    /// A newer Glance is out: a dot on the settings button, for whoever
    /// did not see it said.
    pub newer: bool,
    /// The settings asked from its settings' button are open, or have just poured back into it: the button lit, as
    /// large as this (1 as it is, more while it bounces as they land: see `settings_window::bounce`).
    pub settings_lit: Option<f32>,
    /// What plays is drawn apart (a music widget merged into these readings): the music lane is its head, and room
    /// left under it for that (see `music_room`).
    pub music_apart: bool,
    /// The sound's page is up beside it, opened from it (its output's name shows so: see `beside::Page::Sound`).
    pub sound_open: bool,
    /// A name written in where it shows on it (see `ui::naming`), as it is now.
    pub naming: Option<&'a naming::NameWritten>,
    /// The PCs its bar shows, where others are paired with this one (see `Pcs`): none, it shows this PC's alone.
    pub pcs: Option<&'a Pcs>,
}

impl Scene<'_> {
    /// All it holds that the readings draw but their data (what was read, the choices, the skin, the machine: hashed
    /// by what draws them, see `render`), and the pen's time (only the charts follow it, drawn afresh every frame), as
    /// each is now: what a picture of the readings kept serves again by.
    pub fn hash_drawn(&self, key: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let Scene { info: _, prefs: _, theme: _, history: _, seen: _, pen_ms: _, lang, scrolls, tab, hover, hint, thumbs, pinned, overlay, buttons, newer, settings_lit, music_apart, sound_open, naming, pcs } = self;
        (lang, scrolls.bits(), tab, hover, pinned, overlay, buttons, newer, music_apart, sound_open, naming, pcs).hash(key);
        // (The preview's shortcut as it comes in, the settings' button as it grows: each frame of it.)
        hint.map(|(hit, shown, says)| (hit, shown.to_bits(), says)).hash(key);
        settings_lit.map(f32::to_bits).hash(key);
        // (The sliders' knobs as they ease: kept as they were, the knob grew only as a sample came, once a second.)
        thumbs.hash(key);
    }

    fn latest(&self) -> &Sample {
        self.history.last().unwrap()
    }

    /// Whether it shows a PC paired with this one, not this PC (see `Pcs`): nothing in it acts on either.
    pub fn remote(&self) -> bool {
        self.pcs.is_some_and(Pcs::remote)
    }
}

/// The PCs a panel's bar shows where others are paired with this one (see `pcs`): each, this one first and the others
/// in the order they were paired; which of them the panel shows; and how that one is.
#[derive(Clone, Debug, PartialEq)]
pub struct Pcs {
    pub dots: Vec<PcDot>,
    pub shown: usize,
    pub status: PcStatus,
    /// How tall and how wide its page is (DIPs, whole, its lane's), where it shows one in place of the readings (see
    /// `PcStatus::page`): as the readings were as it came, so that the panel keeps its size (one column wide, it was a
    /// narrow strip where the readings had spread over three).
    pub tall: u32,
    pub wide: u32,
    /// How lit another PC's readings are drawn: 1 current, `render::DIMMED` not (see `PcStatus::dim`), between as
    /// they fade from one to the other.
    pub lit: f32,
    /// What plays on another PC shown, as its time's lane shows it, once it is known (see `pcs::playback`).
    pub playing: Option<PlayedThere>,
}

// (How lit its readings are is not drawn in them: they are drawn as they are, and shown through a layer as lit.)
impl std::hash::Hash for Pcs {
    fn hash<H: std::hash::Hasher>(&self, key: &mut H) {
        let Pcs { dots, shown, status, tall, wide, lit: _, playing } = self;
        (dots, shown, status, tall, wide, playing).hash(key);
    }
}

/// What plays on another PC as its time's lane shows it at a moment: as this PC's is (`now`: its track at whole
/// seconds, no lines), the time on its clock (ms since 1970, to the minute) and its time zone (minutes from UTC), the
/// output's name, and whether its controls act on it (it lets this PC control it, and its readings are current).
#[derive(Clone, Debug, PartialEq)]
pub struct PlayedThere {
    pub now: crate::playing::Now,
    pub clock: u64,
    pub offset_min: i32,
    pub output: Option<String>,
    pub control: bool,
}

impl std::hash::Hash for PlayedThere {
    fn hash<H: std::hash::Hasher>(&self, key: &mut H) {
        let PlayedThere { now, clock, offset_min, output, control } = self;
        let crate::playing::Now { title, artist, album, app, playing, volume, muted, timeline, players, sung: _ } = now;
        let timeline = timeline.map(|timeline| (timeline.at as u32, timeline.length as u32, timeline.seekable));
        (title, artist, album, app, playing, volume, muted, timeline, players).hash(key);
        (clock, offset_min, output, control).hash(key);
    }
}

/// A PC on the bar: which (its fingerprint; none, this PC), what it is called, and whether it was reached (its dot full;
/// a PC not reached, hollow).
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct PcDot {
    pub pc: Option<String>,
    pub name: String,
    pub reached: bool,
}

/// How the PC a panel shows is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PcStatus {
    /// This PC.
    Here,
    /// Another, its readings coming.
    Current,
    /// Another, its readings come before, shown dimmed till new ones come.
    Stale,
    /// Another, its readings stopped coming while it was shown: dimmed, and a red dot by its name.
    Lost,
    /// Another not viewed yet: its page says it is being reached.
    Connecting,
    /// Another that does not answer: its page says so.
    Unreached,
    /// Another that answers but does not let this PC view it.
    Refused,
    /// Another where Glance does not run.
    NotRunning,
}

impl PcStatus {
    /// Whether a page saying how it is shows in place of its readings.
    pub fn page(self) -> bool {
        matches!(self, PcStatus::Connecting | PcStatus::Unreached | PcStatus::Refused | PcStatus::NotRunning)
    }

    /// Whether its readings are dimmed: not current (see `Pcs::lit`).
    pub fn dim(self) -> bool {
        matches!(self, PcStatus::Stale | PcStatus::Lost)
    }
}

impl Pcs {
    /// Whether it shows another PC than this one.
    pub fn remote(&self) -> bool {
        self.shown != 0
    }

    /// What the PC shown is called.
    pub fn name(&self) -> &str {
        &self.dots[self.shown].name
    }

    /// The PC the wheel or a swipe turns to from the one shown, `ahead` (to the next) or back: the nearest that way that
    /// was reached, round past the last to the first; none where none other was.
    pub fn turned(&self, ahead: bool) -> Option<usize> {
        turned_from(&self.dots, self.shown, ahead)
    }
}

/// The PC of `dots` the wheel or a swipe turns to from the one `shown`, `ahead` (to the next) or back: the nearest that
/// way that was reached, round past the last to the first; none where none other was (see `Pcs::turned`).
pub fn turned_from(dots: &[PcDot], shown: usize, ahead: bool) -> Option<usize> {
    let count = dots.len();
    (1..count).map(|step| if ahead { (shown + step) % count } else { (shown + count - step) % count }).find(|&at| dots[at].reached)
}

/// The lanes a panel showing another PC shows of it, of those its choices show: its readings, and its time with what
/// plays there once that is known (see `Pcs::playing`). (Music's own lane, the AI tools, the workbench's, the game's
/// (its mode is this PC's) are this PC's own: not shown of another.)
pub const REMOTE_LANES: [&str; 13] = ["cpu", "memory", "network", "disk", "processes", "storage", "board", "battery", "docker", "devices", "wsl", "system", "time"];

/// The lane of a PC's page (see `PcStatus::page`).
pub const PC_LANE: &str = "pc";

/// The lanes `scene` shows, in their order: as its choices show them (`lane_ids`); showing another PC, those of them it
/// has of it (and its GPUs'), or its page alone in place of them.
pub fn shown_ids(scene: &Scene) -> Vec<String> {
    match scene.pcs.filter(|pcs| pcs.remote()) {
        Some(pcs) if pcs.status.page() => vec![PC_LANE.to_string()],
        Some(pcs) => remote_ids(scene.prefs, pcs.playing.is_some()),
        None => lane_ids(scene.prefs),
    }
}

/// The lanes of those `prefs` show that another PC is shown with (see `shown_ids`): its time only where what plays there
/// is known (`playing`).
pub fn remote_ids(prefs: &Prefs, playing: bool) -> Vec<String> {
    lane_ids(prefs).into_iter().filter(|id| (REMOTE_LANES.contains(&id.as_str()) && (id != "time" || playing)) || id.starts_with("gpu:")).collect()
}

/// One line of a chart: its reading in a sample, if the sample has it.
type Series = std::rc::Rc<dyn Fn(&Sample) -> Option<f64>>;

/// A chart: series read from samples, drawn against a full scale.
#[derive(Clone)]
struct Plot {
    series: Vec<Series>,
    max: f64,
    hot: Option<f64>,
}

impl Plot {
    /// A chart against `max`, or with `None`, against the busiest moment on screen.
    fn new(scene: &Scene, series: Vec<Series>, max: Option<f64>, hot: Option<f64>) -> Self {
        let max = max.unwrap_or_else(|| full_scale(scene, &series));
        Plot { series, max, hot }
    }
}

/// What a pass over the panel draws: everything that holds still between
/// samples, or the charts, which move with every frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    Content,
    Plots,
}

/// One reading in a row of `Block::Columns`: the words before it (empty for none), its value, and whether it is hot.
#[derive(Clone, Debug, PartialEq, Hash)]
struct Cell {
    lead: String,
    value: String,
    hot: bool,
}

/// The room between the words before a reading and its value; between columns, what they leave of the room shared
/// out (the last ending where the room does), between the least and the most; and the least of the label a row of
/// them keeps, where they take of its room.
const LEAD_GAP: f32 = 4.0;
const COLUMN_GAP: f32 = 28.0;
const COLUMN_GAP_LEAST: f32 = 6.0;
const COLUMN_LABEL_LEAST: f32 = 64.0;

/// Where each column of `rows` goes, from the start of the room they are in (`room` wide), each as wide as its widest
/// cell as `measure`d: the words before its readings start at `.0`, its readings end at `.1` (each its value's end
/// lined up with those above and below it). Columns empty in every row take no room. Where even the least gaps leave
/// them short of room, they start before it, by up to `borrow` (taken from the label before them).
fn columns(rows: &[(String, Vec<Option<Cell>>)], room: f32, borrow: f32, measure: impl Fn(&str) -> f32) -> Vec<(f32, f32)> {
    let count = rows.iter().map(|(_, cells)| cells.len()).max().unwrap_or(0);
    let cells = |j: usize| rows.iter().filter_map(move |(_, cells)| cells.get(j).and_then(Option::as_ref));
    let widths: Vec<Option<(f32, f32)>> = (0..count)
        .map(|j| {
            let widest = |of: &dyn Fn(&Cell) -> &str| cells(j).filter(|cell| !of(cell).is_empty()).map(|cell| measure(of(cell))).fold(None, |most: Option<f32>, w| Some(most.map_or(w, |m| m.max(w))));
            let value = widest(&|cell| &cell.value)?;
            Some((widest(&|cell| &cell.lead).map_or(0.0, |lead| lead + LEAD_GAP), value))
        })
        .collect();
    let used: f32 = widths.iter().flatten().map(|(lead, value)| lead + value).sum();
    let shown = widths.iter().flatten().count();
    let gaps = shown.saturating_sub(1) as f32;
    let gap = if shown > 1 { ((room - used) / gaps).clamp(COLUMN_GAP_LEAST, COLUMN_GAP) } else { 0.0 };
    let mut x = -(used + gap * gaps - room).clamp(0.0, borrow);
    widths
        .iter()
        .map(|width| match width {
            Some((lead, value)) => {
                let at = (x, x + lead + value);
                x = at.1 + gap;
                at
            }
            None => (x, x),
        })
        .collect()
}

#[derive(Clone)]
enum Block {
    Head { title: String, device: String, aside: String, aside_hot: bool },
    /// A head whose second words are the first of `dates` there is room for (the fullest first).
    Dated { title: String, dates: Vec<String> },
    /// A figure, and its chart unless the module's chart is switched off.
    Readout { figure: String, unit: &'static str, hot: bool, plot: Option<Plot> },
    /// Two rates by name, and their chart unless the module's chart is switched off, with what its top stands for.
    Rates { rows: Vec<(String, String)>, plot: Option<Plot>, scale: String },
    /// A second chart below a readout's, aligned with it, `gap` below it:
    /// what it charts named over its value.
    Trace { label: String, value: String, hot: bool, plot: Plot, gap: f32 },
    /// Each thread's load (0–1), unread where `None`, whether it is hot,
    /// and what the tag over it says while the pointer is on it.
    Threads(Vec<(Option<f32>, bool, String)>),
    /// A labelled bar; `opens`: a click on it opens that drive (its place among those seen: see `Hit::Drive`).
    Meter { label: String, fraction: f32, value: String, hot: bool, gap: f32, opens: Option<char> },
    /// Rows of a label and its value (hot or not); `presses`: the rows a press on does something, each by its hit and
    /// how far what was done is said over its label (0 to 255: an address copied, see `Address::said`).
    Facts { rows: Vec<(String, String, bool)>, gap: f32, presses: Vec<(usize, Hit, u8)> },
    /// Rows of a label and readings set in columns (see `columns`), so the same reading lines up down the rows; a
    /// row's `None` leaves its column empty.
    Columns { rows: Vec<(String, Vec<Option<Cell>>)>, gap: f32 },
    /// The wireless devices connected now, each its charge's ring round its icon (see `Devices`): rings alone in a row
    /// where `rings` (each told by its icon), else a row for each, named, its charge after it.
    Devices { devices: Vec<DeviceSample>, rings: bool, full: bool },
    /// How loud the sound is, on a track it is dragged along, and what
    /// mutes it; named by the output it plays on, where that is known (pressed, the outputs and the programs' sound
    /// open beside: see `beside::Page::Sound`), and whether those are open.
    Sound { level: u8, muted: bool, output: Option<String>, open: bool },
    /// What plays (and, under it, by whom and where), with what pauses,
    /// plays and skips it.
    /// `players`: how many tell Windows what they play (the line under the title switches between them).
    Playing { title: String, about: String, playing: bool, players: u8 },
    /// How far into its track what plays is and how long the track is (whole seconds), on a track it is dragged
    /// along where its player lets it be (`seekable`).
    Progress { at: u32, length: u32, seekable: bool },
    /// The line sung now, and under it its translation (or the next line); `said`, where they say why there are
    /// none instead.
    Lyric { line: String, under: String, said: bool, glide: Glide },
    /// A list in five columns: headings that sort it (the processes'), or
    /// not; scrolled through past `visible` rows, or not.
    Table { headings: Vec<(String, Option<ProcessSort>)>, sort: Option<ProcessSort>, rows: Vec<[String; 5]>, visible: usize, scrolls: bool, widths: [f32; 4] },
    /// Room this tall left empty, for what is drawn there apart (see `Scene::music_apart`).
    Room(f32),
    /// The station's head: its pages as tabs (`tab` the one shown; how many things are on it; whether what was copied
    /// lately is a page of it, and the files come lately), and its buttons (how what is on it shows, while that is
    /// shown; the rest).
    Tabs { tab: Tab, count: usize, copies: bool, recent: bool, view: ShelfView },
    /// What is on the station, the newest first (as a page of it, as `page` has it), as `shows` lays it out in room `tall`
    /// high, scrolled through past it; `said`, what it says instead of them (nothing on it), or over them (no room left);
    /// `over`, something dragged over it, to be dropped.
    Shelf { tiles: Vec<Tile>, page: LanePage, shows: Shows, tall: f32, said: Option<String>, over: bool },
    /// What was copied lately, as `page` has it, in room `tall` high, scrolled through past it.
    Copies { tiles: Vec<Tile>, page: LanePage, tall: f32 },
    /// The notes, the last written first, as `view` shows them, in room `tall` high (scrolled through past it); in a
    /// small lane, the last written alone.
    Notes { notes: Vec<NoteCard>, view: crate::settings::NotesView, tall: f32 },
    /// A note stuck on the desktop: its page as it is written in, all its lane is (see `stuck_note_lane`).
    StuckNote(StuckNote),
    /// What is kept at hand (quick launch's), each by its name and what opens it, in `rows` rows (named, as a whole
    /// lane shows them; else one row of their pictures alone), and the place to add more.
    /// (`over`: something dragged over it from elsewhere, to be kept at hand as it is let go.)
    Apps { apps: Vec<(String, String)>, rows: usize, named: bool, over: bool },
    /// The files come lately, as `page` has them, the newest first (those come together as one: see
    /// `station::recent::listed`; a list under the day each came), in room `tall` high, scrolled through past it, and
    /// `nowhere`: where none can come (see `station::recent::nowhere`).
    Recent { rows: Vec<Lately>, page: LanePage, tall: f32, nowhere: bool },
    /// A workbench lane in a shape of its own: what it holds, drawn in all the room it is given, in the shape that room
    /// is (see `bench_shape`).
    Bench(Bench),
    /// The search box, and the keys that open search from anywhere (none where none are set).
    Search { keys: String },
    /// A PC's page in place of its readings (see `PcStatus::page`): what it is called, how it is, how tall the page is.
    PcPage { name: String, status: PcStatus, tall: f32, wide: f32 },
    /// The to-dos (see `todo`), their list in room `tall` high.
    Todo { lane: todo::TodoLane, tall: f32 },
    /// The calendar's month and the day chosen (see `calendar`).
    Calendar(Box<calendar::CalendarLane>),
    /// What an event's card tells (see `calendar::card`).
    EventCard(calendar::EventCard),
    /// A day's card: its events, as the pointer rests on its cell.
    DayCard(calendar::DayCard),
    /// What the AI component shows (see `ai`).
    Ai(ai::AiBlock),
    /// The folders' rows in the storage lane (see `folders`), `divided` from its drives over them; `over`, a folder
    /// dragged over the lane, to be let go there. And what the card of one of them tells.
    Folders { rows: Vec<folders::Row>, divided: bool, over: bool },
    Folder(folders::Card),
    /// Parts of a lane side by side, in rows, each drawn as a lane is (its padding outside the room it is given), as
    /// wide as the lane's width shares out among the most a row holds, its row as tall as its tallest part (see
    /// `paint_across`): the AI component laid out across a top edge.
    Across(Vec<Vec<Lane>>),
}

/// How a page of the station's lane shows its things: which of them (`tab`), the choices over them (none: no row of
/// them), what is pinned of them first (see `Groups`), as `view` shows them.
#[derive(Clone, PartialEq, Hash, Debug, Default)]
pub struct LanePage {
    tab: Tab,
    choices: Vec<Choice>,
    groups: Groups,
    view: ShelfView,
}

/// A choice over a page: the page with what it shows of it, what it is called, and whether it is a tag.
#[derive(Clone, PartialEq, Hash, Debug)]
struct Choice {
    tab: Tab,
    name: String,
    tag: bool,
}

impl LanePage {
    /// The page `tab` as `view` shows it, the station holding what `shown` says and the files come lately being `files`,
    /// its things in `groups`.
    fn of(tab: Tab, groups: Groups, view: ShelfView, shown: &crate::station::run::Shown, files: &[crate::station::recent::Came], lang: Lang) -> LanePage {
        LanePage { tab, choices: Choice::of(tab, shown, files, lang), groups, view }
    }

    /// The room its choices take over its things.
    fn choices_tall(&self) -> f32 {
        if self.choices.is_empty() { 0.0 } else { CHIP_H + 6.0 }
    }
}

impl Choice {
    /// The choices over the page `tab`: all of it, what is pinned on it, its tags, and its kinds of things. What is on the
    /// station has none of them while nothing on it is pinned and it has no tag to show (see `station::tags_of`); the
    /// files come lately have what is pinned among them while anything is.
    fn of(tab: Tab, shown: &crate::station::run::Shown, files: &[crate::station::recent::Came], lang: Lang) -> Vec<Choice> {
        use crate::station::{recent, shelf};
        let here = |item: &&shelf::Item| item.copied == matches!(tab, Tab::Copies(_));
        let recent_page = matches!(tab, Tab::Recent(_));
        let pinned = if recent_page { files.iter().any(|came| came.marks.pinned) } else { shown.items.iter().filter(here).any(|item| item.pinned) };
        let of = |tag: u32| if recent_page { files.iter().any(|came| came.marks.tags.contains(&tag)) } else { shown.items.iter().filter(here).any(|item| item.tags.contains(&tag)) };
        let tags = crate::station::tags_of(&shown.tags, of, tab.tag(), &shown.items, files);
        if matches!(tab, Tab::Shelf(_)) && tab == tab.page() && !pinned && tags.is_empty() {
            return Vec::new();
        }
        let choice = |tab: Tab, name: &str, tag: bool| Choice { tab, name: name.to_string(), tag };
        let mut choices = vec![choice(tab.page(), lang.pick("全部", "All"), false)];
        if pinned || tab == tab.pinned() || matches!(tab, Tab::Copies(_)) {
            choices.push(choice(tab.pinned(), lang.pick("已固定", "Pinned"), false));
        }
        choices.extend(tags.into_iter().map(|tag| choice(tab.tagged(tag.id), &tag.name, true)));
        match tab {
            Tab::Shelf(_) => {}
            Tab::Copies(_) => choices.extend(shelf::Filter::KINDS.map(|kind| {
                let name = match kind {
                    shelf::Filter::Words => lang.pick("文字", "Text"),
                    shelf::Filter::Pictures => lang.pick("图片", "Pictures"),
                    _ => lang.pick("文件", "Files"),
                };
                choice(Tab::Copies(kind), name, false)
            })),
            Tab::Recent(_) => choices.extend(recent::Filter::KINDS.map(|kind| {
                let name = match kind {
                    recent::Filter::Downloads => lang.pick("下载", "Downloads"),
                    recent::Filter::Screenshots => lang.pick("截图", "Screenshots"),
                    recent::Filter::Documents => lang.pick("文档", "Documents"),
                    _ => lang.pick("图片和视频", "Pictures and videos"),
                };
                choice(Tab::Recent(kind), name, false)
            })),
        }
        choices
    }
}

/// How a page's things are in two: what is pinned first (`first` of them listed, of `pinned` in all, `folded` away or
/// not), under a heading of their own, the rest under theirs. With none pinned, all as one, with no headings.
#[derive(Clone, Copy, PartialEq, Hash, Debug, Default)]
struct Groups {
    first: usize,
    pinned: usize,
    folded: bool,
    /// How many parts of what is listed first show under what holds them (see `Grouped::Within`).
    under: usize,
}

impl Groups {
    /// The groups of `listed`, what is pinned of it `folded` away or not.
    fn of<T>(listed: &crate::station::shelf::Listed<T>, folded: bool) -> Groups {
        Groups { first: listed.first.len(), pinned: listed.pinned, folded, under: 0 }
    }

    /// How many tiles are laid out under the heading of what is pinned: what is listed first, and the parts shown
    /// under it.
    fn laid_first(self) -> usize {
        self.first + self.under
    }
}

/// What a workbench lane holds, drawn in a shape (see `Block::Bench`).
#[derive(Clone, PartialEq, Hash, Debug)]
pub enum Bench {
    /// The station's page shown: its things (each with what a press on it finds), which page.
    Station { tiles: Vec<(Tile, Hit)>, tab: Tab },
    /// The notes, the last written first.
    Notes(Vec<NoteCard>),
    /// What is kept at hand.
    Apps(Vec<(String, String)>),
    /// The time, and the day.
    Time { figure: String, unit: String, dates: Vec<String> },
    /// The search box (see `Block::Search`).
    Search { keys: String },
    /// The calendar alone, drawn by its size (see `calendar::paint_shaped`).
    Calendar(Box<calendar::Shaped>),
    /// The to-dos not done, the one lit or due soonest first: each one's words, time, whether it is due by today, its
    /// place among the note's, its key (see `todo::key_of`) and how lit it is (an `f32`'s bits); and the one written in
    /// where it shows, where one is (see `todo::write_in`).
    Todo(Vec<todo::BenchRow>, Option<todo::Editing>),
}

/// The most of a note's lines under its title a workbench lane in a shape shows (as many as its room takes).
const BENCH_LINES: usize = 12;

/// How tall a workbench lane in a shape is laid out (it is drawn in all the room it is given).
const BENCH: f32 = 36.0;

/// The most a workbench lane in a shape is padded by (DIPs): small, it is mostly its things.
const BENCH_PAD: f32 = 8.0;

/// The least room a workbench lane in a shape leaves round what it shows (DIPs; see `paint_bench`).
const BENCH_BREATH: f32 = 12.0;

/// How a workbench lane in a shape is padded (across, over, under): as `theme`'s lanes, at most `BENCH_PAD`.
fn bench_pads(theme: &Theme) -> (f32, f32, f32) {
    (theme.pad_x.min(BENCH_PAD), theme.pad_top.min(BENCH_PAD), theme.pad_bottom.min(BENCH_PAD))
}

/// How far a workbench lane in a shape, `lane` large, keeps what it shows off its edge (see `paint_bench`).
fn bench_inset(theme: &Theme, (w, h): (f32, f32)) -> f32 {
    let radius = theme.radius.min(w.min(h) / 2.0);
    (radius * 0.6).max(BENCH_BREATH).min(w.min(h) / 5.0)
}

/// The size a widget showing the calendar alone, made `size`, rests at once let go: on one line (see
/// `calendar::Look::Strip`), as tall as that line wants, else as it was made (its other layouts fill what they are given).
pub fn calendar_rests_at(theme: &Theme, size: (f32, f32)) -> (f32, f32) {
    let (_, pad_top, pad_bottom) = bench_pads(theme);
    let room = |tall: f32| {
        let inset = bench_inset(theme, (size.0, tall));
        tall - pad_top.max(inset) - pad_bottom.max(inset)
    };
    if !calendar::on_one_line(room(size.1)) {
        return size;
    }
    // (Its insets grow with it, small, slower than it does: the room grows with its height, which is found by halves.)
    let (mut low, mut high) = (calendar::STRIP_TALL, calendar::STRIP_TALL / 0.6 + 2.0 * BENCH_PAD);
    while high - low > 0.01 {
        let mid = (low + high) / 2.0;
        if room(mid) < calendar::STRIP_TALL { low = mid } else { high = mid }
    }
    (size.0, high)
}

/// A note as its card shows it: its title, its first lines, how long ago it was written, its colour, and whether it is
/// held from the panel.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct NoteCard {
    /// Its number, as a press on it names it (see `notes::number_of`).
    number: u64,
    title: String,
    lines: Vec<String>,
    when: String,
    colour: crate::notes::Colour,
    held: Held,
}

/// A note's card as it is held from the panel: pressed there (pulled off as the pointer goes far enough), drawn pressed
/// in a little; or carried away, the room it left outlined till it is put down elsewhere or comes back to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Held {
    #[default]
    Not,
    Pressed,
    Away,
}

/// The note pressed on the panel to be pulled off it, by its number (see `press_note`).
static PRESSED_NOTE: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);
/// The notes carried off the panel now, by their numbers (see `carry_notes`).
static AWAY_NOTES: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// The note pressed on the panel to be pulled off it (its number), or none; whether that changed.
pub fn press_note(number: Option<u64>) -> bool {
    std::mem::replace(&mut *PRESSED_NOTE.lock().unwrap(), number) != number
}

/// The notes carried off the panel now (their numbers: in hand, or going back to it); whether they changed.
pub fn carry_notes(numbers: Vec<u64>) -> bool {
    let mut away = AWAY_NOTES.lock().unwrap();
    let changed = *away != numbers;
    *away = numbers;
    changed
}

/// How the note numbered `number` is held from the panel.
fn held(number: u64) -> Held {
    if AWAY_NOTES.lock().unwrap().contains(&number) {
        Held::Away
    } else if *PRESSED_NOTE.lock().unwrap() == Some(number) {
        Held::Pressed
    } else {
        Held::Not
    }
}

/// What is drawn of a note's card held from the panel in the box `room`, its corners rounded by `radius`: carried away,
/// the room it left, outlined (none: nothing of the card drawn there); pressed, the box drawn in by a little round its
/// middle; else the box.
pub(crate) fn held_room(frame: &dyn Canvas, theme: &Theme, held: Held, (x, y, w, h): (f32, f32, f32, f32), radius: f32) -> Option<(f32, f32, f32, f32)> {
    match held {
        Held::Not => Some((x, y, w, h)),
        Held::Pressed => {
            let (dx, dy) = (w * (1.0 - PRESSED_IN) / 2.0, h * (1.0 - PRESSED_IN) / 2.0);
            Some((x + dx, y + dy, w - 2.0 * dx, h - 2.0 * dy))
        }
        Held::Away => {
            frame.fill_rounded(theme.text.alpha(0.03), x, y, w, h, radius);
            frame.stroke_rounded_dashed(theme.text.alpha(0.22), x, y, w, h, radius, 1.5);
            None
        }
    }
}

/// How large a note's card pressed to be pulled off the panel is drawn, of its box (and the notice at the edge, pressed
/// to drag its picture off: see `peek`).
pub(crate) const PRESSED_IN: f32 = 0.97;

/// A thing on a station's lane (a thing on it, copied lately, a file come lately) as it is held to be dragged off it:
/// pressed, one at a time, as the pointer holds one. Carried off it by Glance (see `carry`), with what is chosen with
/// it: their rooms outlined. Put back in them: springing back to their size from a little smaller (since when).
static PRESSED_TILE: std::sync::Mutex<Option<Hit>> = std::sync::Mutex::new(None);
static AWAY_TILES: std::sync::Mutex<Vec<Hit>> = std::sync::Mutex::new(Vec::new());
static LANDED_TILES: std::sync::Mutex<Vec<(Hit, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// How a thing put back in its room springs back to its size (stiffness, damping: see `Spring`; a little past it as
/// it comes, about a third of a second), from how large, and how long it is drawn on for.
const LANDING: (f32, f32) = (400.0, 16.0);
const LANDED_FROM: f32 = 0.94;
pub(crate) const LANDED_FOR: std::time::Duration = std::time::Duration::from_millis(600);

/// How large a thing put back in its room `since` then is drawn, of its size, as it springs back to it.
pub(crate) fn landed_size(since: std::time::Instant) -> f32 {
    let mut spring = crate::ui::motion::Spring::at(LANDED_FROM, LANDING.0, LANDING.1);
    spring.target = 1.0;
    spring.step(since.elapsed().as_secs_f32());
    spring.value
}

/// How many times how a thing on a station's lane is held has changed: what shows one is drawn again as it does.
static TILE_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times how a thing on a station's lane is held has changed (see `TILE_CHANGES`).
pub fn tile_changes() -> u64 {
    TILE_CHANGES.load(std::sync::atomic::Ordering::Relaxed)
}

fn tile_changed(changed: bool) -> bool {
    if changed {
        TILE_CHANGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    changed
}

/// What is chosen on a station's lane changed (see `station::select`): what shows it is drawn again.
pub fn tiles_chosen() {
    tile_changed(true);
}

/// The thing on a station's lane pressed to be dragged off it, or none; whether that changed.
pub fn press_tile(hit: Option<Hit>) -> bool {
    tile_changed(std::mem::replace(&mut *PRESSED_TILE.lock().unwrap(), hit) != hit)
}

/// The things carried off a station's lane together, or none (put back as it is said so: see `land_tiles`), whether
/// that changed.
pub fn carry_tiles(hits: Vec<Hit>) -> bool {
    let mut away = AWAY_TILES.lock().unwrap();
    let changed = *away != hits;
    *away = hits;
    tile_changed(changed)
}

/// Things carried off a station's lane put back in their rooms at `at` (each as it comes back, or all at once): no
/// longer carried, springing back to their size, the others carried still.
pub fn land_tiles(hits: Vec<Hit>, at: std::time::Instant) {
    AWAY_TILES.lock().unwrap().retain(|away| !hits.contains(away));
    let mut landed = LANDED_TILES.lock().unwrap();
    landed.retain(|(hit, when)| !hits.contains(hit) && when.elapsed() < LANDED_FOR);
    landed.extend(hits.into_iter().map(|hit| (hit, at)));
    tile_changed(true);
}

/// Things carried off a station's lane put back in their rooms as they were drawn coming there (each flown back, drawn
/// as its room draws it): no longer carried, drawn full at once, the others carried still.
pub fn settle_tiles(hits: &[Hit]) {
    AWAY_TILES.lock().unwrap().retain(|away| !hits.contains(away));
    LANDED_TILES.lock().unwrap().retain(|(hit, _)| !hits.contains(hit));
    tile_changed(true);
}

/// When the thing on a station's lane pressed as `hit` was last put back in its room, while it springs back to its size.
fn tile_landed(hit: Hit) -> Option<std::time::Instant> {
    LANDED_TILES.lock().unwrap().iter().find(|(landed, at)| *landed == hit && at.elapsed() < LANDED_FOR).map(|(_, at)| *at)
}

/// Whether things put back on a station's lane are springing back to their size still (what shows them is drawn on).
pub fn tile_landing() -> bool {
    LANDED_TILES.lock().unwrap().iter().any(|(_, at)| at.elapsed() < LANDED_FOR)
}

/// How the things on a station's lane are held as they are drawn now: what was drawn of them serves again while it is
/// the same (see `render::PanelLayers::draw_on`), drawn anew as one is held otherwise and as they spring back (since
/// the last was put back).
pub fn tiles_drawn() -> (u64, Option<std::time::Duration>) {
    let landed = LANDED_TILES.lock().unwrap().iter().map(|(_, at)| at.elapsed()).min();
    (tile_changes(), landed.filter(|since| *since < LANDED_FOR))
}

/// Held by a test that holds a thing on a station's lane: one at a time, as the pointer holds one.
#[cfg(test)]
pub static HOLDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The things carried off a station's lane, if any are.
pub fn away_tiles() -> Vec<Hit> {
    AWAY_TILES.lock().unwrap().clone()
}

/// How the thing on a station's lane pressed as `hit` is held to be dragged off it.
fn tile_held(hit: Hit) -> Held {
    if AWAY_TILES.lock().unwrap().contains(&hit) {
        Held::Away
    } else if *PRESSED_TILE.lock().unwrap() == Some(hit) {
        Held::Pressed
    } else {
        Held::Not
    }
}

/// The box a thing on a station's lane (pressed as `hit`) draws its picture in, of `face`: pressed, drawn in a little;
/// put back lately, as large as it has sprung back to by now, about its middle.
fn tile_face(hit: Hit, face: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = face;
    let k = match (tile_held(hit), tile_landed(hit)) {
        (Held::Pressed, _) => PRESSED_IN,
        (_, Some(at)) => landed_size(at),
        _ => 1.0,
    };
    let (dx, dy) = (w * (1.0 - k) / 2.0, h * (1.0 - k) / 2.0);
    (x + dx, y + dy, w - 2.0 * dx, h - 2.0 * dy)
}

/// A note stuck on the desktop as its page shows it (see `ui::note::paint_stuck`): its number (as a press on it names
/// it), its words, its colour, how long ago it was written, its file's name, and whether it is written in where it is
/// (see `written_in_place`).
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct StuckNote {
    number: u64,
    text: String,
    colour: crate::notes::Colour,
    when: String,
    name: String,
    written: bool,
}

/// A file come lately as its row shows it, or files come together (see `station::recent::listed`): what a press on it
/// finds, the day it came (as the rows are grouped), its name, where it came from and how large it is, how long ago,
/// its picture's file, and how many more files there are with it; whether it is pinned, and its tags. `dated`: when it
/// came with the day said (see `text::day_time`), for where no day is over it.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Lately {
    entry: crate::station::recent::Entry,
    day: &'static str,
    label: String,
    about: String,
    when: String,
    dated: String,
    path: std::path::PathBuf,
    more: usize,
    pinned: bool,
    tags: Vec<String>,
    group: Grouped,
}

/// The names of `tags` (those there are, in their order) that `ids` are.
fn tags_named(tags: &[crate::station::shelf::Tag], ids: &[u32]) -> Vec<String> {
    tags.iter().filter(|tag| ids.contains(&tag.id)).map(|tag| tag.name.clone()).collect()
}

/// The folder `path` is in, by its last two names ("Documents\Work").
fn folder_named(path: &std::path::Path) -> String {
    let folders: Vec<String> = path.parent().into_iter().flat_map(|parent| parent.components()).filter_map(|part| match part {
        std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
        _ => None,
    }).collect();
    folders[folders.len().saturating_sub(2)..].join("\\")
}

impl Lately {
    /// `came` as its row shows it, its tags of those there are (`tags`).
    fn of(came: &crate::station::recent::Came, tags: &[crate::station::shelf::Tag], lang: Lang, now: u64) -> Lately {
        let label = came.path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        // The folder it is in, and where it came from, where it says, and in which folder it is unless it is still in
        // Downloads.
        let folder = folder_named(&came.path);
        let from = match &came.site {
            // (Sent from a device nearby: by that, for the folder it is kept in is Glance's own.)
            _ if came.from.is_some() => format!("{} {}", lang.pick("来自", "from"), came.from.as_deref().unwrap_or_default()),
            Some(site) if came.downloaded => format!("{} {site}", lang.pick("来自", "from")),
            Some(site) => format!("{folder} · {} {site}", lang.pick("来自", "from")),
            None => folder,
        };
        Lately {
            entry: crate::station::recent::Entry::File(came.key),
            day: text::day_of(came.came_ms, now, lang),
            label,
            about: format!("{from} · {}", text::bytes(came.bytes as f64)),
            when: text::since(came.came_ms, now, lang),
            dated: text::day_time(came.came_ms, now, lang),
            path: came.path.clone(),
            more: 0,
            pinned: came.marks.pinned,
            tags: tags_named(tags, &came.marks.tags),
            group: Grouped::Alone,
        }
    }

    /// The files come together `files` (the newest first, all in one folder), as `filter` shows them: how many, and
    /// in which folder (named, and where it is, with how large they are together), when the newest came, and its
    /// picture; pinned where all of them are, and the tags all of them have.
    fn together(files: &[&crate::station::recent::Came], filter: crate::station::recent::Filter, tags: &[crate::station::shelf::Tag], lang: Lang, now: u64) -> Lately {
        let newest = files[0];
        let common: Vec<u32> = newest.marks.tags.iter().copied().filter(|tag| files.iter().all(|came| came.marks.tags.contains(tag))).collect();
        let name = newest.path.parent().and_then(|folder| folder.file_name()).map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let label = format!("{} {} · {name}", files.len(), lang.pick("个文件", "files"));
        let bytes: u64 = files.iter().map(|came| came.bytes).sum();
        Lately {
            entry: crate::station::recent::Entry::of_row(files, filter),
            day: text::day_of(newest.came_ms, now, lang),
            label,
            about: format!("{} · {}", folder_named(&newest.path), text::bytes(bytes as f64)),
            when: text::since(newest.came_ms, now, lang),
            dated: text::day_time(newest.came_ms, now, lang),
            path: newest.path.clone(),
            more: files.len() - 1,
            pinned: files.iter().all(|came| came.marks.pinned),
            tags: tags_named(tags, &common),
            group: Grouped::Holds { count: files.len(), unfolded: false },
        }
    }

    /// As a card shows it: its picture, its name, and when it came under it. As a line (`line`) shows it: where it came
    /// from under its name, and when it came at its end, its day said where none is over it (`dated`).
    fn tile(&self, line: bool, dated: bool) -> Tile {
        let when = if dated || self.pinned { &self.dated } else { &self.when };
        let (about, when) = if line { (&self.about, Some(when.clone())) } else { (&self.when, None) };
        Tile { id: 0, label: self.label.clone(), about: about.clone(), when, face: Face::Picture { path: self.path.clone(), more: self.more }, pinned: self.pinned, tags: self.tags.clone(), badge: None, part: None, group: self.group }
    }

    /// `row`, found under `filter` (see `station::recent::page`).
    fn row(row: &[&crate::station::recent::Came], filter: crate::station::recent::Filter, tags: &[crate::station::shelf::Tag], lang: Lang, now: u64) -> Lately {
        match row {
            [came] => Lately::of(came, tags, lang, now),
            together => Lately::together(together, filter, tags, lang, now),
        }
    }

    /// `row`, found under `filter`, and where it is files come together shown unfolded (see `station::run::Shown::
    /// unfolds_files`), each of them after it, as a row of its own under it.
    fn rows(row: &[&crate::station::recent::Came], filter: crate::station::recent::Filter, tags: &[crate::station::shelf::Tag], shown: &crate::station::run::Shown, lang: Lang, now: u64) -> Vec<Lately> {
        let mut first = Lately::row(row, filter, tags, lang, now);
        if row.len() < 2 || !shown.unfolds_files(row.iter().map(|came| &came.key)) {
            return vec![first];
        }
        first.group = Grouped::Holds { count: row.len(), unfolded: true };
        let under = row.iter().map(|came| Lately { group: Grouped::Within, ..Lately::of(came, tags, lang, now) });
        std::iter::once(first).chain(under).collect()
    }

    /// The page's rows of `files` (newest first) that `filter` takes, and how they are in groups, what is pinned of them
    /// `folded` away or not (see `station::recent::page`): the files of those come together that are unfolded each a
    /// row of its own under them.
    fn page(files: &[crate::station::recent::Came], filter: crate::station::recent::Filter, folded: bool, tags: &[crate::station::shelf::Tag], lang: Lang, now: u64) -> (Vec<Lately>, Groups) {
        let shown = crate::station::run::shown();
        let listed = crate::station::recent::page(files, filter, folded);
        let rows = |of: &[(crate::station::recent::Filter, Vec<&crate::station::recent::Came>)]| of.iter().flat_map(|(filter, row)| Lately::rows(row, *filter, tags, &shown, lang, now)).collect::<Vec<_>>();
        let first = rows(&listed.first);
        let under = first.len() - listed.first.len();
        let all = first.into_iter().chain(rows(&listed.rest)).collect();
        (all, Groups { under, ..Groups::of(&listed, folded) })
    }

    /// The page's rows of `files` (newest first) that `filter` takes, with no headings: all that is pinned first (the
    /// files of those come together that are unfolded each a row of its own under them).
    fn every(files: &[crate::station::recent::Came], filter: crate::station::recent::Filter, lang: Lang, now: u64) -> Vec<Lately> {
        let shown = crate::station::run::shown();
        crate::station::recent::page(files, filter, false).every().iter().flat_map(|(filter, row)| Lately::rows(row, *filter, &[], &shown, lang, now)).collect()
    }

    /// What `entry` is as its row shows it, `files` being the files come lately (see `station::recent::files_of`).
    fn entry(files: &[crate::station::recent::Came], entry: crate::station::recent::Entry, lang: Lang, now: u64) -> Option<Lately> {
        let filter = if let crate::station::recent::Entry::Burst(filter, _) = entry { filter } else { Default::default() };
        let row = crate::station::recent::files_of(files, entry);
        (!row.is_empty()).then(|| Lately::row(&row, filter, &[], lang, now))
    }
}

/// `name` (the whole of it) shown as `shown` for what `hit` finds: where it was shortened and `hit`'s box was just put
/// in `hits` (it shows), a mark after it that its name is shortened there (see `named`).
fn name_shown(hits: &mut Vec<HitBox>, hit: Hit, name: &str, shown: &str) {
    if shown == name {
        return;
    }
    let Some(&(x, y, w, h, last)) = hits.last() else { return };
    if last != hit {
        return;
    }
    hits.push((x, y, w, h, Hit::Shortened));
}

/// Where the thing `of` names is on the screen among `on_screen` (each thing drawn, as it was just drawn: see
/// `Hit::Pictured`), and whether it is drawn there by its picture alone (its name shown nowhere by it).
pub fn named_on_screen<R: Copy + PartialEq>(on_screen: &[(R, Hit)], of: naming::Named) -> Option<(R, bool)> {
    let at = on_screen.iter().find(|(_, hit)| of.names(*hit))?.0;
    Some((at, on_screen.iter().any(|(rect, hit)| *hit == Hit::Pictured && *rect == at)))
}

/// The whole name of what `hit` finds, where `hits` (as last drawn) show it shortened: said under it as the pointer
/// comes over it. (Its name as it is now, in `lang`: of the thing on the station, come lately or kept at hand that it
/// finds. None is kept of the names shown.)
pub fn named(hits: &[HitBox], hit: Hit, lang: Lang) -> Option<String> {
    let shortened = hits.windows(2).any(|pair| pair[0].4 == hit && pair[1].4 == Hit::Shortened && (pair[0].0, pair[0].1, pair[0].2, pair[0].3) == (pair[1].0, pair[1].1, pair[1].2, pair[1].3));
    if !shortened {
        return None;
    }
    match hit {
        Hit::Shelf(id) | Hit::Copied(id) => crate::station::run::shown().items.iter().find(|item| item.id == id).map(|item| Tile::of(item, &[], &crate::station::folder::Folder::own(), lang, 0).label),
        Hit::Part(id, at) => crate::station::run::shown().items.iter().find(|item| item.id == id).and_then(|item| Tile::part(item, at, &crate::station::folder::Folder::own(), lang)).map(|tile| tile.label),
        Hit::Recent(entry) => Lately::entry(&crate::station::recent::shown(), entry, lang, 0).map(|row| row.label),
        Hit::App(number) => crate::station::apps::numbered(number).and_then(|app| crate::station::apps::named().into_iter().find(|(_, target)| *target == app.target)).map(|(name, _)| name),
        _ => None,
    }
}

/// What `hit` (a thing on the station, one copied lately, a file come lately) is looked at as (see `ui::look`), its
/// tile at `from` on the screen (physical px): named, and said to be what, as its tile says, and what its buttons do.
/// None for anything else, or for one no longer there.
#[cfg(windows)]
pub fn looked_at(hit: Hit, from: Option<windows::Win32::Foundation::RECT>, lang: Lang) -> Option<crate::ui::look::Item> {
    use crate::station::run::{Ask, FilesAct};
    use crate::station::shelf::What;
    use crate::ui::look::{Item, Shows, Together};
    use crate::station::run::{Given, PartAct};
    let now = crate::station::now_ms();
    // (Files together: each by its name, given by itself as `given` says.)
    let named = |path: &std::path::Path| path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let shows_files = |paths: Vec<std::path::PathBuf>| match paths.as_slice() {
        [one] => Shows::File(one.clone()),
        _ => Shows::Files(paths.into_iter().map(|path| Together { name: named(&path), given: Given::Files(vec![path.clone()]), path }).collect()),
    };
    match hit {
        // Part of what a thing holds together: by itself, as it is given out.
        Hit::Part(id, at) => {
            let shown = crate::station::run::shown();
            let item = shown.items.iter().find(|item| item.id == id)?;
            let tile = Tile::part(item, at, &crate::station::folder::Folder::own(), lang)?;
            let Face::Picture { path, .. } = tile.face else { return None };
            Some(Item { key: hit.key(), title: tile.label, about: tile.about, shows: Shows::File(path), from, open: Some(Ask::Part(id, at, PartAct::Open)), copy: Some(Ask::Part(id, at, PartAct::Copy)), pastes: false, given: Some(Given::Part(id, at)) })
        }
        Hit::Shelf(id) | Hit::Copied(id) => {
            let shown = crate::station::run::shown();
            let item = shown.items.iter().find(|item| item.id == id)?;
            let folder = crate::station::folder::Folder::own();
            let tile = Tile::of(item, &[], &folder, lang, now);
            // (What it holds together, each its part, by the name it shows by.)
            if item.what.parts() > 1 {
                let parts = (0..item.what.parts()).filter_map(|at| Tile::part(item, at, &folder, lang).map(|part| (at, part)));
                let together = parts.filter_map(|(at, part)| match part.face {
                    Face::Picture { path, .. } => Some(Together { path, name: part.label, given: Given::Part(id, at) }),
                    _ => None,
                });
                return Some(Item { key: hit.key(), title: tile.label, about: tile.about, shows: Shows::Files(together.collect()), from, open: Some(Ask::Open(id)), copy: Some(Ask::Copy(id)), pastes: false, given: Some(Given::Item(id)) });
            }
            let (title, shows, pastes) = match &item.what {
                // (A file gone from where it was, by the copy kept of it, where one is. Whether it is gone as last looked
                // at, on a thread of its own, as its tile says: a drive slow to answer never holds the panel.)
                What::Files { paths, kept } => {
                    let gone = |path: &std::path::Path| crate::station::thumbs::looked(path) == Some(crate::station::thumbs::Looked::Gone);
                    let paths = paths
                        .iter()
                        .enumerate()
                        .map(|(at, path)| match kept.get(at).filter(|name| !name.is_empty() && gone(path)) {
                            Some(name) => folder.path(name),
                            None => path.clone(),
                        })
                        .collect();
                    (tile.label, shows_files(paths), false)
                }
                What::Text { text } => (lang.pick("文字", "Text").to_string(), Shows::Words(text.clone()), true),
                What::Link { url } => (tile.label, Shows::Words(url.clone()), false),
                What::Picture { file, name } => (picture_named(name, lang), Shows::File(folder.path(file)), false),
                What::Saved { file, words: true, .. } => (lang.pick("文字", "Text").to_string(), Shows::Kept(folder.path(file)), true),
                What::Saved { file, name, words: false } => (name.clone(), Shows::File(folder.path(file)), false),
                What::Came { files } => (tile.label, shows_files(crate::station::shelf::entries(files).iter().map(|entry| entry_path(&folder, entry)).collect()), false),
            };
            // (Dragged off as the station gives it, a file it keeps by the name it came by.)
            let given = matches!(shows, Shows::File(_) | Shows::Files(_)).then_some(Given::Item(id));
            Some(Item { key: hit.key(), title, about: tile.about, shows, from, open: Some(if pastes { Ask::PasteOut(id) } else { Ask::Open(id) }), copy: Some(Ask::Copy(id)), pastes, given })
        }
        Hit::Recent(entry) => {
            let paths = crate::station::recent::paths_of(entry)?;
            let row = Lately::entry(&crate::station::recent::shown(), entry, lang, now)?;
            let (title, about) = (row.label, row.about);
            Some(Item { key: hit.key(), title, about, shows: shows_files(paths.clone()), from, open: Some(Ask::Files(paths.clone(), FilesAct::Open)), copy: Some(Ask::Files(paths.clone(), FilesAct::Copy(Some(entry)))), pastes: false, given: Some(Given::Files(paths)) })
        }
        _ => None,
    }
}

/// Where one of the files sent from devices nearby is as it is shown (see `shelf::entries`): a file by itself, as it is
/// kept, a folder where it is given out.
fn entry_path(folder: &crate::station::folder::Folder, entry: &crate::station::shelf::Entry) -> std::path::PathBuf {
    match entry {
        crate::station::shelf::Entry::File(arrived) => folder.path(&arrived.file),
        crate::station::shelf::Entry::Folder { name, files } => folder.sent_folder_path(&files[0].file, name),
    }
}

/// How the station's things are laid out: as `ShelfView` says, or (a small lane) in one row of pictures, named.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Shows {
    View(ShelfView),
    Row,
}

/// A thing on the station as its tile shows it: its number, its name, what it is and when it came (said under it, its
/// tags before that; in a line, when it came at its end, where it has that apart), its face, and whether it is pinned.
#[derive(Clone, Debug, PartialEq, Hash)]
pub struct Tile {
    id: u64,
    label: String,
    about: String,
    when: Option<String>,
    face: Face,
    pinned: bool,
    tags: Vec<String>,
    /// The mark of the device nearby it came from (or comes from), where it did.
    badge: Option<Icon>,
    /// Its place among what the thing `id` holds together, where it is part of it, shown under it (see `Tile::part`).
    part: Option<usize>,
    group: Grouped,
}

/// How a thing shown is of what holds things together (see `station::shelf::What::parts`): it is not; it holds them,
/// so many, shown under it (`unfolded`) or not, its count pressed to show them or not (see `Hit::Unfold`); it is one
/// of them, shown under what holds them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Grouped {
    #[default]
    Alone,
    Holds { count: usize, unfolded: bool },
    Within,
}

/// The mark of a device nearby of the kind `kind` (as LocalSend names kinds): a phone's, else a computer's.
pub(crate) fn device_mark(kind: Option<&str>) -> Icon {
    if kind == Some("mobile") { Icon::Smartphone } else { Icon::Monitor }
}

/// What a tile shows: a file's picture as Explorer shows it (with how many more files there are with it), the
/// first lines of text, or a web address's mark.
#[derive(Clone, Debug, PartialEq, Hash)]
enum Face {
    Picture { path: std::path::PathBuf, more: usize },
    Text(String),
    Link,
    /// What a device nearby is sending, as it comes: how much of it has (in thousandths).
    Receiving { per_mille: u16 },
}

/// What a picture the station keeps is called: the name it was given, else what it is.
pub fn picture_named(name: &str, lang: Lang) -> String {
    if name.is_empty() { lang.pick("图片", "Picture").into() } else { name.to_string() }
}

impl Tile {
    /// `item` as its tile shows it (its tags of those there are, `tags`, its own files in `folder`), `now` (ms since 1970).
    fn of(item: &crate::station::shelf::Item, tags: &[crate::station::shelf::Tag], folder: &crate::station::folder::Folder, lang: Lang, now: u64) -> Tile {
        use crate::station::shelf::What;
        let (label, kind, face) = match &item.what {
            What::Files { paths, kept } => {
                // (A file gone from where it was, by its copy where one is kept. Whether it is gone as last looked at,
                // on a thread of its own: a drive slow to answer, one on the network gone, never holds the drawing.)
                let gone = |path: &std::path::Path| crate::station::thumbs::looked(path) == Some(crate::station::thumbs::Looked::Gone);
                let first = match kept.first().filter(|name| !name.is_empty() && paths.first().is_some_and(|path| gone(path))) {
                    Some(name) => folder.path(name),
                    None => paths.first().cloned().unwrap_or_default(),
                };
                let name = paths.first().and_then(|path| path.file_name()).map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                // (All gone, with no copy kept of any: said so, as nothing of them can be given again.)
                let lost = !paths.is_empty() && paths.iter().enumerate().all(|(at, path)| gone(path) && kept.get(at).is_none_or(|name| name.is_empty()));
                let kind = match (paths.len(), lost) {
                    (1, false) => lang.pick("文件", "File").to_string(),
                    (1, true) => lang.pick("文件已不存在", "File no longer exists").to_string(),
                    (n, false) => format!("{n} {}", lang.pick("个文件", "files")),
                    (n, true) => format!("{n} {}", lang.pick("个文件已不存在", "files no longer exist")),
                };
                // (Sent from a device nearby to the folder chosen for them: from whom said with it.)
                let kind = match &item.from {
                    Some(device) => format!("{kind} · {} {}", lang.pick("来自", "from"), device.alias),
                    None => kind,
                };
                (name, kind, Face::Picture { path: first, more: paths.len().saturating_sub(1) })
            }
            What::Text { text } => (
                text.split_whitespace().collect::<Vec<_>>().join(" "),
                format!("{} {}", text.chars().filter(|c| !c.is_whitespace()).count(), lang.pick("字", "characters")),
                Face::Text(text.lines().filter(|line| !line.trim().is_empty()).take(FACE_LINES).collect::<Vec<_>>().join("\n")),
            ),
            What::Link { url } => (url.split("://").nth(1).unwrap_or(url).trim_end_matches('/').to_string(), lang.pick("链接", "Link").into(), Face::Link),
            What::Picture { file, name } => (picture_named(name, lang), lang.pick("图片", "Picture").into(), Face::Picture { path: folder.path(file), more: 0 }),
            What::Saved { file, name, words } => (name.clone(), if *words { lang.pick("文字", "Text") } else { lang.pick("文件", "File") }.into(), Face::Picture { path: folder.path(file), more: 0 }),
            // (Where they came from said with what they are: a folder sent, as that folder.)
            What::Came { files } => {
                use crate::station::shelf::Entry;
                let entries = crate::station::shelf::entries(files);
                let all_files = entries.iter().all(|entry| matches!(entry, Entry::File(_)));
                let count = match (entries.as_slice(), all_files) {
                    ([Entry::Folder { .. }], _) => lang.pick("文件夹", "Folder").to_string(),
                    ([_], _) => lang.pick("文件", "File").to_string(),
                    (all, true) => format!("{} {}", all.len(), lang.pick("个文件", "files")),
                    (all, false) => format!("{} {}", all.len(), lang.pick("项", "items")),
                };
                let kind = match &item.from {
                    Some(device) => format!("{count} · {} {}", lang.pick("来自", "from"), device.alias),
                    None => count,
                };
                let label = match entries.first() {
                    Some(Entry::File(arrived)) => arrived.name.clone(),
                    Some(Entry::Folder { name, .. }) => name.to_string(),
                    None => String::new(),
                };
                let path = entries.first().map_or_else(Default::default, |entry| entry_path(folder, entry));
                (label, kind, Face::Picture { path, more: entries.len().saturating_sub(1) })
            }
        };
        let about = format!("{kind} · {}", text::since(item.added_ms, now, lang));
        Tile { id: item.id, label, about, when: None, face, pinned: item.pinned, tags: tags_named(tags, &item.tags), badge: item.from.as_ref().map(|device| device_mark(device.kind.as_deref())), part: None, group: Grouped::Alone }
    }

    /// Part `at` of what `item` holds together (see `station::shelf::What::parts`; its own files in `folder`) as its
    /// tile shows it under it: its name, what it is (a file, a folder), its picture (a
    /// file gone from where it was, by its copy kept). None where it holds no such part.
    fn part(item: &crate::station::shelf::Item, at: usize, folder: &crate::station::folder::Folder, lang: Lang) -> Option<Tile> {
        use crate::station::shelf::{Entry, What};
        if item.what.parts() < 2 {
            return None;
        }
        let (label, path) = match &item.what {
            What::Files { paths, kept } => {
                let path = paths.get(at)?;
                let gone = crate::station::thumbs::looked(path) == Some(crate::station::thumbs::Looked::Gone);
                let face = match kept.get(at).filter(|name| gone && !name.is_empty()) {
                    Some(name) => folder.path(name),
                    None => path.clone(),
                };
                (path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned()), face)
            }
            What::Came { files } => {
                let entries = crate::station::shelf::entries(files);
                let entry = entries.get(at)?;
                let label = match entry {
                    Entry::File(arrived) => arrived.name.clone(),
                    Entry::Folder { name, .. } => name.to_string(),
                };
                (label, entry_path(folder, entry))
            }
            What::Text { .. } | What::Link { .. } | What::Picture { .. } | What::Saved { .. } => return None,
        };
        let about = if crate::station::thumbs::looked(&path) == Some(crate::station::thumbs::Looked::Folder) { lang.pick("文件夹", "Folder") } else { lang.pick("文件", "File") };
        Some(Tile { id: item.id, label, about: about.to_string(), when: None, face: Face::Picture { path, more: 0 }, pinned: false, tags: Vec::new(), badge: None, part: Some(at), group: Grouped::Within })
    }

    /// `tile`, of `item`, as what it holds together shows with it (see `Grouped`): told how many it holds, and where they
    /// are `unfolded`, each of them after it (see `part`). What holds one is alone.
    fn with_parts(mut tile: Tile, item: &crate::station::shelf::Item, unfolded: bool, folder: &crate::station::folder::Folder, lang: Lang) -> Vec<Tile> {
        let count = item.what.parts();
        if count < 2 {
            return vec![tile];
        }
        tile.group = Grouped::Holds { count, unfolded };
        let parts = (0..count).filter(|_| unfolded).filter_map(|at| Tile::part(item, at, folder, lang));
        std::iter::once(tile).chain(parts).collect()
    }

    /// What a press on it finds: a thing on the station or copied lately as `whole` finds it by its number (see
    /// `Hit::Shelf`, `Hit::Copied`), or part of one (see `Hit::Part`).
    fn pressed(&self, whole: fn(u64) -> Hit) -> Hit {
        match self.part {
            Some(at) => Hit::Part(self.id, at),
            None => whole(self.id),
        }
    }

    /// What a device nearby is sending (`receiving`), as its tile shows it while it comes: named as its first file, how
    /// much of it has come, its mark of the device.
    fn receiving(receiving: &crate::nearby::Receiving, lang: Lang) -> Tile {
        let done = if receiving.of == 0 { 0.0 } else { (receiving.done as f64 / receiving.of as f64).clamp(0.0, 1.0) };
        let label = match receiving.files.as_slice() {
            [one] => one.name.clone(),
            [first, ..] => match lang {
                Lang::Zh => format!("{} 等 {} 项", first.name, receiving.files.len()),
                Lang::En => format!("{} and {} more", first.name, receiving.files.len() - 1),
            },
            [] => String::new(),
        };
        let about = format!("{} · {}%", lang.pick("正在接收", "Receiving"), (done * 100.0).floor());
        Tile { id: 0, label, about, when: None, face: Face::Receiving { per_mille: (done * 1000.0) as u16 }, pinned: false, tags: Vec::new(), badge: Some(device_mark(receiving.from.kind.as_deref())), part: None, group: Grouped::Alone }
    }
}

/// How many of a text's lines its tile keeps to show (more than the largest face holds rows, that one left off is
/// known of by the ellipsis on the last).
const FACE_LINES: usize = 16;

/// What a note stuck on the desktop is shown as: a lane of this name and its file's (see `stuck_note_lane`).
pub const STUCK_NOTE_LANE: &str = "note:";

/// How tall the room under a whole notes lane's head is, and a small lane's.
const NOTES_TALL: f32 = 250.0;
const NOTE_SMALL: f32 = 64.0;
/// A note's title strip in the deck, a row of the list, a small card.
const NOTE_STRIP: f32 = 30.0;
const NOTE_ROW: f32 = 40.0;
const NOTE_CARD: f32 = 104.0;
/// The gap between the cards, two across.
const NOTE_CARDS_GAP: f32 = 8.0;
/// How far a note's strip in the deck is lifted under the pointer (DIPs).
const NOTE_LIFT: f32 = 3.0;
/// How many of a note's lines after its title its card in the notes' lane is given.
const NOTE_CARD_LINES: usize = 6;

/// The notes' lane: whole (`full`), its name and how many there are, the menu of how they show and a new note, over
/// them as they show; else the last written alone.
fn notes_lane(full: bool, lang: Lang) -> Vec<Block> {
    let now = crate::station::now_ms();
    let notes: Vec<NoteCard> = crate::notes::listed().iter().map(|note| note_card(note, lang, now, NOTE_CARD_LINES)).collect();
    // (The number alone, as the station's count is.)
    let count = match notes.len() {
        0 => String::new(),
        n => n.to_string(),
    };
    let view = crate::notes::view();
    if full {
        vec![head(lang.pick("便签", "Notes"), count, "", false), Block::Notes { notes, view, tall: NOTES_TALL }]
    } else {
        vec![head(lang.pick("便签", "Notes"), count, "", false), Block::Notes { notes: notes.into_iter().take(1).collect(), view: crate::settings::NotesView::Deck, tall: NOTE_SMALL }]
    }
}

/// `note` as its card shows it, with up to `lines` of its lines after its title.
fn note_card(note: &crate::notes::Note, lang: Lang, now: u64, lines: usize) -> NoteCard {
    let read = crate::notes::markdown::plain_lines(&note.text);
    let title = read.first().map_or(lang.pick("无标题", "Untitled"), String::as_str);
    NoteCard {
        number: crate::notes::number_of(&note.name),
        // (A conflict's copy said to be one: its words, and so its title, are those of the note it was kept apart from.)
        title: format!(
            "{}{}",
            title,
            if crate::notes::is_apart(&note.name) { lang.pick("（冲突副本）", " (conflicted copy)") } else { "" }
        ),
        lines: read.iter().skip(1).take(lines).cloned().collect(),
        when: text::since(note.stamp.written_ms, now, lang),
        colour: note.colour,
        held: held(crate::notes::number_of(&note.name)),
    }
}

/// The note numbered `number` as its card on the panel shows it (in its lane's cards: as many of its lines), in the box
/// (`x`, `y`, `w`, `h`), held by nothing: as it is carried off the panel (see `widget`). Nothing where it is gone.
pub(crate) fn paint_carried_card(frame: &dyn Canvas, scene: &Scene, number: u64, room: (f32, f32, f32, f32)) {
    let shown = crate::notes::shown();
    let Some(note) = shown.iter().find(|note| crate::notes::number_of(&note.name) == number) else { return };
    let card = NoteCard { held: Held::Not, ..note_card(note, scene.lang, crate::station::now_ms(), NOTE_CARD_LINES) };
    paint_note_card(frame, scene, &card, room, false);
}

/// A note stuck on the desktop (`name`, its file's): its page as it is written in (see `ui::note::paint_stuck`), so that
/// written in where it is, it looks as it did. None where the note is gone.
fn stuck_note_lane(name: &str, lang: Lang) -> Option<Vec<Block>> {
    let shown = crate::notes::shown();
    let note = shown.iter().find(|note| note.name == name)?;
    Some(vec![stuck_note(note, lang, crate::station::now_ms())])
}

/// The note `note` stuck on the desktop, as it is drawn (see `stuck_note_lane`) at `now`.
fn stuck_note(note: &crate::notes::Note, lang: Lang, now: u64) -> Block {
    let written = IN_PLACE.with_borrow(|names| names.contains(&note.name));
    Block::StuckNote(StuckNote { number: crate::notes::number_of(&note.name), text: note.text.clone(), colour: note.colour, when: text::since(note.stamp.written_ms, now, lang), name: note.name.clone(), written })
}

/// How large a note stuck on the desktop is made where it is not stuck from its page (DIPs): its page's width beside
/// the panel, room to write in under its head and over its foot.
pub const STUCK_NOTE: (f32, f32) = (360.0, 320.0);

/// The least a note stuck on the desktop is made (DIPs): its head, a few lines, its foot.
pub const STUCK_NOTE_LEAST: (f32, f32) = (220.0, 180.0);

/// A note's colour's mark: its dot (chart paper's, a list's), its band (Windows 11's), its page's.
pub(crate) fn note_colour(colour: crate::notes::Colour) -> Color {
    use crate::notes::Colour;
    match colour {
        Colour::Blue => Color::hex(0x5B8DEF, 1.0),
        Colour::Yellow => Color::hex(0xE8B64A, 1.0),
        Colour::Green => Color::hex(0x4FBF82, 1.0),
        Colour::Pink => Color::hex(0xEF7AA5, 1.0),
        Colour::Purple => Color::hex(0x9B7BF0, 1.0),
        Colour::Grey => Color::hex(0x8E949C, 1.0),
    }
}

/// A note's colour as a pane of coloured glass (glass's cards: the swatches of alexko0421/glass-card, MIT): its tint,
/// laid over what it frosts `GLASS_TINT` strong, and the ink written on it in the light (a deep shade of the tint).
fn note_glass(colour: crate::notes::Colour) -> (Color, Color) {
    use crate::notes::Colour;
    let (tint, ink) = match colour {
        Colour::Blue => (0x3769F5, 0x18428E),
        Colour::Yellow => (0xF2F766, 0x5A5E12),
        Colour::Green => (0x68BD81, 0x1F5E33),
        Colour::Pink => (0xEE556D, 0x881D2D),
        Colour::Purple => (0x9B38EC, 0x4A1478),
        Colour::Grey => (0x3A3F4A, 0x15181E),
    };
    (Color::hex(tint, 1.0), Color::hex(ink, 1.0))
}

/// How strong a glass note's tint is over what it frosts. (In the dark as in the light, over a pane of light of its own:
/// see `note_light`; over the dark sheet alone, its colours went deep and muddy.)
fn glass_tint(_dark: bool) -> f32 {
    0.58
}

/// What a glass note's tint lies over in the dark, that it have the colours it has in the light: a pane of white as
/// much as the light sheet shows under it.
fn note_light(dark: bool) -> Option<Color> {
    dark.then(|| Color::hex(0xFFFFFF, 0.55))
}

/// How blurred what lies under a glass note shows through it (DIPs).
const NOTE_FROST: f32 = 7.0;

/// What is written on a note's card in `theme`: its title's, its words', and the faint (when it was written). On glass
/// the tint's ink (white in the dark); else the skin's own.
pub(crate) fn note_inks(theme: &Theme, colour: crate::notes::Colour) -> (Color, Color, Color) {
    match theme.skin {
        Skin::Glass => {
            let ink = note_glass(colour).1;
            (ink, ink.alpha(0.84), ink.alpha(0.7))
        }
        _ => (theme.text, theme.text2, theme.text3),
    }
}

/// Windows 11's note card's ground: its sheet, so much of the note's colour in it.
fn fluent_note_ground(theme: &Theme, colour: crate::notes::Colour) -> Color {
    let mark = note_colour(colour);
    let sheet = if theme.dark { Color::hex(0x282A2E, 1.0) } else { Color::hex(0xFAFBFC, 1.0) };
    let k = 0.16;
    Color { r: sheet.r + (mark.r - sheet.r) * k, g: sheet.g + (mark.g - sheet.g) * k, b: sheet.b + (mark.b - sheet.b) * k, a: 0.94 }
}

/// What lies under a pane of glass, drawn (see `Canvas::frosted`).
type Under<'a> = &'a dyn Fn(&dyn Canvas);

/// A note's card at (`x`, `y`), `w` × `h`, its corners rounded by `radius`, as its skin draws it, `lit` under the
/// pointer:
/// - glass a pane of the note's coloured glass, frosting what `below` draws (the cards it lies over: none, where it
///   lies over none), a soft white rim round it, its shadow under it; `plain` (drawn as what another frosts) its tint
///   alone, as a pane under another shows through it;
/// - Windows 11 its sheet a little of its colour, ruled round, a band of the colour along its top;
/// - chart paper what lies on its sheet (the station's things' plates), ruled round; its colour a dot by its title
///   (see `note_dot`).
///
/// Its shadow on the sheet, its ground of its colour (see `note_card_fill`), its rim (see `note_card_rim`). `plain`
/// (under another in a deck), on glass its colour alone.
#[allow(clippy::too_many_arguments)]
fn note_card_ground(frame: &dyn Canvas, theme: &Theme, colour: crate::notes::Colour, (x, y, w, h): (f32, f32, f32, f32), radius: f32, lit: bool, plain: bool, below: Option<Under>) {
    let glass = theme.skin == Skin::Glass;
    if !plain {
        let shade = if theme.dark { 2.5 } else { 1.0 };
        match theme.skin {
            Skin::Glass => {
                frame.shadow(Color::hex(0, (if lit { 0.06 } else { 0.035 }) * shade), x, y, w, h, radius, 12.0, 8.0);
                frame.shadow(Color::hex(0, 0.045 * shade), x, y, w, h, radius, 3.0, 2.0);
            }
            // (A soft shadow under it, as Windows 11's cards on a sheet have, and as it needs stuck on the desktop.)
            Skin::Fluent => frame.shadow(Color::hex(0, if theme.dark { 0.3 } else { 0.08 }), x, y, w, h, radius, 4.0, 2.0),
            Skin::Paper => {}
        }
    }
    note_card_fill(frame, theme, colour, (x, y, w, h), radius, below.filter(|_| !plain));
    if !(plain && glass) {
        note_card_rim(frame, theme, colour, (x, y, w, h), radius, lit);
    }
}

/// A note's card's ground: glass's its coloured glass (the desktop frosted under it by `below`), Windows 11's its
/// sheet a little of the colour, the band of it along its top; chart paper's its paper, opaque as an index card is.
fn note_card_fill(frame: &dyn Canvas, theme: &Theme, colour: crate::notes::Colour, (x, y, w, h): (f32, f32, f32, f32), radius: f32, below: Option<Under>) {
    match theme.skin {
        Skin::Glass => {
            if let Some(below) = below {
                frame.frosted(x, y, w, h, radius, NOTE_FROST, below);
            }
            if let Some(light) = note_light(theme.dark) {
                frame.fill_rounded(light, x, y, w, h, radius);
            }
            frame.fill_rounded(note_glass(colour).0.alpha(glass_tint(theme.dark)), x, y, w, h, radius);
        }
        Skin::Fluent => {
            frame.fill_rounded(fluent_note_ground(theme, colour), x, y, w, h, radius);
            frame.clip(x, y, w, 4.0);
            frame.fill_rounded(note_colour(colour), x, y, w, h.min(2.0 * radius + 4.0), radius);
            frame.unclip();
        }
        Skin::Paper => frame.fill_rounded(over(theme.paper, theme.track), x, y, w, h, radius),
    }
}

/// The gap between a lane's pages side by side as they are turned, and between them and its edge (see `page_place`).
const PAGE_GAP: f32 = 10.0;

/// Where a lane's page is drawn, `off` pages from where the lane is turned to (the lane `wide` across): how large (of
/// the lane), how far along it its left edge is, and how much of it shows. Each page whole within the lane all the
/// while: the one turned from going smaller to one side as the one turned to comes up from nothing at the other,
/// at that edge; half way, the two side by side, as large as two go in it with the gap between them and
/// round them; then the one turned from going to nothing by its edge as the one turned to comes to the middle, whole.
/// (Slid in from past the lane's edge, a page was cut off there, or faded to nothing before it was in.)
fn page_place(wide: f32, off: f32) -> (f32, f32, f32) {
    let (far, side) = (off.abs().min(1.0), off.signum());
    // Its left and right edges half way: its half of the lane, the gap round it.
    let half = ((wide - 3.0 * PAGE_GAP) / 2.0).max(0.0);
    let (left, right) = if side > 0.0 { (wide - PAGE_GAP - half, wide - PAGE_GAP) } else { (PAGE_GAP, PAGE_GAP + half) };
    let (left, right, shows) = if far <= 0.5 {
        // From the whole lane to its half.
        let t = far / 0.5;
        (left * t, wide + (right - wide) * t, 1.0)
    } else {
        // From its half to nothing at the lane's edge (the gap between it and the other page opening as they go).
        let t = (far - 0.5) / 0.5;
        if side > 0.0 { (left + (wide - left) * t, right + (wide - right) * t, 1.0 - t) } else { (left * (1.0 - t), right * (1.0 - t), 1.0 - t) }
    };
    ((right - left) / wide, left, shows)
}

/// A note's card's rim: glass's soft white, brighter under the pointer; Windows 11's a rule, the note's colour under
/// the pointer; chart paper's ruled round in the sheet's ink, as chart paper's rules are (and lit all over).
fn note_card_rim(frame: &dyn Canvas, theme: &Theme, colour: crate::notes::Colour, (x, y, w, h): (f32, f32, f32, f32), radius: f32, lit: bool) {
    match theme.skin {
        Skin::Glass => {
            let rim = match (theme.dark, lit) {
                (false, false) => 0.65,
                (false, true) => 0.9,
                (true, false) => 0.22,
                (true, true) => 0.45,
            };
            frame.stroke_rounded(Fill::Solid(Color::hex(0xFFFFFF, rim)), x, y, w, h, radius, 1.5);
        }
        Skin::Fluent => frame.stroke_rounded(Fill::Solid(if lit { note_colour(colour).alpha(0.8) } else { theme.rule }), x, y, w, h, radius, if lit { 1.5 } else { 1.0 }),
        Skin::Paper => {
            frame.stroke_rounded(Fill::Solid(theme.stroke), x, y, w, h, radius, 1.0);
            if lit {
                frame.fill_rounded(theme.hover, x, y, w, h, radius);
            }
        }
    }
}

/// A note's page (`width` × `height`, on the skin's sheet) of its colour as its card on the panel is: glass's a pane of
/// its coloured glass (the desktop frosted under it by the sheet), its soft white rim round it; Windows 11's its sheet
/// a little of the colour, ruled round; chart paper's its paper.
pub(crate) fn note_page(frame: &dyn Canvas, theme: &Theme, colour: crate::notes::Colour, (x, y, width, height): (f32, f32, f32, f32)) {
    match theme.skin {
        Skin::Glass => {
            // (Lighter than its card: over a page's breadth the card's own reads as a sheet of paint, the desktop frosted
            // under it no longer seen through; at half of it, it read as another colour.)
            // (No rim of its own: the sheet's is round it, the two a thick frame.)
            // (In the dark, less of the pane of light under it than a card has: its words, the skin's light ones, read
            // on it; with more, a light colour's page, yellow's, came to a middle grey no words read well on.)
            if let Some(light) = note_light(theme.dark) {
                frame.fill_rounded(light.alpha(0.2), x, y, width, height, theme.radius);
            }
            frame.fill_rounded(note_glass(colour).0.alpha(glass_tint(theme.dark) * 0.45), x, y, width, height, theme.radius);
        }
        // Windows 11's: its acrylic through it, a little of the note's colour over it, the band of it along its top
        // its card has (near opaque, the acrylic was lost and the card's band with it).
        Skin::Fluent => {
            frame.fill_rounded(note_colour(colour).alpha(if theme.dark { 0.1 } else { 0.08 }), x, y, width, height, theme.radius);
            frame.clip(x, y, width, 4.0);
            frame.fill_rounded(note_colour(colour), x, y, width, 2.0 * theme.radius + 4.0, theme.radius);
            frame.unclip();
        }
        Skin::Paper => {}
    }
}

/// `top` laid over `under` (an opaque colour): the opaque colour they make.
pub(crate) fn over(under: Color, top: Color) -> Color {
    let mix = |a: f32, b: f32| a + (b - a) * top.a;
    Color { r: mix(under.r, top.r), g: mix(under.g, top.g), b: mix(under.b, top.b), a: 1.0 }
}

/// A note's colour as a dot, its middle at (`x` + its radius, `middle`); the room it takes before its title.
fn note_dot(frame: &dyn Canvas, colour: crate::notes::Colour, x: f32, middle: f32) -> f32 {
    frame.fill_circle(note_colour(colour), Point { x: x + 3.5, y: middle }, 3.5);
    15.0
}

/// How round a note's card's corners are in `theme`: glass's round (its panes'), Windows 11's a little, chart paper's
/// a little more (the owner's: its square ones too stark).
pub(crate) fn note_radius(theme: &Theme, small: bool) -> f32 {
    match theme.skin {
        // (Concentric with the lane's corners near them, as the lane's padding leaves them, a little rounder for the
        // deck's large card; see `plate_round`.)
        Skin::Glass => if small { 10.0 } else { 12.0 },
        Skin::Fluent => 6.0,
        Skin::Paper => 6.0,
    }
}

/// The notes (see `Block::Notes`) from (`left`, `top`), `width` across, in room `tall` high, as `view` lays them out:
/// pressed, each is opened beside.
#[allow(clippy::too_many_arguments)]
fn paint_notes(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), notes: &[NoteCard], view: crate::settings::NotesView, tall: f32, hits: &mut Vec<HitBox>) {
    use crate::settings::NotesView;
    let theme = scene.theme;
    let lang = scene.lang;
    if notes.is_empty() {
        let middle = top + tall / 2.0;
        frame.icon(Icon::File, Point { x: left + width / 2.0, y: middle - 12.0 }, 20.0, theme.text3);
        centred(frame, lang.pick("还没有便签", "No notes yet"), theme.small, theme.text2, left, middle + 4.0, width);
        return;
    }
    let lit = |at: usize| notes.get(at).is_some_and(|note| scene.hover == Some(Hit::Note(note.number)));
    let bold = |font: Font, weight: f32| Font { weight, ..font };
    // (Chart paper's colour a dot by the title; glass's card is of it, Windows 11's banded in it.)
    let dotted = theme.skin == Skin::Paper;
    let dot = |frame: &dyn Canvas, note: &NoteCard, x: f32, y: f32| if dotted { note_dot(frame, note.colour, x, y) } else { 0.0 };
    // (Under Windows 11's band, what is on its card a little lower.)
    let banded = if theme.skin == Skin::Fluent { 2.0 } else { 0.0 };
    let inset = 14.0;
    // (Glass's cards' shadows reach past them: room for them either side, and under.)
    let reach = if theme.skin == Skin::Glass { 12.0 } else { 4.0 };
    frame.clip(left - reach, top - 2.0, width + 2.0 * reach, tall + reach);
    match view {
        NotesView::Deck => {
            // The others' titles as the tops of cards stacked over the last written, each lying over the one before
            // it (a strip of each shows; on glass, the one under showing through it), as many as leave it a card's
            // room, the rest scrolled to; the last written whole at the foot.
            let others = notes.len() - 1;
            let room = (others as f32 * NOTE_STRIP).min((tall - NOTE_CARD).max(0.0));
            let (most, scroll) = notes_scroll(scene, others as f32 * NOTE_STRIP, room);
            let radius = note_radius(theme, false);
            // (As tall as reaches under the next: its foot hidden there, as a card's in a stack.)
            let foot = radius + 6.0;
            // (Under the pointer, a strip lifted a little from the deck, easing up and back: as far up as its thumb's ease
            // has come, of the way.)
            let lift = |at: usize| NOTE_LIFT * ((scene.thumbs.of(Hit::Note(notes[at].number)) - 1.0) / (super::thumb::OVER - 1.0)).clamp(0.0, 1.0);
            let strip_y = |at: usize| top + (at - 1) as f32 * NOTE_STRIP - scroll - lift(at);
            // (The strips cut off where they scroll out at the top only: their feet, and their shadows, reach on under
            // the last written, which shows the last of them through it on glass.)
            let (side, under_room) = (12.0, room + foot + 12.0);
            let shows = |at: usize| strip_y(at) + NOTE_STRIP >= top && strip_y(at) <= top + room;
            // On glass, each the narrower the farther back it lies (by so much a strip it is above the last written,
            // so as it scrolls too), as a stack drawn away: its sides inside the corners of the one over it. Of the
            // same width, a card under showed sharp in the corners of the one over it and blurred under it, broken
            // off at its edge.
            // (Chart paper's index cards so too, a little more: of one width and ruled alike, they read as rows.)
            let recede = match theme.skin {
                Skin::Glass => radius * 2.0 / 3.0,
                Skin::Paper => 8.0,
                Skin::Fluent => 0.0,
            };
            let across = |at: usize| {
                let back = recede * ((top + room - strip_y(at)) / NOTE_STRIP).max(0.0);
                (left + back, width - 2.0 * back)
            };
            let strip = |frame: &dyn Canvas, at: usize, plain: bool| {
                let note = &notes[at];
                let y = strip_y(at);
                // What it lies over: the strips before it, as they show.
                let under = |frame: &dyn Canvas| {
                    frame.clip(left - side, top - 2.0, width + 2.0 * side, under_room);
                    for below in (1..at).filter(|below| shows(*below) && notes[*below].held != Held::Away) {
                        let (x, w) = across(below);
                        note_card_ground(frame, theme, notes[below].colour, (x, strip_y(below), w, NOTE_STRIP + foot), radius, false, true, None);
                    }
                    frame.unclip();
                };
                let (x, w) = across(at);
                if note.held == Held::Away {
                    if !plain {
                        held_room(frame, theme, Held::Away, (x, y, w, NOTE_STRIP), radius);
                    }
                    return;
                }
                note_card_ground(frame, theme, note.colour, (x, y, w, NOTE_STRIP + foot), radius, !plain && lit(at), plain, (at > 1).then_some(&under as Under));
                let (title_ink, _, faint) = note_inks(theme, note.colour);
                let middle = y + NOTE_STRIP / 2.0 + banded;
                let when_w = frame.measure(&note.when, theme.small);
                let lead = dot(frame, note, x + inset, middle);
                let room_w = w - inset - lead - when_w - 24.0;
                let title = bold(theme.body, 600.0);
                frame.text(&fitted(frame, &note.title, title, room_w), title, title_ink, x + inset + lead, frame.line_top(title, middle), room_w, Align::Start);
                frame.text(&note.when, theme.small, faint, x, frame.line_top(theme.small, middle), w - 14.0, Align::End);
            };
            frame.clip(left - side, top - 2.0, width + 2.0 * side, under_room);
            for at in (1..notes.len()).filter(|at| shows(*at)) {
                // On glass, up to the pane lying on it: under that it is seen only through it, frosted, not sharp. (The
                // others' cards hide what they lie on, and in their corners it shows, as a stack's does.)
                let covered = if at + 1 < notes.len() { strip_y(at + 1) } else { top + room };
                if theme.skin == Skin::Glass {
                    frame.clip(left - side, top - 2.0, width + 2.0 * side, covered - (top - 2.0));
                }
                // (Each named, that it moves from where it was as the notes are laid out anew: see `morph`.)
                frame.key(&format!("note.{}", notes[at].number));
                strip(frame, at, false);
                frame.key("");
                if theme.skin == Skin::Glass {
                    frame.unclip();
                }
                // (Where it lies at rest: lifted, it does not move from under the pointer.)
                let (x, w) = across(at);
                hits.extend(shown_in((x, strip_y(at) + lift(at), w, NOTE_STRIP, Hit::Note(notes[at].number)), (left - 4.0, top, width + 8.0, room)));
            }
            frame.unclip();
            // (After its strips: a press finds a strip before the list they are on.)
            if most > 0.0 {
                hits.push((left, top, width, room, Hit::List(List::Notes, most.to_bits())));
            }
            // The last written over the strips' feet: on glass, the last of them showing through it.
            let under = |frame: &dyn Canvas| {
                frame.clip(left - side, top - 2.0, width + 2.0 * side, under_room);
                for at in (1..notes.len()).filter(|at| shows(*at)) {
                    strip(frame, at, true);
                }
                frame.unclip();
            };
            let front_top = top + room;
            frame.key(&format!("note.{}", notes[0].number));
            paint_front_note(frame, scene, &notes[0], (left, front_top, width, tall - room), lit(0), (others > 0).then_some(&under as Under), hits);
            frame.key("");
        }
        NotesView::Cards => {
            let across = 2;
            let gap = NOTE_CARDS_GAP;
            let card_w = (width - gap) / across as f32;
            let whole = notes.len().div_ceil(across) as f32 * (NOTE_CARD + gap) - gap;
            let (most, scroll) = notes_scroll(scene, whole, tall);
            for (at, note) in notes.iter().enumerate() {
                let (x, y) = (left + (at % across) as f32 * (card_w + gap), top + (at / across) as f32 * (NOTE_CARD + gap) - scroll);
                if y + NOTE_CARD < top || y > top + tall {
                    continue;
                }
                frame.key(&format!("note.{}", note.number));
                paint_note_card(frame, scene, note, (x, y, card_w, NOTE_CARD), lit(at));
                frame.key("");
                hits.extend(shown_in((x, y, card_w, NOTE_CARD, Hit::Note(note.number)), (left - 4.0, top, width + 8.0, tall)));
            }
            if most > 0.0 {
                hits.push((left, top, width, tall, Hit::List(List::Notes, most.to_bits())));
            }
        }
        NotesView::List => {
            // A row each: its colour (Windows 11's a band of it, the others' a dot), its title over its first line,
            // when it was written (no rule between them: as the station's rows are not).
            let (most, scroll) = notes_scroll(scene, notes.len() as f32 * NOTE_ROW, tall);
            for (at, note) in notes.iter().enumerate() {
                let y = top + at as f32 * NOTE_ROW - scroll;
                if y + NOTE_ROW < top || y > top + tall {
                    continue;
                }
                frame.key(&format!("note.{}", note.number));
                paint_note_row(frame, scene, note, (left, y, width, NOTE_ROW), lit(at));
                frame.key("");
                hits.extend(shown_in((left, y, width, NOTE_ROW, Hit::Note(note.number)), (left - 4.0, top, width + 8.0, tall)));
            }
            if most > 0.0 {
                hits.push((left, top, width, tall, Hit::List(List::Notes, most.to_bits())));
            }
        }
    }
    frame.unclip();
}

/// A note's card as the cards show it, in the box (`x`, `y`, `w`, `h`), `lit` under the pointer: its colour's ground,
/// its title (after its colour's dot, on chart paper), as many of its lines as fit over when it was written, at its
/// foot.
fn paint_note_card(frame: &dyn Canvas, scene: &Scene, note: &NoteCard, room: (f32, f32, f32, f32), lit: bool) {
    let theme = scene.theme;
    let Some((x, y, w, h)) = held_room(frame, theme, note.held, room, note_radius(theme, true)) else { return };
    note_card_ground(frame, theme, note.colour, (x, y, w, h), note_radius(theme, true), lit, false, None);
    let (title_ink, words, faint) = note_inks(theme, note.colour);
    let inner = if theme.skin == Skin::Glass { 13.0 } else { 11.0 };
    // (Under Windows 11's band, a little lower.)
    let head = y + 10.0 + if theme.skin == Skin::Fluent { 2.0 } else { 0.0 };
    let lead = if theme.skin == Skin::Paper { note_dot(frame, note.colour, x + inner, head + LINE / 2.0) } else { 0.0 };
    let title = Font { weight: 700.0, ..theme.body };
    let room = w - inner - lead - 10.0;
    frame.text(&fitted(frame, &note.title, title, room), title, title_ink, x + inner + lead, head, room, Align::Start);
    let when_y = y + h - LINE - 8.0;
    for (at, line) in note.lines.iter().enumerate() {
        let line_y = head + LINE + 6.0 + at as f32 * (LINE + 1.0);
        if line_y + LINE > when_y - 2.0 {
            break;
        }
        frame.text(&fitted(frame, line, theme.small, w - inner - 10.0), theme.small, words, x + inner, line_y, w - inner - 10.0, Align::Start);
    }
    frame.text(&note.when, theme.small, faint, x + inner, when_y, w - inner - 10.0, Align::Start);
}

/// A note's row as the list shows it, in the box (`left`, `y`, `width`, `h`), `lit` under the pointer: its colour
/// (Windows 11's a band of it, the others' a dot), its title over its first line, when it was written at its end.
fn paint_note_row(frame: &dyn Canvas, scene: &Scene, note: &NoteCard, room: (f32, f32, f32, f32), lit: bool) {
    let theme = scene.theme;
    let Some((left, y, width, h)) = held_room(frame, theme, note.held, room, plate_round(theme, GLASS_ROW_ROUND - 4.0, 4.0)) else { return };
    if lit {
        frame.fill_rounded(theme.hover, left - 4.0, y + 1.0, width + 8.0, h - 2.0, plate_round(theme, GLASS_ROW_ROUND - 4.0, 4.0));
    }
    // (Its title over its first line; with none, in the row's middle, as when it was written is.)
    let title = Font { weight: 600.0, ..theme.body };
    let title_middle = if note.lines.is_empty() { y + NOTE_ROW / 2.0 } else { y + 4.0 + LINE / 2.0 };
    let title_y = frame.line_top(title, title_middle);
    if theme.skin == Skin::Fluent {
        frame.fill_rounded(note_colour(note.colour), left, y + 7.0, 4.0, h - 14.0, 2.0);
    } else {
        note_dot(frame, note.colour, left, title_middle);
    }
    let when_w = frame.measure(&note.when, theme.small);
    let x = left + if theme.skin == Skin::Fluent { 14.0 } else { 15.0 };
    frame.text(&fitted(frame, &note.title, title, width - 24.0 - when_w), title, theme.text, x, title_y, width - 24.0 - when_w, Align::Start);
    // (Short of when it was written, as the title is: under it, it ran on under the time.)
    for (at, line) in note.lines.iter().enumerate() {
        let line_y = y + 4.0 + LINE + at as f32 * (LINE + 1.0);
        if line_y + LINE > y + h - 4.0 {
            break;
        }
        frame.text(&fitted(frame, line, theme.small, width - 24.0 - when_w), theme.small, theme.text3, x, line_y, width - 24.0 - when_w, Align::Start);
    }
    frame.text(&note.when, theme.small, theme.text3, left, frame.line_in(theme.small, y, NOTE_ROW), width, Align::End);
}

/// The deck's last written note, whole, in the box (`x`, `y`, `w`, `h`), `lit` under the pointer, over what `below`
/// draws (see `note_card_ground`): when it was written, its title, as many of its lines as fit.
#[allow(clippy::too_many_arguments)]
fn paint_front_note(frame: &dyn Canvas, scene: &Scene, note: &NoteCard, room: (f32, f32, f32, f32), lit: bool, below: Option<Under>, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let Some((left, y, width, card)) = held_room(frame, theme, note.held, room, note_radius(theme, false)) else { return };
    note_card_ground(frame, theme, note.colour, (left, y, width, card), note_radius(theme, false), lit, false, below);
    let (title_ink, words, faint) = note_inks(theme, note.colour);
    let x = left + if theme.skin == Skin::Glass { 16.0 } else { 14.0 };
    let head = y + if theme.skin == Skin::Glass { 14.0 } else { 12.0 } + if theme.skin == Skin::Fluent { 2.0 } else { 0.0 };
    // (Before when it was written: chart paper's its colour's dot, Windows 11's a note's mark; glass's nothing, the
    // card of its colour.)
    let lead = match theme.skin {
        Skin::Paper => note_dot(frame, note.colour, x, head + LINE / 2.0),
        Skin::Fluent => {
            frame.icon(Icon::File, Point { x: x + 6.0, y: head + LINE / 2.0 }, 12.0, theme.text3);
            18.0
        }
        Skin::Glass => 0.0,
    };
    let room = width - (x - left) - 14.0;
    frame.text(&note.when, theme.small, if theme.skin == Skin::Fluent { theme.text2 } else { faint }, x + lead, head + 1.0, room - lead, Align::Start);
    let title = Font { size: theme.title.size + 1.0, weight: 700.0, ..theme.title };
    frame.text(&fitted(frame, &note.title, title, room), title, title_ink, x, head + LINE + 6.0, room, Align::Start);
    for (at, line) in note.lines.iter().enumerate() {
        let line_y = head + LINE + 6.0 + title.size * 1.4 + 4.0 + at as f32 * (LINE + 4.0);
        if line_y + LINE > y + card - 8.0 {
            break;
        }
        frame.text(&fitted(frame, line, theme.body, room), theme.body, words, x, line_y, room, Align::Start);
    }
    hits.push((left, y, width, card, Hit::Note(note.number)));
}

/// How far the notes scroll at most, their whole `whole` tall in room `tall`, and how far they are scrolled now.
fn notes_scroll(scene: &Scene, whole: f32, tall: f32) -> (f32, f32) {
    let most = (whole - tall).max(0.0);
    (most, scene.scrolls.at(List::Notes).clamp(0.0, most))
}

/// What is kept at hand: its cell (a picture and its name under it) as a whole lane lays it out, the picture's side,
/// and the gap between rows; a rail's cell, and its picture's side.
const APP_CELL_W: f32 = 64.0;
const APP_CELL_H: f32 = 62.0;
const APP_SIDE: f32 = 36.0;
const APP_GAP: f32 = 6.0;
const RAIL_CELL: f32 = 46.0;
const RAIL_SIDE: f32 = 32.0;
/// A rail's cell along it where things are named under their pictures (see `apps::always_named`), and the room between a
/// picture and its name.
const RAIL_NAMED_CELL: f32 = 60.0;
const RAIL_NAME_GAP: f32 = 2.0;

/// A rail's cell along it, its things `named` or not.
fn rail_cell(named: bool) -> f32 {
    if named { RAIL_NAMED_CELL } else { RAIL_CELL }
}
/// The most rows of what is kept at hand a whole lane shows.
const APP_ROWS: usize = 3;

/// Quick launch's lane: whole (`full`), what is kept at hand under its name, named, in as many rows as they take (up
/// to `APP_ROWS`, the place to add more after them); else their pictures in one row, named too where `named` (its
/// names always shown: see `apps::always_named`).
fn apps_lane(full: bool, named: bool, theme: &Theme, lang: Lang) -> Vec<Block> {
    let apps = crate::station::apps::named();
    let rows = if full { apps_rows(apps.len(), theme) } else { 1 };
    vec![head(lang.pick("快捷启动", "Quick launch"), "", "", false), Block::Apps { apps, rows, named: full || named, over: crate::station::run::shown().apps_over }]
}

/// The rows a whole quick launch lane takes for `count` things (and the place to add more) across a column's room in
/// `theme`'s skin, up to `APP_ROWS` (more scrolled to).
fn apps_rows(count: usize, theme: &Theme) -> usize {
    let across = (((COLUMN_WIDTH - 2.0 * theme.pad_x) / APP_CELL_W) as usize).max(1);
    (count + 1).div_ceil(across).clamp(1, APP_ROWS)
}

/// The picture of what is kept at hand (`target`, what opens it) in the square `side` wide at (`x`, `y`): as Explorer
/// shows it (a file with a thumbnail of its own by that, whole); a web address, by its site's first letter. Where it is
/// not `named` beside it, one shown by a picture others of its kind share (a folder, a file shown by its kind's icon, a
/// shortcut to either) carries a tag of its name's first two characters in a colour of its own (see `paint_tag`), so
/// that those of a kind are told apart.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_app(frame: &dyn Canvas, theme: &Theme, name: &str, target: &str, x: f32, y: f32, side: f32, named: bool) {
    let web = target.starts_with("https://") || target.starts_with("http://");
    let path = std::path::Path::new(target);
    // A file or folder on the disk: a folder, or a file not a program, by its mark on a plate (as the station draws
    // them); a program by its picture. One no longer there, faint.
    let on_disk = !web && !target.starts_with("shell:");
    let found = on_disk.then(|| crate::station::thumbs::looked(path)).flatten();
    let gone = found == Some(crate::station::thumbs::Looked::Gone);
    // (One gone, or not yet looked at: a folder where it has no extension.)
    let folder = match found {
        Some(crate::station::thumbs::Looked::Folder) => true,
        Some(crate::station::thumbs::Looked::File(_)) => false,
        _ => path.extension().is_none(),
    };
    if on_disk && (folder || !crate::station::apps::pictured(path)) {
        let centre = Point { x: x + side / 2.0, y: y + side / 2.0 };
        // (A file by its thumbnail, whole, where it has one; else, and till it is made, by its kind's icon, tagged.)
        let thumbnail = (!folder && !gone).then(|| crate::station::thumbs::thumbnail(path, APP_PIXELS)).flatten();
        match (&thumbnail, crate::station::thumbs::icon(path, APP_PIXELS).filter(|_| !gone)) {
            (Some(picture), _) => {
                let (px, py, pw, ph) = picture.fitted_in(x, y, side, side);
                frame.picture(picture, px, py, pw, ph, 0.0, 1.0);
            }
            (None, Some(icon)) => frame.picture(&icon, x, y, side, side, 0.0, 1.0),
            (None, None) => paint_file_mark(frame, theme, folder, path, centre, side * 0.8, side >= 26.0, gone),
        }
        if !named && thumbnail.is_none() {
            paint_tag(frame, theme, name, (x, y, side), gone);
        }
        return;
    }
    // (A program by its icon alone: its thumbnail is, for some, its icon on a white square. A shortcut to a folder or a
    // document is drawn by its icon too, as Explorer draws it, the icon of what it points at: tagged as that is.)
    let shortcut_to_kind = on_disk && crate::station::apps::runs(path) && !crate::station::apps::is_program(target);
    match crate::station::thumbs::icon(path, APP_PIXELS).filter(|_| !web) {
        Some(picture) => frame.picture(&picture, x, y, side, side, side / 5.0, if gone { 0.4 } else { 1.0 }),
        None => {
            frame.fill_rounded(theme.track, x, y, side, side, side / 5.0);
            let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let font = Font { size: side * 0.45, weight: 650.0, ..theme.body };
            let ink = if gone { theme.text2.alpha(0.45) } else { theme.text2 };
            centred(frame, &letter, font, ink, x, frame.line_in(font, y, side), side);
        }
    }
    if !named && shortcut_to_kind {
        paint_tag(frame, theme, name, (x, y, side), gone);
    }
}

/// The least a picture is (DIPs) to carry its tag (see `paint_tag`): smaller, it would hide it.
const TAG_LEAST: f32 = 24.0;

/// How high a tag's words are written for the side of its picture (10 for a rail's, 32 wide).
const TAG_WORDS: f32 = 10.0 / 32.0;

/// The colours a tag is drawn in, one chosen by its name: each deep enough for white words on either ground.
const TAG_COLOURS: [u32; 8] = [0xC8503A, 0x2F78CF, 0x2C9364, 0x8455CC, 0xB97C14, 0xC74478, 0x24909D, 0x60708F];

/// The tag a picture `side` wide at (`x`, `y`) carries at its bottom right corner (where it is `TAG_LEAST` wide at
/// least): `name`'s first two characters (see `tag_of`) in white on a colour chosen by the name, faint where what it
/// is of is gone.
fn paint_tag(frame: &dyn Canvas, theme: &Theme, name: &str, (x, y, side): (f32, f32, f32), faint: bool) {
    let words = tag_of(name);
    if side < TAG_LEAST || words.is_empty() {
        return;
    }
    // (On a rail's picture, 32 wide, written 10 high: at 8.6 it was hard to read, as the owner found.)
    let font = Font { size: (side * TAG_WORDS).max(8.5), weight: 650.0, ..theme.body };
    let tall = (font.size * 1.55).round();
    let wide = (frame.measure(&words, font) + tall * 0.55).max(tall);
    let (right, bottom) = (x + side + side * 0.05, y + side);
    let colour = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        name.hash(&mut hasher);
        TAG_COLOURS[(hasher.finish() % TAG_COLOURS.len() as u64) as usize]
    };
    let shade = if faint { 0.45 } else { 1.0 };
    frame.fill_rounded(Color::hex(colour, shade), right - wide, bottom - tall, wide, tall, tall * 0.34);
    centred(frame, &words, font, Color::hex(0xFFFFFF, shade), right - wide, frame.line_in(font, bottom - tall, tall), wide);
}

/// What a tag says of `name`: its first two characters where it starts with a Chinese, Japanese or Korean one (those
/// of them, past spaces and figures); else the first letters of its first two words, as capitals, or its first two
/// letters where it is one word, the first a capital; else (no letters) its first two characters.
fn tag_of(name: &str) -> String {
    let wide = |c: char| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF);
    let letters: Vec<char> = name.chars().filter(|c| c.is_alphabetic()).collect();
    match letters.first() {
        Some(&first) if wide(first) => letters.iter().filter(|&&c| wide(c)).take(2).collect(),
        Some(_) => {
            let words: Vec<&str> = name.split(|c: char| !c.is_alphabetic()).filter(|word| !word.is_empty()).collect();
            match words.as_slice() {
                [one, other, ..] => one.chars().take(1).chain(other.chars().take(1)).flat_map(char::to_uppercase).collect(),
                [one] => {
                    let mut chars = one.chars().take(2);
                    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
                }
                [] => String::new(),
            }
        }
        None => name.chars().filter(|c| !c.is_whitespace()).take(2).collect(),
    }
}

/// The place to add to what is kept at hand: a plus in a dashed round, `side` wide at (`x`, `y`), lit under the pointer.
/// (`over`: something dragged over what is kept at hand: the place it goes to, in the accent, an arrow down in it.)
fn paint_adder(frame: &dyn Canvas, scene: &Scene, x: f32, y: f32, side: f32, over: bool, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let lit = scene.hover == Some(Hit::AddApp);
    let centre = Point { x: x + side / 2.0, y: y + side / 2.0 };
    let accent = if theme.skin == Skin::Paper { theme.text } else { super::theme::accent(theme.dark) };
    let edge = if over { accent } else if lit { theme.text2 } else { theme.text3 };
    // Its ring dashed, its corners rounded as its skin rounds a small square (glass's the most).
    let (ring, round) = (side * 0.92, match theme.skin {
        Skin::Glass => side * 0.26,
        Skin::Fluent => 4.0,
        Skin::Paper => 6.0,
    });
    let (rx, ry) = (centre.x - ring / 2.0, centre.y - ring / 2.0);
    if over {
        frame.fill_rounded(accent.alpha(0.12), rx, ry, ring, ring, round);
    }
    frame.stroke_dashed(&rounded_outline(rx, ry, ring, ring, round), edge, if over { 1.6 } else { 1.2 });
    match over {
        true => frame.icon(Icon::ArrowDown, centre, side * 0.45, accent),
        false => frame.icon(Icon::Add, centre, side * 0.45, if lit { theme.text } else { theme.text2 }),
    }
    hits.push((x, y, side, side, Hit::AddApp));
}

/// The outline of the box `w` × `h` at (`x`, `y`), its corners rounded by `radius`, as points round it (closed), for a
/// dashed line to be drawn along.
pub(crate) fn rounded_outline(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Vec<Point> {
    let radius = radius.min(w / 2.0).min(h / 2.0);
    let corners = [(x + w - radius, y + radius, -0.25), (x + w - radius, y + h - radius, 0.0), (x + radius, y + h - radius, 0.25), (x + radius, y + radius, 0.5)];
    let mut points = Vec::new();
    for (cx, cy, from) in corners {
        for step in 0..=6 {
            let angle = (from + step as f32 / 6.0 * 0.25) * std::f32::consts::TAU;
            points.push(Point { x: cx + radius * angle.cos(), y: cy + radius * angle.sin() });
        }
    }
    points.push(points[0]);
    points
}

/// How tall quick launch's `rows` are: of named cells, or of its pictures alone.
fn apps_tall(rows: usize, named: bool) -> f32 {
    rows as f32 * if named { APP_CELL_H } else { APP_SIDE } + rows.saturating_sub(1) as f32 * APP_GAP
}

/// What is kept at hand as a lane lays it out (see `Block::Apps`) from (`left`, `top`), `width` across, `tall` down:
/// named cells spread over the width, in as many rows as there is room for, scrolled through where they take more; or
/// one row of pictures (as many as fit); the place to add more after them. What is dragged there may be dropped to be
/// kept at hand.
#[allow(clippy::too_many_arguments)]
fn paint_apps(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), apps: &[(String, String)], tall: f32, named: bool, over: bool, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (cell_w, cell_h) = if named { (APP_CELL_W, APP_CELL_H) } else { (APP_SIDE + APP_GAP, APP_SIDE) };
    let mut placed = Vec::new();
    let across = ((width / cell_w) as usize).max(1);
    let gap = if named && across > 1 { (width - across as f32 * cell_w) / (across - 1) as f32 } else { 0.0 };
    let count = if named { apps.len() + 1 } else { (apps.len() + 1).min(across) };
    let whole = count.div_ceil(across) as f32 * (cell_h + APP_GAP) - APP_GAP;
    let most = (whole - tall).max(0.0);
    let scroll = scene.scrolls.at(List::Apps).clamp(0.0, most);
    let view = (left - 4.0, top - 2.0, width + 8.0, tall + 4.0);
    frame.clip(view.0, view.1, view.2, view.3);
    let cell = |at: usize| (left + (at % across) as f32 * (cell_w + gap), top + (at / across) as f32 * (cell_h + APP_GAP) - scroll);
    // (The one held: its picture's middle at the pointer, its cell round it.)
    let picture_in = if named { (cell_w - APP_SIDE) / 2.0 } else { 0.0 };
    let held_cell = |(px, py): (f32, f32)| (px - APP_SIDE / 2.0 - picture_in, py - APP_SIDE / 2.0);
    for at in 0..count {
        // Each in its place, or on its way to it; the one held drawn after all, where the pointer has it.
        let spot = match apps.get(at) {
            Some((_, target)) => app_spot(scene, target, at, &cell, &held_cell),
            None => Some(cell(at)),
        };
        let Some((x, y)) = spot else { continue };
        if y + cell_h < top || y > top + tall {
            continue;
        }
        let px = if named { x + (cell_w - APP_SIDE) / 2.0 } else { x };
        let Some((name, target)) = apps.get(at) else {
            paint_adder(frame, scene, px, y, APP_SIDE, over, &mut placed);
            break;
        };
        let hit = Hit::App(crate::station::apps::number_of(target));
        // (Its name written in where it shows, under it: drawn so, not lit.)
        let written = scene.naming.filter(|written| named && written.of.names(hit));
        if scene.hover == Some(hit) && written.is_none() {
            frame.fill_rounded(theme.hover, x - 2.0, y - 2.0, (if named { cell_w } else { APP_SIDE }) + 4.0, cell_h + 4.0, plate_round(theme, GLASS_ROW_ROUND, 2.0));
        }
        frame.key(&format!("app.{target}"));
        paint_app(frame, theme, name, target, px, y, APP_SIDE, named);
        // (Its name under it where it is named, shortened to the cell: its whole name said as the pointer comes over it
        // where it is shortened, or not shown.)
        let shown = if named { fitted(frame, name, theme.small, cell_w) } else { "".into() };
        match written {
            Some(written) => {
                let field = naming::field_round_words(frame, theme.small, x + naming::FIELD_OUT, y + APP_SIDE + 4.0, cell_w - 2.0 * naming::FIELD_OUT);
                naming::paint_written(frame, scene.theme, written, theme.small, field, naming::FIELD_OUT, true, true, view, hits);
            }
            None if named => centred(frame, &shown, theme.small, theme.text2, x, y + APP_SIDE + 4.0, cell_w),
            None => {}
        }
        placed.push((x, y, if named { cell_w } else { APP_SIDE }, cell_h, hit));
        name_shown(&mut placed, hit, name, &shown);
        if !named {
            placed.push((x, y, APP_SIDE, cell_h, Hit::Pictured));
        }
    }
    frame.key("");
    if let Some((held, point)) = scene.thumbs.app_held() {
        placed.retain(|hit| !matches!(hit.4, Hit::App(_)));
        if let Some((name, target)) = apps.iter().find(|(_, target)| target == held) {
            let (x, y) = held_cell(point);
            paint_held_app(frame, scene, name, target, x + picture_in, y, APP_SIDE);
        }
    }
    frame.unclip();
    // (Its things first, as much of them as shows: a press finds a thing before the list, and the room round it.)
    hits.extend(placed.into_iter().filter_map(|hit| shown_in(hit, view)));
    // The places one dragged among them may go to, standing still (see `Hit::AppSlot`), after all else.
    let places: Vec<HitBox> = (0..apps.len()).map(|at| {
        let (x, y) = cell(at);
        (x, y, if named { cell_w } else { APP_SIDE }, cell_h, Hit::AppSlot(at as u16))
    }).collect();
    if most > 0.0 {
        hits.push((left, top, width, tall, Hit::List(List::Apps, most.to_bits())));
    }
    scroll_bar(frame, theme, List::Apps, (left, top, width, tall), scroll, most, hits);
    hits.push((left - 4.0, top - SHELF_GAP - HEAD - HEAD_GAP, width + 8.0, tall + SHELF_GAP + HEAD + HEAD_GAP + 4.0, Hit::AppsArea));
    hits.extend(places.into_iter().filter_map(|hit| shown_in(hit, view)));
}

/// A thing kept at hand held and dragged, its picture `side` square at (`x`, `y`): lifted off the others, a little
/// larger, on its shadow.
fn paint_held_app(frame: &dyn Canvas, scene: &Scene, name: &str, target: &str, x: f32, y: f32, side: f32) {
    let grown = side * 1.12;
    let (x, y) = (x - (grown - side) / 2.0, y - (grown - side) / 2.0);
    frame.shadow(Color::hex(0, if scene.theme.dark { 0.45 } else { 0.22 }), x, y, grown, grown, grown * 0.22, 8.0, 4.0);
    paint_app(frame, scene.theme, name, target, x, y, grown, false);
}

/// Where the thing kept at hand `target` (at `at` among them) is drawn, its cell's corner (see `thumb::Dots::apps`):
/// in its place (`cell` of a place), between two places as it goes from one to the other, or on its way from where
/// it was let go (its cell there as it was drawn held: `held_cell` of the pointer) to its place; none while it is held.
fn app_spot(scene: &Scene, target: &str, at: usize, cell: &dyn Fn(usize) -> (f32, f32), held_cell: &dyn Fn((f32, f32)) -> (f32, f32)) -> Option<(f32, f32)> {
    use super::thumb::AppPlace;
    let lerp = |a: (f32, f32), b: (f32, f32), t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    Some(match scene.thumbs.app_place(target, at)? {
        AppPlace::Slot(slot) => {
            let low = slot.floor().max(0.0);
            lerp(cell(low as usize), cell(slot.ceil().max(0.0) as usize), slot - low)
        }
        AppPlace::From { x, y, to, done } => lerp(held_cell((x, y)), cell(to), done),
    })
}

/// Quick launch's lane as a rail along the panel's edge (`area`, at `side`): what is kept at hand, a picture each,
/// down it (across it, under the columns), the place to add more after them, and at its foot the panel's buttons
/// as its bar has them (see `panel_button`): the pin, the settings.
fn paint_rail(frame: &dyn Canvas, scene: &Scene, lane: &Lane, area: Rect, side: RailSide, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (apps, over): (&[(String, String)], bool) = lane.blocks.iter().find_map(|block| if let Block::Apps { apps, over, .. } = block { Some((apps.as_slice(), *over)) } else { None }).unwrap_or((&[], false));
    let across = side == RailSide::Bottom;
    let foot = RAIL_FOOT;
    // Each thing's cell: square round its picture; named (see `apps::always_named`), as wide as the rail down a side (as tall as
    // the one under the columns) and longer along it, the name under the picture.
    let named = crate::station::apps::always_named();
    let along = rail_cell(named);
    let (cell_w, cell_h) = match (named, across) {
        (false, _) => (RAIL_CELL, RAIL_CELL),
        (true, false) => (area.w, along),
        (true, true) => (along, area.h),
    };
    let name_font = theme.small;
    let name_tall = (name_font.size * 1.3).ceil();
    let (picture_x, picture_y) = ((cell_w - RAIL_SIDE) / 2.0, if named { (cell_h - RAIL_SIDE - RAIL_NAME_GAP - name_tall) / 2.0 } else { (cell_h - RAIL_SIDE) / 2.0 });
    // (Along the rail: down it, or across it under the columns.)
    let (start, length) = if across { (area.x + 6.0, area.w - 12.0 - foot) } else { (area.y + 8.0, area.h - 16.0 - foot) };
    let cell = |at: usize| -> (f32, f32) {
        let on = start + at as f32 * along;
        if across { (on, area.y + (area.h - cell_h) / 2.0) } else { (area.x + (area.w - cell_w) / 2.0, on) }
    };
    let lit_on = |hit: Hit| scene.hover == Some(hit);
    // Its things, and the place to add more after them, scrolled along by the wheel where they are more than fit.
    let whole = (apps.len() + 1) as f32 * along;
    let most = (whole - length).max(0.0);
    let scroll = scene.scrolls.at(List::Apps).clamp(0.0, most);
    let (view_x, view_y, view_w, view_h) = if across { (start, area.y, length, area.h) } else { (area.x, start, area.w, length) };
    frame.clip(view_x, view_y, view_w, view_h);
    let mut placed = Vec::new();
    // (Scrolled along: where each place shows.)
    let shown_cell = |at: usize| {
        let (x, y) = cell(at);
        if across { (x - scroll, y) } else { (x, y - scroll) }
    };
    // (The one held: along the rail as the pointer has it, in its middle across it.)
    let held_cell = |(px, py): (f32, f32)| if across { (px - cell_w / 2.0, area.y + (area.h - cell_h) / 2.0) } else { (area.x + (area.w - cell_w) / 2.0, py - cell_h / 2.0) };
    for at in 0..=apps.len() {
        // Each in its place, or on its way to it; the one held drawn after all, where the pointer has it.
        let spot = match apps.get(at) {
            Some((_, target)) => app_spot(scene, target, at, &shown_cell, &held_cell),
            None => Some(shown_cell(at)),
        };
        let Some((x, y)) = spot else { continue };
        if if across { x + cell_w < view_x || x > view_x + view_w } else { y + cell_h < view_y || y > view_y + view_h } {
            continue;
        }
        let Some((name, target)) = apps.get(at) else {
            paint_adder(frame, scene, x + picture_x, y + picture_y, RAIL_SIDE, over, &mut placed);
            continue;
        };
        let hit = Hit::App(crate::station::apps::number_of(target));
        // (Its name written in where it shows, under it: drawn so, not lit.)
        let written = scene.naming.filter(|written| named && written.of.names(hit));
        if lit_on(hit) && written.is_none() {
            frame.fill_rounded(theme.hover, x + 2.0, y + 2.0, cell_w - 4.0, cell_h - 4.0, plate_round(theme, GLASS_ROW_ROUND, (cell_w.min(cell_h) - 4.0 - RAIL_SIDE) / 2.0));
        }
        paint_app(frame, theme, name, target, x + picture_x, y + picture_y, RAIL_SIDE, named);
        // (As in the station's lane: its whole name said on hover where it is shortened or not shown.)
        let room = cell_w - 4.0;
        let shown = if named { fitted(frame, name, name_font, room) } else { "".into() };
        match written {
            Some(written) => {
                let field = naming::field_round_words(frame, name_font, x + 2.0 + naming::FIELD_OUT, y + picture_y + RAIL_SIDE + RAIL_NAME_GAP, room - 2.0 * naming::FIELD_OUT);
                naming::paint_written(frame, scene.theme, written, name_font, field, naming::FIELD_OUT, true, true, (view_x, view_y, view_w, view_h), hits);
            }
            None if named => centred(frame, &shown, name_font, theme.text2, x + 2.0, y + picture_y + RAIL_SIDE + RAIL_NAME_GAP, room),
            None => {}
        }
        placed.push((x, y, cell_w, cell_h, hit));
        name_shown(&mut placed, hit, name, &shown);
        if !named {
            placed.push((x, y, cell_w, cell_h, Hit::Pictured));
        }
    }
    // The one held, lifted where the pointer has it along the rail; the places it may go to, standing still, all of
    // the rail between them (before the first, past the last).
    if scene.thumbs.app_held().is_some() {
        placed.retain(|hit| !matches!(hit.4, Hit::App(_)));
    }
    if let Some((held, point)) = scene.thumbs.app_held() {
        if let Some((name, target)) = apps.iter().find(|(_, target)| target == held) {
            let (x, y) = held_cell(point);
            paint_held_app(frame, scene, name, target, x + picture_x, y + picture_y, RAIL_SIDE);
        }
    }
    frame.unclip();
    // The places one dragged among them may go to, standing still (see `Hit::AppSlot`), all of the rail between them
    // (before the first, past the last, the "+" over it): after all else.
    let places: Vec<HitBox> = (0..apps.len()).map(|at| {
        let (x, y) = shown_cell(at);
        let (lead, tail) = (if at == 0 { 1000.0 } else { 0.0 }, if at + 1 == apps.len() { 1000.0 } else { 0.0 });
        if across { (x - lead, area.y, along + lead + tail, area.h, Hit::AppSlot(at as u16)) } else { (area.x, y - lead, area.w, along + lead + tail, Hit::AppSlot(at as u16)) }
    }).collect();
    // (Only what shows of them is pressed.)
    hits.extend(placed.into_iter().filter_map(|hit| shown_in(hit, (view_x, view_y, view_w, view_h))));
    if most > 0.0 {
        hits.push((view_x, view_y, view_w, view_h, Hit::List(List::Apps, most.to_bits())));
    }
    // Where something dragged may be dropped to be kept at hand: all of the rail (after its things).
    hits.push((area.x, area.y, area.w, area.h, Hit::AppsArea));
    hits.extend(places.into_iter().filter_map(|hit| shown_in(hit, (view_x, view_y, view_w, view_h))));
    // The foot: the pin (lit while pinned), the settings, as the bar has them and as far apart.
    for (at, hit) in [Hit::Pin, Hit::Settings].into_iter().enumerate() {
        let along = at as f32 * (BUTTON + BUTTON_GAP);
        let (x, y) = if across { (area.x + area.w - 6.0 - (foot - RAIL_FOOT_GAP) + along, area.y + (area.h - BUTTON) / 2.0) } else { (area.x + (area.w - BUTTON) / 2.0, area.y + area.h - 8.0 - (foot - RAIL_FOOT_GAP) + along) };
        // (Before the rail's own: a press on the foot is the button's.)
        hits.insert(0, panel_button(frame, scene, hit, x, y));
    }
    // Chart paper sets the rail off from the columns by a rule.
    if theme.ruled {
        match side {
            RailSide::Start => frame.fill(theme.rule, area.x + area.w, area.y, 1.0, area.h),
            RailSide::End => frame.fill(theme.rule, area.x - 1.0, area.y, 1.0, area.h),
            RailSide::Bottom => frame.fill(theme.rule, area.x, area.y - 1.0, area.w, 1.0),
        }
    }
}

/// The station's tiles as one row (a small lane): each one's room across, its picture's side, its room down (the
/// picture and its name under it); the gap between tiles (and cards: see `cards_across`).
const TILE_W: f32 = 72.0;
const TILE_PICTURE: f32 = 56.0;
const TILE_H: f32 = TILE_PICTURE + 4.0 + 16.0;
const TILE_GAP: f32 = 8.0;
/// The room between the station's head and what is under it.
const SHELF_GAP: f32 = 6.0;
/// How tall the room under a whole station lane's head is, whichever page it shows.
const STATION_TALL: f32 = 284.0;
/// A row of the station's list, and of what was copied lately; the side of the picture at its start.
const LIST_ROW: f32 = 40.0;
const LIST_PICTURE: f32 = 30.0;
/// How many large cards go across (see `ShelfView::Large`), their plate as tall as so much of their width at most (two
/// rows of them whole in the room they are shown in: see `large_plate`).
const LARGE_ACROSS: usize = 2;
const LARGE_PLATE: f32 = 0.75;

/// How tall a large card's plate is, `w` wide, shown in room `tall` high: as tall as `LARGE_PLATE` of its width, no
/// taller than lets two rows of them, their words under them, show whole (the second's names were cut off under the
/// room's foot, the files on no plate of their own seeming to float).
fn large_plate(w: f32, tall: f32) -> f32 {
    (w * LARGE_PLATE).min((tall - 4.0 * CARD_PAD - CARD_APART) / 2.0 - CARD_WORDS).max(w * 0.4)
}

/// The box under a card that is lit under the pointer or marked chosen (see `tile_plate`): how far it reaches past the
/// card all round (the card's picture and words held as far in from its edges), how far apart two cards' boxes lie,
/// and how far the outer ones reach past the room the cards are laid out in (into the lane's own inset). A card filled
/// its box to 4 in from its edges, its words to 2 off its foot, and the boxes of two cards side by side touched.
const CARD_PAD: f32 = 6.0;
const CARD_APART: f32 = 4.0;
const CARD_REACH: f32 = 4.0;
/// A tab's height, and the room round its name.
const TAB_H: f32 = 24.0;
const TAB_PAD: f32 = 8.0;
/// How many physical px the side a picture is asked for at is rounded up to a whole number of: a face sized a little
/// (the panel's width dragged) asks for no new one at each pixel.
const PICTURE_STEP: u32 = 32;
/// The side a thing kept at hand's icon is asked for (physical px): the largest every program has (Windows' extra
/// large icon). Asked larger, a program with only small icons is given one small in the middle of a white box.
pub(crate) const APP_PIXELS: u32 = 48;

/// A card's plate as tall as so much of its width, and the room under it for its name and what it is.
const PLATE: f32 = 0.74;
const CARD_WORDS: f32 = 5.0 + 2.0 * LINE;

/// The side a picture drawn `side` DIPs square on `frame` is asked for at (physical px): as many as it is drawn on,
/// rounded up to `PICTURE_STEP`.
pub(super) fn picture_pixels(frame: &dyn Canvas, side: f32) -> u32 {
    ((side * frame.pixels_per_dip()).ceil().max(1.0) as u32).div_ceil(PICTURE_STEP) * PICTURE_STEP
}

/// How many cards go across `width`: three in a column (as many as fit in a wider one), each at least a tile wide.
fn cards_across(width: f32) -> usize {
    (((width + TILE_GAP) / (TILE_W + 24.0 + TILE_GAP)) as usize).clamp(1, 4)
}

/// How many tiles go across `width`.
fn tiles_across(width: f32) -> usize {
    (((width + TILE_GAP) / (TILE_W + TILE_GAP)) as usize).max(1)
}

/// The station's lane: whole (`full`), its head's pages (what is on it, and with Recently copied on, what was copied
/// lately, and with Recent files on, the files come lately) over the page `tab` (as far as there is one); else what is on it in a row
/// under its name.
fn station_lane(full: bool, tab: Tab, lang: Lang) -> Vec<Block> {
    use crate::station::shelf::Filter;
    let shown = crate::station::run::shown();
    let folder = crate::station::folder::Folder::own();
    let now = crate::station::now_ms();
    // (Each with what it holds together under it, where that is unfolded.)
    let tile = |item: &&crate::station::shelf::Item| Tile::with_parts(Tile::of(item, &shown.tags, &folder, lang, now), item, shown.unfolds(item.id), &folder, lang);
    // (What a device nearby is sending first, as it comes: where what it sends will be.)
    let receiving: Vec<Tile> = shown.receiving.iter().map(|receiving| Tile::receiving(receiving, lang)).collect();
    let count = receiving.len() + put_on(&shown.items).count();
    use crate::station::keep::Refused;
    let said = if let Some(refused) = shown.refused {
        Some(match refused {
            Refused::Full => lang.pick("空间已满：请取消一些内容的固定和标签，或在设置中调大上限", "Full. Unpin or untag some items, or raise the limit in Settings"),
            Refused::Unwritten => lang.pick("未能保存副本：请检查磁盘空间，并确认文件未被其他程序占用", "Couldn't keep a copy. Check free disk space, and that no other program is using the file"),
        }.to_string())
    } else {
        None
    };
    if !full {
        let tiles: Vec<Tile> = receiving.into_iter().chain(put_on(&shown.items).flat_map(|item| tile(&item))).collect();
        let said = said.or_else(|| tiles.is_empty().then(|| shelf_empty(Filter::All, lang).to_string()));
        let count = if count == 0 { String::new() } else { count.to_string() };
        return vec![head(lang.pick("中转站", "Station"), count, "", false), Block::Shelf { tiles, page: LanePage::default(), shows: Shows::Row, tall: TILE_H, said, over: shown.over }];
    }
    let tab = tab.there(&shown);
    let view = match tab {
        Tab::Shelf(_) => shown.view,
        Tab::Copies(_) => shown.copies_view,
        Tab::Recent(_) => shown.recent_view,
    };
    let folded = shown.folded.on(tab.station_page());
    let files = crate::station::recent::shown();
    let page = |groups: Groups| LanePage::of(tab, groups, view, &shown, &files, lang);
    let mut blocks = vec![Block::Tabs { tab, count, copies: shown.history, recent: crate::station::recent::on(), view }];
    blocks.push(match tab {
        Tab::Shelf(filter) => {
            let listed = crate::station::shelf::listed(&shown.items, false, filter, folded);
            let first: Vec<Tile> = listed.first.iter().flat_map(tile).collect();
            let groups = Groups { under: first.len() - listed.first.len(), ..Groups::of(&listed, folded) };
            // (What is coming, after what is pinned, as it will be.)
            let coming = receiving.into_iter().filter(|_| filter == Filter::All);
            let tiles: Vec<Tile> = first.into_iter().chain(coming).chain(listed.rest.iter().flat_map(tile)).collect();
            let said = said.or_else(|| (tiles.is_empty() && groups.pinned == 0).then(|| shelf_empty(filter, lang).to_string()));
            Block::Shelf { tiles, page: page(groups), shows: Shows::View(view), tall: STATION_TALL, said, over: shown.over }
        }
        Tab::Copies(filter) => {
            let listed = crate::station::shelf::listed(&shown.items, true, filter, folded);
            let first: Vec<Tile> = listed.first.iter().flat_map(tile).collect();
            let groups = Groups { under: first.len() - listed.first.len(), ..Groups::of(&listed, folded) };
            Block::Copies { tiles: first.into_iter().chain(listed.rest.iter().flat_map(tile)).collect(), page: page(groups), tall: STATION_TALL }
        }
        Tab::Recent(filter) => {
            // (Looked at: the journals read from now, the machine settled or not.)
            crate::settle::want(crate::settle::Work::Recent);
            let (rows, groups) = Lately::page(&files, filter, folded, &shown.tags, lang, now);
            Block::Recent { rows, page: page(groups), tall: STATION_TALL, nowhere: crate::station::recent::nowhere() }
        }
    });
    blocks
}

/// What a page says with nothing pinned on it, and with nothing of the tag it shows.
fn none_pinned(lang: Lang) -> &'static str {
    lang.pick("固定的内容会出现在这里", "What you pin shows here")
}

fn none_tagged(lang: Lang) -> &'static str {
    lang.pick("没有带这个标签的内容", "Nothing has this tag")
}

/// What the station's page says with nothing on it that `filter` takes.
fn shelf_empty(filter: crate::station::shelf::Filter, lang: Lang) -> &'static str {
    use crate::station::shelf::Filter;
    match filter {
        Filter::Pinned => none_pinned(lang),
        Filter::Tagged(_) => none_tagged(lang),
        _ => lang.pick("把文件、图片或文字拖到这里", "Drag files, pictures or text here"),
    }
}

/// What was put on the station of `items` (the station's), the newest first.
fn put_on(items: &[crate::station::shelf::Item]) -> impl Iterator<Item = &crate::station::shelf::Item> {
    items.iter().rev().filter(|item| !item.copied)
}

/// The things a page of the station's lane lists, in its order, each as a press on it finds it (where things are
/// chosen together: see `station::select`): under its headings (`whole`: the lane shows it whole, under its head), or
/// with none, as a grid of its things shows it (all that is pinned first, see `bench`).
pub fn lane_order(page: Tab, whole: bool) -> Vec<Hit> {
    use crate::station::{recent, shelf};
    let shown = crate::station::run::shown();
    let page = page.there(&shown);
    let folded = whole && shown.folded.on(page.station_page());
    let listed = |copied: bool, filter: shelf::Filter| {
        let listed = shelf::listed(&shown.items, copied, filter, folded);
        let hits = |items: Vec<&shelf::Item>| items.into_iter().flat_map(|item| with_parts(&shown, item, if copied { Hit::Copied(item.id) } else { Hit::Shelf(item.id) })).collect();
        if whole { hits(listed.first.into_iter().chain(listed.rest).collect()) } else { hits(listed.every()) }
    };
    match page {
        Tab::Shelf(filter) => listed(false, filter),
        Tab::Copies(filter) => listed(true, filter),
        Tab::Recent(filter) => {
            let files = recent::shown();
            let listed = recent::page(&files, filter, folded);
            let rows = if whole { listed.first.into_iter().chain(listed.rest).collect() } else { listed.every() };
            // (Files come together, unfolded: each of them under them, as itself.)
            rows.iter()
                .flat_map(|(filter, row)| {
                    let under = (row.len() > 1 && shown.unfolds_files(row.iter().map(|came| &came.key))).then(|| row.iter().map(|came| Hit::Recent(recent::Entry::File(came.key))));
                    std::iter::once(Hit::Recent(recent::Entry::of_row(row, *filter))).chain(under.into_iter().flatten())
                })
                .collect()
        }
    }
}

/// `item`, as a press on it finds it (`whole`), and where it holds things together and shows them unfolded (see
/// `station::run::Shown::unfolds`), each of them after it, as a press on it finds it.
fn with_parts(shown: &crate::station::run::Shown, item: &crate::station::shelf::Item, whole: Hit) -> Vec<Hit> {
    let parts = if shown.unfolds(item.id) && item.what.parts() > 1 { item.what.parts() } else { 0 };
    std::iter::once(whole).chain((0..parts).map(|at| Hit::Part(item.id, at))).collect()
}

/// What a thing on a station's lane is named as it is drawn (see `morph::Part`): each moves from where it was, as they
/// flow anew, and is drawn carried off as it is there (see `carry`). Files come together are named by their newest
/// alone, whichever page's filter found them, so that pinned, or no longer, they move to their place.
pub fn tile_key(hit: Hit) -> String {
    match hit {
        // (Unfolded, its newest shown under it, by its own name.)
        Hit::Recent(crate::station::recent::Entry::Burst(_, newest)) if crate::station::run::shown().unfolds_files([newest].iter()) => format!("tile.together.{newest:?}"),
        Hit::Recent(crate::station::recent::Entry::Burst(_, newest)) => format!("tile.{:?}", Hit::Recent(crate::station::recent::Entry::File(newest))),
        hit => format!("tile.{hit:?}"),
    }
}

/// The things on the station in a row, or a grid, of them all, in its order (see `lane_order`).
pub fn row_order() -> Vec<Hit> {
    let shown = crate::station::run::shown();
    put_on(&shown.items).flat_map(|item| with_parts(&shown, item, Hit::Shelf(item.id))).collect()
}

/// Whether `hits` (as last drawn) show a page of the station's lane whole, under its head: what is on the station in its
/// page's order (see `lane_order`), not in a row, or a grid, of it all (see `row_order`).
pub fn lane_whole(hits: &[HitBox]) -> bool {
    hits.iter().any(|hit| hit.4 == Hit::StationView)
}

/// Where in `hits` (as last drawn) the point (`x`, `y`) is on a list of things that may be chosen together (see
/// `station::select`): over one of them, or between them (the room the things of one kind are laid out in: those on
/// the station, those copied lately below them, files come lately), one of them there, by which the list is known.
/// None elsewhere.
pub fn list_at(hits: &[HitBox], x: f32, y: f32) -> Option<Hit> {
    let kind = |hit: Hit| std::mem::discriminant(&hit);
    let mut kinds: Vec<Hit> = Vec::new();
    for hit in hits.iter().map(|hit| hit.4).filter(|hit| hit.drags()) {
        if !kinds.iter().any(|one| kind(*one) == kind(hit)) {
            kinds.push(hit);
        }
    }
    kinds.into_iter().find(|first| {
        let things = hits.iter().filter(|hit| kind(hit.4) == kind(*first));
        let (left, top, right, bottom) = things.fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(l, t, r, b), hit| (l.min(hit.0), t.min(hit.1), r.max(hit.0 + hit.2), b.max(hit.1 + hit.3)));
        x >= left && x < right && y >= top && y < bottom
    })
}

/// The least a list at a lane's foot is shown in (a couple of rows; the rest scrolled to), as its lane is made
/// shorter than it is laid out (a workbench widget sized down: see `Layout::fitted`).
const LIST_LEAST: f32 = 96.0;

/// The least a workbench lane is drawn across (DIPs, its padding in): its things laid out again for the width it has
/// down to this (the station's pages, where their names do not fit side by side, one menu: see `paint_tabs`).
pub const LANE_LEAST: f32 = 220.0;

impl Block {
    /// How tall a list at a lane's foot is laid out (what of it may give way, down to `LIST_LEAST`); none for others.
    fn list_tall(&self) -> Option<f32> {
        match self {
            Block::Shelf { tall, .. } | Block::Copies { tall, .. } | Block::Recent { tall, .. } | Block::Notes { tall, .. } | Block::Todo { tall, .. } => Some(*tall),
            // (Quick launch's named cells: its pictures in one row stay as they are.)
            Block::Apps { rows, named: true, .. } => Some(apps_tall(*rows, true)),
            Block::Calendar(lane) => calendar::list_tall(lane),
            _ => None,
        }
    }

    /// Whether a list at a lane's foot shows more given more room: every one but the calendar's, whose day shows as
    /// many events as it was laid out for (empty, it stretched for nothing), unless it holds more.
    fn list_grows(&self) -> bool {
        match self {
            Block::Calendar(lane) => calendar::list_grows(lane),
            _ => self.list_tall().is_some(),
        }
    }

    /// How tall it is drawn given the room to tell more (see `Devices::of`): a devices' block with all of it, its
    /// devices named; any other, as tall as it is.
    pub fn told_height(&self) -> f32 {
        match self {
            Block::Devices { devices, full, .. } => devices_told(*full, devices.len(), self.height()),
            _ => self.height(),
        }
    }

    fn height(&self) -> f32 {
        match self {
            Block::Head { .. } | Block::Dated { .. } => HEAD + HEAD_GAP,
            Block::Readout { .. } => PLOT,
            Block::Rates { .. } => RATE_PLOT,
            Block::Trace { gap, .. } => gap + RATE_PLOT,
            Block::Threads(_) => 10.0 + 14.0,
            Block::Meter { gap, .. } => gap + LINE,
            Block::Facts { rows, gap, .. } if !rows.is_empty() => gap + rows.len() as f32 * LINE + (rows.len() - 1) as f32 * FACT_GAP,
            Block::Facts { .. } => 0.0,
            Block::Columns { rows, gap } if !rows.is_empty() => gap + rows.len() as f32 * LINE + (rows.len() - 1) as f32 * FACT_GAP,
            Block::Columns { .. } => 0.0,
            Block::Devices { devices, rings: true, .. } => DEVICE_RINGS_TOP + rings_tall(devices.len()),
            Block::Devices { devices, rings: false, .. } => devices.len() as f32 * (DEVICE_ROW_GAP + DEVICE_ROW),
            Block::Sound { .. } => MEDIA_GAP + MEDIA_ROW,
            Block::Playing { .. } => MEDIA_GAP + 2.0 * LINE,
            Block::Progress { .. } => MEDIA_ROW,
            Block::Lyric { .. } => MEDIA_GAP + 2.0 * LINE,
            Block::Table { visible, .. } => *visible as f32 * TABLE_ROW,
            Block::Room(tall) => *tall,
            Block::Tabs { .. } => HEAD + HEAD_GAP,
            Block::StuckNote(_) => STUCK_NOTE.1,
            Block::Bench(_) => BENCH,
            Block::Search { .. } => SEARCH_BOX,
            Block::PcPage { tall, .. } => *tall,
            Block::Todo { lane, tall } => todo::height(lane, *tall),
            Block::Calendar(lane) => calendar::height(lane),
            Block::EventCard(card) => card.height(),
            Block::DayCard(card) => card.height(),
            Block::Ai(block) => block.height(),
            Block::Folders { rows, divided, .. } => folders::height(rows, *divided),
            Block::Folder(card) => card.height(),
            Block::Across(rows) => rows.iter().map(|row| across_tall(row)).sum::<f32>() + rows.len().saturating_sub(1) as f32 * ACROSS_ROW_GAP,
            Block::Shelf { tall, .. } | Block::Copies { tall, .. } | Block::Recent { tall, .. } | Block::Notes { tall, .. } => SHELF_GAP + tall,
            Block::Apps { rows, named, .. } => SHELF_GAP + apps_tall(*rows, *named),
        }
    }
}

impl Hash for Block {
    /// Everything the content pass draws from: two blocks that hash alike
    /// draw alike.
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Block::Head { title, device, aside, aside_hot } => (title, device, aside, aside_hot).hash(state),
            Block::Dated { title, dates } => (title, dates).hash(state),
            Block::Room(tall) => tall.to_bits().hash(state),
            Block::Readout { figure, unit, hot, .. } => (figure, unit, hot).hash(state),
            Block::Rates { rows, plot, scale } => (rows, plot.as_ref().map(|plot| plot.max.to_bits()), scale).hash(state),
            Block::Trace { label, value, hot, plot, gap } => (label, value, hot, plot.max.to_bits(), gap.to_bits()).hash(state),
            Block::Threads(cells) => cells.iter().for_each(|(load, hot, tag)| (load.map(f32::to_bits), hot, tag).hash(state)),
            Block::Meter { label, fraction, value, hot, gap, opens } => (label, fraction.to_bits(), value, hot, gap.to_bits(), opens).hash(state),
            Block::Facts { rows, gap, presses } => (rows, gap.to_bits(), presses).hash(state),
            Block::Columns { rows, gap } => (rows, gap.to_bits()).hash(state),
            Block::Devices { devices, rings, full } => (devices, rings, full).hash(state),
            Block::Sound { level, muted, output, open } => (level, muted, output, open).hash(state),
            Block::Playing { title, about, playing, players } => (title, about, playing, players).hash(state),
            Block::Progress { at, length, seekable } => (at, length, seekable).hash(state),
            Block::Lyric { line, under, said, glide } => (line, under, said, glide).hash(state),
            Block::Table { headings, sort, rows, visible, scrolls, widths } => {
                headings.iter().for_each(|(label, key)| (label, key.map(|key| key as u8)).hash(state));
                (sort.map(|sort| sort as u8), rows, visible, scrolls, widths.map(f32::to_bits)).hash(state);
            }
            Block::Tabs { tab, count, copies, recent, view } => (tab, count, copies, recent, view).hash(state),
            Block::Bench(what) => what.hash(state),
            Block::Search { keys } => keys.hash(state),
            Block::PcPage { name, status, tall, wide } => (name, status, tall.to_bits(), wide.to_bits()).hash(state),
            Block::Notes { notes, view, tall } => (notes, view, tall.to_bits()).hash(state),
            Block::Todo { lane, tall } => (lane, tall.to_bits()).hash(state),
            Block::Calendar(lane) => lane.hash(state),
            Block::EventCard(card) => card.hash(state),
            Block::DayCard(card) => card.hash(state),
            Block::Ai(block) => block.hash(state),
            Block::Folders { rows, divided, over } => (rows, divided, over).hash(state),
            Block::Folder(card) => card.hash(state),
            Block::Across(rows) => rows.iter().for_each(|row| row.iter().for_each(|lane| (&lane.id, lane).hash(state))),
            Block::StuckNote(note) => note.hash(state),
            Block::Apps { apps, rows, named, over } => {
                (apps, rows, named, over).hash(state);
                crate::station::thumbs::changes().hash(state);
            }
            // (A station's pages: the devices nearby drawn at their foot as something is dragged too, see `paint_strip`.)
            Block::Recent { rows, page, tall, nowhere } => {
                (rows, page, tall.to_bits(), nowhere).hash(state);
                (crate::station::thumbs::changes(), crate::station::send::changes()).hash(state);
            }
            Block::Shelf { tiles, page, shows, tall, said, over } => {
                (tiles, page, shows, tall.to_bits(), said, over).hash(state);
                (crate::station::thumbs::changes(), crate::station::send::changes()).hash(state);
            }
            Block::Copies { tiles, page, tall } => {
                (tiles, page, tall.to_bits()).hash(state);
                (crate::station::thumbs::changes(), crate::station::send::changes()).hash(state);
            }
        }
    }
}

/// How much of its module a lane shows (see `arrange::Form`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Detail {
    /// All of it.
    #[default]
    Full,
    /// Its figure and chart, and what belongs with them (a card's video
    /// memory, its volumes, a few processes); none of the rows below.
    Compact,
    /// A workbench lane in a widget too small for it all: its things in a shape of their own (see `Shape`).
    Shape(Shape),
}

/// What a workbench lane is drawn as in a widget too small for all of it: a strip across (a row of its things), a
/// strip down (a column of them), or the least (one, and how many there are).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    Across,
    Down,
    Least,
}

impl Shape {
    /// How a widget of `lanes` workbench lanes in shape `self` sets them (how many columns): across, side by side,
    /// down, one over another, the least, as near a square as they go.
    pub fn columns(self, lanes: usize) -> usize {
        match self {
            Shape::Across => lanes.max(1),
            Shape::Down => 1,
            Shape::Least => ((lanes as f32).sqrt().ceil() as usize).max(1),
        }
    }

    /// Its name, as a form is saved by (see `arrange::Form::key`).
    pub fn key(self) -> &'static str {
        match self {
            Shape::Across => "across",
            Shape::Down => "down",
            Shape::Least => "least",
        }
    }

    /// The shape a workbench lane takes in a widget `size` (DIPs) too small for all of it: a strip down where it is
    /// clearly taller than wide, across where clearly wider than tall, else the least.
    pub fn of(size: (f32, f32)) -> Shape {
        let (w, h) = size;
        if h >= w * 1.3 && h >= 90.0 {
            Shape::Down
        } else if w >= h * 1.6 && w >= 120.0 {
            Shape::Across
        } else {
            Shape::Least
        }
    }
}

#[derive(Clone)]
pub struct Lane {
    /// Its module's (what names its parts, see `morph`).
    id: String,
    blocks: Vec<Block>,
    ink: Ink,
}

impl Lane {
    /// How far the list on it scrolls, where it is a card whose list does (a day's: see `List::DayCard`).
    pub fn card_scrolls(&self) -> f32 {
        self.blocks.iter().map(|block| if let Block::DayCard(card) = block { card.most() } else { 0.0 }).fold(0.0, f32::max)
    }

    /// Its module's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether it draws a chart, which creeps along as time goes.
    fn charts(&self) -> bool {
        self.blocks.iter().any(|block| match block {
            Block::Readout { plot: Some(_), .. } | Block::Rates { plot: Some(_), .. } | Block::Trace { .. } => true,
            Block::Across(rows) => rows.iter().flatten().any(Lane::charts),
            _ => false,
        })
    }

    /// How wide it is to be drawn, its padding in: a lane of parts side by side (see `Block::Across`) as wide as the
    /// most a row holds take; none for another, drawn as wide as its column is.
    fn wide(&self, theme: &Theme) -> f32 {
        match self.blocks.as_slice() {
            [Block::Across(rows)] => {
                let most = rows.iter().map(Vec::len).max().unwrap_or(0) as f32;
                2.0 * theme.pad_x + most * ACROSS_COLUMN + (most - 1.0).max(0.0) * ACROSS_GAP
            }
            [Block::PcPage { wide, .. }] => *wide,
            _ => 0.0,
        }
    }
}

/// The share of echoes lost (see `latency::loss`) told in the signal colour: one in twenty or more.
const LOSS_HOT: f32 = 0.05;

/// A row of parts side by side (see `Block::Across`): as tall as the tallest.
fn across_tall(row: &[Lane]) -> f32 {
    row.iter().map(|lane| lane.blocks.iter().map(Block::height).sum::<f32>()).fold(0.0, f32::max)
}

/// The room a part of a lane laid out across is given (see `Block::Across`): its width, without its padding; between two
/// side by side; and between two rows.
const ACROSS_COLUMN: f32 = 300.0;
const ACROSS_GAP: f32 = 32.0;
const ACROSS_ROW_GAP: f32 = 22.0;

/// Draws the parts of a lane laid out across (see `Block::Across`) from `y` across `width`, each as a lane is.
fn paint_across(frame: &dyn Canvas, scene: &Scene, rows: &[Vec<Lane>], (left, y, width): (f32, f32, f32), pass: Pass, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let most = rows.iter().map(Vec::len).max().unwrap_or(1).max(1) as f32;
    let column = (width - (most - 1.0) * ACROSS_GAP) / most;
    let mut top = y;
    for row in rows {
        let tall = across_tall(row);
        for (at, lane) in row.iter().enumerate() {
            let x = left + at as f32 * (column + ACROSS_GAP);
            let area = Rect { x: x - theme.pad_x, y: top - theme.pad_top, w: column + 2.0 * theme.pad_x, h: tall + theme.pad_top + theme.pad_bottom };
            paint_lane(frame, scene, lane, area, (0.0, 0.0), pass, hits);
        }
        top += tall + ACROSS_ROW_GAP;
    }
}

/// How wide the widest of the lanes `scene` shows is to be drawn (see `Lane::wide`): none where each is drawn as wide as
/// its column.
pub fn wide(scene: &Scene) -> f32 {
    lanes(scene).iter().map(|lane| lane.wide(scene.theme)).fold(0.0, f32::max)
}

impl Hash for Lane {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.blocks.hash(state);
    }
}

/// The game in `s`: one found, or the window in front taken for one by hand.
fn found_game(s: &Sample) -> Option<&crate::reading::GameSample> {
    s.game.as_ref()
}

/// The game in `s`, if it is the process `pid`: a chart of a game's frames
/// is of that game's alone, not of another's before it.
fn same_game(s: &Sample, pid: Option<u32>) -> Option<&crate::reading::GameSample> {
    found_game(s).filter(|game| Some(game.pid) == pid)
}

/// (see `presents::GameMode`).
pub fn front_is_game() -> bool {
    #[cfg(windows)]
    return crate::presents::game_mode() == crate::presents::GameMode::On;
    #[cfg(not(windows))]
    false
}

/// Whether a game shows (the game button lit): one found and not turned off, or one asked for by hand.
pub fn game_shown(history: &[Arc<Sample>]) -> bool {
    if front_is_game() {
        true
    } else if game_hidden() {
        false
    } else {
        history.last().is_some_and(|s| s.game.is_some())
    }
}

/// Whether games are turned off by hand: none shows, found or not.
pub fn game_hidden() -> bool {
    #[cfg(windows)]
    return crate::presents::game_mode() == crate::presents::GameMode::Off;
    #[cfg(not(windows))]
    false
}

/// Whether a module's lane shows: switched on; or the game's, asked for by hand (the game button pressed: the
/// window in front taken for a game) though it is switched off.
pub fn shows_module(entry: &super::prefs::ModuleEntry) -> bool {
    entry.on || (entry.id == "game" && front_is_game())
}

/// The AI component's lane: its sources' modules (`ai:` and the source) on one plate (see `ai::together`).
pub const AI_LANE: &str = "ai";

/// The lanes `prefs` show, in their order: each module that is on its own, the AI component's in one, where the first
/// of them is.
pub fn lane_ids(prefs: &Prefs) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for entry in prefs.modules.iter().filter(|entry| shows_module(entry)) {
        let id = if entry.id.starts_with("ai:") { AI_LANE } else { entry.id.as_str() };
        if !ids.iter().any(|shown| shown == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

/// What a GPU asleep says in place of its temperature (see `GpuSample::asleep`): it has none to read, and it is not
/// woken to read one.
pub fn sleeping(lang: Lang) -> &'static str {
    lang.pick("已休眠", "Sleeping")
}

/// What a game asked for by hand says before its first frames.
pub fn waiting(lang: Lang) -> String {
    if front_is_game() { lang.pick("等待画面", "Waiting for frames").into() } else { String::new() }
}

/// The lanes of the modules that are on and have something to show, all
/// of each.
pub fn lanes(scene: &Scene) -> Vec<Lane> {
    lanes_at(scene, |_| Detail::Full)
}

impl Lane {
    /// A lane of module `id` showing nothing, for tests of what follows lanes by their modules.
    #[cfg(test)]
    pub fn empty(id: &str, theme: &Theme) -> Self {
        Lane { id: id.to_string(), blocks: Vec::new(), ink: theme.ink(id) }
    }

    pub fn height(&self, theme: &Theme) -> f32 {
        theme.pad_top + theme.pad_bottom + self.blocks.iter().map(Block::height).sum::<f32>()
    }
}

/// The lanes of the modules that are on and have something to show, each
/// showing as much as `detail` says for it.
pub fn lanes_at(scene: &Scene, detail: impl Fn(&str) -> Detail) -> Vec<Lane> {
    shown_ids(scene).into_iter().filter_map(|id| Some(Lane { blocks: lane(scene, &id, detail(&id))?, ink: scene.theme.ink(&id), id })).collect()
}

/// How far below the head a row of the devices' rings starts.
const DEVICE_RINGS_TOP: f32 = 10.0;
/// The most of the devices' rings a row holds.
const DEVICE_RINGS_ACROSS: usize = 4;
/// A ring of the devices' alone: across, its line, its icon, then the gap to its charge under it, and the gap between
/// one row of them and the next.
const DEVICE_RING: (f32, f32, f32) = (46.0, 3.4, 19.0);
const DEVICE_RING_UNDER: f32 = 6.0;
const DEVICE_RINGS_GAP: f32 = 12.0;
/// A device's row: how tall, the gap above it, and its ring's size (as `DEVICE_RING`).
const DEVICE_ROW: f32 = 28.0;
const DEVICE_ROW_GAP: f32 = 6.0;
const DEVICE_ROW_RING: (f32, f32, f32) = (26.0, 2.5, 13.0);
/// A device's row told more of (what it is reached by, under its name), where the lane has the room: as `DEVICE_ROW`.
const DEVICE_NAMED: f32 = 42.0;
const DEVICE_NAMED_GAP: f32 = 8.0;
const DEVICE_NAMED_RING: (f32, f32, f32) = (38.0, 3.0, 16.0);
/// The least a named device takes across (its ring, a name of some length, its figure), and the room between two side
/// by side: a lane wide enough has them in as many columns as fit.
const DEVICE_NAMED_WIDE: f32 = 200.0;
const DEVICE_NAMED_APART: f32 = 24.0;

/// How tall `count` of the devices' rings alone are, in rows of `DEVICE_RINGS_ACROSS`, each its charge under it.
fn rings_tall(count: usize) -> f32 {
    let rows = count.div_ceil(DEVICE_RINGS_ACROSS).max(1) as f32;
    rows * (DEVICE_RING.0 + DEVICE_RING_UNDER + LINE) + (rows - 1.0) * DEVICE_RINGS_GAP
}

/// Whether `devices` are shown as their rings alone, in a lane with all of it: as many as a row holds, no two drawn
/// alike (each told by its icon, without its name).
fn rings_alone(devices: &[DeviceSample]) -> bool {
    let mut icons: Vec<Icon> = devices.iter().map(|device| device_icon(device.kind)).collect();
    icons.sort_by_key(|icon| *icon as u16);
    icons.dedup();
    devices.len() <= DEVICE_RINGS_ACROSS && icons.len() == devices.len()
}

/// What a wireless device is drawn as.
pub(crate) fn device_icon(kind: DeviceKind) -> Icon {
    match kind {
        DeviceKind::Headphones => Icon::Headphones,
        DeviceKind::Earbuds => Icon::Earbuds,
        DeviceKind::Headset => Icon::Headset,
        DeviceKind::Speaker => Icon::PortableSpeaker,
        DeviceKind::Keyboard => Icon::Keyboard,
        DeviceKind::Mouse => Icon::Mouse,
        DeviceKind::Gamepad => Icon::Game,
        DeviceKind::Phone => Icon::Smartphone,
        DeviceKind::Watch => Icon::Watch,
        DeviceKind::Other => Icon::Bluetooth,
    }
}

/// How the devices' lane draws them: rings alone in rows, a row for each named, or each named and told what it is
/// reached by, in as many columns side by side as the lane's width holds.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Devices {
    Rings,
    Rows,
    Named(usize),
}

/// How tall a devices' block with all of it (`full`) is drawn given the room to tell more (see `Devices::of`): its
/// `count` devices named one under another, where that is taller than as `laid`.
fn devices_told(full: bool, count: usize, laid: f32) -> f32 {
    if full {
        laid.max(count as f32 * (DEVICE_NAMED_GAP + DEVICE_NAMED))
    } else {
        laid
    }
}

impl Devices {
    /// The columns `count` named devices take in `width`: as many as fit across, each `DEVICE_NAMED_WIDE` at least,
    /// and no more than there are devices (one at least).
    fn columns(count: usize, width: f32) -> usize {
        let fit = ((width + DEVICE_NAMED_APART) / (DEVICE_NAMED_WIDE + DEVICE_NAMED_APART)).floor().max(1.0) as usize;
        fit.min(count.max(1))
    }

    /// As a lane laid out for `rings` alone or not, with all of it (`full`) or not, `laid` tall, draws `count` devices
    /// in `room` (as tall as it was laid out, or taller where its widget was made taller), `width` across: a lane with
    /// all of it given more room than it was laid out for tells more of each, named, in as many columns as its width
    /// holds, where their rows fit (a widget made larger never shows less). Laid out `laid_width` across: given more
    /// width than that, as given more height, it tells more of each where their named rows fit in its height (names
    /// before larger rings: a name tells what a ring does not).
    fn of(rings: bool, full: bool, count: usize, laid: f32, room: f32, width: f32, laid_width: f32) -> Devices {
        let columns = Devices::columns(count, width);
        let more = room > laid + 0.5 || width > laid_width + 0.5;
        if full && more && count.div_ceil(columns) as f32 * (DEVICE_NAMED_GAP + DEVICE_NAMED) <= room + 0.5 {
            Devices::Named(columns)
        } else if rings {
            Devices::Rings
        } else {
            Devices::Rows
        }
    }
}

/// What a wireless device is reached by, as its named row tells it.
fn device_via(via: DeviceVia, lang: Lang) -> &'static str {
    match via {
        DeviceVia::Bluetooth => lang.pick("蓝牙", "Bluetooth"),
        DeviceVia::Logitech => lang.pick("罗技接收器", "Logitech receiver"),
        DeviceVia::Xbox => lang.pick("Xbox 无线", "Xbox Wireless"),
        DeviceVia::Receiver => lang.pick("2.4G 接收器", "2.4 GHz receiver"),
        DeviceVia::Cable => lang.pick("有线连接", "Cable"),
    }
}

/// The wireless devices from (`left`, `top`), `width` across, as `how` draws them (see `Devices`).
fn paint_devices(frame: &dyn Canvas, scene: &Scene, ink: Ink, devices: &[DeviceSample], how: Devices, (left, top, width): (f32, f32, f32), part: &dyn Fn(&str)) {
    let theme = scene.theme;
    let percent = |device: &DeviceSample| device.level.map_or(UNREAD.to_string(), |level| format!("{level}%"));
    match how {
        Devices::Rings => {
            let (size, ..) = DEVICE_RING;
            for (row, devices) in devices.chunks(DEVICE_RINGS_ACROSS).enumerate() {
                let row_top = top + DEVICE_RINGS_TOP + row as f32 * (size + DEVICE_RING_UNDER + LINE + DEVICE_RINGS_GAP);
                // (Spread across as evenly as they go, each in the middle of its share.)
                let share = width / devices.len() as f32;
                for (i, device) in devices.iter().enumerate() {
                    part(&device.key);
                    let cx = left + share * (i as f32 + 0.5);
                    device_ring(frame, theme, ink, device, Point { x: cx, y: row_top + size / 2.0 }, DEVICE_RING);
                    let (said, font) = (percent(device), Font { weight: 600.0, ..theme.value });
                    let wide = frame.measure(&said, font).min(share);
                    frame.text(&said, font, theme.text, cx - wide / 2.0, row_top + size + DEVICE_RING_UNDER, wide + 1.0, Align::Start);
                }
            }
        }
        Devices::Rows | Devices::Named(_) => {
            let (named, columns) = match how {
                Devices::Named(columns) => (true, columns.max(1)),
                _ => (false, 1),
            };
            let (tall, gap, ring) = if named { (DEVICE_NAMED, DEVICE_NAMED_GAP, DEVICE_NAMED_RING) } else { (DEVICE_ROW, DEVICE_ROW_GAP, DEVICE_ROW_RING) };
            let figure = frame.measure("100%", theme.small);
            let across = (width - DEVICE_NAMED_APART * (columns - 1) as f32) / columns as f32;
            for (i, device) in devices.iter().enumerate() {
                part(&device.key);
                let (row, column) = (i / columns, i % columns);
                let row_top = top + gap + row as f32 * (gap + tall);
                let (left, width) = (left + column as f32 * (across + DEVICE_NAMED_APART), across);
                device_ring(frame, theme, ink, device, Point { x: left + ring.0 / 2.0, y: row_top + tall / 2.0 }, ring);
                let words = left + ring.0 + if named { 12.0 } else { 10.0 };
                let room = (left + width - figure - 8.0 - words).max(0.0);
                if named {
                    let lines = row_top + (tall - 2.0 * LINE) / 2.0;
                    frame.text(&device.called(scene.lang == Lang::Zh), theme.body, theme.text, words, lines, room, Align::Start);
                    frame.text(device_via(device.via, scene.lang), theme.small, theme.text3, words, lines + LINE, room, Align::Start);
                } else {
                    frame.text(&device.called(scene.lang == Lang::Zh), theme.small, theme.text, words, row_top + (tall - LINE) / 2.0, room, Align::Start);
                }
                frame.text(&percent(device), theme.small, theme.text2, left + width - figure, row_top + (tall - LINE) / 2.0, figure, Align::End);
            }
        }
    }
}

/// `device`'s charge as a ring about `centre` (`size`: across, its line, its icon inside it), as an iPhone's battery
/// widget draws one: its track all round, its charge from the top clockwise as far as it goes, in the lane's ink (the
/// signal colour as it runs low), and charging, a gap at the top with a bolt in it. Its charge not read, the track
/// alone, its icon dimmed.
fn device_ring(frame: &dyn Canvas, theme: &Theme, ink: Ink, device: &DeviceSample, centre: Point, (size, line, icon): (f32, f32, f32)) {
    device_charge(frame, theme, ink, device, centre, (size, line));
    frame.icon(device_icon(device.kind), centre, icon, if device.level.is_some() { theme.text } else { theme.text3 });
}

/// `device`'s charge as a ring about `centre` (`size`, across and its line), as `device_ring` draws it, without what
/// is inside it (round what else is drawn there: an output's mark, see `outputs`).
pub(crate) fn device_charge(frame: &dyn Canvas, theme: &Theme, ink: Ink, device: &DeviceSample, centre: Point, (size, line): (f32, f32)) {
    use std::f32::consts::TAU;
    let radius = (size - line) / 2.0;
    let round = TAU * radius;
    // The bolt drawn this much larger than as it is designed (see `BOLT`).
    let bolt = line / 2.5;
    let gap = if device.charging { 4.6 * bolt + 1.8 * line } else { 0.0 };
    let run = round - gap;
    let Some(level) = device.level else {
        // (Not read: the track alone.)
        frame.arc(centre, radius, 0.0, TAU, theme.track, line);
        return;
    };
    let lit = (level as f32 / 100.0).clamp(0.001, 1.0) * run;
    let from = gap / 2.0 / radius;
    if gap > 0.0 {
        // (Its ends round, drawn as far in again as they reach past them: the gap as wide as it is meant.)
        frame.arc(centre, radius, from + line / 2.0 / radius, (run - line) / radius, theme.track, line);
        let points: Vec<Point> = BOLT.iter().map(|(x, y)| Point { x: centre.x + x * bolt, y: centre.y - radius + y * bolt }).collect();
        frame.fill_shape(&points, Fill::Solid(ink.trace));
    } else {
        frame.arc(centre, radius, 0.0, TAU, theme.track, line);
    }
    let color = if device.low() { theme.signal } else { ink.trace };
    frame.arc(centre, radius, from, lit / radius, color, line);
}

/// The bolt in a charging ring's gap, about its middle, 7.2 tall.
const BOLT: [(f32, f32); 6] = [(0.7, -3.6), (-2.3, 0.7), (-0.1, 0.7), (-0.7, 3.6), (2.3, -0.7), (0.1, -0.7)];

fn head(title: impl Into<String>, device: impl Into<String>, aside: impl Into<String>, aside_hot: bool) -> Block {
    Block::Head { title: title.into(), device: device.into(), aside: aside.into(), aside_hot }
}

/// The first of `said` (the fullest first) that `room` holds; else the last.
fn roomy<'a>(frame: &dyn Canvas, said: &'a [String], font: Font, room: f32) -> &'a str {
    said.iter().find(|one| frame.measure(one, font) <= room).or(said.last()).map_or("", String::as_str)
}

fn celsius(value: f32) -> String {
    format!("{value:.0} °C")
}

/// What a reading shows while it is not there to read.
const UNREAD: &str = "—";

/// A reading as a fact's value: as `show` writes it, or "—".
fn shown<T>(value: Option<T>, show: impl Fn(T) -> String) -> String {
    value.map_or_else(|| UNREAD.to_string(), show)
}

/// Each lane's module and its height at every detail (see
/// `arrange::Heights`), for the modules that are on and have something to
/// show.
pub fn heights(scene: &Scene) -> Vec<(String, [f32; 3])> {
    let pads = scene.theme.pad_top + scene.theme.pad_bottom;
    let height = |id: &str, detail: Detail| lane(scene, id, detail).map(|blocks| pads + blocks.iter().map(Block::height).sum::<f32>());
    let told = |id: &str| lane(scene, id, Detail::Full).map(|blocks| pads + blocks.iter().map(Block::told_height).sum::<f32>());
    shown_ids(scene).into_iter().filter_map(|id| Some(([height(&id, Detail::Full)?, height(&id, Detail::Compact)?, told(&id)?], id))).map(|(heights, id)| (id, heights)).collect()
}

/// How a lane's list at its foot lets it be drawn other than designed: how much shorter (its list given way to
/// `LIST_LEAST`), and whether it takes what its column is made taller by (its list shows more). A lane with no list at
/// its foot does neither.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Give {
    pub shorter: f32,
    pub grows: bool,
}

/// How each lane of `heights` may be drawn other than designed, in the same order (see `Give`, `Layout::giving`).
pub fn gives(scene: &Scene) -> Vec<Give> {
    shown_ids(scene)
        .into_iter()
        .filter_map(|id| {
            let blocks = lane(scene, &id, Detail::Full)?;
            let list = blocks.last();
            Some(list.and_then(Block::list_tall).map_or(Give::default(), |tall| Give { shorter: (tall - LIST_LEAST).max(0.0), grows: list.is_some_and(Block::list_grows) }))
        })
        .collect()
}

/// What each of a column's lanes is drawn taller (or, less than 0, shorter) by, the column made `change` taller than
/// its lanes need, each lane able to be drawn shorter by its `gives`: the lanes with a list at their foot (some give)
/// take it, made shorter as evenly as each can give; the others are drawn as designed (their readings and controls
/// fill them as they are: drawn shorter, they were drawn over the lane under). Only with none to take it, or made
/// shorter than they all give (smaller than its least: a widget's lanes take shapes then, see `widget`), is it shared
/// by all.
/// Taller, the lanes that tell more given more room (`tells`: how much more each takes to, see `Block::told_height`)
/// take that first, in order, as far as it goes; the rest as `shared`. Each lane's whole share, and how much of it is
/// taken to tell more in (not its charts' to grow into: see `Layout::grows`).
fn shares(gives: &[Give], tells: &[f32], change: f32) -> Vec<(f32, f32)> {
    let mut left = change;
    let mut told = vec![0.0; gives.len()];
    for (at, tell) in tells.iter().enumerate().take(gives.len()) {
        let taken = tell.min(left).max(0.0);
        told[at] = taken;
        left -= taken;
    }
    shared(gives, left).into_iter().zip(told).map(|(share, told)| (share + told, told)).collect()
}

/// What each of a column's lanes is drawn taller (or shorter) by, as `shares` says, of what is left to share. Taller,
/// every lane whose list grows takes an even share (its list shows more, however few it holds now: a to-do list of
/// two, the search's field and the time's readings drawn as they are, not stretched); shorter, those whose lists give
/// way.
fn shared(gives: &[Give], change: f32) -> Vec<f32> {
    let count = gives.len();
    let given = |at: usize| gives[at].shorter;
    let takers: Vec<usize> = if change >= 0.0 { (0..count).filter(|&at| gives[at].grows).collect() } else { (0..count).filter(|&at| given(at) > 0.0).collect() };
    let mut takers = takers;
    let mut shares = vec![0.0; count];
    if takers.is_empty() {
        return vec![change / count.max(1) as f32; count];
    }
    if change >= 0.0 {
        for &at in &takers {
            shares[at] = change / takers.len() as f32;
        }
        return shares;
    }
    // Shorter: the least giving give all they can first, the rest an even share of what is left.
    takers.sort_by(|a, b| given(*a).total_cmp(&given(*b)));
    let mut left = -change;
    for (done, &at) in takers.iter().enumerate() {
        let taken = (left / (takers.len() - done) as f32).min(given(at));
        shares[at] = -taken;
        left -= taken;
    }
    if left > 0.0 {
        for share in &mut shares {
            *share -= left / count as f32;
        }
    }
    shares
}

/// The height of the lane of module `id` showing `detail`, holding what
/// `seen` holds; `None` where there is no such lane.
pub fn lane_height(scene: &Scene, id: &str, seen: &Seen, detail: Detail) -> Option<f32> {
    let scene = Scene { seen, ..*scene };
    let blocks = lane(&scene, id, detail)?;
    Some(scene.theme.pad_top + scene.theme.pad_bottom + blocks.iter().map(Block::height).sum::<f32>())
}

/// The least height `id`'s lane is drawn at holding `seen`, at `detail`: as `lane_height`, its list at its foot given
/// way as far as it gives (see `gives`).
pub fn lane_least(scene: &Scene, id: &str, seen: &Seen, detail: Detail) -> Option<f32> {
    let scene = Scene { seen, ..*scene };
    let blocks = lane(&scene, id, detail)?;
    let gives = blocks.last().and_then(Block::list_tall).map_or(0.0, |tall| (tall - LIST_LEAST).max(0.0));
    Some(scene.theme.pad_top + scene.theme.pad_bottom + blocks.iter().map(Block::height).sum::<f32>() - gives)
}

/// What a board's sensor `name` of `group` ("temps" or "fans") is called, unless the user named it (see
/// `Prefs::sensor_name`): by what it is wired to, where the board is known; else by its number.
pub fn board_sensor(name: &str, group: &str, lang: Lang) -> String {
    if name.parse::<u32>().is_ok() {
        let numbered = if group == "fans" { ("风扇", "Fan") } else { ("传感器", "Sensor") };
        format!("{} {name}", lang.pick(numbered.0, numbered.1))
    } else {
        lang.name(name)
    }
}

/// The blocks of module `id`'s lane: all of it, or (`Compact`) none of the
/// rows below its figure and chart.
fn lane(scene: &Scene, id: &str, detail: Detail) -> Option<Vec<Block>> {
    // (A PC's page has no readings of it to draw from.)
    if id == PC_LANE {
        let pcs = scene.pcs.filter(|pcs| pcs.remote() && pcs.status.page())?;
        return Some(vec![Block::PcPage { name: pcs.name().to_string(), status: pcs.status, tall: (pcs.tall as f32).max(PC_PAGE_LEAST), wide: pcs.wide as f32 }]);
    }
    let (s, prefs, lang, info) = (scene.latest(), scene.prefs, scene.lang, scene.info);
    let hot_load = super::prefs::HOT_LOAD;
    let hot_temp = prefs.hot_temp;
    let full = detail == Detail::Full;
    // Whether the module's item is switched on.
    let on = |item: &str| prefs.shows(id, item);
    let chart = on("chart");
    let readout = |value: Option<f32>, read: Series| Block::Readout {
        figure: shown(value, |value| format!("{value:.0}")),
        unit: "%",
        hot: value.is_some_and(|value| value > hot_load),
        plot: chart.then(|| Plot::new(scene, vec![read], Some(100.0), Some(hot_load as f64))),
    };
    // A workbench lane in a shape of its own (see `Shape`).
    // (A note stuck on the desktop alone is its page whatever its size: it has none.)
    if let (Detail::Shape(_), Some(what)) = (detail, bench(scene, id)) {
        return Some(vec![Block::Bench(what)]);
    }
    Some(match id {
        "cpu" => {
            let sensors = s.cpu_sensors.as_ref();
            let temp = sensors.and_then(|c| c.temp);
            let had_temp = on("temp") && scene.seen.cpu_temp;
            let clock = s.ghz.map(|ghz| format!("{ghz:.2} GHz"));
            let had_clock = on("clock") && scene.seen.cpu_clock;
            // The temperature takes the corner, as on the GPU lanes; the
            // clock, the power and each chiplet's temperature go below.
            let aside = if had_temp {
                shown(temp, celsius)
            } else if had_clock {
                clock.clone().unwrap_or_else(|| UNREAD.into())
            } else {
                String::new()
            };
            let mut facts = Vec::new();
            // Cores of more than one kind: each kind's clock, the big first.
            let kinds = &s.kinds_ghz;
            if on("clock") && kinds.len() > 1 {
                let names: &[(&str, &str)] = if kinds.len() == 2 { &[("大核频率", "P-core clock"), ("小核频率", "E-core clock")] } else { &[("大核频率", "P-core clock"), ("小核频率", "E-core clock"), ("低功耗核频率", "LP E-core clock")] };
                for (ghz, (zh, en)) in kinds.iter().zip(names) {
                    facts.push((lang.pick(zh, en).into(), shown(*ghz, |ghz| format!("{ghz:.2} GHz")), false));
                }
            } else if had_temp && had_clock {
                facts.push((lang.pick("频率", "Clock").into(), clock.unwrap_or_else(|| UNREAD.into()), false));
            }
            if on("power") && scene.seen.cpu_power {
                facts.push((lang.pick("功耗", "Power").into(), shown(sensors.and_then(|c| c.power), |power| format!("{power:.1} W")), false));
            }
            // Its fans, of the board's seen turning (a header with none on it reads 0), as switched: its own by default
            // (see `prefs::CPU_FAN`). One alone, as "Fan" (unless the user named it); more, each by its name.
            if let Some(board) = scene.seen.board.as_ref().filter(|_| on("fans")) {
                let fans: Vec<&String> = board.fans.iter().filter(|n| board.turning.contains(n) && on(&format!("fans:{n}"))).collect();
                for n in &fans {
                    let rpm = s.board.as_ref().and_then(|b| b.fans.iter().find(|(read, _)| read == *n)).map(|(_, rpm)| *rpm);
                    let label = match prefs.given_name(&info.board, "fans", n) {
                        Some(given) => given.to_string(),
                        None if fans.len() == 1 => lang.pick("风扇", "Fan").into(),
                        None => prefs.sensor_name(&info.board, "fans", n, lang),
                    };
                    facts.push((label, shown(rpm, |rpm| format!("{rpm:.0} RPM")), false));
                }
            }
            let chiplets = &scene.seen.ccds;
            if on("ccds") && chiplets.len() > 1 {
                for &ccd in chiplets {
                    let value = sensors.and_then(|c| c.ccds.iter().find(|(read, _)| *read == ccd)).map(|(_, value)| *value);
                    facts.push((format!("CCD {}", ccd + 1), shown(value, celsius), value.is_some_and(|v| v > hot_temp)));
                }
            }
            if !full {
                facts.clear();
            }
            let mut blocks = vec![
                head("CPU", &info.cpu_name, aside, had_temp && temp.is_some_and(|t| t > hot_temp)),
                readout(s.cpu, std::rc::Rc::new(|s| s.cpu.map(f64::from))),
                Block::Facts { rows: facts, gap: 10.0, presses: Vec::new() },
            ];
            let threads = scene.seen.threads;
            if full && on("threads") && threads > 0 {
                let load = |i: usize| s.threads.get(i).copied().flatten();
                // Each one's tag: which thread, its clock and its load.
                let tag = |i: usize| {
                    let ghz = s.threads_ghz.get(i).copied().flatten();
                    let thread = if lang == Lang::Zh { format!("线程 {}", i + 1) } else { format!("Thread {}", i + 1) };
                    match ghz {
                        Some(ghz) => format!("{thread} · {ghz:.2} GHz · {}", shown(load(i), text::percent)),
                        None => format!("{thread} · {}", shown(load(i), text::percent)),
                    }
                };
                blocks.push(Block::Threads((0..threads).map(|i| (load(i).map(|load| load / 100.0), load(i).is_some_and(|load| load > hot_load), tag(i))).collect()));
            }
            blocks
        }
        _ if id.starts_with("gpu:") => {
            let index = info.gpu_of(id)?;
            let gpu = &info.gpus[index];
            let had = scene.seen.gpus.get(index).filter(|seen| seen.present)?;
            let reading = s.gpus.get(index);
            let shows_temp = on("temp") && had.temp;
            let temp = reading.and_then(|g| g.temp).filter(|_| shows_temp);
            let aside = if reading.is_some_and(|g| g.asleep) {
                sleeping(lang).into()
            } else if shows_temp {
                shown(temp, celsius)
            } else {
                String::new()
            };
            let usage = reading.and_then(|g| g.usage);
            let mut blocks = vec![
                head("GPU", &gpu.name, aside, temp.is_some_and(|t| t > hot_temp)),
                readout(usage, std::rc::Rc::new(move |s| s.gpus.get(index)?.usage.map(f64::from))),
            ];
            // (Of one built into the processor, the system's memory it takes too: see `GpuInfo::memory`.)
            if on("vram") {
                let used = reading.and_then(|g| gpu.memory_used(g));
                blocks.push(Block::Meter {
                    label: lang.pick("显存", "VRAM").into(),
                    fraction: used.map_or(0.0, |used| used as f32 / gpu.memory().max(1) as f32),
                    value: shown(used, |used| text::usage(used, gpu.memory())),
                    hot: false,
                    gap: 8.0,
                    opens: None,
                });
            }
            if full && on("engines") {
                // An engine the counters no longer list has nothing running
                // on it; with the engines unread, none is known.
                const SHOWN: [&str; 6] = ["3D", "Copy", "VideoDecode", "VideoEncode", "VideoCodec", "Compute"];
                for kind in had.engines.iter().map(String::as_str).filter(|kind| SHOWN.contains(kind)) {
                    let load = reading.and_then(|g| g.engines.as_ref()).map(|engines| engines.iter().find(|(known, _)| known == kind).map_or(0.0, |(_, load)| *load));
                    blocks.push(Block::Meter {
                        label: lang.name(kind),
                        fraction: load.unwrap_or(0.0) / 100.0,
                        value: shown(load, text::percent),
                        hot: load.is_some_and(|load| load > hot_load),
                        gap: 6.0,
                        opens: None,
                    });
                }
            }
            let mut facts = Vec::new();
            // (The warmest point of the chip, on the cards that say it apart: red as the temperature is.)
            if on("hotspot") && had.hot_spot {
                let hot_spot = reading.and_then(|g| g.hot_spot);
                facts.push((lang.pick("热点温度", "Hot spot").into(), shown(hot_spot, celsius), hot_spot.is_some_and(|t| t > scene.prefs.hot_temp)));
            }
            // (Its memory's, on the cards whose driver tells it: red as the temperature is.)
            if on("memtemp") && had.memory_temp {
                let memory_temp = reading.and_then(|g| g.memory_temp);
                facts.push((lang.pick("显存温度", "VRAM temperature").into(), shown(memory_temp, celsius), memory_temp.is_some_and(|t| t > scene.prefs.hot_temp)));
            }
            if on("clock") && had.clock {
                facts.push((lang.pick("频率", "Clock").into(), shown(reading.and_then(|g| g.clock_mhz), |clock| format!("{clock:.0} MHz")), false));
            }
            if on("power") && had.power {
                facts.push((lang.pick("功耗", "Power").into(), shown(reading.and_then(|g| g.power), |power| format!("{power:.1} W")), false));
            }
            if on("fan") && had.fan {
                facts.push((lang.pick("风扇", "Fan").into(), shown(reading.and_then(|g| g.fan_rpm), |rpm| format!("{rpm} RPM")), false));
            }
            // Memory the card borrows from the system's, where it has its own
            // besides (not where all of it is the system's, as on a Mac or of
            // one built into the processor: told as its memory).
            if on("shared") && gpu.shared_total > 0 && !gpu.integrated {
                facts.push((lang.pick("共享显存", "Shared").into(), shown(reading.and_then(|g| g.shared_used), |used| text::usage(used, gpu.shared_total)), false));
            }
            if full {
                blocks.push(Block::Facts { rows: facts, gap: 10.0, presses: Vec::new() });
            }
            blocks
        }
        "memory" => {
            let total = info.mem_total.max(1) as f64;
            let percent = (s.memory.used as f64 / total * 100.0) as f32;
            let mut facts = Vec::new();
            // What it runs at, and what it is rated for where that is more.
            if let Some((speed, rated)) = info.memory_speed.filter(|_| on("speed")) {
                let value = match rated {
                    Some(rated) if lang == Lang::Zh => format!("{speed} MT/s（额定 {rated}）"),
                    Some(rated) => format!("{speed} MT/s (rated {rated})"),
                    None => format!("{speed} MT/s"),
                };
                facts.push((lang.pick("频率", "Speed").into(), value, false));
            }
            // Each module's own temperature, as each chiplet's on the CPU lane.
            for i in 0..if on("dimms") { scene.seen.dimms } else { 0 } {
                let name = if lang == Lang::Zh { format!("内存条 {}", i + 1) } else { format!("Module {}", i + 1) };
                let value = s.dimm_temps.get(i).copied();
                facts.push((name, shown(value, celsius), value.is_some_and(|v| v > hot_temp)));
            }
            if on("committed") {
                facts.push((lang.pick("已提交", "Committed").into(), text::usage(s.memory.committed, s.memory.commit_limit), false));
            }
            if on("cached") {
                facts.push((lang.pick("缓存", "Cached").into(), text::size(s.memory.cached), false));
            }
            if !full {
                facts.clear();
            }
            vec![
                head(lang.pick("内存", "Memory"), info.memory_modules.clone().unwrap_or_default(), text::usage(s.memory.used, info.mem_total), false),
                Block::Readout {
                    figure: format!("{percent:.0}"),
                    unit: "%",
                    hot: percent > hot_load,
                    plot: chart.then(|| Plot::new(scene, vec![std::rc::Rc::new(move |s| Some(s.memory.used as f64 / total * 100.0))], Some(100.0), Some(hot_load as f64))),
                },
                Block::Facts { rows: facts, gap: 10.0, presses: Vec::new() },
            ]
        }
        "network" => {
            let bits = prefs.network.bits;
            let plot = Plot::new(scene, vec![std::rc::Rc::new(|s| s.net_down), std::rc::Rc::new(|s| s.net_up)], None, None);
            let scale = plot.max;
            let mut facts = Vec::new();
            let adapter = s.network.as_ref();
            if on("adapter") {
                facts.push((lang.pick("网卡", "Adapter").into(), adapter.map_or(lang.pick("未连接", "Not connected").into(), |a| a.model.clone()), false));
            }
            if on("wifi") && scene.seen.wifi {
                facts.push(("Wi-Fi".into(), shown(adapter.and_then(|a| a.wifi.clone()), |name| name), false));
            }
            // Each address a press on copies (one it has now): its row's name says so for a while.
            let mut presses = Vec::new();
            let now = std::time::Instant::now();
            let mut address = |facts: &mut Vec<(String, String, bool)>, address: Address, name: &str| {
                let value = adapter.and_then(|a| address.of(a));
                if value.is_some() {
                    presses.push((facts.len(), Hit::Address(address), address.said(now)));
                }
                facts.push((name.to_string(), shown(value, str::to_string), false));
            };
            if on("address") && scene.seen.address {
                address(&mut facts, Address::V4, "IPv4");
            }
            if on("address") && scene.seen.ipv6 {
                address(&mut facts, Address::V6, "IPv6");
            }
            if on("gateway") && scene.seen.gateway {
                address(&mut facts, Address::Gateway, lang.pick("网关", "Gateway"));
            }
            let link = |s: &Sample| s.network.as_ref().map(|a| a.link_bps).filter(|bps| *bps > 0);
            if on("link") && scene.seen.link {
                facts.push((lang.pick("链路", "Link").into(), shown(link(s), text::link_speed), false));
            }
            if on("latency") {
                facts.push((lang.pick("延迟", "Latency").into(), shown(s.ping_ms, |ms| format!("{ms:.0} ms")), false));
            }
            if on("loss") {
                facts.push((lang.pick("丢包", "Loss").into(), shown(s.ping_loss, |loss| if loss == 0.0 { "0%".into() } else { text::percent(loss * 100.0) }), s.ping_loss.is_some_and(|loss| loss >= LOSS_HOT)));
            }
            if on("totals") {
                let (down, up) = (text::bytes(s.net_total_down as f64), text::bytes(s.net_total_up as f64));
                let total = if lang == Lang::Zh { format!("下载 {down}，上传 {up}") } else { format!("{down} down, {up} up") };
                facts.push((lang.pick("开机以来", "Since boot").into(), total, false));
            }
            if !full {
                facts.clear();
                presses.clear();
            }
            vec![
                // The network it is on (the wireless network's name, else the connection's), by the adapter traffic
                // leaves by now, which may have changed.
                head(lang.pick("网络", "Network"), adapter.map_or(lang.pick("未连接", "Not connected").into(), |a| a.wifi.clone().unwrap_or_else(|| a.name.clone())), String::new(), false),
                Block::Rates {
                    rows: vec![
                        (lang.pick("下载", "Down").into(), shown(s.net_down, |rate| text::rate(rate, bits))),
                        (lang.pick("上传", "Up").into(), shown(s.net_up, |rate| text::rate(rate, bits))),
                    ],
                    plot: chart.then_some(plot),
                    scale: if chart { text::rate(scale, bits) } else { String::new() },
                },
                Block::Facts { rows: facts, gap: 10.0, presses },
            ]
        }
        "disk" => {
            let plot = Plot::new(scene, vec![std::rc::Rc::new(|s| s.disk_read), std::rc::Rc::new(|s| s.disk_write)], None, None);
            let scale = plot.max;
            let drives: &[(u32, String)] = if on("drives") { &scene.seen.drives } else { &[] };
            let temp = |id: u32| s.drive_temps.iter().find(|d| d.id == id).map(|d| d.celsius);
            let hottest = drives.iter().filter_map(|(id, _)| temp(*id)).fold(None, |max: Option<f32>, t| Some(max.map_or(t, |m| m.max(t))));
            // A drive's temperature takes the corner, as a GPU's does.
            let mut facts: Vec<(String, String, bool)> = Vec::new();
            // More than one drive: each on a line of its own, by name, with
            // its temperature (unread, for one that gives none).
            // (Those the machine started with, and any that has given a
            // temperature since: one plugged in later.)
            // Each line tells the drive's reading and writing (as switched on), then its temperature (as switched on),
            // each in a column of its own: the same reading lined up down the drives.
            let mut all: Vec<(u32, &String)> = info.drive_ids.iter().copied().zip(&info.drives).collect();
            all.extend(drives.iter().filter(|(id, _)| !info.drive_ids.contains(id)).map(|(id, name)| (*id, name)));
            let every = if on("drives") || on("rates") { all.len() } else { 0 };
            let mut lines: Vec<(String, Vec<Option<Cell>>)> = Vec::new();
            if every > 1 {
                for (id, name) in &all {
                    let value = temp(*id);
                    let mut cells = Vec::new();
                    // (A drive whose rates are not read leaves their columns empty.)
                    if on("rates") {
                        let rates = s.drive_rates.iter().find(|rate| rate.id == *id);
                        let rate = |lead: &str, of: Option<f64>| Cell { lead: lead.into(), value: shown(of, |rate| text::rate(rate, false)), hot: false };
                        cells.push(rates.map(|rates| rate(lang.pick("读", "R"), rates.read)));
                        cells.push(rates.map(|rates| rate(lang.pick("写", "W"), rates.write)));
                    }
                    if on("drives") {
                        cells.push(value.map(|t| Cell { lead: String::new(), value: celsius(t), hot: t > hot_temp }));
                    }
                    // (One that tells nothing: that it is not read, in its first column.)
                    if cells.iter().all(Option::is_none) {
                        cells[0] = Some(Cell { lead: String::new(), value: UNREAD.into(), hot: false });
                    }
                    lines.push(((*name).clone(), cells));
                }
            }
            if on("active") {
                facts.push((lang.pick("活动时间", "Active time").into(), shown(s.disk_active, text::percent), false));
            }
            // (Its drives' hottest at the corner, where they are shown.)
            let aside = if drives.is_empty() { String::new() } else { shown(hottest, celsius) };
            if !full {
                facts.clear();
                lines.clear();
            }
            // (The facts after the drives go on as their lines do, as one list.)
            let lines_shown = !lines.is_empty();
            vec![
                // Named below, where there are several.
                head(lang.pick("磁盘", "Disk"), if every > 1 { if lang == Lang::Zh { format!("{every} 块硬盘") } else { format!("{every} drives") } } else { info.drives.join(", ") }, aside, hottest.is_some_and(|t| t > hot_temp)),
                Block::Rates {
                    rows: vec![
                        (lang.pick("读取", "Read").into(), shown(s.disk_read, |rate| text::rate(rate, false))),
                        (lang.pick("写入", "Write").into(), shown(s.disk_write, |rate| text::rate(rate, false))),
                    ],
                    plot: chart.then_some(plot),
                    scale: if chart { text::rate(scale, false) } else { String::new() },
                },
                Block::Columns { rows: lines, gap: 10.0 },
                Block::Facts { rows: facts, gap: if lines_shown { FACT_GAP } else { 10.0 }, presses: Vec::new() },
            ]
        }
        "processes" => {
            let sort = prefs.processes.sort;
            let mut ranked: Vec<&ProcessSample> = s.processes.iter().collect();
            ranked.sort_by(|a, b| sort_value(b, sort).total_cmp(&sort_value(a, sort)));
            vec![head(lang.pick("进程", "Processes"), "", "", false), Block::Table {
                headings: vec![
                    ("CPU".into(), Some(ProcessSort::Cpu)),
                    (lang.pick("内存", "Memory").into(), Some(ProcessSort::Memory)),
                    (lang.pick("读写", "I/O").into(), Some(ProcessSort::Io)),
                    ("GPU".into(), Some(ProcessSort::Gpu)),
                ],
                sort: Some(sort),
                scrolls: true,
                widths: PROCESS_COLUMNS,
                rows: ranked
                    .iter()
                    .map(|p| [p.name.clone(), text::percent(p.cpu), text::size(p.mem), text::rate(p.io, false), shown(p.gpu, text::percent)])
                    .collect(),
                visible: if full { prefs.processes.count } else { prefs.processes.count.min(COMPACT_PROCESSES) },
            }]
        }
        "storage" => {
            // The drives switched on (see `Prefs::shows`), and the folders told of; neither, no lane.
            let drives: Vec<&String> = scene.seen.volumes.iter().filter(|name| on(&format!("volumes:{name}"))).collect();
            // (The folders told of are this PC's: not shown of another.)
            let rows = if scene.remote() { Vec::new() } else { folders::rows(lang) };
            if drives.is_empty() && rows.is_empty() {
                return None;
            }
            let over = !scene.remote() && crate::station::run::shown().folders_over;
            let aside = if over { folders::dropping(lang) } else { String::new() };
            let mut blocks = vec![head(lang.pick("存储", "Storage"), "", aside, false)];
            let divided = !drives.is_empty();
            for (i, name) in drives.into_iter().enumerate() {
                let volume = s.volumes.iter().find(|v| v.name == *name);
                let fraction = volume.map_or(0.0, |v| v.used as f32 / v.total.max(1) as f32);
                blocks.push(Block::Meter {
                    label: name.clone(),
                    fraction,
                    value: shown(volume, |v| text::usage(v.used, v.total)),
                    hot: fraction * 100.0 > hot_load,
                    gap: if i == 0 { 0.0 } else { 8.0 },
                    opens: scene.seen.volumes.iter().any(|seen| seen == name).then(|| name.chars().next()).flatten(),
                });
            }
            blocks.push(Block::Folders { rows, divided, over });
            blocks
        }
        "board" => {
            let had = scene.seen.board.as_ref()?;
            let board = s.board.as_ref();
            let named = |name: &str, group: &str| prefs.sensor_name(&info.board, group, name, lang);
            // Each sensor shown as it is switched (see `Prefs::shows`).
            let temps: Vec<&String> = had.temps.iter().filter(|n| on(&format!("temps:{n}"))).collect();
            let fans: Vec<&String> = had.fans.iter().filter(|n| on(&format!("fans:{n}"))).collect();
            let value = |list: Option<&Vec<(String, f32)>>, name: &str| list.and_then(|list| list.iter().find(|(n, _)| n == name)).map(|(_, v)| *v);
            vec![
                head(lang.pick("主板", "Motherboard"), &info.board, "", false),
                Block::Facts {
                    rows: temps
                        .iter()
                        .map(|n| {
                            let t = value(board.map(|b| &b.temps), n);
                            (named(n, "temps"), shown(t, celsius), t.is_some_and(|t| t > hot_temp))
                        })
                        .collect(),
                    gap: 0.0,
                    presses: Vec::new(),
                },
                Block::Facts {
                    rows: fans
                        .iter()
                        .filter(|_| full)
                        .map(|n| (named(n, "fans"), shown(value(board.map(|b| &b.fans), n), |rpm| format!("{rpm:.0} RPM")), false))
                        .collect(),
                    gap: 10.0,
                    presses: Vec::new(),
                },
            ]
        }
        "game" => {
            // A game played, or asked for by hand (waiting for its frames).
            // (In the panel as in the widgets: the game button is the same everywhere.)
            let by_hand = front_is_game();
            if !(scene.seen.game || by_hand) || game_hidden() {
                return None;
            }
            // In the panel, only a game found (one taken for a game by hand is
            // the widgets' own).
            let game = found_game(s);
            let pid = game.map(|g| g.pid);
            // Its screen's refresh rate in the corner: the most frames it can show.
            let refresh = game.and_then(|g| g.refresh_hz);
            // A stutter: a frame taking as long as three at the screen's rate.
            let stutter = refresh.map(|hz| 3000.0 / hz as f64);
            let longest = game.and_then(|g| g.longest_ms);
            let frametimes = on("frametimes");
            let mut facts = Vec::new();
            if on("low") {
                facts.push(("1% low".into(), shown(game.and_then(|g| g.low), |low| format!("{low:.0} FPS")), false));
            }
            // Beside its chart, with that on.
            if on("longest") && !frametimes {
                let hot = longest.zip(stutter).is_some_and(|(ms, stutter)| ms as f64 > stutter);
                facts.push((lang.pick("最长一帧", "Longest frame").into(), shown(longest, |ms| format!("{ms:.1} ms")), hot));
            }
            if on("usage") {
                let cpu = shown(game.and_then(|g| g.cpu), text::percent);
                let gpu = shown(game.and_then(|g| g.gpu), text::percent);
                facts.push((lang.pick("占用", "Use").into(), format!("CPU {cpu} · GPU {gpu}"), false));
            }
            if on("memory") {
                let memory = shown(game.and_then(|g| g.mem), text::size);
                let vram = shown(game.and_then(|g| g.vram), text::size);
                let value = if lang == Lang::Zh { format!("{memory} · 显存 {vram}") } else { format!("{memory} · VRAM {vram}") };
                facts.push((lang.pick("内存", "Memory").into(), value, false));
            }
            if on("limit") && scene.seen.game_limit {
                let limit = game.and_then(|g| g.gpu_limit);
                let value = shown(limit, |limit| {
                    match limit {
                        GpuLimit::Free => lang.pick("未受限", "Not limited"),
                        GpuLimit::Power => lang.pick("功耗墙", "Power limit"),
                        GpuLimit::Thermal => lang.pick("温度墙", "Thermal limit"),
                        GpuLimit::Hardware => lang.pick("硬件降频", "Slowed by board"),
                    }
                    .into()
                });
                facts.push((lang.pick("显卡", "GPU").into(), value, limit.is_some_and(|limit| matches!(limit, GpuLimit::Thermal | GpuLimit::Hardware))));
            }
            if on("time") {
                facts.push((lang.pick("已玩", "Played").into(), shown(game.map(|g| g.playing_s), |s| lang.duration(s)), false));
            }
            if on("mic") && scene.seen.mic {
                let muted = s.mic_muted;
                let value = shown(muted, |muted| if muted { lang.pick("已静音", "Muted") } else { lang.pick("开启", "On") }.into());
                facts.push((lang.pick("麦克风", "Microphone").into(), value, muted == Some(true)));
            }
            // Full scale: the screen's rate, or the most frames drawn, if more
            // (a game not held to the screen's rate draws frames it never shows).
            let most = scene.history.iter().filter_map(|s| same_game(s, pid).and_then(|g| g.fps).map(f64::from)).fold(0.0, f64::max);
            let scale = refresh.map(f64::from).map(|hz| hz.max(most));
            let mut blocks = vec![
                head(lang.pick("游戏", "Game"), game.map_or_else(|| if by_hand { waiting(lang) } else { String::new() }, |g| g.name.clone()), shown(refresh, |hz| lang.pick(&format!("屏幕 {hz} Hz"), &format!("Screen {hz} Hz")).to_string()), false),
                Block::Readout {
                    figure: shown(game.and_then(|g| g.fps), |fps| format!("{fps:.0}")),
                    unit: "FPS",
                    hot: false,
                    plot: chart.then(|| Plot::new(scene, vec![std::rc::Rc::new(move |s| same_game(s, pid).and_then(|g| g.fps).map(f64::from))], scale, None)),
                },
            ];
            if !full {
                facts.clear();
            }
            if full && frametimes {
                // Full scale: two frames at the screen's rate, or the longest
                // frame on screen, if longer, rounded up.
                let series: Series = std::rc::Rc::new(move |s| same_game(s, pid).and_then(|g| g.longest_ms).map(f64::from));
                let floor = stutter.map_or(MIN_FRAME_SCALE, |stutter| (stutter * 2.0 / 3.0).max(MIN_FRAME_SCALE));
                let peak = visible_peak(scene, &series).max(floor);
                blocks.push(Block::Trace {
                    label: lang.pick("帧时间", "Frame time").into(),
                    value: shown(longest, |ms| format!("{ms:.1} ms")),
                    hot: longest.zip(stutter).is_some_and(|(ms, stutter)| ms as f64 > stutter),
                    plot: Plot { series: vec![series], max: round_up(peak), hot: stutter },
                    gap: 10.0,
                });
            }
            blocks.push(Block::Facts { rows: facts, gap: 10.0, presses: Vec::new() });
            blocks
        }
        "battery" => {
            if !scene.seen.battery {
                return None;
            }
            let battery = s.battery.as_ref();
            let state = match battery {
                Some(battery) if battery.charging => lang.pick("正在充电", "Charging").to_string(),
                Some(battery) if battery.plugged => lang.pick("已接通电源", "Plugged in").to_string(),
                Some(battery) => match battery.seconds_left {
                    Some(left) => {
                        let left = lang.duration(left as u64);
                        if lang == Lang::Zh { format!("剩余 {left}") } else { format!("{left} left") }
                    }
                    None => lang.pick("使用电池", "On battery").into(),
                },
                None => UNREAD.into(),
            };
            // In, charging; out, what the whole machine draws.
            let power = |watts: f32| match watts {
                w if w > 0.05 => format!("{} {w:.1} W", lang.pick("充电", "In")),
                w if w < -0.05 => format!("{} {:.1} W", lang.pick("耗电", "Out"), -w),
                _ => "0 W".to_string(),
            };
            let mut facts = Vec::new();
            if scene.seen.battery_power && on("power") {
                facts.push((lang.pick("功率", "Power").to_string(), shown(battery.and_then(|b| b.watts), power), false));
            }
            if scene.seen.battery_health && on("health") {
                facts.push((lang.pick("健康度", "Health").to_string(), shown(battery.and_then(|b| b.health), |h| format!("{h:.0}%")), false));
            }
            if !full {
                facts.clear();
            }
            vec![
                head(lang.pick("电池", "Battery"), "", state, false),
                Block::Readout {
                    figure: shown(battery, |b| b.percent.to_string()),
                    unit: "%",
                    hot: battery.is_some_and(|b| !b.plugged && b.percent <= 20),
                    plot: chart.then(|| Plot::new(scene, vec![std::rc::Rc::new(|s| s.battery.as_ref().map(|b| b.percent as f64))], Some(100.0), None)),
                },
                Block::Facts { rows: facts, gap: 8.0, presses: Vec::new() },
            ]
        }
        "docker" => {
            use crate::reading::DockerSample;
            // Only while its engine runs (see `Seen::docker`).
            if !scene.seen.docker {
                return None;
            }
            let (context, state, mut containers) = match &s.docker {
                Some(DockerSample::Stopped { context }) => (context.clone(), lang.pick("未运行", "Not running").to_string(), Vec::new()),
                Some(DockerSample::Unsupported { context, .. }) => (context.clone(), lang.pick("不支持这种连接", "Connection type not supported").to_string(), Vec::new()),
                Some(DockerSample::Running { context, containers }) => {
                    let count = containers.len();
                    (context.clone(), if lang == Lang::Zh { format!("{count} 个容器") } else if count == 1 { "1 container".into() } else { format!("{count} containers") }, containers.iter().collect())
                }
                None => (String::new(), UNREAD.to_string(), Vec::new()),
            };
            containers.sort_by(|a, b| b.cpu.unwrap_or(0.0).total_cmp(&a.cpu.unwrap_or(0.0)));
            vec![
                // The head row holds the table's headings: the engine and
                // what it is doing go under the list.
                head("Docker", "", "", false),
                Block::Table {
                    headings: vec![
                        ("CPU".into(), None),
                        (lang.pick("内存", "Memory").into(), None),
                        (lang.pick("网络", "Network").into(), None),
                        (lang.pick("读写", "I/O").into(), None),
                    ],
                    sort: None,
                    rows: containers
                        .iter()
                        .map(|c| [c.name.clone(), shown(c.cpu, text::percent), shown(c.mem, text::size), shown(c.net, |rate| text::rate(rate, false)), shown(c.io, |rate| text::rate(rate, false))])
                        .collect(),
                    // A row for each of the most there have been at once (an
                    // open panel is laid out for those), as many as the
                    // processes' list shows at most.
                    visible: scene.seen.containers.min(if full { prefs.processes.count } else { prefs.processes.count.min(COMPACT_PROCESSES) }),
                    scrolls: false,
                    widths: CONTAINER_COLUMNS,
                },
                Block::Facts { rows: vec![(if context.is_empty() { "Docker".into() } else { context }, state, false)], gap: 6.0, presses: Vec::new() },
            ]
        }
        "devices" => {
            // Only while one is connected (see `Seen::devices`).
            if scene.seen.devices.is_empty() {
                return None;
            }
            // (Those the lane holds, as they are now: one joined since it was laid out is taken in where it fits, see
            // `Opening::grow`.)
            let devices: Vec<DeviceSample> = s.devices.iter().filter(|device| scene.seen.devices.iter().any(|(key, ..)| *key == device.key)).cloned().collect();
            // (Listed, a row for each, compact too: as chosen. As rings, compact, their rings alone whatever they are.)
            let rings = scene.prefs.devices.form == DevicesForm::Rings && (!full || rings_alone(&devices));
            vec![head(lang.pick("设备", "Devices"), "", "", false), Block::Devices { devices, rings, full }]
        }
        "wsl" => {
            use crate::reading::WslSample;
            // Only while its machine runs (see `Seen::wsl`): stopped while the panel is up, the panel is laid out anew
            // without it (see `Seen::join`).
            if !scene.seen.wsl {
                return None;
            }
            let (state, distros, cpu, used, total, gpu) = match &s.wsl {
                Some(WslSample::Missing) => (lang.pick("未安装", "Not installed"), None, None, None, None, None),
                Some(WslSample::Stopped) => (lang.pick("已停止", "Stopped"), None, None, None, None, None),
                Some(WslSample::Running { distros, cpu, used, total, gpu }) => (lang.pick("运行中", "Running"), distros.as_ref(), *cpu, *used, *total, *gpu),
                None => (UNREAD, None, None, None, None, None),
            };
            let names = match distros {
                Some(names) if names.is_empty() => lang.pick("没有发行版在运行", "No distribution running").to_string(),
                Some(names) => names.join(", "),
                None => String::new(),
            };
            // Its processors in the figure (named, as the lane is not theirs
            // alone), its memory and its GPU charted under them.
            let mut figure = readout(cpu, std::rc::Rc::new(|s| match &s.wsl {
                Some(crate::reading::WslSample::Running { cpu, .. }) => cpu.map(f64::from),
                _ => None,
            }));
            if let Block::Readout { unit, .. } = &mut figure {
                *unit = "% CPU";
            }
            let mut blocks = vec![head("WSL", if on("distros") { names } else { String::new() }, state, false), figure];
            if on("memory") {
                let both = used.zip(total);
                let value = shown(both, |(used, total)| text::usage(used, total));
                let series: Series = std::rc::Rc::new(|s| match &s.wsl {
                    Some(crate::reading::WslSample::Running { used: Some(used), total: Some(total), .. }) => Some(*used as f64 / (*total).max(1) as f64 * 100.0),
                    _ => None,
                });
                if chart {
                    blocks.push(Block::Trace { label: lang.pick("内存", "Memory").into(), value, hot: false, plot: Plot::new(scene, vec![series], Some(100.0), None), gap: 10.0 });
                } else {
                    blocks.push(Block::Meter {
                        label: lang.pick("内存", "Memory").into(),
                        fraction: both.map_or(0.0, |(used, total)| used as f32 / total.max(1) as f32),
                        value,
                        hot: false,
                        gap: 8.0,
                        opens: None,
                    });
                }
            }
            // The GPU as the memory: charted with the usage chart on.
            if on("gpu") {
                let value = shown(gpu, text::percent);
                let hot = gpu.is_some_and(|gpu| gpu > hot_load);
                if chart {
                    let series: Series = std::rc::Rc::new(|s| match &s.wsl {
                        Some(crate::reading::WslSample::Running { gpu, .. }) => gpu.map(f64::from),
                        _ => None,
                    });
                    blocks.push(Block::Trace { label: "GPU".into(), value, hot, plot: Plot::new(scene, vec![series], Some(100.0), Some(hot_load as f64)), gap: 10.0 });
                } else {
                    blocks.push(Block::Meter { label: "GPU".into(), fraction: gpu.unwrap_or(0.0) / 100.0, value, hot, gap: 8.0, opens: None });
                }
            }
            blocks
        }
        // The time of day, and the day under its name, as the sample has them.
        // With it, what else is the PC's own to set at a glance: how loud the sound is, and what plays (as last
        // looked at: see `playing`).
        "time" => {
            // (Another PC's: its own clock where it is, what plays there; see `Pcs::playing`.)
            let there = scene.pcs.filter(|pcs| pcs.remote()).and_then(|pcs| pcs.playing.as_ref());
            let now = there.map_or_else(|| text::Local::at(s.t), |there| text::Local::at_offset(there.clock, there.offset_min));
            let (figure, unit) = now.time(text::twelve_hours(), lang);
            let mut blocks = vec![Block::Dated { title: lang.pick("时间", "Time").into(), dates: now.dates(lang, super::prefs::lunar(&scene.prefs.modules, lang)) }, Block::Readout { figure, unit, hot: false, plot: None }];
            // Each of what plays as the panel was laid out for it (see `Seen::note_playing`): not there yet, nothing
            // (drawn as it came, it was drawn over the lane under, the panel laid out before it was known); there and
            // gone a while, its room kept, as a reading's is.
            let seen = scene.seen;
            let heard = match there {
                Some(there) => Some(there.now.clone()),
                None => crate::playing::now(),
            };
            if on("sound") && seen.sound {
                #[cfg(windows)]
                let (output, open) = match there {
                    Some(there) => (there.output.clone(), false),
                    None => (crate::audio::output().map(|output| output.name), scene.sound_open),
                };
                #[cfg(not(windows))]
                let (output, open) = (there.and_then(|there| there.output.clone()), false);
                blocks.push(match heard.as_ref().and_then(|heard| heard.volume.map(|level| (level, heard.muted))) {
                    Some((level, muted)) => Block::Sound { level, muted, output, open },
                    None => Block::Room(Block::Sound { level: 0, muted: false, output: None, open: false }.height()),
                });
            }
            if on("media") && seen.media {
                let heard = heard.clone().unwrap_or_default();
                let (title, about) = said_of(&heard, lang);
                blocks.push(Block::Playing { title, about, playing: heard.playing, players: heard.players });
                if seen.timeline {
                    blocks.push(match heard.timeline {
                        Some(timeline) => {
                            let whole = |seconds: f64| seconds.max(0.0).round() as u32;
                            Block::Progress { at: whole(timeline.at).min(whole(timeline.length)), length: whole(timeline.length), seekable: timeline.seekable }
                        }
                        None => Block::Room(Block::Progress { at: 0, length: 0, seekable: false }.height()),
                    });
                }
            }
            // The music's line, while what plays is it (a video playing meanwhile has none); none where none were found.
            // (Another PC's lines are not shown: its music is not followed here.)
            if on("lyrics") && seen.lyric && there.is_none() {
                let heard = playing_music();
                blocks.push(match sung_now(heard.as_ref(), lang, prefs.shows("lyrics", "translation")).filter(|_| heard.is_some()) {
                    Some((line, under, said)) => Block::Lyric { line, under, said, glide: glide_of(heard.as_ref()) },
                    None => Block::Room(Block::Lyric { line: String::new(), under: String::new(), said: false, glide: Glide::default() }.height()),
                });
            }
            blocks
        }
        "station" => station_lane(full, scene.tab, lang),
        "apps" => apps_lane(full, crate::station::apps::always_named(), scene.theme, lang),
        "notes" => notes_lane(full, lang),
        "todo" => todo::todo_lane(full, lang),
        "calendar" => calendar::calendar_lane(full, prefs, lang),
        "search" => vec![Block::Search { keys: crate::tray::search_keys() }],
        id if id.starts_with(STUCK_NOTE_LANE) => return stuck_note_lane(&id[STUCK_NOTE_LANE.len()..], lang),
        // What plays, in a widget merged with readings: drawn apart (see `Scene::music_apart`), its lane its head and
        // room under it (a player's, full; a strip's, compact).
        "lyrics" if scene.music_apart => {
            let heard = crate::playing::music();
            vec![
                head(lang.pick("音乐", "Music"), heard.as_ref().map_or(String::new(), |heard| heard.app.clone()), "", false),
                Block::Room(if full { MUSIC_ROOM.0 } else { MUSIC_ROOM.1 }),
            ]
        }
        "system" => {
            let rows = [
                ("uptime", lang.pick("开机时长", "Uptime"), lang.duration(s.system.uptime_s)),
                ("processes", lang.pick("进程", "Processes"), s.system.processes.to_string()),
                ("threads", lang.pick("线程", "Threads"), s.system.threads.to_string()),
                ("handles", lang.pick("句柄", "Handles"), s.system.handles.to_string()),
            ];
            vec![
                head(lang.pick("系统", "System"), "", "", false),
                // Past `Full`, the first of them alone.
                Block::Facts {
                    rows: rows
                        .into_iter()
                        .filter(|(item, ..)| on(item))
                        .map(|(_, label, value)| (label.into(), value, false))
                        .take(if full { usize::MAX } else { 1 })
                        .collect(),
                    gap: 0.0,
                    presses: Vec::new(),
                },
            ]
        }
        #[cfg(windows)]
        AI_LANE => return ai::ai_lane(prefs, lang, detail, scene.theme),
        _ => return None,
    })
}

fn sort_value(p: &ProcessSample, sort: ProcessSort) -> f64 {
    match sort {
        ProcessSort::Cpu => p.cpu as f64,
        ProcessSort::Memory => p.mem as f64,
        ProcessSort::Io => p.io,
        // Not read sorts last.
        ProcessSort::Gpu => p.gpu.map_or(-1.0, f64::from),
    }
}

/// Rounds a byte rate up to 1, 2 or 5 times a power of ten of its unit.
fn round_up_rate(value: f64) -> f64 {
    let unit = 1024f64.powf((value.ln() / 1024f64.ln()).floor());
    let magnitude = 10f64.powf((value / unit).log10().floor());
    let leading = value / unit / magnitude;
    let step = if leading <= 1.0 { 1.0 } else if leading <= 2.0 { 2.0 } else if leading <= 5.0 { 5.0 } else { 10.0 };
    step * magnitude * unit
}

/// The most `series` reads in the samples on screen, or 0.
fn visible_peak(scene: &Scene, series: &Series) -> f64 {
    let oldest = scene.pen_ms - scene.prefs.chart_seconds * 1000.0;
    scene.history.iter().filter(|s| s.t as f64 >= oldest).filter_map(|s| series(s)).fold(0.0, f64::max)
}

/// Rounds `value` (above 0) up to 1, 2 or 5 times a power of ten.
fn round_up(value: f64) -> f64 {
    let magnitude = 10f64.powf(value.log10().floor());
    let leading = value / magnitude;
    let step = if leading <= 1.0 { 1.0 } else if leading <= 2.0 { 2.0 } else if leading <= 5.0 { 5.0 } else { 10.0 };
    step * magnitude
}

fn full_scale(scene: &Scene, series: &[Series]) -> f64 {
    let oldest = scene.pen_ms - scene.prefs.chart_seconds * 1000.0;
    let peak = scene
        .history
        .iter()
        .filter(|s| s.t as f64 >= oldest)
        .flat_map(|s| series.iter().filter_map(move |read| read(s)))
        .fold(MIN_RATE_SCALE, f64::max);
    round_up_rate(peak)
}

/// Where each column starts, and the tallest column's height, when the
/// lanes, in order and `gap` apart, are split into `columns` so the tallest
/// is as short as it can be.
pub fn split(heights: &[f32], columns: usize, gap: f32) -> (Vec<usize>, f32) {
    let n = heights.len();
    // With every module switched off, there is only the bar.
    if n == 0 {
        return (vec![0; columns], 0.0);
    }
    let span = |from: usize, to: usize| heights[from..to].iter().sum::<f32>() + (to - from).saturating_sub(1) as f32 * gap;
    let mut best = vec![vec![f32::INFINITY; n + 1]; columns + 1];
    let mut from = vec![vec![0usize; n + 1]; columns + 1];
    best[0][0] = 0.0;
    for k in 1..=columns {
        for i in k..=n {
            for j in (k - 1)..i {
                let candidate = best[k - 1][j].max(span(j, i));
                if candidate < best[k][i] {
                    best[k][i] = candidate;
                    from[k][i] = j;
                }
            }
        }
    }
    let mut cuts = vec![0; columns];
    let mut i = n;
    for k in (1..=columns).rev() {
        cuts[k - 1] = from[k][i];
        i = from[k][i];
    }
    (cuts, best[columns][n])
}

/// A rectangle in DIPs: left, top, width, height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The panel laid out: lanes dealt into columns, and the bar below them.
/// Where a panel's rail goes (see `Layout::with_rail`): along its start (the screen's left edge), its end (the right),
/// or under its columns (the top edge's panel).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RailSide {
    Start,
    End,
    Bottom,
}

/// A rail's width beside the columns, and its height under them.
pub const RAIL_W: f32 = 60.0;
pub const RAIL_ROW: f32 = 56.0;
/// The least a rail down a side is tall: its foot's buttons, a thing over them (named, the longer), and the room round
/// them (see `paint_rail`).
pub(crate) const RAIL_LEAST: f32 = RAIL_FOOT + RAIL_NAMED_CELL + 16.0;

/// How long a rail down a side is to show all of `things` (`named` under their pictures or not: see `apps::always_named`) and
/// the place to add more over its foot, with the room round them (see `paint_rail`).
pub(crate) fn rail_length(things: usize, named: bool) -> f32 {
    RAIL_FOOT + 16.0 + (things + 1) as f32 * rail_cell(named)
}
/// The room a rail's foot takes along it: the room before its two buttons (see `paint_rail`), and them.
const RAIL_FOOT: f32 = RAIL_FOOT_GAP + 2.0 * BUTTON + BUTTON_GAP;
const RAIL_FOOT_GAP: f32 = 8.0;

#[derive(Clone)]
pub struct Layout {
    pub columns: usize,
    pub cuts: Vec<usize>,
    pub heights: Vec<f32>,
    /// The tallest column; every column is drawn this tall.
    pub lanes_height: f32,
    /// How much shorter than in `heights` each lane may be drawn (see `giving`); none, each lane takes an even share of
    /// what its column is made taller or shorter by.
    /// How much more each lane takes to tell more, given more room (see `telling`).
    tells: Vec<f32>,
    gives: Vec<Give>,
    outer: (f32, f32, f32),
    /// The band naming the PC a widget shows, under its lanes (see `named_band`): none where it names none.
    named: f32,
    lane_gap: f32,
    column_gap: f32,
    bar_gap: f32,
    bar_height: f32,
    /// Each column's width: as designed, or wider (see `stretched`).
    column_width: f32,
    /// Each column's width as laid out for what its lanes are (see `widened`), before it was made wider or narrower
    /// for the room it is given (see `stretched`, `fitted`): what `wider` tells the lanes they have past.
    laid_column: f32,
    /// How much taller than its lanes need each column was made, for their
    /// charts to grow into (see `stretched`).
    grow: f32,
    /// The lane drawn as a rail instead of in a column (its place among the lanes; `heights` leaves it out), and
    /// where; the panel's bar's buttons are at the rail's foot then, and the bar goes.
    rail: Option<(usize, RailSide)>,
}

impl Layout {
    /// The fewest columns, up to `max_columns`, whose tallest fits in `room`
    /// DIPs (bar included); failing that, the most.
    pub fn new(heights: Vec<f32>, room: f32, max_columns: usize, theme: &Theme) -> Self {
        let most = max_columns.min(heights.len()).max(1);
        let chrome = theme.outer.0 + named_band(theme) + theme.outer.2 + theme.bar_gap + theme.bar_height;
        let mut chosen = (1, split(&heights, 1, theme.lane_gap));
        for columns in 1..=most {
            chosen = (columns, split(&heights, columns, theme.lane_gap));
            if chosen.1 .1 + chrome <= room {
                break;
            }
        }
        let (columns, (cuts, tallest)) = chosen;
        Layout::built(heights, columns, cuts, tallest, theme)
    }

    /// The lanes in exactly `columns` columns (at least one, and no more
    /// than there are lanes), however tall that makes them.
    pub fn with_columns(heights: Vec<f32>, columns: usize, theme: &Theme) -> Self {
        let columns = columns.min(heights.len()).max(1);
        let (cuts, tallest) = split(&heights, columns, theme.lane_gap);
        Layout::built(heights, columns, cuts, tallest, theme)
    }

    fn built(heights: Vec<f32>, columns: usize, cuts: Vec<usize>, tallest: f32, theme: &Theme) -> Self {
        Layout {
            columns,
            cuts,
            heights,
            lanes_height: tallest,
            tells: Vec::new(),
            gives: Vec::new(),
            outer: theme.outer,
            named: named_band(theme),
            lane_gap: theme.lane_gap,
            column_gap: theme.column_gap,
            bar_gap: theme.bar_gap,
            bar_height: theme.bar_height,
            column_width: COLUMN_WIDTH,
            laid_column: COLUMN_WIDTH,
            grow: 0.0,
            rail: None,
        }
    }

    /// The same with each lane able to be drawn shorter by `gives` (in the order of the lanes, see `gives`): made larger
    /// or smaller than its lanes need (see `fitted`), the lanes with a list at their foot take it (see `shares`).
    /// The same with each lane given more room first by as much as it takes to tell more (`tells`, in the order of the
    /// lanes: see `Block::told_height`), where it is made taller.
    pub fn telling(mut self, tells: Vec<f32>) -> Self {
        self.tells = tells;
        self
    }

    /// (Given for every lane, the rail's among them, where it has one: the rail's left out, as its height is.)
    pub fn giving(mut self, mut gives: Vec<Give>) -> Self {
        if let Some((at, _)) = self.rail.filter(|_| gives.len() > self.heights.len()) {
            gives.remove(at.min(gives.len() - 1));
        }
        self.gives = gives;
        self
    }

    /// The least it may be made as tall as, its lanes each as short as it gives (see `giving`), its columns as they are.
    pub fn least_height(&self) -> f32 {
        let least = (0..self.columns)
            .map(|column| {
                let start = self.cuts[column];
                let end = self.cuts.get(column + 1).copied().unwrap_or(self.heights.len());
                (start..end).map(|at| self.heights[at] - self.gives.get(at).map_or(0.0, |give| give.shorter)).sum::<f32>() + (end - start).saturating_sub(1) as f32 * self.lane_gap
            })
            .fold(0.0, f32::max);
        self.height() - self.lanes_height + least
    }

    /// The same with the lane at `at` among the lanes (its height left out of the columns') drawn as a rail at `side`,
    /// down a side `length` long where the columns are shorter.
    pub fn with_rail(mut self, at: usize, side: RailSide, length: f32) -> Self {
        self.rail = Some((at, side));
        self.bar_gap = 0.0;
        self.bar_height = 0.0;
        // (A rail down a side as tall as the columns, and no shorter than it is long nor than its foot and a thing
        // over it: with few lanes, or none, beside it, the columns are drawn as tall.)
        if side != RailSide::Bottom {
            self.lanes_height = self.lanes_height.max(length).max(RAIL_LEAST);
        }
        self
    }

    /// The rail's lane and where it goes, if it has one.
    pub fn rail(&self) -> Option<(usize, RailSide)> {
        self.rail
    }

    /// The room the rail takes beside the columns.
    fn rail_across(&self) -> f32 {
        match self.rail {
            Some((_, RailSide::Start | RailSide::End)) => RAIL_W + self.column_gap,
            _ => 0.0,
        }
    }

    /// The room the rail takes under the columns.
    fn rail_down(&self) -> f32 {
        match self.rail {
            Some((_, RailSide::Bottom)) => RAIL_ROW + self.lane_gap,
            _ => 0.0,
        }
    }

    /// The same, each lane at least `wide` wide (as wide as its widest lane is to be drawn: see `wide`), its columns as
    /// much wider as that takes (their share of the room at the panel's sides too: see `lanes`).
    pub fn widened(mut self, wide: f32) -> Self {
        self.column_width = self.column_width.max(wide + 2.0 * self.outer.1 / self.columns as f32);
        self.laid_column = self.column_width;
        self
    }

    /// How much wider each lane is drawn than it was laid out (a workbench widget made wider, a panel stretched):
    /// room across for lanes that tell more given it (see `Devices::of`). Never less than nothing.
    pub fn wider(&self) -> f32 {
        (self.column_width - self.laid_column).max(0.0)
    }

    /// The same, `by` DIPs wider and taller: the width shared out among
    /// the columns, the height given to every column, for its charts (see
    /// `grows`).
    pub fn stretched(mut self, by: (f32, f32)) -> Self {
        self.column_width += by.0.max(0.0) / self.columns as f32;
        self.lanes_height += by.1.max(0.0);
        self.grow = by.1.max(0.0);
        self
    }

    /// The same, as large as `size` (DIPs) whatever it is laid out as: its columns as wide as that leaves them, and as
    /// tall (shorter, its lanes' lists given way: see `paint_lane`). A workbench widget's, laid out again for its size,
    /// not scaled to it.
    pub fn fitted(mut self, size: (f32, f32)) -> Self {
        let chrome = self.outer.0 + self.outer.2 + self.rail_down() + self.named + self.bar_gap + self.bar_height;
        self.column_width = (size.0 - self.rail_across() - (self.columns - 1) as f32 * self.column_gap) / self.columns as f32;
        self.lanes_height = size.1 - chrome;
        self.grow = 0.0;
        self
    }

    /// The shape each workbench lane in a shape is drawn in (see `paint_bench`), as the room it is given is; in order of
    /// the lanes.
    pub fn shapes(&self, theme: &Theme) -> Vec<Shape> {
        let (pad_x, pad_top, pad_bottom) = bench_pads(theme);
        let mut lanes = self.lanes();
        if let Some((at, _)) = self.rail {
            lanes.remove(at.min(lanes.len() - 1));
        }
        lanes.iter().map(|lane| Shape::of((lane.w - 2.0 * pad_x, lane.h - pad_top - pad_bottom))).collect()
    }

    /// How what it shows flows in its columns: how many of the station's cards, and of quick launch's things, go
    /// across one (as it is laid out again for another width, these change by steps: see `widget`'s turns).
    pub fn flow(&self, theme: &Theme) -> (usize, usize) {
        let inner = self.column_width - 2.0 * theme.pad_x;
        (cards_across(inner), ((inner / APP_CELL_W) as usize).max(1))
    }

    /// How much each lane's charts may grow, in order of the lanes: its even share of what the layout was stretched
    /// by, as far as the room it is given takes it, past what it takes to tell more in (see `shares`: where the lanes
    /// that tell more took the stretch, the others' charts grew past their lanes, over the lane under).
    pub fn grows(&self) -> Vec<f32> {
        let mut grows: Vec<f32> = self
            .allotted()
            .into_iter()
            .map(|(_, count, (extra, told))| (self.grow / count as f32).min(extra - told).max(0.0))
            .collect();
        if let Some((at, _)) = self.rail {
            grows.insert(at.min(grows.len()), 0.0);
        }
        grows
    }

    /// Each lane (not the rail's) by its place in order: its column, how many lanes are in that column, and what it is
    /// given past its height and how much of that to tell more in (see `shares`). A shorter column's lanes share
    /// what is left over, so every column ends at the same line.
    fn allotted(&self) -> Vec<(usize, usize, (f32, f32))> {
        let mut allotted = Vec::with_capacity(self.heights.len());
        for column in 0..self.columns {
            let start = self.cuts[column];
            let end = self.cuts.get(column + 1).copied().unwrap_or(self.heights.len());
            let count = end - start;
            let natural = self.heights[start..end].iter().sum::<f32>() + count.saturating_sub(1) as f32 * self.lane_gap;
            let gives: Vec<Give> = (start..end).map(|at| self.gives.get(at).copied().unwrap_or_default()).collect();
            let tells: Vec<f32> = (start..end).map(|at| self.tells.get(at).copied().unwrap_or(0.0)).collect();
            allotted.extend(shares(&gives, &tells, self.lanes_height - natural).into_iter().map(|share| (column, count, share)));
        }
        allotted
    }

    pub fn width(&self) -> f32 {
        self.columns as f32 * self.column_width + (self.columns - 1) as f32 * self.column_gap + self.rail_across()
    }

    pub fn height(&self) -> f32 {
        self.outer.0 + self.lanes_height + self.rail_down() + self.named + self.outer.2 + self.bar_gap + self.bar_height
    }

    /// The band under its lanes naming the PC a widget shows, where it has one (see `named_band`).
    pub fn named(&self) -> Option<Rect> {
        (self.named > 0.0).then(|| Rect { x: 0.0, y: self.outer.0 + self.lanes_height + self.rail_down(), w: self.width(), h: self.named })
    }

    /// On glass, the piece of glass under the lanes the PC is named on (see `named_band`): as wide as they are, as far
    /// under them as they are from each other.
    pub fn named_piece(&self) -> Option<Rect> {
        self.named().map(|band| Rect { x: self.outer.1, y: band.y + self.lane_gap, w: band.w - 2.0 * self.outer.1, h: band.h - self.lane_gap })
    }

    /// Where a column starts across.
    fn column_x(&self, column: usize) -> f32 {
        let (_, side, _) = self.outer;
        let column_width = (self.width() - self.rail_across() - 2.0 * side - (self.columns - 1) as f32 * self.column_gap) / self.columns as f32;
        let start = if matches!(self.rail, Some((_, RailSide::Start))) { side + self.rail_across() } else { side };
        start + column as f32 * (column_width + self.column_gap)
    }

    /// Each lane's box, in order. A shorter column's lanes share what is
    /// left over, so every column ends at the same line.
    /// (The rail's lane, where there is one, is its rail's box, in its place among them.)
    pub fn lanes(&self) -> Vec<Rect> {
        let (top, side, _) = self.outer;
        let column_width = (self.width() - self.rail_across() - 2.0 * side - (self.columns - 1) as f32 * self.column_gap) / self.columns as f32;
        let mut boxes = Vec::with_capacity(self.heights.len() + 1);
        let mut y = top;
        for (at, (column, _, (extra, _))) in self.allotted().into_iter().enumerate() {
            if self.cuts[column] == at {
                y = top;
            }
            let height = self.heights[at] + extra;
            boxes.push(Rect { x: self.column_x(column), y, w: column_width, h: height });
            y += height + self.lane_gap;
        }
        if let Some((at, rail)) = self.rail {
            let width = self.width();
            let rail = match rail {
                RailSide::Start => Rect { x: side, y: top, w: RAIL_W, h: self.lanes_height },
                RailSide::End => Rect { x: width - side - RAIL_W, y: top, w: RAIL_W, h: self.lanes_height },
                RailSide::Bottom => Rect { x: side, y: top + self.lanes_height + self.lane_gap, w: width - 2.0 * side, h: RAIL_ROW },
            };
            boxes.insert(at.min(boxes.len()), rail);
        }
        boxes
    }

    pub fn bar(&self) -> Rect {
        let y = self.outer.0 + self.lanes_height + self.rail_down() + self.named + self.outer.2 + self.bar_gap;
        Rect { x: 0.0, y, w: self.width(), h: self.bar_height }
    }

    /// How wide a percentage chart is (rate charts are a little narrower), in the first of `lanes` (laid out here)
    /// that draws one: none where none does (a workbench, or quick launch alone on its rail).
    pub fn plot_width(&self, theme: &Theme, lanes: &[Lane]) -> Option<f32> {
        lanes.iter().zip(self.lanes()).find(|(lane, _)| lane.charts()).map(|(_, area)| area.w - 2.0 * theme.pad_x - LABEL - LABEL_GAP)
    }
}

/// How each of `lanes` that lays itself out in the room `layout` gives it is laid out there (the AI component's in a
/// widget: see `ai::arranged`), in their order: laid out otherwise as a widget is sized, it turns into that as into
/// another form (see `widget::Readings::show`).
pub fn arranged(frame: &dyn Canvas, scene: &Scene, lanes: &[Lane], layout: &Layout) -> Vec<Option<ai::Arranged>> {
    lanes
        .iter()
        .zip(layout.lanes())
        .filter_map(|(lane, area)| match lane.blocks.as_slice() {
            [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] => Some(ai::arranged(frame, scene, lane.ink, (dock, mounted, rich), (area.x, area.y, area.w, area.h))),
            _ => None,
        })
        .collect()
}

/// Draws one pass over the panel with its top-left corner at the origin,
/// and returns where clicks and wheel turns land.
pub fn paint(frame: &dyn Canvas, scene: &Scene, lanes: &[Lane], layout: &Layout, pass: Pass) -> Vec<HitBox> {
    let theme = scene.theme;
    let mut hits = Vec::new();
    let boxes = layout.lanes();
    let rail = layout.rail();
    for (at, ((lane, area), grow)) in lanes.iter().zip(&boxes).zip(layout.grows()).enumerate() {
        // The rail's lane (quick launch's) along the edge, its own way.
        if let Some((_, side)) = rail.filter(|(rail, _)| *rail == at) {
            if pass == Pass::Content {
                frame.scope(&lane.id);
                paint_rail(frame, scene, lane, *area, side, &mut hits);
                frame.unscope();
            }
            continue;
        }
        paint_lane(frame, scene, lane, *area, (grow, layout.wider()), pass, &mut hits);
        // Chart paper rules each lane off below; the last rule in a column
        // also sets off the bar.
        if pass == Pass::Content && theme.ruled {
            frame.scope(&format!("{}.rule", lane.id));
            frame.fill(theme.rule, area.x, area.y + area.h - 1.0, area.w, 1.0);
            frame.unscope();
        }
    }
    if pass == Pass::Content {
        if theme.ruled {
            frame.scope("columns");
            for column in 1..layout.columns {
                let x = layout.column_x(column);
                frame.fill(theme.rule, x, 0.0, 1.0, layout.lanes_height);
            }
            frame.unscope();
        }
        // (A widget showing another PC: named under its lanes, in the middle, its line the band's top (a lane's own room
        // under it is over it, and on paper the rule after it); on glass, on a piece of its own.)
        if let Some(band) = layout.named() {
            let middle = match layout.named_piece().filter(|_| theme.skin == Skin::Glass) {
                Some(piece) => piece.y + piece.h / 2.0,
                None => band.y + NAME_LINE / 2.0,
            };
            paint_foot_name(frame, scene, (band.w / 2.0, middle), band.w - 2.0 * (theme.outer.1 + theme.pad_x), &mut hits);
        }
        // (None where it has no room: a widget of the workbench's lanes.)
        if rail.is_none() && layout.bar().h > 0.0 {
            frame.scope("bar");
            paint_bar(frame, scene, layout, &mut hits);
            frame.unscope();
        }
    }
    hits
}

/// Draws what `lane` shows alone in `area`: none of what the panel draws round its lanes (its bar, chart paper's rules).
pub fn paint_alone(frame: &dyn Canvas, scene: &Scene, lane: &Lane, area: Rect) {
    for pass in [Pass::Content, Pass::Plots] {
        paint_lane(frame, scene, lane, area, (0.0, 0.0), pass, &mut Vec::new());
    }
}

/// Draws `text` so that its baseline sits where a CSS line box `line` DIPs
/// tall, aligned to `bottom`, would put it.
#[allow(clippy::too_many_arguments)]
fn text_on_line(frame: &dyn Canvas, text: &str, font: Font, color: Color, x: f32, bottom: f32, line: f32, width: f32) {
    let (ascent, descent) = frame.baseline(font);
    // The glyphs' ascent and descent centred in the line box.
    let baseline = bottom - line / 2.0 + (ascent - descent) / 2.0;
    frame.text(text, font, color, x, baseline - ascent, width, Align::Start);
}

/// How tall the room left in the music lane for what plays drawn apart is (DIPs): in full, and compact.
const MUSIC_ROOM: (f32, f32) = (176.0, 64.0);

/// Where what plays is drawn apart in the readings `layout` lays out, their lanes `ids` in its order (see
/// `Scene::music_apart`): the music lane's room under its head, as wide as what the lanes show; none without one.
pub fn music_room(layout: &Layout, ids: &[String], theme: &Theme) -> Option<Rect> {
    let index = ids.iter().position(|id| id == "lyrics")?;
    let lane = layout.lanes().get(index).copied()?;
    let top = lane.y + theme.pad_top + HEAD + HEAD_GAP;
    Some(Rect { x: lane.x + theme.pad_x, y: top, w: lane.w - 2.0 * theme.pad_x, h: (lane.y + lane.h - theme.pad_bottom - top).max(0.0) })
}

/// Draws `lane` in `area`, its charts `grow` DIPs taller between them (each
/// at most twice as tall as designed).
fn paint_lane(frame: &dyn Canvas, scene: &Scene, lane: &Lane, area: Rect, (grow, wider): (f32, f32), pass: Pass, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let first = hits.len();
    let ink = lane.ink;
    // (A workbench lane in a shape, padded less: see `BENCH_PAD`. The AI component's shape fills it all: see
    // `ai::paint_shaped`.)
    let (pad_x, pad_top, pad_bottom) = match lane.blocks.as_slice() {
        [Block::Bench(_)] => bench_pads(theme),
        [Block::Ai(ai::AiBlock::Shaped { .. })] => (0.0, 0.0, 0.0),
        _ => (theme.pad_x, theme.pad_top, theme.pad_bottom),
    };
    let left = area.x + pad_x;
    let width = area.w - 2.0 * pad_x;
    let plot_left = left + LABEL + LABEL_GAP;
    let plot_width = left + width - plot_left;
    let mut y = area.y + pad_top;
    let charts = lane.blocks.iter().filter(|block| matches!(block, Block::Readout { plot: Some(_), .. } | Block::Rates { plot: Some(_), .. })).count();
    let taller = if charts > 0 { (grow / charts as f32).min(RATE_PLOT) } else { 0.0 };
    // The room the lane is given past what its blocks take (a column's lanes share what is left over): a list at its
    // foot takes it, its things down to the lane's foot, not stopping part way.
    let natural = pad_top + pad_bottom + lane.blocks.iter().map(Block::height).sum::<f32>() + taller * charts as f32;
    // (Given less, as a workbench widget is sized down, it gives way down to `LIST_LEAST`.)
    let spare = match lane.blocks.last().and_then(Block::list_tall) {
        Some(tall) => (area.h - natural).max(LIST_LEAST.min(tall) - tall),
        None => 0.0,
    };
    // Each part named by its lane and what it is, the small layouts naming
    // theirs alike (see `morph`): the CPU's figure is "cpu.value" in both.
    let id = &lane.id;
    let name = |part: &str| frame.key(&format!("{id}.{part}"));
    // (What of it is drawn unnamed is its own: see `Canvas::scope`.)
    frame.scope(id);
    let mut kinds: Vec<String> = Vec::new();
    // (The AI component's: each source's blocks in its ink from its head on, named by it (in a lane of its own, by its
    // lane) till another head, the sessions at work, every source's, by none; and not by the lane they are in, each named
    // alike however the component is laid out, a lane or a lane for each of its parts: see `ai::paint_shaped`.)
    let (mut ink, mut named_by) = (ink, ai::Source::of(id));
    for block in &lane.blocks {
        let kind = match block {
            Block::Head { .. } | Block::Dated { .. } => "head",
            Block::Room(_) => "room",
            Block::Readout { .. } => "readout",
            Block::Rates { .. } => "rates",
            Block::Trace { .. } => "trace",
            Block::Threads(_) => "threads",
            Block::Meter { .. } => "meter",
            Block::Facts { .. } => "facts",
            Block::Columns { .. } => "columns",
            Block::Devices { .. } => "devices",
            Block::Sound { .. } => "sound",
            Block::Playing { .. } => "playing",
            Block::Progress { .. } => "progress",
            Block::Lyric { .. } => "lyric",
            Block::Table { .. } => "table",
            Block::Tabs { .. } => "tabs",
            Block::Shelf { .. } => "shelf",
            Block::Copies { .. } => "copies",
            Block::Recent { .. } => "recent",
            Block::Apps { .. } => "apps",
            Block::Notes { .. } => "notes",
            Block::StuckNote(_) => "stuck",
            Block::Bench(_) => "bench",
            Block::Search { .. } => "search",
            Block::PcPage { .. } => "pc",
            Block::Todo { .. } => "todo",
            Block::Calendar(_) => "calendar",
            Block::EventCard(_) => "event",
            Block::DayCard(_) => "day",
            Block::Ai(_) => "ai",
            Block::Folders { .. } => "folders",
            Block::Folder(_) => "folder",
            Block::Across(_) => "across",
        };
        match block {
            Block::Ai(ai::AiBlock::Head { source: of, .. }) => (ink, named_by) = (theme.ink(of.id()), Some(*of)),
            Block::Head { .. } => named_by = None,
            _ => {}
        }
        let kind = match block {
            Block::Ai(working @ ai::AiBlock::Working { .. }) => format!("all.{}", working.kind()),
            Block::Ai(block) => format!("{}.{}", named_by.map_or("all", |source: ai::Source| source.id()), block.kind()),
            _ => kind.to_string(),
        };
        let nth = kinds.iter().filter(|k| **k == kind).count();
        kinds.push(kind.clone());
        let part = |what: &str| match block {
            Block::Ai(_) => frame.key(&format!("{kind}{nth}.{what}")),
            _ => name(&format!("{kind}{nth}.{what}")),
        };
        // (What of it is not named otherwise, as a whole: see `Canvas::scope`.)
        frame.scope(&format!("{kind}{nth}"));
        let charted = matches!(block, Block::Readout { plot: Some(_), .. } | Block::Rates { plot: Some(_), .. });
        let height = block.height() + if charted { taller } else { 0.0 };
        match (block, pass) {
            (Block::Room(_), _) => {}
            (Block::Across(rows), _) => paint_across(frame, scene, rows, (left, y, width), pass, hits),
            (Block::Readout { plot: Some(plot), .. }, Pass::Plots) => {
                name("chart");
                paint_plot(frame, scene, ink, plot, plot_left, y, plot_width, height);
            }
            (Block::Rates { plot: Some(plot), .. }, Pass::Plots) => {
                name("chart");
                paint_plot(frame, scene, ink, plot, plot_left + RATE_INDENT, y, plot_width - RATE_INDENT, height);
            }
            (Block::Trace { plot, gap, .. }, Pass::Plots) => {
                part("chart");
                paint_plot(frame, scene, ink, plot, plot_left, y + gap, plot_width, height - gap);
            }
            (_, Pass::Plots) => {}
            (Block::Head { title, device, .. }, Pass::Content) if lane.id == "todo" => todo::paint_head(frame, scene, (left, y, width), title, device, hits),
            (Block::Todo { lane, tall }, Pass::Content) => todo::paint(frame, scene, (left, y, width), pad_x, lane, *tall + spare, hits),
            (Block::Head { title, .. }, Pass::Content) if lane.id == "calendar" => {
                let shown = lane.blocks.iter().find_map(|block| match block {
                    Block::Calendar(shown) => Some(shown.as_ref()),
                    _ => None,
                });
                calendar::paint_head(frame, scene, (left, y, width), title, shown, hits)
            }
            (Block::EventCard(card), Pass::Content) => card.paint(frame, scene, (left, y, width)),
            (Block::DayCard(card), Pass::Content) => card.paint(frame, scene, (left, y, width)),
            (Block::Calendar(shown), Pass::Content) => calendar::paint(frame, scene, (left, y, width), shown, height + spare, hits),
            (Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. }), Pass::Content) => ai::paint_shaped(frame, scene, ink, (dock, mounted, rich), (area.x, area.y, area.w, area.h), hits),
            (Block::Ai(block), Pass::Content) => ai::paint(frame, scene, ink, block, (left, y, width), &part, hits),
            (Block::Folders { rows, divided, over }, Pass::Content) => folders::paint(frame, scene, (left, y, width), area, rows, (*divided, *over), hits),
            (Block::Folder(card), Pass::Content) => card.paint(frame, scene, ink, (left, y, width)),
            (Block::Head { title, device, .. }, Pass::Content) if lane.id == "notes" => {
                let title_width = frame.measure(title, theme.title);
                let row = y + (HEAD - theme.title.size) / 2.0 - 1.0;
                frame.text(title, theme.title, theme.text, left, row, width, Align::Start);
                frame.text(device, theme.small, theme.text3, left + title_width + 8.0, row + 1.0, width, Align::Start);
                let button = y + (HEAD - MEDIA_ROW) / 2.0;
                pressed(frame, scene, hits, Hit::NewNote, Icon::Add, left + width - MEDIA_ROW, button, false);
                // Its views side by side, the one shown marked as the skin marks the station's chosen tab: glass's on a
                // pill of its glass (see `glass_choice`), Windows 11's a bar of its accent under it, chart paper's
                // underlined in ink.
                let shown = crate::notes::view();
                let views = [(crate::settings::NotesView::Deck, Icon::Layers), (crate::settings::NotesView::Cards, Icon::LayoutGrid), (crate::settings::NotesView::List, Icon::List)];
                let cell = MEDIA_ROW + 2.0;
                let wide = views.len() as f32 * cell + 4.0;
                let x0 = left + width - MEDIA_ROW - 8.0 - wide;
                let round = theme.control_radius.min(MEDIA_ROW / 2.0 + 2.0);
                {
                    let boxes: Vec<(f32, f32)> = (0..views.len()).map(|at| (x0 + 2.0 + at as f32 * cell, cell)).collect();
                    let at = |view: crate::settings::NotesView| views.iter().position(|(one, _)| *one == view);
                    let slid = slid_at(scene.thumbs.slid(CHOICE_NOTES, Hit::NotesShow(shown)), |from| match from {
                        Hit::NotesShow(from) => at(from),
                        _ => None,
                    });
                    if theme.skin == Skin::Glass {
                        let hovered = views.iter().position(|(view, _)| scene.hover == Some(Hit::NotesShow(*view)));
                        glass_choice(frame, theme, (button, MEDIA_ROW), &boxes, at(shown).unwrap_or(0), slid, hovered);
                    } else {
                        choice_mark(frame, theme, &boxes, at(shown).unwrap_or(0), slid, button + MEDIA_ROW + 1.0, 14.0, 4.0);
                    }
                }
                for (at, (view, icon)) in views.into_iter().enumerate() {
                    let x = x0 + 2.0 + at as f32 * cell;
                    let hit = Hit::NotesShow(view);
                    let chosen = view == shown;
                    match theme.skin {
                        Skin::Glass => {}
                        _ if chosen => {}
                        _ if scene.hover == Some(hit) => frame.fill_rounded(theme.hover, x, button, cell, MEDIA_ROW, if theme.skin == Skin::Glass { MEDIA_ROW / 2.0 } else { round }),
                        _ => {}
                    }
                    let ink = if chosen { theme.text } else { theme.text3 };
                    frame.icon(icon, Point { x: x + cell / 2.0, y: button + MEDIA_ROW / 2.0 }, 16.0, ink);
                    hits.push((x, button, cell, MEDIA_ROW, hit));
                }
            }
            (Block::Head { title, device, aside, aside_hot }, Pass::Content) => {
                let title_width = frame.measure(title, theme.title);
                let row = y + (HEAD - theme.title.size) / 2.0 - 1.0;
                name("label");
                frame.text(title, theme.title, theme.text, left, row, width, Align::Start);
                let aside_width = if aside.is_empty() { 0.0 } else { frame.measure(aside, theme.body) };
                let device_left = left + title_width + 8.0;
                let device_width = width - title_width - 8.0 - if aside_width > 0.0 { aside_width + 8.0 } else { 0.0 };
                name("device");
                frame.text(device, theme.small, theme.text3, device_left, row + 1.0, device_width, Align::Start);
                let color = if *aside_hot { theme.signal } else { theme.text2 };
                name("detail");
                frame.text(aside, theme.body, color, left, row, width, Align::End);
            }
            (Block::Dated { title, dates }, Pass::Content) => {
                let title_width = frame.measure(title, theme.title);
                let row = y + (HEAD - theme.title.size) / 2.0 - 1.0;
                name("label");
                frame.text(title, theme.title, theme.text, left, row, width, Align::Start);
                let room = width - title_width - 8.0;
                name("device");
                frame.text(roomy(frame, dates, theme.small, room), theme.small, theme.text3, left + title_width + 8.0, row + 1.0, room, Align::Start);
            }
            (Block::Readout { figure, unit, hot, plot }, Pass::Content) => {
                let color = if *hot { theme.signal } else { theme.text };
                // The figure and its unit stand on the chart's baseline: in
                // the room before the chart, or, with none, the lane's.
                let room = if plot.is_some() { LABEL } else { width };
                let figure_width = frame.measure(figure, theme.figure);
                let bottom = y + height;
                name("value");
                text_on_line(frame, figure, theme.figure, color, left, bottom, theme.figure.size * theme.figure_line, room);
                name("unit");
                text_on_line(frame, unit, theme.unit, theme.text2, left + figure_width + 3.0, bottom, theme.unit.size, (room - figure_width - 3.0).max(30.0));
            }
            (Block::Rates { rows, scale, .. }, Pass::Content) => {
                // What the chart's top stands for, small in its corner.
                if !scale.is_empty() {
                    name("scale");
                    frame.text(scale, theme.small, theme.text3, plot_left + RATE_INDENT, y, plot_width - RATE_INDENT, Align::End);
                }
                for (i, (label, value)) in rows.iter().enumerate() {
                    let row_y = y + height - (rows.len() - i) as f32 * (LINE + 2.0) + 1.0;
                    // A stroke sample in front of each label says which trace it names.
                    let stroke = if i == 0 { (ink.trace, 2.0) } else { (ink.trace2, 1.0) };
                    let which = if i == 0 { "a" } else { "b" };
                    name(&format!("{which}.mark"));
                    frame.fill(stroke.0, left, row_y + LINE / 2.0, 10.0, stroke.1);
                    frame.text(label, theme.small, theme.text2, left + 15.0, row_y + 1.0, 40.0, Align::Start);
                    name(&format!("{which}.value"));
                    frame.text(value, theme.value, theme.text, left, row_y, LABEL + RATE_INDENT, Align::End);
                }
            }
            (Block::Trace { label, value, hot, .. }, Pass::Content) => {
                // The value on the chart's baseline, its name above it.
                let bottom = y + height;
                part("text");
                frame.text(label, theme.small, theme.text2, left, bottom - 2.0 * LINE - 2.0, LABEL, Align::Start);
                frame.text(value, theme.value, if *hot { theme.signal } else { theme.text }, left, bottom - LINE, LABEL, Align::Start);
            }
            (Block::Threads(cells), Pass::Content) => {
                part("cells");
                let gap = 2.0;
                let count = cells.len().max(1) as f32;
                let cell = (width - gap * (count - 1.0)) / count;
                let radius = theme.thread_radius;
                for (i, (load, hot, _)) in cells.iter().enumerate() {
                    // A thread not read leaves its cell empty.
                    let Some(load) = load else { continue };
                    let cx = left + i as f32 * (cell + gap);
                    let cy = y + 10.0;
                    // Its clock and load, in the CPU's facts, while the pointer is on it.
                    hits.push((cx - gap / 2.0, y, cell + gap, 24.0, Hit::Thread(i as u16)));
                    let track = if scene.hover == Some(Hit::Thread(i as u16)) { theme.text3 } else { theme.track };
                    let whole = frame.on_pixels(cx, cy, cell, 14.0);
                    let (bx, by, bw, bh) = whole;
                    frame.fill_rounded(track, bx, by, bw, bh, radius);
                    // The load fills from the bottom, inside the cell's rounding, to the cell's own bottom.
                    if filled_part(frame, whole, *load, true).3 > 0.0 {
                        frame.clip_part(cx, cy, cell, 14.0, *load, true);
                        frame.fill_rounded(if *hot { theme.signal } else { ink.trace }, bx, by, bw, bh, radius);
                        frame.unclip();
                    }
                }
                // The cell pointed at: its tag over it, in the ink's colour
                // and against it, inside the lane.
                if let Some(Hit::Thread(i)) = scene.hover {
                    if let Some((_, hot, tag)) = cells.get(i as usize) {
                        let width_of = frame.measure(tag, theme.small) + 16.0;
                        let centre = left + i as f32 * (cell + gap) + cell / 2.0;
                        let tag_left = (centre - width_of / 2.0).clamp(left, (left + width - width_of).max(left));
                        let (tag_height, tag_top) = (LINE + 6.0, y + 10.0 - LINE - 10.0);
                        // A hot thread's tag in the signal colour, as its cell is.
                        let (ground, ink_on) = match (hot, theme.dark) {
                            (true, _) => (theme.signal, Color::hex(0xFFFFFF, 1.0)),
                            (false, true) => (theme.text, Color::hex(0x000000, 1.0)),
                            (false, false) => (theme.text, Color::hex(0xFFFFFF, 1.0)),
                        };
                        name("tag");
                        frame.fill_rounded(ground, tag_left, tag_top, width_of, tag_height, theme.control_radius.min(tag_height / 2.0));
                        frame.text(tag, theme.small, ink_on, tag_left + 8.0, tag_top + 3.0, width_of - 16.0, Align::Start);
                    }
                }
            }
            (Block::Sound { level, muted, output, open }, Pass::Content) => {
                // As a meter is laid out: its name, its track (dragged along, a knob where it is), its figure;
                // and after that what mutes it.
                let (row, middle) = (y + MEDIA_GAP, y + MEDIA_GAP + MEDIA_ROW / 2.0);
                part("label");
                match output {
                    // Named by the output it plays on, an arrow after pointing on to more (as Windows' own volume does):
                    // rested on or pressed, the outputs and the programs' sound open beside (pressed again, they close).
                    // Its plate as round as a button's, as wide as the name and the arrow are, under the pointer and
                    // while they are open. (The arrow as narrow as it is drawn: the name has the rest.)
                    Some(name) => {
                        let hit = Hit::Outputs;
                        let lit = *open || scene.hover == Some(hit);
                        let (pad, arrow, gap) = (OUTPUT_PAD, OUTPUT_ARROW, 2.0);
                        let arrow_width = arrow / 2.0;
                        let plate_left = left - pad;
                        let most = LABEL - gap - arrow_width - 6.0;
                        let name_width = frame.measure(name, theme.small).min(most);
                        let plate_width = pad + name_width + gap + arrow_width + 6.0;
                        if lit {
                            frame.fill_rounded(theme.hover, plate_left, row, plate_width, MEDIA_ROW, theme.control_radius.min(MEDIA_ROW / 2.0));
                        }
                        let ink = if lit { theme.text } else { theme.text2 };
                        frame.text(name, theme.small, ink, left, frame.line_top(theme.small, middle), name_width, Align::Start);
                        frame.icon(Icon::ChevronRight, Point { x: left + name_width + gap + arrow_width / 2.0, y: middle }, arrow, ink);
                        hits.push((plate_left, row, plate_width, MEDIA_ROW, hit));
                    }
                    None => frame.text(scene.lang.pick("音量", "Volume"), theme.small, theme.text2, left, frame.line_top(theme.small, middle), LABEL, Align::Start),
                }
                let said = format!("{level}%");
                let said_width = frame.measure("100%", theme.small);
                let mute = left + width - MEDIA_ROW;
                // (Room past its end for its knob, at the full level.)
                let track = (mute - 6.0 - said_width - LABEL_GAP - knob_reach(theme) - plot_left).max(0.0);
                part("track");
                slider(frame, theme, if *muted { theme.text3 } else { ink.trace }, plot_left, middle, track, *level as f32 / 100.0, Some(scene.thumbs.of(Hit::Volume)));
                hits.push((plot_left, row, track, MEDIA_ROW, Hit::Volume));
                part("level");
                frame.text(&said, theme.small, if *muted { theme.text3 } else { theme.text2 }, mute - 6.0 - said_width, frame.line_top(theme.small, middle), said_width, Align::End);
                let hit = Hit::Media(crate::playing::Key::Mute, crate::playing::Follow::Any);
                pressed(frame, scene, hits, hit, if *muted { Icon::Muted } else { Icon::Volume }, mute, row, *muted);
            }
            (Block::Progress { at, length, seekable }, Pass::Content) => {
                // How far in it is where a meter's name is; the track, with a knob where it is dragged along; how
                // long it is at the end.
                let middle = y + MEDIA_ROW / 2.0;
                part("at");
                frame.text(&text::clock(*at), theme.small, theme.text2, left, frame.line_top(theme.small, middle), LABEL, Align::Start);
                let long = text::clock(*length);
                let long_width = frame.measure(&long, theme.small);
                let reach = if *seekable { knob_reach(theme) } else { 0.0 };
                let track = (left + width - long_width - LABEL_GAP - reach - plot_left).max(0.0);
                part("track");
                let fraction = if *length > 0 { *at as f32 / *length as f32 } else { 0.0 };
                slider(frame, theme, ink.trace, plot_left, middle, track, fraction, seekable.then(|| scene.thumbs.of(Hit::Seek(crate::playing::Follow::Any))));
                if *seekable {
                    hits.push((plot_left, y, track, MEDIA_ROW, Hit::Seek(crate::playing::Follow::Any)));
                }
                part("length");
                frame.text(&long, theme.small, theme.text3, left + width - long_width, frame.line_top(theme.small, middle), long_width, Align::End);
            }
            (Block::Playing { title, about, playing, players }, Pass::Content) => {
                use crate::playing::Key;
                // What plays and what is said of it, in the room before the three that are pressed.
                let top = y + MEDIA_GAP;
                let pressed_from = left + width - 3.0 * MEDIA_ROW - 2.0 * 2.0;
                part("title");
                frame.text(title, theme.body, theme.text, left, top, pressed_from - 8.0 - left, Align::Start);
                part("about");
                // Where several players tell what they play: the line is pressed to follow the next (lit under the
                // pointer; what a press does said under it).
                let switches = *players > 1;
                let switch = Hit::Media(crate::playing::Key::Player, crate::playing::Follow::Any);
                let lit = switches && scene.hover == Some(switch);
                frame.text(about, theme.small, if lit { theme.text } else { theme.text3 }, left, top + LINE, pressed_from - 8.0 - left, Align::Start);
                if switches {
                    hits.push((left, top + LINE, pressed_from - 8.0 - left, LINE, switch));
                }
                let row = top + (2.0 * LINE - MEDIA_ROW) / 2.0;
                for (place, (key, icon)) in [(Key::Previous, Icon::SkipBack), (Key::Toggle, if *playing { Icon::Pause } else { Icon::Play }), (Key::Next, Icon::SkipForward)].into_iter().enumerate() {
                    pressed(frame, scene, hits, Hit::Media(key, crate::playing::Follow::Any), icon, pressed_from + place as f32 * (MEDIA_ROW + 2.0), row, false);
                }
            }
            (Block::Lyric { line, under, said, glide }, Pass::Content) => {
                // The line sung now rises into its place as the one before rises away, each fading as it goes.
                let top = y + MEDIA_GAP;
                let rise = (1.0 - glide.done) * LINE;
                if glide.done < 1.0 {
                    GLIDING.with(|gliding| gliding.set(true));
                }
                frame.clip(left - 2.0, top, width + 4.0, 2.0 * LINE);
                if glide.done < 1.0 && !glide.was.is_empty() {
                    part("was");
                    frame.text(&glide.was, theme.body, theme.text.alpha(1.0 - glide.done), left, top + rise - LINE, width, Align::Start);
                }
                part("line");
                let fade = if glide.was.is_empty() { 1.0 } else { glide.done };
                frame.text(line, if *said { theme.small } else { theme.body }, (if *said { theme.text2 } else { theme.text }).alpha(fade), left, top + rise, width, Align::Start);
                part("under");
                frame.text(under, theme.small, theme.text3.alpha(fade), left, top + LINE + rise, width, Align::Start);
                frame.unclip();
            }
            (Block::Meter { label, fraction, value, hot, gap, opens }, Pass::Content) => {
                let row_y = y + gap;
                part("meter");
                if let Some(drive) = opens {
                    hits.push((left, row_y, width, LINE, Hit::Drive(*drive)));
                }
                // Under the pointer, a row that opens its drive says so, lightly (the rows are close, and a band
                // across one would crowd them): its words in full ink, its name marked as its skin marks what opens,
                // and a folder after it.
                let hovered = opens.is_some_and(|drive| scene.hover == Some(Hit::Drive(drive)));
                let words = if hovered { theme.text } else { theme.text2 };
                let name = if hovered && theme.skin == Skin::Fluent { super::theme::accent(theme.dark) } else { words };
                if hovered {
                    opens_marked(frame, theme, label, left, row_y);
                }
                frame.text(label, theme.small, name, left, row_y, LABEL, Align::Start);
                let value_width = frame.measure(value, theme.small);
                frame.text(value, theme.small, words, left, row_y, width, Align::End);
                let bar_width = left + width - value_width - LABEL_GAP - plot_left;
                let bar_y = row_y + (LINE - theme.meter_height) / 2.0;
                let radius = theme.meter_radius;
                // (Its box on whole pixels once, what is filled cut out of it: see `filled_part`.)
                let whole = frame.on_pixels(plot_left, bar_y, bar_width, theme.meter_height);
                let (bx, by, bw, bh) = whole;
                frame.fill_rounded(theme.track, bx, by, bw, bh, radius);
                if filled_part(frame, whole, *fraction, false).2 > 0.0 {
                    frame.clip_part(plot_left, bar_y, bar_width, theme.meter_height, *fraction, false);
                    frame.fill_rounded(if *hot { theme.signal } else { ink.trace }, bx, by, bw, bh, radius);
                    frame.unclip();
                }
            }
            (Block::Devices { devices, rings, full }, Pass::Content) => {
                // (No hover: nothing of it is pressed, and nothing more is told of a device than it shows.)
                let room = height + (area.h - natural).max(0.0);
                // (As wide as it was laid out, past what it is drawn wider: a widget made wider holds more across.)
                let how = Devices::of(*rings, *full, devices.len(), height, room, width, width - wider);
                paint_devices(frame, scene, ink, devices, how, (left, y, width), &part);
            }
            (Block::Facts { rows, gap, presses }, Pass::Content) => {
                for (i, (label, value, hot)) in rows.iter().enumerate() {
                    let row_y = y + gap + i as f32 * (LINE + FACT_GAP);
                    part(&i.to_string());
                    // A row a press on does something (copies its value, or goes where it says, as an AI provider's key
                    // not set does): its hit across it, and under the pointer its label in full ink, marked as its skin
                    // marks what is pressed, with what a press does after it.
                    let pressed = presses.iter().find(|(row, ..)| *row == i).map(|(_, hit, _)| *hit);
                    let said = presses.iter().find(|(row, ..)| *row == i).map_or(0.0, |(.., said)| *said as f32 / 255.0);
                    if let Some(hit) = pressed {
                        hits.push((left, row_y, width, LINE, hit));
                    }
                    let hovered = pressed.is_some_and(|hit| scene.hover == Some(hit));
                    let words = if hovered { theme.text } else { theme.text2 };
                    let name = if hovered && theme.skin == Skin::Fluent { super::theme::accent(theme.dark) } else { words };
                    if let Some(hit) = pressed.filter(|_| hovered) {
                        pressed_marked(frame, theme, label, left, row_y, if matches!(hit, Hit::Address(_)) { Icon::Copy } else { Icon::ChevronRight });
                    }
                    // (Copied: its name rises and fades over the first half, the word saying so rises into its place
                    // over the second, each eased in and out, neither over the other; back the same way as it goes.)
                    let smooth = |t: f32| {
                        let t = t.clamp(0.0, 1.0);
                        t * t * (3.0 - 2.0 * t)
                    };
                    let (gone, come) = (smooth(said * 2.0), smooth(said * 2.0 - 1.0));
                    if gone < 1.0 {
                        frame.text(label, theme.small, name.alpha(1.0 - gone), left, row_y - COPIED_RISE * gone, LABEL, Align::Start);
                    }
                    if come > 0.0 {
                        let word = scene.lang.pick("已复制", "Copied");
                        frame.text(word, theme.small, name.alpha(come), left, row_y + COPIED_RISE * (1.0 - come), LABEL, Align::Start);
                    }
                    let color = if *hot { theme.signal } else { theme.text };
                    frame.text(value, theme.small, color, plot_left, row_y, left + width - plot_left, Align::Start);
                }
            }
            (Block::Columns { rows, gap }, Pass::Content) => {
                // Each row's label as a fact's, its readings in columns after it, each reading's words before it as
                // its label is, its value ended where those above and below it end.
                let room = left + width - plot_left;
                let at = columns(rows, room, LABEL - COLUMN_LABEL_LEAST, |text| frame.measure(text, theme.small));
                // (The label as wide as the columns leave it.)
                let label_w = LABEL + at.first().map_or(0.0, |(start, _)| start.min(0.0));
                for (i, (label, cells)) in rows.iter().enumerate() {
                    let row_y = y + gap + i as f32 * (LINE + FACT_GAP);
                    part(&i.to_string());
                    frame.text(label, theme.small, theme.text2, left, row_y, label_w, Align::Start);
                    for (cell, (start, end)) in cells.iter().zip(&at) {
                        let Some(cell) = cell else { continue };
                        if !cell.lead.is_empty() {
                            frame.text(&cell.lead, theme.small, theme.text2, plot_left + start, row_y, end - start, Align::Start);
                        }
                        let color = if cell.hot { theme.signal } else { theme.text };
                        frame.text(&cell.value, theme.small, color, plot_left + start, row_y, end - start, Align::End);
                    }
                }
            }
            (Block::Table { headings, sort, rows, visible, scrolls, widths }, Pass::Content) => {
                part("rows");
                // The headings share the lane's head row, after the title.
                let head_y = y - HEAD - HEAD_GAP;
                let columns = table_columns(left, width, *widths);
                // Every heading's ink centred on the title's: Chinese, from
                // another face than the Latin, and a heavier weight each sit
                // differently in their line boxes.
                let title_top = head_y + (HEAD - theme.title.size) / 2.0 - 1.0;
                let middle = |text: &str, font: Font| {
                    let (top, bottom) = frame.ink(text, font);
                    (top + bottom) / 2.0
                };
                let centre = title_top + middle(scene.lang.pick("进程", "Processes"), theme.title);
                for ((label, key), (cx, cw)) in headings.iter().zip(&columns[1..]) {
                    let chosen = key.is_some() && key == sort;
                    let font = if chosen { Font { weight: 650.0, ..theme.small } } else { theme.small };
                    let lit = chosen || key.is_some_and(|key| scene.hover == Some(Hit::Sort(key)));
                    frame.text(label, font, if lit { theme.text } else { theme.text2 }, *cx, centre - middle(label, font), *cw, Align::End);
                    if let Some(key) = key {
                        hits.push((*cx, head_y, *cw, HEAD, Hit::Sort(*key)));
                    }
                }
                let list_height = *visible as f32 * TABLE_ROW;
                let max_scroll = if *scrolls { (rows.len().saturating_sub(*visible)) as f32 * TABLE_ROW } else { 0.0 };
                if *scrolls {
                    hits.push((left, y, width, list_height, Hit::List(List::Processes, max_scroll.to_bits())));
                }
                let scroll = scene.scrolls.at(List::Processes).clamp(0.0, max_scroll);
                frame.clip(left, y, width, list_height);
                for (i, row) in rows.iter().enumerate() {
                    let row_y = y + i as f32 * TABLE_ROW - scroll;
                    if row_y + TABLE_ROW < y || row_y > y + list_height {
                        continue;
                    }
                    let middle = row_y + TABLE_ROW / 2.0;
                    for (j, (cx, cw)) in columns.iter().enumerate() {
                        let (font, color, align) = if j == 0 { (theme.body, theme.text, Align::Start) } else { (theme.small, theme.text2, Align::End) };
                        frame.text(&row[j], font, color, *cx, frame.line_top(font, middle), *cw, align);
                    }
                }
                frame.unclip();
                scroll_bar(frame, theme, List::Processes, (left, y, width, list_height), scroll, max_scroll, hits);
            }
            (Block::Tabs { tab, count, copies, recent, view }, Pass::Content) => {
                paint_tabs(frame, scene, (left, y, width), *tab, *count, *copies, *recent, *view, hits);
            }
            (Block::Bench(what), Pass::Content) => {
                let room = (left, y, width, (area.y + area.h - pad_bottom - y).max(0.0));
                paint_bench(frame, scene, ink, room, area, what, Shape::of((room.2, room.3)), hits);
            }
            (Block::Search { keys }, Pass::Content) => paint_search(frame, scene, area, keys, hits),
            (Block::PcPage { name, status, .. }, Pass::Content) => paint_pc_page(frame, scene, area, name, *status, hits),
            (Block::Notes { notes, view, tall }, Pass::Content) => {
                paint_notes(frame, scene, (left, y + SHELF_GAP, width), notes, *view, *tall + spare, hits);
            }
            // (All the room it is given, whatever its size. Written in where it is, drawn by what writes it. Not written
            // in, its words scrolled by the wheel as far as they reach past their box.)
            (Block::StuckNote(note), Pass::Content) => {
                let room = (left, y, width, (area.y + area.h - pad_bottom - y).max(0.0));
                let most = (!note.written).then(|| super::note::stuck_scrolls(frame, &note.text, (room.2, room.3)));
                if let Some(most) = most {
                    let scrolled = scene.scrolls.at(List::Words).clamp(0.0, most);
                    super::note::paint_stuck(frame, theme, scene.lang, &note.text, note.colour, &note.when, &note.name, room, scrolled);
                }
                let (wx, wy, ww, wh) = super::note::words_in(room.2, room.3);
                hits.push((room.0 + wx, room.1 + wy, ww, wh, Hit::Words(note.number)));
                hits.push((room.0, room.1, room.2, room.3, Hit::Note(note.number)));
                if let Some(most) = most.filter(|most| *most > 0.0) {
                    hits.push((room.0 + wx, room.1 + wy, ww, wh, Hit::List(List::Words, most.to_bits())));
                }
            }
            (Block::Apps { apps, rows, named, over }, Pass::Content) => {
                paint_apps(frame, scene, (left, y + SHELF_GAP, width), apps, apps_tall(*rows, *named) + spare, *named, *over, hits);
            }
            (Block::Recent { rows, page, tall, nowhere }, Pass::Content) => {
                paint_recent(frame, scene, ink, (left, y + SHELF_GAP, width), rows, page, *tall + spare, *nowhere, hits);
            }
            (Block::Shelf { tiles, page, shows, tall, said, over }, Pass::Content) => {
                paint_shelf(frame, scene, ink, (left, y + SHELF_GAP, width), tiles, page, *shows, *tall + spare, said.as_deref(), *over, hits);
            }
            (Block::Copies { tiles, page, tall }, Pass::Content) => {
                paint_copies(frame, scene, ink, (left, y + SHELF_GAP, width), tiles, page, *tall + spare, hits);
            }
        }
        frame.key("");
        frame.unscope();
        y += height;
    }
    // While something is dragged off a station and a while after: the devices nearby at its foot, over what it shows.
    if pass == Pass::Content && lane.blocks.iter().any(|block| matches!(block, Block::Shelf { .. } | Block::Copies { .. } | Block::Recent { .. })) {
        if let Some(strip) = crate::station::send::shown() {
            let boxes = paint_strip(frame, scene, ink, area, &strip);
            hits.splice(first..first, boxes);
        }
    }
    frame.unscope();
}

/// Its room round the devices, the line naming what it is, and each device's (DIPs: see `paint_strip`): how narrow
/// its box may be, how round, the room inside its edge (as round as it is, all round), its mark's radius, and the
/// room under its mark and between its name and what it is.
const STRIP_INSET: f32 = 10.0;
const STRIP_PAD: (f32, f32) = (10.0, 8.0);
const STRIP_SAYS: f32 = 14.0;
const STRIP_SAYS_GAP: f32 = 6.0;
const STRIP_GAP: f32 = 6.0;
const CHIP_LEAST: f32 = 72.0;
const CHIP_ROUND: f32 = 10.0;
const CHIP_INSET: f32 = CHIP_ROUND;
const CHIP_MARK: f32 = 16.0;
const CHIP_MARK_GAP: f32 = 6.0;
const CHIP_LINE_GAP: f32 = 3.0;
/// How far below its place it rises from.
const STRIP_RISES: f32 = 24.0;

/// A box: where it starts, how wide, how tall (DIPs).
type Boxed = (f32, f32, f32, f32);

/// A device's name on the strip in `theme`, and what it is under that.
fn chip_fonts(theme: &Theme) -> (Font, Font) {
    (Font { weight: 600.0, size: theme.small.size * 0.92, ..theme.small }, Font { size: theme.small.size * 0.88, ..theme.small })
}

/// How tall a device's box on the strip is in `theme`: its mark, its name and what it is under that, the room inside
/// its edge above and below.
fn chip_tall(theme: &Theme) -> f32 {
    let (name, kind) = chip_fonts(theme);
    2.0 * CHIP_INSET + 2.0 * CHIP_MARK + CHIP_MARK_GAP + name.size + CHIP_LINE_GAP + kind.size
}

/// Where the strip and its devices are in a lane's `area` (DIPs), with `count` devices each `chip_tall` tall: the
/// strip, and each device's box (as many across as fit, three at most; one row with none, where it says it looks for
/// them).
fn strip_places(area: Rect, count: usize, chip_tall: f32) -> (Boxed, Vec<Boxed>) {
    let (x, w) = (area.x + STRIP_INSET, area.w - 2.0 * STRIP_INSET);
    let inner = w - 2.0 * STRIP_PAD.0;
    let across = (((inner + STRIP_GAP) / (CHIP_LEAST + STRIP_GAP)).floor() as usize).clamp(1, 3);
    let rows = count.div_ceil(across).max(1);
    let tall = (2.0 * STRIP_PAD.1 + STRIP_SAYS + STRIP_SAYS_GAP + rows as f32 * chip_tall + (rows - 1) as f32 * STRIP_GAP).min(area.h - 2.0 * STRIP_INSET);
    let y = area.y + area.h - STRIP_INSET - tall;
    let wide = (inner - (across - 1) as f32 * STRIP_GAP) / across as f32;
    let chips = (0..count)
        .map(|at| {
            let (column, row) = ((at % across) as f32, (at / across) as f32);
            (x + STRIP_PAD.0 + column * (wide + STRIP_GAP), y + STRIP_PAD.1 + STRIP_SAYS + STRIP_SAYS_GAP + row * (chip_tall + STRIP_GAP), wide, chip_tall)
        })
        .collect();
    ((x, y, w, tall), chips)
}

/// What a device's kind is called (as LocalSend names kinds).
fn kind_named(kind: Option<&str>, lang: Lang) -> &'static str {
    match kind {
        Some("mobile") => lang.pick("手机", "Phone"),
        Some("desktop") => lang.pick("电脑", "Computer"),
        Some("web") => lang.pick("浏览器", "Browser"),
        _ => lang.pick("设备", "Device"),
    }
}

/// What is said under a device as a sending to it goes.
fn sending_said(sending: &crate::nearby::Sending, lang: Lang) -> String {
    use crate::nearby::Sending;
    match sending {
        Sending::Waiting => lang.pick("等待对方接受", "Waiting for them to accept").into(),
        Sending::Held => lang.pick("等待手机接收", "Waiting for the phone").into(),
        Sending::Going { done, of } => {
            let per_cent = if *of == 0 { 0 } else { (done.saturating_mul(100) / of).min(100) };
            format!("{} {per_cent}%", lang.pick("正在发送", "Sending"))
        }
        Sending::Sent => lang.pick("已发送", "Sent").into(),
        Sending::Refused => lang.pick("对方已拒绝", "Declined").into(),
        Sending::Busy => lang.pick("对方正忙", "Busy").into(),
        Sending::Pin { .. } => lang.pick("需要 PIN 码", "PIN required").into(),
        Sending::Cancelled => lang.pick("已取消", "Canceled").into(),
        Sending::Failed { .. } => lang.pick("发送失败", "Couldn't send").into(),
    }
}

/// The strip of devices nearby at the foot of a station's lane (`area`; see `station::send`), as `strip` shows it: a
/// plate in the skin's look rising into its place as it comes, "发送到" on it, and the devices across it, each its
/// mark in a round, its name, and its kind or how a sending to it goes (a ring of how much has gone, a tick on the
/// lane's ink as it is sent); the one the pointer is over grown and lit, all dimmed where what is dragged may not
/// leave this PC. A device a sending to goes on, the pointer on it, offers to cancel it: a cross in its round, "取消发送"
/// under it. Its boxes: each device where something is dragged (to be let go there), or a sending to it may be
/// cancelled, then the strip, over what is under it.
fn paint_strip(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, area: Rect, strip: &crate::station::send::Shown) -> Vec<HitBox> {
    let (theme, lang) = (scene.theme, scene.lang);
    let ((x, y, w, h), chips) = strip_places(area, strip.chips.len(), chip_tall(theme));
    let up = strip.up.clamp(0.0, 1.0);
    if up <= 0.0 {
        return Vec::new();
    }
    let drop = (1.0 - up) * STRIP_RISES;
    let seen = |color: Color, much: f32| color.alpha(up * much);
    let plate = super::menu::plate_seen(frame, super::menu::Look::of(theme.skin, theme.dark), (x, y + drop, w, h), up);
    // (A sending going on is cancelled from its device, nothing being dragged.)
    let cancels = |chip: &crate::station::send::ChipShown| !strip.open && !strip.stays_here && chip.sending.as_ref().is_some_and(|(sending, _)| !sending.over());
    let says = Font { weight: 600.0, ..theme.small };
    frame.text(lang.pick("发送到", "Send to"), says, seen(theme.text2, 1.0), x + STRIP_PAD.0, frame.line_in(says, y + drop + STRIP_PAD.1, STRIP_SAYS), w - 2.0 * STRIP_PAD.0, Align::Start);
    let dim = if strip.stays_here { 0.4 } else { 1.0 };
    let (name_font, kind_font) = chip_fonts(theme);
    if strip.chips.is_empty() {
        let middle = y + drop + STRIP_PAD.1 + STRIP_SAYS + STRIP_SAYS_GAP + chip_tall(theme) / 2.0;
        centred(frame, lang.pick("正在查找附近的设备", "Looking for nearby devices"), theme.small, seen(theme.text3, 1.0), x, frame.line_top(theme.small, middle), w);
    }
    for (chip, &(cx, cy, cw, ch)) in strip.chips.iter().zip(&chips) {
        let cy = cy + drop;
        let cancelling = cancels(chip) && scene.hover == Some(Hit::SendTo(chip.key));
        if chip.lit {
            frame.fill_rounded(seen(ink.trace, 0.22), cx, cy, cw, ch, CHIP_ROUND);
        } else if cancelling {
            frame.fill_rounded(seen(plate.highlight, 1.0), cx, cy, cw, ch, CHIP_ROUND);
        }
        // (Each in from its box's edge by the room inside it, all round.)
        let (inner_x, inner_w) = (cx + CHIP_INSET, cw - 2.0 * CHIP_INSET);
        let centre = Point { x: cx + cw / 2.0, y: cy + CHIP_INSET + CHIP_MARK };
        let scale = 1.0 + crate::station::send::GROWN * chip.grown;
        let sent = chip.sending.as_ref().filter(|(sending, _)| *sending == crate::nearby::Sending::Sent);
        match sent {
            // Sent: a tick on the lane's ink, springing in.
            Some((_, ticked)) => {
                let grows = 0.7 + 0.3 * ticked;
                frame.fill_circle(seen(ink.trace, dim), centre, CHIP_MARK * scale * grows);
                frame.icon(Icon::Check, centre, CHIP_MARK * grows, seen(ink_on(ink.trace), dim));
            }
            None => {
                let round = theme.text.alpha(if theme.dark { 0.12 } else { 0.07 } * if cancelling { 1.5 } else { 1.0 });
                frame.fill_circle(seen(round, dim), centre, CHIP_MARK * scale);
                let mark = if cancelling { Icon::Close } else { device_mark(chip.kind.as_deref()) };
                frame.icon(mark, centre, CHIP_MARK * scale, seen(theme.text, dim));
            }
        }
        if let Some((crate::nearby::Sending::Going { done, of }, _)) = &chip.sending {
            let gone = if *of == 0 { 0.0 } else { (*done as f32 / *of as f32).clamp(0.0, 1.0) };
            frame.arc(centre, CHIP_MARK + 1.5, 0.0, std::f32::consts::TAU, seen(theme.text3, 0.25 * dim), 2.5);
            frame.arc(centre, CHIP_MARK + 1.5, 0.0, std::f32::consts::TAU * gone, seen(ink.trace, dim), 2.5);
        }
        let name_middle = cy + CHIP_INSET + 2.0 * CHIP_MARK + CHIP_MARK_GAP + name_font.size / 2.0;
        let name = fitted(frame, &chip.alias, name_font, inner_w);
        centred(frame, &name, name_font, seen(theme.text, dim), inner_x, frame.line_top(name_font, name_middle), inner_w);
        let said = match &chip.sending {
            _ if cancelling => lang.pick("取消发送", "Cancel").to_string(),
            Some((sending, _)) => sending_said(sending, lang),
            None => kind_named(chip.kind.as_deref(), lang).to_string(),
        };
        // (Asked for what only the user can give: said as what wants them.)
        let asks = !cancelling && matches!(chip.sending, Some((crate::nearby::Sending::Pin { .. }, _)));
        let said = fitted(frame, &said, kind_font, inner_w);
        let said_middle = name_middle + name_font.size / 2.0 + CHIP_LINE_GAP + kind_font.size / 2.0;
        centred(frame, &said, kind_font, seen(if asks { theme.signal } else { theme.text2 }, 0.85 * dim), inner_x, frame.line_top(kind_font, said_middle), inner_w);
    }
    // (Its places where it stands, risen, and as it rises, all the way it comes up into them: the boxes stay put as it
    // rises, the windows catching drops over them with them, and a device is caught wherever it is drawn on its way.)
    let reach = if up < 1.0 { STRIP_RISES } else { 0.0 };
    let mut boxes: Vec<HitBox> = Vec::new();
    boxes.extend(strip.chips.iter().zip(&chips).filter(|(chip, _)| strip.open || strip.stays_here || cancels(chip)).map(|(chip, &(cx, cy, cw, ch))| (cx, cy, cw, ch + reach, Hit::SendTo(chip.key))));
    boxes.push((x, y, w, h + reach, Hit::Strip));
    boxes
}

/// The station's head (see `Block::Tabs`) on the head row at `top`, from `left`, `width` across: its pages' tabs,
/// the one shown marked as its skin marks what is chosen, and its buttons at the end.
#[allow(clippy::too_many_arguments)]
fn paint_tabs(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), tab: Tab, count: usize, copies: bool, recent: bool, view: ShelfView, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let lang = scene.lang;
    let small = theme.small;
    // (Paper underlines the one chosen under its name, as its rules are drawn: no room round it.)
    let glass = theme.skin == Skin::Glass;
    let pad = if theme.skin == Skin::Paper { 0.0 } else { TAB_PAD };
    let start = left - pad;
    // (Each chosen again with the filter it has.)
    let mut pages = vec![(Tab::default().again(tab), lang.pick("中转站", "Station"), if count > 0 { count.to_string() } else { String::new() })];
    if copies {
        pages.push((Tab::Copies(Default::default()).again(tab), lang.pick("最近复制", "Copied"), String::new()));
    }
    if recent {
        pages.push((Tab::Recent(Default::default()).again(tab), lang.pick("最近文件", "Recent"), String::new()));
    }
    // (In the room the buttons at the end leave, whichever page shows: names that do not fit there set a size smaller,
    // and shortened, each to a like share of it, only where they still do not. A tab's room never reaches a button's.)
    let gap = if theme.skin == Skin::Paper { 16.0 } else { 2.0 };
    let room = left + width - (MEDIA_ROW + 12.0 + 6.0) - start;
    let whole_in = |font: Font| -> f32 {
        pages.iter().map(|(_, name, aside)| 2.0 * pad + frame.measure(name, font) + if aside.is_empty() { 0.0 } else { 5.0 + frame.measure(aside, small) }).sum::<f32>() + gap * (pages.len() - 1) as f32
    };
    let smaller = Font { size: theme.title.size - 2.0, ..theme.title };
    let font = if whole_in(theme.title) <= room { theme.title } else { smaller };
    // Not side by side even so: the one shown alone, a chevron after it, its menu of them all (cut to a letter each,
    // they said nothing).
    if whole_in(smaller) > room {
        let row = top + (HEAD - TAB_H) / 2.0;
        let (name, aside) = pages.iter().find(|(page, ..)| page.page() == tab.page()).map(|(_, name, aside)| (*name, aside.clone())).unwrap_or_default();
        let name_w = frame.measure(name, theme.title);
        let aside_w = if aside.is_empty() { 0.0 } else { frame.measure(&aside, small) + 5.0 };
        let wide = (pad + name_w + aside_w + 6.0 + 10.0 + pad).min(room);
        let lit = scene.hover == Some(Hit::StationPages);
        if lit {
            frame.fill_rounded(theme.hover, start, row, wide, TAB_H, if glass { TAB_H / 2.0 } else { theme.control_radius.min(TAB_H / 2.0) });
        }
        let name_top = top + (HEAD - theme.title.size) / 2.0 - 1.0;
        frame.text(&fitted(frame, name, theme.title, wide - 2.0 * pad - aside_w - 16.0), theme.title, theme.text, start + pad, name_top, name_w + 1.0, Align::Start);
        if !aside.is_empty() {
            frame.text(&aside, small, theme.text3, start + pad + name_w + 5.0, name_top + 2.0, aside_w, Align::Start);
        }
        frame.icon(Icon::ChevronDown, Point { x: start + wide - pad - 5.0, y: row + TAB_H / 2.0 + 0.5 }, 10.0, if lit { theme.text } else { theme.text2 });
        hits.push((start, row, wide, TAB_H, Hit::StationPages));
        paint_view_button(frame, scene, (left, top, width), view, hits);
        return;
    }
    // The names on the head's line as the other lanes' titles are; their plates and the buttons about the middle of
    // the names' ink (not of their line box: a plate round it stood higher than the words in it), the chosen one's
    // mark so far under it (under the line box's foot, it met the words).
    let name_top = top + (HEAD - font.size) / 2.0 - 1.0;
    let (ink_top, ink_bottom) = frame.ink(lang.pick("中转站最近复制最近文件", "StationCopiedRecent"), font);
    let middle = name_top + (ink_top + ink_bottom) / 2.0;
    let row = middle - TAB_H / 2.0;
    let measured: Vec<(f32, f32)> = pages.iter().map(|(_, name, aside)| (frame.measure(name, font), if aside.is_empty() { 0.0 } else { frame.measure(aside, small) })).collect();
    let whole: f32 = measured.iter().map(|(name_w, aside_w)| 2.0 * pad + name_w + if *aside_w > 0.0 { 5.0 + aside_w } else { 0.0 }).sum::<f32>() + gap * (pages.len() - 1) as f32;
    let share = (room - gap * (pages.len() - 1) as f32) / pages.len() as f32;
    // Each laid out: its name (shortened to its share where they do not all fit), its count, where it is.
    let mut x = start;
    let laid: Vec<(Tab, String, f32, String, f32, f32, f32)> = pages
        .into_iter()
        .zip(measured)
        .map(|((page, name, aside), (name_w, aside_w))| {
            let (name, name_w) = if whole > room {
                let fit = (share - 2.0 * pad - if aside_w > 0.0 { 5.0 + aside_w } else { 0.0 }).min(name_w).max(0.0);
                let name = fitted(frame, name, font, fit).into_owned();
                let name_w = frame.measure(&name, font);
                (name, name_w)
            } else {
                (name.to_string(), name_w)
            };
            let wide = pad + name_w + if aside_w > 0.0 { 5.0 + aside_w } else { 0.0 } + pad;
            let at = x;
            x += wide + gap;
            (page, name, name_w, aside, aside_w, at, wide)
        })
        .collect();
    // The one chosen marked, sliding to it as another is chosen.
    {
        let boxes: Vec<(f32, f32)> = laid.iter().map(|tab| (tab.5, tab.6)).collect();
        let at = |page: Tab| laid.iter().position(|tab| tab.0 == page);
        let chosen = at(tab).unwrap_or(0);
        let slid = slid_at(scene.thumbs.slid(CHOICE_PAGE, Hit::Tab(tab.page())), |from| match from {
            Hit::Tab(from) => laid.iter().position(|one| one.0.page() == from),
            _ => None,
        });
        if glass {
            let hovered = laid.iter().position(|tab| scene.hover == Some(Hit::Tab(tab.0)));
            glass_choice(frame, theme, (row, TAB_H), &boxes, chosen, slid, hovered);
        } else {
            choice_mark(frame, theme, &boxes, chosen, slid, name_top + ink_bottom + 4.0, 16.0, 0.0);
        }
    }
    for (page, name, name_w, aside, aside_w, x, wide) in laid {
        let chosen = page == tab;
        let hovered = scene.hover == Some(Hit::Tab(page));
        if theme.skin == Skin::Fluent && hovered {
            frame.fill_rounded(theme.hover.alpha(0.6), x, row, wide, TAB_H, theme.control_radius.min(TAB_H / 2.0));
        }
        // (Glass's others a shade lighter than the chosen one's, none faint.)
        let words = match (chosen || hovered, glass) {
            (true, _) => theme.text,
            (false, true) => theme.text2,
            (false, false) => theme.text3,
        };
        frame.text(&name, font, words, x + pad, name_top, name_w + 1.0, Align::Start);
        if aside_w > 0.0 {
            frame.text(&aside, small, theme.text3, x + pad + name_w + 5.0, name_top + 2.0, aside_w + 1.0, Align::Start);
        }
        hits.push((x, row, wide, TAB_H, Hit::Tab(page)));
    }
    paint_view_button(frame, scene, (left, top, width), view, hits);
}

/// The station's head's menu button at its end (on the head row at `top`, from `left`, `width` across): how what is on
/// the page shows (its view's mark, and a chevron), and the rest.
fn paint_view_button(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), view: ShelfView, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let font = theme.title;
    let name_top = top + (HEAD - font.size) / 2.0 - 1.0;
    let (ink_top, ink_bottom) = frame.ink(scene.lang.pick("中转站最近复制最近文件", "StationCopiedRecent"), font);
    let middle = name_top + (ink_top + ink_bottom) / 2.0;
    let row = middle - MEDIA_ROW / 2.0;
    {
        let wide = MEDIA_ROW + 12.0;
        let vx = left + width - wide;
        let lit = scene.hover == Some(Hit::StationView);
        if lit {
            frame.fill_rounded(theme.hover, vx, row, wide, MEDIA_ROW, theme.control_radius.min(MEDIA_ROW / 2.0));
        }
        let color = if lit { theme.text } else { theme.text2 };
        let icon = match view {
            ShelfView::Cards => Icon::LayoutGrid,
            ShelfView::Large => Icon::Image,
            ShelfView::List => Icon::List,
        };
        frame.icon(icon, Point { x: vx + MEDIA_ROW / 2.0, y: row + MEDIA_ROW / 2.0 }, 16.0, color);
        frame.icon(Icon::ChevronDown, Point { x: vx + MEDIA_ROW + 3.0, y: row + MEDIA_ROW / 2.0 + 0.5 }, 10.0, color);
        hits.push((vx, row, wide, MEDIA_ROW, Hit::StationView));
    }
}

/// Glass's choice of one of several, in the panel's own look: the chosen one (`chosen` of `boxes`, each its left and
/// width, all `pills` (top, height) down) on a pill of the sheet's glass, as the lanes lie on it (whiter than what is
/// round it, a rim lit along its top, fainter round its foot), `slid` from the one chosen before so far (eased: see
/// `thumb::Dots::choose`); the one under the pointer, `hovered`, lit faintly. What each says is drawn over it after.
pub(crate) fn glass_choice(frame: &dyn Canvas, theme: &Theme, pills: (f32, f32), boxes: &[(f32, f32)], chosen: usize, slid: Option<SlidAt>, hovered: Option<usize>) {
    let (py, ph) = pills;
    let dark = theme.dark;
    if let Some(&(x, w)) = hovered.filter(|at| *at != chosen).and_then(|at| boxes.get(at)) {
        frame.fill_rounded(if dark { Color::hex(0xFFFFFF, 0.06) } else { Color::hex(0xFFFFFF, 0.24) }, x, py, w, ph, ph / 2.0);
    }
    let (x, w) = slid_box(boxes, chosen, slid);
    glass_pill(frame, theme, (x, py, w, ph), ph / 2.0, false);
}

/// Where the mark of what is chosen (`chosen` of `boxes`, each its left and width) is: on it, or on its way to it from
/// the one chosen before (`slid`, so far: see `thumb::Dots::choose`).
pub(crate) fn slid_box(boxes: &[(f32, f32)], chosen: usize, slid: Option<SlidAt>) -> (f32, f32) {
    let lerp = |a: (f32, f32), b: (f32, f32), t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    let to = boxes[chosen];
    let Some(slid) = slid else { return to };
    let Some(&from) = boxes.get(slid.from) else { return to };
    // (From mid-way, where it was chosen again on its way.)
    let start = match slid.mid.and_then(|(mid, t)| Some((*boxes.get(mid)?, t))) {
        Some((mid, t)) => lerp(from, mid, t),
        None => from,
    };
    lerp(start, to, slid.done)
}

/// A choice's mark on its way (see `thumb::Dots::slid`), by the places of what it slides from among the boxes it is
/// drawn over: from which, mid-way to which and how far, and how far it has come since.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct SlidAt {
    pub from: usize,
    pub mid: Option<(usize, f32)>,
    pub done: f32,
}

/// `slid` by the places of what it slides from (`at`: where each is among the boxes; none, where one no longer is).
pub(crate) fn slid_at<K: Copy>(slid: Option<(super::thumb::Slid<K>, f32)>, at: impl Fn(K) -> Option<usize>) -> Option<SlidAt> {
    let (slid, done) = slid?;
    let mid = match slid.mid {
        Some((mid, t)) => Some((at(mid)?, t)),
        None => None,
    };
    Some(SlidAt { from: at(slid.from)?, mid, done })
}

/// The mark under what is chosen, as Windows 11 (a short bar of its accent under its middle, `bar` long) and chart
/// paper (a line of ink under all of it) draw it, `y` down, on its way to it from the one before as it slides (see
/// `slid_box`). Glass marks it otherwise (see `glass_choice`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn choice_mark(frame: &dyn Canvas, theme: &Theme, boxes: &[(f32, f32)], chosen: usize, slid: Option<SlidAt>, y: f32, bar: f32, inset: f32) {
    let (x, w) = slid_box(boxes, chosen, slid);
    match theme.skin {
        Skin::Fluent => frame.fill_rounded(super::theme::accent(theme.dark), x + w / 2.0 - bar / 2.0, y, bar, 3.0, 1.5),
        Skin::Paper => frame.fill(theme.text, x + inset, y, w - 2.0 * inset, 2.0),
        Skin::Glass => {}
    }
}

/// The mark of a thing on a station's lane chosen with others (see `station::select`), under it in the box the plate
/// under the pointer takes, rounded by `radius`, `lit` as the pointer is over it: on glass its blue washed in under a
/// hairline of it, as what was copied is marked, on chart paper its ink washed in faintly, ruled round in its pencil line (in
/// ink under the pointer), on Windows 11 its accent washed in under a hairline of it, as Explorer marks what is chosen.
pub(crate) fn chosen_plate(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): (f32, f32, f32, f32), radius: f32, lit: bool) {
    match theme.skin {
        // (Glass's blue, as what was copied is marked, washed in and edged: glass's own white, as its pages' chosen
        // tab is drawn, was white on white as the plate under the pointer is, and what was chosen looked pointed at.)
        Skin::Glass => {
            let blue = theme.ink("station").trace;
            let wash = match (theme.dark, lit) {
                (true, false) => 0.22,
                (true, true) => 0.28,
                (false, false) => 0.14,
                (false, true) => 0.19,
            };
            frame.fill_rounded(blue.alpha(wash), x, y, w, h, radius);
            frame.stroke_rounded(Fill::Solid(blue.alpha(0.45)), x, y, w, h, radius, 1.0);
        }
        Skin::Paper => {
            frame.fill_rounded(theme.text.alpha(if lit { 0.13 } else { 0.09 }), x, y, w, h, radius);
            frame.stroke_rounded(Fill::Solid(if lit { theme.text } else { theme.text2 }), x, y, w, h, radius, 1.0);
        }
        Skin::Fluent => {
            let accent = super::theme::accent(theme.dark);
            frame.fill_rounded(accent.alpha(if lit { 0.18 } else { 0.13 }), x, y, w, h, radius);
            frame.stroke_rounded(Fill::Solid(accent.alpha(0.42)), x, y, w, h, radius, 1.0);
        }
    }
}

/// Under a thing on a station's lane in the box `room`, rounded by `radius`: its mark chosen (see `chosen_plate`), else
/// the plate under the pointer where it is `lit`, else nothing.
fn tile_plate(frame: &dyn Canvas, theme: &Theme, room: (f32, f32, f32, f32), radius: f32, lit: bool, chosen: bool) {
    if chosen {
        chosen_plate(frame, theme, room, radius, lit);
    } else if lit {
        frame.fill_rounded(theme.hover, room.0, room.1, room.2, room.3, radius);
    }
}

/// A pill of glass's glass at (x, y, w, h), its corners `radius` round, as the lanes lie on the sheet (whiter than what
/// is round it, a rim lit along its top, fainter round its foot): what is chosen, a button; `lit` under the pointer.
pub(crate) fn glass_pill(frame: &dyn Canvas, theme: &Theme, (x, py, w, ph): (f32, f32, f32, f32), radius: f32, lit: bool) {
    let dark = theme.dark;
    // (On a light sheet, white on white: its shadow and a faint dark edge under its lit one tell it from what is round
    // it, as the lanes' tell them from the sheet.)
    if !dark {
        frame.shadow(Color::hex(0, 0.08), x, py, w, ph, radius, 3.0, 1.0);
    }
    let fill = match (dark, lit) {
        (true, false) => Color::hex(0xFFFFFF, 0.12),
        (true, true) => Color::hex(0xFFFFFF, 0.18),
        (false, false) => Color::hex(0xFFFFFF, 0.62),
        (false, true) => Color::hex(0xFFFFFF, 0.85),
    };
    frame.fill_rounded(fill, x, py, w, ph, radius);
    // (Under the pointer, also as everything else on glass is: white on a white sheet, whiter only was not seen.)
    if lit {
        frame.fill_rounded(theme.hover, x, py, w, ph, radius);
    }
    if !dark {
        frame.stroke_rounded(Fill::Solid(Color::hex(0, 0.07)), x, py, w, ph, radius, 1.0);
    }
    let (top, foot) = if dark { (Color::hex(0xFFFFFF, 0.3), Color::hex(0xFFFFFF, 0.08)) } else { (Color::hex(0xFFFFFF, 0.95), Color::hex(0xFFFFFF, 0.4)) };
    frame.stroke_rounded(Fill::Down { top: py, from: top, bottom: py + ph, to: foot }, x, py, w, ph, radius, 1.0);
}

/// The choices whose marks slide (see `thumb::Dots::choose`): the station's pages, the notes' views, the choices over a
/// page.
pub const CHOICE_PAGE: usize = 0;
pub const CHOICE_NOTES: usize = 1;
pub const CHOICE_FILTER: usize = 2;

/// What is chosen of the station's pages, of the notes' views and of the choices over the page shown, for their marks to
/// slide (see `thumb::Dots::choose`).
pub fn choices(tab: Tab) -> Vec<(usize, Hit)> {
    let tab = tab.there(&crate::station::run::shown());
    let mut chosen = vec![(CHOICE_PAGE, Hit::Tab(tab.page())), (CHOICE_NOTES, Hit::NotesShow(crate::notes::view()))];
    chosen.push((CHOICE_FILTER, Hit::Tab(tab)));
    chosen
}

/// A count's mark: a pill `BADGE` tall, as wide as its figures and the room either side of them (see `badge_width`).
const BADGE: f32 = 16.0;

/// A count's figures (see `paint_badge`): small and bold, in the skin's face.
fn badge_font(theme: &Theme) -> Font {
    Font { size: 10.5, weight: 700.0, ..theme.small }
}

/// How wide `text`'s mark is (see `paint_badge`): no narrower than tall.
fn badge_width(frame: &dyn Canvas, theme: &Theme, text: &str) -> f32 {
    (frame.measure(text, badge_font(theme)) + 12.0).max(BADGE)
}

/// `text` (a count) on a pill of `ground` from `x`, its middle at `middle` down: small bold figures, white on a dark
/// ground and dark on a light one, in its middle.
fn paint_badge(frame: &dyn Canvas, theme: &Theme, text: &str, ground: Color, x: f32, middle: f32) {
    let (font, wide) = (badge_font(theme), badge_width(frame, theme, text));
    frame.fill_rounded(ground, x, middle - BADGE / 2.0, wide, BADGE, BADGE / 2.0);
    // (Figures stand from their line's top to its base: their middle is so far down it.)
    centred(frame, text, font, ink_on(ground), x, middle - font.size * 0.71, wide);
}

/// The count on what holds things together drawn on its picture (see `Grouped::Holds`, `count_on_face`): the room before
/// its figures, between them and its chevron, after that, and the chevron's side.
const COUNT_PAD: f32 = 7.0;
const COUNT_GAP: f32 = 2.0;
const COUNT_END: f32 = 5.0;
const COUNT_CHEVRON: f32 = 11.0;
/// How tall it is on a picture.
const COUNT_FACE: f32 = BADGE + 2.0;
/// How far in from what holds them the parts it shows under it are, in a list (see `Grouped::Within`): told apart from
/// the rest by that alone, as Explorer tells what is in a folder unfolded.
const PART_INDENT: f32 = 16.0;

/// How wide the count `count` is (see `paint_count`).
fn count_width(frame: &dyn Canvas, theme: &Theme, count: usize) -> f32 {
    COUNT_PAD + frame.measure(&count.to_string(), badge_font(theme)) + COUNT_GAP + COUNT_CHEVRON + COUNT_END
}

/// The count `count` on what holds things together, from `x`, its middle at `middle`, `tall` high: its figures and a
/// chevron down (up, where they are `unfolded`, shown under it), in `ink` on a pill of `ground`. Its box.
#[allow(clippy::too_many_arguments)]
fn paint_count(frame: &dyn Canvas, theme: &Theme, count: usize, unfolded: bool, (ground, ink): (Color, Color), x: f32, middle: f32, tall: f32) -> (f32, f32, f32, f32) {
    let (font, figures) = (badge_font(theme), count.to_string());
    let wide = count_width(frame, theme, count);
    let top = middle - tall / 2.0;
    frame.fill_rounded(ground, x, top, wide, tall, tall / 2.0);
    // (Figures stand from their line's top to its base: their middle is so far down it.)
    frame.text(&figures, font, ink, x + COUNT_PAD, middle - font.size * 0.71, wide, Align::Start);
    frame.icon(if unfolded { Icon::ChevronUp } else { Icon::ChevronDown }, Point { x: x + wide - COUNT_END - COUNT_CHEVRON / 2.0, y: middle + 0.5 }, COUNT_CHEVRON, ink);
    (x, top, wide, tall)
}

/// The count on what holds things together drawn on its picture (`face`), in its corner, the pointer on it or not
/// (`on`): its box, where the picture is large enough for it.
fn count_on_face(frame: &dyn Canvas, theme: &Theme, count: usize, unfolded: bool, on: bool, (x, y, w, h): (f32, f32, f32, f32)) -> Option<(f32, f32, f32, f32)> {
    if w.min(h) < 40.0 {
        return None;
    }
    let ground = if on { theme.text } else { theme.text2 };
    let wide = count_width(frame, theme, count).min(w - 6.0);
    Some(paint_count(frame, theme, count, unfolded, (ground, ink_on(ground)), x + w - 5.0 - wide, y + h - 5.0 - COUNT_FACE / 2.0, COUNT_FACE))
}

/// What is written or drawn on a mark of `ground`: white on a dark one, near black on a light one (chart paper's dark
/// ink is light).
pub(crate) fn ink_on(ground: Color) -> Color {
    let light = 0.2126 * ground.r + 0.7152 * ground.g + 0.0722 * ground.b;
    if light > 0.6 { Color::hex(0x111111, 1.0) } else { Color::hex(0xFFFFFF, 1.0) }
}

/// Where each of the station's `count` things is laid out as `shows` says, `width` across: each one's room (from the
/// list's top, unscrolled), and how tall they all are.
fn shelf_places(shows: Shows, count: usize, width: f32, tall: f32) -> (Vec<Rect>, f32) {
    let grid = |across: usize, w: f32, h: f32, gap: f32| {
        // (Spread over the width: the gaps share what is left over.)
        let gap_x = if across > 1 { (width - across as f32 * w) / (across - 1) as f32 } else { 0.0 };
        let places: Vec<Rect> = (0..count).map(|at| Rect { x: (at % across) as f32 * (w + gap_x), y: (at / across) as f32 * (h + gap), w, h }).collect();
        let lines = count.div_ceil(across);
        (places, lines as f32 * (h + gap) - if lines > 0 { gap } else { 0.0 })
    };
    match shows {
        Shows::View(ShelfView::Cards) => {
            let across = cards_across(width);
            let w = card_width(across, width);
            cards(across, count, w, w * PLATE + CARD_WORDS)
        }
        Shows::Row => {
            let (mut places, _) = grid(tiles_across(width), TILE_W, TILE_H, TILE_GAP);
            // (One row: as many as fit, the rest left out.)
            places.truncate(tiles_across(width));
            (places, TILE_H)
        }
        Shows::View(ShelfView::List) => grid(1, width, LIST_ROW, 0.0),
        Shows::View(ShelfView::Large) => {
            let w = card_width(LARGE_ACROSS, width);
            cards(LARGE_ACROSS, count, w, large_plate(w, tall) + CARD_WORDS)
        }
    }
}

/// A heading among a page's things in two (see `Groups`): over what is pinned, under it where more is pinned than is
/// listed there, over the rest; over those of a day among the rest (see `Lately::day`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Heading {
    Pinned,
    More,
    Rest,
    Day(&'static str),
}

impl Heading {
    /// What it is named by as things flow anew (see `morph`).
    fn key(self) -> String {
        match self {
            Heading::Pinned => "heading.pinned".into(),
            Heading::More => "heading.more".into(),
            Heading::Rest => "heading.rest".into(),
            Heading::Day(day) => format!("heading.{day}"),
        }
    }

    /// How tall it is.
    fn tall(self) -> f32 {
        if matches!(self, Heading::Day(_)) { DAY_ROW } else { HEADING }
    }
}

/// A heading's height, and the side of a button at the end of a line.
const HEADING: f32 = 24.0;
const ROW_PIN: f32 = 26.0;

/// Where each of a page's `count` things is laid out (see `shelf_places`), what is pinned of them first, apart (see
/// `Groups`), the rest under their days where they are in those (`days`: each one's day, in their order; none: in none):
/// each one's room, how tall they all are, and where its headings are.
fn grouped_places(shows: Shows, count: usize, groups: Groups, days: &[&'static str], width: f32, tall: f32) -> (Vec<Rect>, f32, Vec<(f32, Heading)>) {
    let mut places = Vec::with_capacity(count);
    let mut headings = Vec::new();
    let mut y = 0.0;
    let mut lay = |these: usize, y: &mut f32| {
        let (laid, high) = shelf_places(shows, these, width, tall);
        places.extend(laid.into_iter().map(|place| Rect { y: *y + place.y, ..place }));
        *y += high;
    };
    let mut under = |heading: Heading, y: &mut f32| {
        headings.push((*y, heading));
        *y += heading.tall();
    };
    if groups.pinned > 0 {
        under(Heading::Pinned, &mut y);
        lay(groups.laid_first(), &mut y);
        if !groups.folded && groups.pinned > groups.first {
            under(Heading::More, &mut y);
        }
    }
    let rest = count - groups.laid_first();
    if days.is_empty() {
        if groups.pinned > 0 && rest > 0 {
            under(Heading::Rest, &mut y);
        }
        lay(rest, &mut y);
    } else {
        for of_day in days.chunk_by(|one, next| one == next) {
            under(Heading::Day(of_day[0]), &mut y);
            lay(of_day.len(), &mut y);
        }
    }
    (places, y, headings)
}

/// A heading of the things of a page (`page`) from (`left`, `top`), `width` across: what it says, and where it is pressed.
fn paint_heading(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, (left, top, width): (f32, f32, f32), heading: Heading, page: &LanePage, shows: Shows) -> Option<HitBox> {
    let (theme, lang, groups) = (scene.theme, scene.lang, page.groups);
    let line = frame.line_in(theme.small, top, HEADING);
    // (No rounder than its words, at its edge, stand clear of.)
    let round = theme.control_radius.min(6.0);
    let plate = |hit: Hit| {
        if scene.hover == Some(hit) {
            frame.fill_rounded(theme.hover, left - 4.0, top + 1.0, width + 8.0, HEADING - 2.0, round);
        }
        (left - 4.0, top, width + 8.0, HEADING, hit)
    };
    match heading {
        Heading::Rest => {
            frame.text(lang.pick("最近", "Recent"), theme.small, theme.text3, left, line, width, Align::Start);
            None
        }
        Heading::Day(day) => {
            frame.text(day, theme.small, theme.text3, left, frame.line_top(theme.small, top + DAY_ROW / 2.0 + 1.0), width, Align::Start);
            None
        }
        Heading::Pinned => {
            let head = Hit::PinsHead(page.tab.station_page());
            let hit = plate(head);
            let words = if scene.hover == Some(head) { theme.text } else { theme.text3 };
            frame.text(&format!("{} {}", lang.pick("已固定", "Pinned"), groups.pinned), theme.small, words, left, line, width - 20.0, Align::Start);
            frame.icon(if groups.folded { Icon::ChevronRight } else { Icon::ChevronDown }, Point { x: left + width - 7.0, y: top + HEADING / 2.0 }, 11.0, words);
            Some(hit)
        }
        Heading::More => {
            let hit = plate(Hit::Tab(page.tab.pinned()));
            let said = match lang {
                Lang::Zh => format!("查看全部 {} 项", groups.pinned),
                Lang::En => format!("See all {}", groups.pinned),
            };
            // (Under the names, in lines.)
            let in_by = if matches!(shows, Shows::View(ShelfView::List)) { LIST_PICTURE + 10.0 } else { 0.0 };
            frame.text(&said, theme.small, ink.trace, left + in_by, line, width - in_by, Align::Start);
            Some(hit)
        }
    }
}

/// How wide each of `across` cards is in `width`: their boxes (see `CARD_PAD`) filling it and `CARD_REACH` past it on
/// either side, `CARD_APART` apart.
fn card_width(across: usize, width: f32) -> f32 {
    (width + 2.0 * CARD_REACH - (across - 1) as f32 * CARD_APART) / across as f32 - 2.0 * CARD_PAD
}

/// `count` cards `w` wide and `h` high laid `across` a row as `card_width` lays them, the rows under each other their
/// boxes `CARD_APART` apart, the first's box at the room's top (see `paint_tiles`): their places, and how far down the
/// last box reaches.
fn cards(across: usize, count: usize, w: f32, h: f32) -> (Vec<Rect>, f32) {
    let (step_x, step_y) = (w + 2.0 * CARD_PAD + CARD_APART, h + 2.0 * CARD_PAD + CARD_APART);
    let places = (0..count).map(|at| Rect { x: CARD_PAD - CARD_REACH + (at % across) as f32 * step_x, y: CARD_PAD + (at / across) as f32 * step_y, w, h }).collect();
    let lines = count.div_ceil(across);
    (places, if lines > 0 { lines as f32 * step_y - CARD_APART } else { 0.0 })
}

/// How round a plate is that lies round something `inner` round, `gap` from it all round: concentric with it (the same
/// centres: its radius the inner's and the gap), as a lane's corners are with the sheet's. A plate rounder than that
/// (glass's used to be a capsule round a row of two lines, round a picture of a smaller radius) showed its corners off
/// what it held. On glass alone: Windows 11's and chart paper's plates keep their own small, square-ish corners.
fn plate_round(theme: &Theme, inner: f32, gap: f32) -> f32 {
    if theme.skin == Skin::Glass { inner + gap } else { theme.control_radius.max(6.0) }
}

/// The plate under a thing kept at hand under the pointer (or held), its box (x, y, side), its picture `gap` in from
/// its edges: as the rail and quick launch's adding page both draw it, its corners concentric with its picture's.
pub(crate) fn app_plate(frame: &dyn Canvas, theme: &Theme, (x, y, side): (f32, f32, f32), gap: f32) {
    frame.fill_rounded(theme.hover, x, y, side, side, plate_round(theme, GLASS_ROW_ROUND, gap));
}

/// How round glass's things on the sheet are where they hold no picture of their own (a row of words): as round as a
/// picture on a tile is, so the two sit alike in a lane (see `face_round`).
const GLASS_ROW_ROUND: f32 = 8.0;

/// How round a tile's face's plate is, its smaller side `small`: glass's as round as its lanes' corners allow within
/// them (the sheet's radius less the lane's padding, rounded up so as not to read as square; see `plate_round`),
/// smaller for a small face; Windows 11's and chart paper's square-cornered.
fn face_round(theme: &Theme, small: f32) -> f32 {
    match theme.skin {
        Skin::Glass => (small / 5.0).clamp(4.0, 10.0),
        Skin::Fluent => 4.0,
        Skin::Paper => 3.0,
    }
}

/// A tile's face (see `Face`) in the box `w` × `h` at (`x`, `y`), on a plate as its skin draws one (glass's round,
/// Windows 11's and chart paper's square-cornered and ruled round): a picture filling it (asked for at as many pixels
/// as it covers), another file's or a folder's icon in its middle, a text's first lines, or a web address's mark; how
/// many more files are with it, and a pin where it is pinned.
#[allow(clippy::too_many_arguments)]
fn paint_face(frame: &dyn Canvas, theme: &Theme, ink: super::theme::Ink, tile: &Tile, x: f32, y: f32, w: f32, h: f32, shows: f32) {
    let small = w.min(h);
    let radius = face_round(theme, small);
    // (A plate under what fills it: a picture, words, a link's mark. A file or folder stands on the card itself, by
    // its icon: on a plate of its own, an icon looked like a picture of the screen.)
    let plate = || {
        frame.fill_rounded(theme.track, x, y, w, h, radius);
        if theme.skin != Skin::Glass {
            frame.stroke_rounded(Fill::Solid(theme.rule), x, y, w, h, radius, 1.0);
        }
    };
    match &tile.face {
        Face::Picture { path, more } => {
            // A picture is shown whole on its plate, as large as fits; a folder, or another file, by Windows' own icon
            // for it.
            let centre = Point { x: x + w / 2.0, y: y + h / 2.0 };
            // (What the count goes with: the picture, its plate's corner; an icon, its own corner.)
            let corner = if shows_itself(path) {
                plate();
                match crate::station::thumbs::of(path, picture_pixels(frame, w.max(h))) {
                    // (Square-cornered on its plate, cut round only where it meets the plate's corners.)
                    Some(picture) => frame.picture_within(&picture, picture.fitted_in(x, y, w, h), (x, y, w, h, radius), shows),
                    None => frame.icon(Icon::Image, centre, small * 0.4, theme.text3),
                }
                (x + w - 5.0, y + h - 5.0)
            } else {
                let side = (small * 0.62).min(96.0);
                paint_shell_icon(frame, theme, path, centre, side);
                (centre.x + side / 2.0 + 4.0, centre.y + side / 2.0)
            };
            // Files put on it together: how many more, on the icon's corner, in the sheet's ink (a mark of the lane's
            // ink was the loudest thing on the panel). (Where they may be unfolded, their count instead, drawn with
            // what a press finds: see `count_on_face`.)
            if *more > 0 && small >= 40.0 && !matches!(tile.group, Grouped::Holds { .. }) {
                let badge = format!("+{more}");
                let wide = badge_width(frame, theme, &badge);
                paint_badge(frame, theme, &badge, theme.text2, (corner.0 - wide).min(x + w - wide), (corner.1 - BADGE / 2.0).min(y + h - BADGE / 2.0));
            }
        }
        Face::Text(text) => {
            plate();
            if small < 40.0 {
                frame.icon(Icon::Clipboard, Point { x: x + w / 2.0, y: y + h / 2.0 }, small / 2.0, theme.text3);
            } else {
                // Its first lines, broken into rows as wide as the tile, as many as it holds (the last cut short where
                // more is left off).
                let font = Font { size: if small > 80.0 { 12.0 } else { 11.0 }, ..theme.small };
                let line = font.size * 1.28;
                let room = w - 10.0;
                // (Its first rows short of a pin in the corner, those that reach down beside it.)
                let mark = corner_button(tile, (x, y, w, h), 0);
                let short = if tile.pinned { (((mark.1 + mark.3 - y - 5.0) / line).ceil() as usize, mark.0 - 3.0 - x - 5.0) } else { (0, room) };
                for (at, row) in face_rows(frame, text, font, short, room, ((h - 10.0) / line) as usize).iter().enumerate() {
                    frame.text(row, font, theme.text2, x + 5.0, y + 5.0 + at as f32 * line, room, Align::Start);
                }
            }
        }
        Face::Link => {
            plate();
            frame.icon(Icon::Link, Point { x: x + w / 2.0, y: y + h / 2.0 }, (small * 0.42).min(28.0), ink.trace);
        }
        // Coming: a picture's mark in a ring that fills as it comes.
        Face::Receiving { per_mille } => {
            plate();
            let centre = Point { x: x + w / 2.0, y: y + h / 2.0 };
            let radius = (small * 0.25).min(15.0);
            frame.icon(Icon::Image, centre, radius * 1.1, theme.text3);
            let line = (radius / 6.0).clamp(1.5, 2.5);
            frame.arc(centre, radius, 0.0, std::f32::consts::TAU, theme.text3.alpha(0.25), line);
            if *per_mille > 0 {
                frame.arc(centre, radius, 0.0, std::f32::consts::TAU * f32::from(*per_mille) / 1000.0, theme.text3, line);
            }
        }
    }
    // Pinned: a pin in its corner; from a device nearby, its mark over the corner (the pin then beside it).
    if corner_marked(tile, small) {
        if let Some(badge) = tile.badge {
            let corner = Point { x: x + w - 4.0, y: y + 4.0 };
            frame.fill_circle(ink.trace, corner, 9.0);
            frame.icon(badge, corner, 11.0, ink_on(ink.trace));
        }
        if tile.pinned {
            paint_button(frame, theme, corner_button(tile, (x, y, w, h), 0), Icon::Pin, Some(ink.trace), false);
        }
    }
}

/// What came from a device nearby just now (see `station::run::Shown::arrived`), `t` of the way through coming in (none:
/// not coming in): how much of its face shows (it fades in first), and how clear the glow round it is (after).
fn arriving(t: Option<f32>) -> (f32, f32) {
    /// The part of its coming in its face takes to fade in.
    const FADES_IN: f32 = 0.3;
    let Some(t) = t else { return (1.0, 0.0) };
    let shows = super::morph::ease((t / FADES_IN).min(1.0));
    let after = ((t - FADES_IN) / (1.0 - FADES_IN)).clamp(0.0, 1.0);
    let glow = if t < FADES_IN { 0.0 } else if after < 0.3 { after / 0.3 } else { (1.0 - after) / 0.7 };
    (shows, glow * 0.9)
}

/// A glow `clear` round a tile's face (`x`, `y`, `w`, `h`) in the lane's ink, as something that just came lands there
/// (see `arriving`).
fn arrival_glow(frame: &dyn Canvas, theme: &Theme, ink: super::theme::Ink, clear: f32, (x, y, w, h): (f32, f32, f32, f32)) {
    if clear <= 0.0 {
        return;
    }
    let gap = 3.0;
    frame.stroke_rounded(Fill::Solid(ink.trace.alpha(clear)), x - gap, y - gap, w + 2.0 * gap, h + 2.0 * gap, face_round(theme, w.min(h)) + gap, 2.5);
}

/// The face of the thing `id` on the station drawn at (`x`, `y`), `w` × `h`, in `theme`, as its tile draws it, `shows`
/// of it: whether it was drawn whole (none: there is no such thing; false: its picture is still being made, and is
/// told as it is, as the station's are).
pub(crate) fn paint_kept_face(frame: &dyn Canvas, theme: &Theme, id: u64, (x, y, w, h): (f32, f32, f32, f32), shows: f32, lang: Lang) -> Option<bool> {
    let shown = crate::station::run::shown();
    let item = shown.items.iter().find(|item| item.id == id)?;
    let tile = Tile::of(item, &[], &crate::station::folder::Folder::own(), lang, crate::station::now_ms());
    let whole = match &tile.face {
        Face::Picture { path, .. } if shows_itself(path) => crate::station::thumbs::of(path, picture_pixels(frame, w.max(h))).is_some(),
        _ => true,
    };
    paint_face(frame, theme, theme.ink("station"), &tile, x, y, w, h, shows);
    Some(whole)
}

/// The room a thing's face drawn at (`x`, `y`), `w` × `h` (see `paint_kept_face`) leaves as it is carried off: outlined,
/// as a room on a station's lane is.
pub(crate) fn paint_kept_room(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): (f32, f32, f32, f32)) {
    let radius = face_round(theme, w.min(h));
    frame.fill_rounded(theme.text.alpha(0.03), x, y, w, h, radius);
    frame.stroke_rounded_dashed(theme.text.alpha(0.22), x, y, w, h, radius, 1.5);
}

/// The file or folder at `path` by Windows' own icon for it, `side` wide round `centre` (asked for at as many pixels as
/// it covers); till
/// it is had, or where there is none (gone), its mark (see `paint_file_mark`), faint where it is gone.
fn paint_shell_icon(frame: &dyn Canvas, theme: &Theme, path: &std::path::Path, centre: Point, side: f32) {
    match crate::station::thumbs::icon(path, picture_pixels(frame, side)) {
        Some(icon) => frame.picture(&icon, centre.x - side / 2.0, centre.y - side / 2.0, side, side, 0.0, 1.0),
        None => {
            let looked = crate::station::thumbs::looked(path);
            let folder = looked.map_or(path.extension().is_none(), |looked| looked == crate::station::thumbs::Looked::Folder);
            paint_file_mark(frame, theme, folder, path, centre, side * 0.8, side >= 40.0, looked == Some(crate::station::thumbs::Looked::Gone));
        }
    }
}

/// A folder's or a file's mark, as the panel's icons are drawn (a line, not the shell's picture of it), `side` wide
/// round `centre`: a folder; a page, its kind (the file's extension) named on a tag of its colour where it is
/// `tagged` (large enough to read). `faint`: as for one no longer where it was.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_file_mark(frame: &dyn Canvas, theme: &Theme, folder: bool, path: &std::path::Path, centre: Point, side: f32, tagged: bool, faint: bool) {
    let shade = if faint { 0.45 } else { 1.0 };
    if folder {
        frame.icon(Icon::Folder, centre, side, theme.text3.alpha(shade));
        return;
    }
    frame.icon(Icon::File, centre, side, theme.text3.alpha(shade));
    let kind = path.extension().map(|extension| extension.to_string_lossy().to_uppercase()).unwrap_or_default();
    if tagged && !kind.is_empty() && kind.chars().count() <= 4 {
        // (Over the page's foot, from its left edge out, as the mockup has it.)
        let font = Font { size: (side * 0.2).clamp(6.5, 9.0), weight: 700.0, ..theme.small };
        let wide = frame.measure(&kind, font) + font.size * 0.9;
        let tall = font.size + 4.0;
        let (tx, ty) = (centre.x - side * 0.42, centre.y + side * 0.36 - tall);
        frame.fill_rounded(kind_colour(&kind).alpha(shade), tx, ty, wide, tall, 2.5);
        centred(frame, &kind, font, Color::hex(0xFFFFFF, shade), tx, ty + (tall - font.size * 1.33) / 2.0, wide);
    }
}

/// The colour a file's kind is tagged with (see `paint_file_mark`): by what it holds, as the programs that open it mark
/// it (a document's blue, a sheet's green, a slide's orange, a PDF's red), grey for one of no known kind.
fn kind_colour(kind: &str) -> Color {
    let hex = match kind {
        "PDF" => 0xD93A3A,
        "DOC" | "DOCX" | "RTF" | "ODT" => 0x2B65C8,
        "XLS" | "XLSX" | "CSV" | "ODS" => 0x1F8A4C,
        "PPT" | "PPTX" | "ODP" | "KEY" => 0xD2562A,
        "ZIP" | "RAR" | "7Z" | "TAR" | "GZ" | "XZ" | "ZST" | "ISO" => 0xB7861B,
        "MP4" | "MKV" | "MOV" | "AVI" | "WEBM" | "WMV" | "FLV" => 0x7A4FC9,
        "MP3" | "FLAC" | "WAV" | "M4A" | "AAC" | "OGG" | "OPUS" | "APE" => 0xC23F86,
        "EXE" | "MSI" | "BAT" | "CMD" | "PS1" | "LNK" | "DLL" | "SYS" => 0x5D636D,
        "TXT" | "MD" | "LOG" | "INI" | "JSON" | "XML" | "YAML" | "YML" | "TOML" => 0x6B7380,
        "RS" | "PY" | "JS" | "TS" | "C" | "CPP" | "H" | "CS" | "GO" | "JAVA" | "HTML" | "CSS" | "SH" => 0x1F8A8A,
        "PSD" | "AI" | "SVG" | "FIG" | "XD" | "SKETCH" => 0x2F7FD0,
        _ => 0x7B8190,
    };
    Color::hex(hex, 1.0)
}

/// Whether the file at `path` is a picture, shown as itself (its thumbnail filling its plate); any other, or a folder,
/// by its kind's icon.
fn shows_itself(path: &std::path::Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "tif", "tiff", "avif", "jfif"].contains(&extension.as_str())
}

/// A page's choices over its things (see `paint_choices`) from (`left`, `top`), `width` across, its room `tall` high: the
/// room they leave.
fn under_choices(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), tall: f32, page: &LanePage, hits: &mut Vec<HitBox>) -> ((f32, f32, f32), f32) {
    if page.choices.is_empty() {
        return ((left, top, width), tall);
    }
    paint_choices(frame, scene, (left, top, width), page, hits);
    let taken = page.choices_tall();
    ((left, top + taken, width), tall - taken)
}

/// What a page says with none of its things to show: in the middle of the room from (`left`, `top`), `width` across and
/// `tall` high, under `icon` (what is pinned's, or a tag's, where the page shows that).
fn paint_none(frame: &dyn Canvas, theme: &Theme, (left, top, width): (f32, f32, f32), tall: f32, tab: Tab, icon: Icon, said: &str) {
    let icon = if tab == tab.pinned() {
        Icon::Pin
    } else if tab.tag().is_some() {
        Icon::Tag
    } else {
        icon
    };
    let middle = top + tall / 2.0;
    frame.icon(icon, Point { x: left + width / 2.0, y: middle - 12.0 }, 22.0, theme.text3);
    centred(frame, said, theme.small, theme.text2, left, middle + 4.0, width);
}

/// What is on the station (see `Block::Shelf`) from (`left`, `top`), `width` across, in room `tall` high and scrolled
/// through past it, as `shows` lays it out, under the choices over it where `page` has any.
#[allow(clippy::too_many_arguments)]
fn paint_shelf(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, (left, top, width): (f32, f32, f32), tiles: &[Tile], page: &LanePage, shows: Shows, tall: f32, said: Option<&str>, over: bool, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    // Something dragged over it: where it goes, lit.
    if over {
        frame.fill_rounded(ink.trace.alpha(0.12), left - 4.0, top - 4.0, width + 8.0, tall + 8.0, 10.0);
        frame.stroke_rounded(Fill::Solid(ink.trace.alpha(0.8)), left - 4.0, top - 4.0, width + 8.0, tall + 8.0, 10.0, 1.5);
    }
    let (room, room_tall) = under_choices(frame, scene, (left, top, width), tall, page, hits);
    if tiles.is_empty() && page.groups.pinned == 0 {
        // Nothing on it: where to drop, and what. (Nothing of what is chosen of it: that said.)
        if !over && page.tab == page.tab.page() {
            frame.stroke_rounded(Fill::Solid(theme.text3.alpha(0.5)), room.0, room.1, room.2, room_tall, 10.0, 1.0);
        }
        paint_none(frame, theme, room, room_tall, page.tab, Icon::Inbox, said.unwrap_or_default());
        hits.push(drop_area(left, top, width, tall));
        return;
    }
    let hit = |tile: &Tile, _| if matches!(tile.face, Face::Receiving { .. }) { Hit::Receiving } else { tile.pressed(Hit::Shelf) };
    paint_tiles(frame, scene, ink, room, tiles, page, &[], shows, room_tall, List::Shelf, &hit, hits);
    // Where something dragged may be dropped: all of its lane, its head too (after its things: a press finds the
    // first box it is in, a thing before the list it is on).
    hits.push(drop_area(left, top, width, tall));
    // No room left: said over it.
    if let Some(said) = said {
        let wide = (frame.measure(said, theme.small) + 20.0).min(width);
        frame.fill_rounded(theme.signal, left + (width - wide) / 2.0, top + tall - 24.0, wide, 22.0, 11.0);
        centred(frame, &fitted(frame, said, theme.small, wide - 12.0), theme.small, Color::hex(0xFFFFFF, 1.0), left + (width - wide) / 2.0, top + tall - 21.0, wide);
    }
}

/// A thing's tags, each on a small grey pill, and what it is after them, on the line of small words at `top`, in `room`
/// from `x`: as many of them as the room holds, the first whatever it holds of it; what it is, where room enough for the
/// first of it is left.
#[allow(clippy::too_many_arguments)]
fn paint_about(frame: &dyn Canvas, theme: &Theme, tile: &Tile, x: f32, top: f32, room: f32) {
    let font = Font { size: theme.small.size - 1.0, ..theme.small };
    let middle = top - frame.line_top(theme.small, 0.0);
    let right = x + room;
    let mut at = x;
    for name in &tile.tags {
        let left = right - at;
        if at > x && left < PILL_LEAST {
            break;
        }
        let name = fitted(frame, name, font, (PILL_MOST - 2.0 * PILL_PAD).min(left - 2.0 * PILL_PAD));
        let wide = frame.measure(&name, font) + 2.0 * PILL_PAD;
        if at > x && wide > left {
            break;
        }
        frame.fill_rounded(theme.text.alpha(if theme.dark { 0.12 } else { 0.08 }), at, middle - PILL / 2.0, wide, PILL, theme.control_radius.min(PILL / 2.0));
        frame.text(&name, font, theme.text2, at + PILL_PAD, frame.line_top(font, middle), wide, Align::Start);
        at += wide + PILL_APART;
    }
    // (What it is begun where the first of it can be read: "18 字…", not "18…".)
    let left = right - at;
    let first = tile.about.split(" · ").next().unwrap_or_default();
    let least = if first.len() < tile.about.len() { frame.measure(&format!("{first}…"), theme.small) } else { frame.measure(first, theme.small) };
    if tile.tags.is_empty() || left >= least {
        frame.text(&fitted(frame, &tile.about, theme.small, left), theme.small, theme.text3, at, top, left, Align::Start);
    }
}

/// A tag's pill on a thing (see `paint_about`): how tall, the room round its name, the most it is wide, how far it is
/// from what is after it; and the least room one is begun in.
const PILL: f32 = 15.0;
const PILL_PAD: f32 = 5.0;
const PILL_MOST: f32 = 92.0;
const PILL_APART: f32 = 4.0;
const PILL_LEAST: f32 = 24.0;

/// A page's things (`tiles`, each pressed as `hit` says, by it and its place) from (`left`, `top`), `width` across,
/// laid out as `shows` says, what is pinned of them apart and the rest under their `days` (see `grouped_places`), in room
/// `tall` high, scrolled through past it (as `list`): a card each (its picture, its name and what it is under it;
/// larger, two across), a line each, or (a small lane) one row of pictures, named. Each is tagged and pinned from its
/// buttons, shown as the pointer is over it (a pinned one's pin all the while).
#[allow(clippy::too_many_arguments)]
fn paint_tiles(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, (left, top, width): (f32, f32, f32), tiles: &[Tile], page: &LanePage, days: &[&'static str], shows: Shows, tall: f32, list: List, hit: &dyn Fn(&Tile, usize) -> Hit, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (places, whole, headings) = grouped_places(shows, tiles.len(), page.groups, days, width, tall);
    let most = (whole - tall).max(0.0);
    let scroll = scene.scrolls.at(list).clamp(0.0, most);
    let room = (left - 4.0, top, width + 8.0, tall);
    frame.clip(left - 4.0, top - 2.0, width + 8.0, tall + 4.0);
    for (at, heading) in headings {
        let y = top + at - scroll;
        if y + heading.tall() < top || y > top + tall {
            continue;
        }
        frame.key(&heading.key());
        let hit = paint_heading(frame, scene, ink, (left, y, width), heading, page, shows);
        hits.extend(hit.and_then(|hit| shown_in(hit, room)));
    }
    for (at, (tile, place)) in tiles.iter().zip(&places).enumerate() {
        let (x, y) = (left + place.x, top + place.y - scroll);
        if y + place.h < top || y > top + tall {
            continue;
        }
        let pressed = hit(tile, at);
        // (Its buttons, pressed apart from it: its pin, and its tags; the count on what holds things together.)
        let buttons = crate::station::Thing::of(pressed).map(|thing| [(Hit::PinThing(thing), Icon::Pin), (Hit::TagThing(thing), Icon::Tag)]);
        let unfold = crate::station::Thing::of(pressed).filter(|_| matches!(tile.group, Grouped::Holds { .. })).map(Hit::Unfold);
        let on_button = buttons.is_some_and(|buttons| buttons.iter().any(|(button, _)| scene.hover == Some(*button))) || unfold.is_some_and(|unfold| scene.hover == Some(unfold));
        let within = tile.group == Grouped::Within;
        // (Named, each, that it moves from where it was as they flow anew: see `morph`; and that what is carried off
        // the lane is drawn as it is here, see `carry`.)
        frame.key(&tile_key(pressed));
        let held = tile_held(pressed);
        // (Its name written in where it shows: drawn so, not lit, its buttons and the preview's shortcut put away.)
        let written = scene.naming.filter(|written| written.of.names(pressed));
        let lit = (scene.hover == Some(pressed) || on_button) && held != Held::Away && written.is_none();
        let chosen = scene.thumbs.chosen(pressed);
        let words = if lit || chosen { theme.text } else { theme.text2 };
        let copied = scene.thumbs.copied(pressed);
        let arriving = arriving(scene.thumbs.arrived(pressed));
        // Carried off it: the room it left, outlined (its picture's, or as a row, the row's), nothing of it there.
        if held == Held::Away {
            let left_room = match shows {
                Shows::View(view @ (ShelfView::Cards | ShelfView::Large)) => {
                    let plate = if view == ShelfView::Large { large_plate(place.w, tall) } else { place.w * PLATE };
                    (x, y, place.w, plate, face_round(theme, place.w.min(plate)))
                }
                Shows::Row => (x + (TILE_W - TILE_PICTURE) / 2.0, y, TILE_PICTURE, TILE_PICTURE, face_round(theme, TILE_PICTURE)),
                Shows::View(ShelfView::List) => (x - 4.0, y + 1.0, place.w + 8.0, place.h - 2.0, plate_round(theme, face_round(theme, LIST_PICTURE), 4.0)),
            };
            held_room(frame, theme, Held::Away, (left_room.0, left_room.1, left_room.2, left_room.3), left_room.4);
            hits.extend(shown_in((x, y, place.w, place.h, pressed), room));
            continue;
        }
        // Its buttons on its picture (in `face`), and the preview's shortcut at its foot, over what is drawn of it (the
        // count of what it holds together in its stead, where it has one).
        let on_face = |face: (f32, f32, f32, f32), hits: &mut Vec<HitBox>| {
            if let (Grouped::Holds { count, unfolded }, Some(unfold)) = (tile.group, unfold) {
                if let Some(at) = count_on_face(frame, theme, count, unfolded, scene.hover == Some(unfold), face) {
                    hits.extend(shown_in((at.0, at.1, at.2, at.3, unfold), room));
                }
            } else if let Some((_, said, says)) = scene.hint.filter(|hint| hint.0 == pressed && copied <= 0.0 && written.is_none()) {
                hint_mark(frame, theme, says, said, (face.0 + face.2, face.1 + face.3, face.2));
            }
            for (at, (button, icon)) in buttons.iter().flatten().enumerate() {
                let pin = *icon == Icon::Pin;
                if !(lit || pin && tile.pinned) {
                    continue;
                }
                let at = corner_button(tile, face, at);
                if lit {
                    paint_button(frame, theme, at, *icon, (pin && tile.pinned).then_some(ink.trace), scene.hover == Some(*button));
                }
                hits.extend(shown_in((at.0, at.1, at.2, at.3, *button), room));
            }
        };
        let shown = match shows {
            Shows::View(view @ (ShelfView::Cards | ShelfView::Large)) => {
                let plate = if view == ShelfView::Large { large_plate(place.w, tall) } else { place.w * PLATE };
                let card = (x - CARD_PAD, y - CARD_PAD, place.w + 2.0 * CARD_PAD, place.h + 2.0 * CARD_PAD);
                tile_plate(frame, theme, card, plate_round(theme, face_round(theme, place.w.min(plate)), CARD_PAD), lit, chosen);
                let (fx, fy, fw, fh) = tile_face(pressed, (x, y, place.w, plate));
                face_drawn(pressed, Rect { x: fx, y: fy, w: fw, h: fh });
                paint_face(frame, theme, ink, tile, fx, fy, fw, fh, arriving.0);
                arrival_glow(frame, theme, ink, arriving.1, (fx, fy, fw, fh));
                // (Its name in the main ink, as the list's is; what it is and when under it, as the list's is.)
                let shown = fitted(frame, &tile.label, theme.small, place.w);
                match written {
                    Some(written) => {
                        // (Its field as wide as its picture, nothing of it out past the card.)
                        let field = naming::field_round_words(frame, theme.small, x + naming::FIELD_OUT, y + plate + 5.0, place.w - 2.0 * naming::FIELD_OUT);
                        naming::paint_written(frame, scene.theme, written, theme.small, field, naming::FIELD_OUT, false, true, room, hits);
                    }
                    None => frame.text(&shown, theme.small, theme.text, x, y + plate + 5.0, place.w, Align::Start),
                }
                match written.and_then(|written| written.said.as_deref()) {
                    Some(said) => naming::paint_said(frame, theme, said, x, y + plate + 5.0 + LINE, place.w),
                    None => paint_about(frame, theme, tile, x, y + plate + 5.0 + LINE, place.w),
                }
                copied_mark(frame, theme, scene.lang, ink.trace, copied, Mark::Centre(x + place.w / 2.0, y + plate / 2.0, place.w - 8.0));
                on_face((fx, fy, fw, fh), hits);
                shown
            }
            Shows::Row => {
                tile_plate(frame, theme, (x - 2.0, y - 2.0, place.w + 4.0, place.h + 4.0), 8.0, lit, chosen);
                let (fx, fy, fw, fh) = tile_face(pressed, (x + (TILE_W - TILE_PICTURE) / 2.0, y, TILE_PICTURE, TILE_PICTURE));
                face_drawn(pressed, Rect { x: fx, y: fy, w: fw, h: fh });
                paint_face(frame, theme, ink, tile, fx, fy, fw, fh, arriving.0);
                arrival_glow(frame, theme, ink, arriving.1, (fx, fy, fw, fh));
                let shown = fitted(frame, &tile.label, theme.small, TILE_W);
                match written {
                    Some(written) => {
                        // (Its field as wide as the thing, its foot the thing's: nothing of it out past it, in a row as
                        // tall as the things are.)
                        let (fx, fy, fw, fh) = naming::field_round_words(frame, theme.small, x + naming::FIELD_OUT, y + TILE_PICTURE + 4.0, TILE_W - 2.0 * naming::FIELD_OUT);
                        naming::paint_written(frame, scene.theme, written, theme.small, (fx, fy.min(y + place.h - fh), fw, fh), naming::FIELD_OUT, true, true, room, hits);
                    }
                    None => centred(frame, &shown, theme.small, words, x, y + TILE_PICTURE + 4.0, TILE_W),
                }
                copied_mark(frame, theme, scene.lang, ink.trace, copied, Mark::Centre(x + TILE_W / 2.0, y + TILE_PICTURE / 2.0, TILE_W));
                on_face((fx, fy, fw, fh), hits);
                // (No line under its name for why what was written was refused: said on its picture.)
                if let Some(said) = written.and_then(|written| written.said.as_deref()) {
                    naming::paint_said_on(frame, theme, said, (fx, fy, fw, fh));
                }
                shown
            }
            Shows::View(ShelfView::List) => {
                // (Part of what holds it, shown under it: in from it.)
                let indent = if within { PART_INDENT } else { 0.0 };
                tile_plate(frame, theme, (x - 4.0 + indent, y + 1.0, place.w + 8.0 - indent, place.h - 2.0), plate_round(theme, face_round(theme, LIST_PICTURE), 4.0), lit, chosen);
                let x = x + indent;
                let width = width - indent;
                let (fx, fy, fw, fh) = tile_face(pressed, (x, y + (LIST_ROW - LIST_PICTURE) / 2.0, LIST_PICTURE, LIST_PICTURE));
                face_drawn(pressed, Rect { x: fx, y: fy, w: fw, h: fh });
                paint_face(frame, theme, ink, tile, fx, fy, fw, fh, arriving.0);
                arrival_glow(frame, theme, ink, arriving.1, (fx, fy, fw, fh));
                // At its end: its buttons (a pinned one's pin, with the pointer not over it), and when it came, which
                // gives way to them.
                let mut right = x + width;
                // What holds things together unfolded by a chevron, always, at its very end (where it stays, the pointer
                // come on the line or not: its buttons come before it), a button as they are: how many it holds is said
                // under its name.
                if let (Grouped::Holds { unfolded, .. }, Some(unfold)) = (tile.group, unfold) {
                    let (bx, by, on) = (right - ROW_PIN, y + (LIST_ROW - ROW_PIN) / 2.0, scene.hover == Some(unfold));
                    if on {
                        frame.fill_rounded(theme.hover, bx, by, ROW_PIN, ROW_PIN, theme.control_radius.min(ROW_PIN / 2.0));
                    }
                    frame.icon(if unfolded { Icon::ChevronUp } else { Icon::ChevronDown }, Point { x: bx + ROW_PIN / 2.0, y: y + LIST_ROW / 2.0 }, 13.0, if on { theme.text } else { theme.text2 });
                    hits.extend(shown_in((bx, by, ROW_PIN, ROW_PIN, unfold), room));
                    right = bx;
                }
                for (button, icon) in buttons.iter().flatten() {
                    let pin = *icon == Icon::Pin;
                    if !(lit || pin && tile.pinned) {
                        continue;
                    }
                    let (bx, by, on) = (right - ROW_PIN, y + (LIST_ROW - ROW_PIN) / 2.0, scene.hover == Some(*button));
                    if on {
                        frame.fill_rounded(theme.hover, bx, by, ROW_PIN, ROW_PIN, theme.control_radius.min(ROW_PIN / 2.0));
                    }
                    let mark = if pin && tile.pinned { ink.trace } else if on { theme.text } else { theme.text2 };
                    frame.icon(*icon, Point { x: bx + ROW_PIN / 2.0, y: y + LIST_ROW / 2.0 }, 13.0, mark);
                    hits.extend(shown_in((bx, by, ROW_PIN, ROW_PIN, *button), room));
                    right -= ROW_PIN;
                }
                // Before them, the preview's shortcut, where the pointer has rested on it (its picture too small to hold
                // it): in the room when it came leaves while it is lit.
                if let Some((_, said, says)) = scene.hint.filter(|hint| hint.0 == pressed && copied <= 0.0 && written.is_none()) {
                    let wide = hint_wide(frame, theme, says);
                    let gap = if right < x + width { 4.0 } else { 0.0 };
                    hint_plate(frame, theme, says, said, (right - gap - wide, y + (LIST_ROW - HINT_TALL) / 2.0));
                    right -= gap + wide;
                }
                if let Some(when) = tile.when.as_ref().filter(|_| !lit && written.is_none()) {
                    let wide = frame.measure(when, theme.small);
                    frame.text(when, theme.small, theme.text3, right - wide, frame.line_in(theme.small, y, LIST_ROW), wide + 1.0, Align::Start);
                    right -= wide;
                }
                let words_room = right - x - LIST_PICTURE - 10.0 - if right < x + width { 8.0 } else { 0.0 };
                let shown = fitted(frame, &tile.label, theme.body, words_room);
                match written {
                    Some(written) => {
                        let field = naming::field_round_words(frame, theme.body, x + LIST_PICTURE + 10.0, y + 4.0, words_room);
                        naming::paint_written(frame, scene.theme, written, theme.body, field, naming::FIELD_OUT, false, true, room, hits);
                    }
                    None => frame.text(&shown, theme.body, theme.text, x + LIST_PICTURE + 10.0, y + 4.0, words_room, Align::Start),
                }
                match written.and_then(|written| written.said.as_deref()) {
                    Some(said) => naming::paint_said(frame, theme, said, x + LIST_PICTURE + 10.0, y + 4.0 + LINE, words_room),
                    None => paint_about(frame, theme, tile, x + LIST_PICTURE + 10.0, y + 4.0 + LINE, words_room),
                }
                copied_mark(frame, theme, scene.lang, ink.trace, copied, Mark::Right(if lit { right } else { x + width }, y + LIST_ROW / 2.0));
                shown
            }
        };
        hits.extend(shown_in((x, y, place.w, place.h, pressed), room));
        name_shown(hits, pressed, &tile.label, &shown);
    }
    frame.key("");
    frame.unclip();
    // What the wheel scrolls (after its things: a press finds a thing before the list it is on).
    if most > 0.0 {
        hits.push((left, top, width, tall, Hit::List(list, most.to_bits())));
    }
    scroll_bar(frame, theme, list, (left, top, width, tall), scroll, most, hits);
}

/// Recent files' page (see `Block::Recent`) from (`left`, `top`), `width` across, in room `tall` high: its choices in a
/// row, and under them the files chosen, under the day each came where they are lines (those come together one thing, their
/// count on its picture). With none, what comes here (`nowhere`: that no folder is chosen to list).
#[allow(clippy::too_many_arguments)]
fn paint_recent(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, (left, top, width): (f32, f32, f32), rows: &[Lately], page: &LanePage, tall: f32, nowhere: bool, hits: &mut Vec<HitBox>) {
    use crate::station::recent::Filter;
    let lang = scene.lang;
    let (room, tall) = under_choices(frame, scene, (left, top, width), tall, page, hits);
    if rows.is_empty() && page.groups.pinned == 0 {
        let said = match page.tab {
            Tab::Recent(Filter::Pinned) => none_pinned(lang),
            Tab::Recent(Filter::Tagged(_)) => none_tagged(lang),
            _ if nowhere => lang.pick("尚未选择要列出的文件夹", "No folders chosen"),
            Tab::Recent(Filter::All) => lang.pick("下载、截图和新保存的文件会出现在这里", "Files you download, capture or save appear here"),
            _ => lang.pick("这一类没有新文件", "No new files of this kind"),
        };
        paint_none(frame, scene.theme, room, tall, page.tab, Icon::File, said);
        return;
    }
    // Lines under their days (what is pinned, and what is of a tag, told apart from the rest, in one list: each with its
    // day said at its end).
    let line = page.view == ShelfView::List;
    let by_day = line && page.tab != page.tab.pinned() && page.tab.tag().is_none();
    let days: Vec<&'static str> = if by_day { rows.iter().skip(page.groups.laid_first()).map(|row| row.day).collect() } else { Vec::new() };
    let tiles: Vec<Tile> = rows.iter().map(|row| row.tile(line, !by_day)).collect();
    paint_tiles(frame, scene, ink, room, &tiles, page, &days, Shows::View(page.view), tall, List::Recent, &|_, at| Hit::Recent(rows[at].entry), hits);
}

/// A page's choices (see `LanePage`) at `top` from `left`, `width` across: in a row, the one shown marked as the
/// station's page over them is, sliding to it, a tag by its mark, the one shown of them with a button that opens its
/// menu. More than fit, they are turned across by the wheel, fading out at the ends past which there are more.
fn paint_choices(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), page: &LanePage, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (choices, chosen) = (&page.choices, page.tab);
    // (A tag's name written in where it shows: in its choice's stead, as wide as what is written, its button put away.)
    let written = |choice: &Choice| scene.naming.filter(|written| choice.tab.tag().is_some_and(|tag| written.of == naming::Named::Tag(tag)));
    // Each laid out, the room round their names narrowed where they do not fit, down to `CHIP_PAD_LEAST`.
    let names: Vec<_> = choices.iter().map(|choice| fitted(frame, &choice.name, theme.small, CHIP_NAME)).collect();
    let inner = |at: usize| {
        let choice = &choices[at];
        let mark = if choice.tag { CHOICE_MARK + CHOICE_MARK_GAP } else { 0.0 };
        match written(choice) {
            Some(written) => (mark, frame.measure(&String::from_utf16_lossy(&written.text), theme.small).clamp(CHIP_WRITTEN_LEAST, CHIP_NAME), 0.0),
            None => (mark, frame.measure(&names[at], theme.small), if choice.tag && choice.tab == chosen { CHIP_MORE } else { 0.0 }),
        }
    };
    let all: Vec<(f32, f32, f32)> = (0..choices.len()).map(inner).collect();
    // (A tag's button as far in from its end as it is from its top and foot.)
    let wide = |at: usize, pad: f32| {
        let (mark, name, more) = all[at];
        pad + mark + name + if more > 0.0 { CHOICE_MARK_GAP + more + (CHIP_H - CHIP_MORE) / 2.0 } else { pad }
    };
    let whole = |pad: f32| (0..choices.len()).map(|at| wide(at, pad)).sum::<f32>() + CHIP_APART * choices.len().saturating_sub(1) as f32;
    let pads = choices.iter().enumerate().map(|(at, _)| if all[at].2 > 0.0 { 1.0 } else { 2.0 }).sum::<f32>();
    let fits = CHIP_PAD.min((width - whole(0.0)) / pads);
    let pad = if fits >= CHIP_PAD_LEAST { fits } else { CHIP_PAD };
    let most = (whole(pad) - width).max(0.0);
    let most = if most < 0.5 { 0.0 } else { most };
    let scroll = scene.scrolls.at(List::Choices).clamp(0.0, most);
    let mut at = 0.0;
    let laid: Vec<(f32, f32)> = (0..choices.len())
        .map(|one| {
            let here = (at, wide(one, pad));
            at += here.1 + CHIP_APART;
            here
        })
        .collect();
    let room = (left, top, width, CHIP_H);
    if most > 0.0 {
        frame.clip_fading(left - 2.0, top - 3.0, width + 4.0, CHIP_H + 6.0, (scroll.min(CHIP_FADE), (most - scroll).min(CHIP_FADE)));
    }
    // The one chosen marked as the station's page over them is, sliding to it (glass's on a pill of its glass, Windows
    // 11's a bar of its accent under it, chart paper's underlined in ink: filled, they were a second way of choosing
    // under the first).
    {
        let boxes: Vec<(f32, f32)> = laid.iter().map(|(at, wide)| (left + at - scroll, *wide)).collect();
        let place = |tab: Tab| choices.iter().position(|one| one.tab == tab);
        let slid = slid_at(scene.thumbs.slid(CHOICE_FILTER, Hit::Tab(chosen)), |from| match from {
            Hit::Tab(from) => place(from),
            _ => None,
        });
        let marked = place(chosen).unwrap_or(0);
        if theme.skin == Skin::Glass {
            let hovered = choices.iter().position(|one| scene.hover == Some(Hit::Tab(one.tab)));
            glass_choice(frame, theme, (top, CHIP_H), &boxes, marked, slid, hovered);
        } else {
            let under = if theme.skin == Skin::Paper { top + CHIP_H - 2.0 } else { top + CHIP_H - 3.0 };
            choice_mark(frame, theme, &boxes, marked, slid, under, 14.0, 4.0);
        }
    }
    for (one, choice) in choices.iter().enumerate() {
        let ((at, wide), (mark, name_w, more)) = (laid[one], all[one]);
        hits.push((left, top, 0.0, 0.0, Hit::Choice(choice.tab, at.to_bits(), wide.to_bits())));
        let x = left + at - scroll;
        if x + wide < left || x > left + width {
            continue;
        }
        let is_chosen = choice.tab == chosen;
        let hit = Hit::Tab(choice.tab);
        let button = choice.tab.tag().filter(|_| more > 0.0).map(Hit::TagMore);
        let on_button = button.is_some() && scene.hover == button;
        let hovered = scene.hover == Some(hit) || on_button;
        if hovered && !is_chosen && theme.skin != Skin::Glass {
            frame.fill_rounded(theme.hover, x, top, wide, CHIP_H, theme.control_radius.min(CHIP_H / 2.0));
        }
        let words = if is_chosen || hovered { theme.text } else { theme.text2 };
        if choice.tag {
            frame.icon(Icon::Tag, Point { x: x + pad + CHOICE_MARK / 2.0, y: top + CHIP_H / 2.0 }, CHOICE_MARK, words.alpha(0.8));
        }
        match written(choice) {
            Some(written) => {
                let out = naming::FIELD_OUT.min(pad);
                let field = (x + pad + mark - out, top + 1.0, name_w + 2.0 * out, CHIP_H - 2.0);
                naming::paint_written(frame, scene.theme, written, theme.small, field, out, false, false, room, hits);
            }
            None => frame.text(&names[one], theme.small, words, x + pad + mark, frame.line_in(theme.small, top, CHIP_H), name_w + 1.0, Align::Start),
        }
        // (The button of its menu, a press on it apart from its own.)
        if let Some(button) = button {
            let side = (x + wide - (CHIP_H - CHIP_MORE) / 2.0 - CHIP_MORE, top + (CHIP_H - CHIP_MORE) / 2.0);
            if on_button {
                frame.fill_rounded(theme.hover, side.0, side.1, CHIP_MORE, CHIP_MORE, theme.control_radius.min(CHIP_MORE / 2.0));
            }
            frame.icon(Icon::Ellipsis, Point { x: side.0 + CHIP_MORE / 2.0, y: top + CHIP_H / 2.0 }, 13.0, if on_button { theme.text } else { theme.text2 });
            hits.extend(shown_in((side.0, side.1, CHIP_MORE, CHIP_MORE, button), room));
        }
        hits.extend(shown_in((x, top, wide, CHIP_H, hit), room));
    }
    if most > 0.0 {
        frame.unclip();
        // (After them: a press finds one before the row it is in.)
        hits.push((left, top, width, CHIP_H, Hit::List(List::Choices, most.to_bits())));
    }
}

/// Where a thing just copied is marked: in the middle of its picture at (x, y), in that much room across; at the end
/// of its row, its right edge at x, its middle at y.
#[derive(Clone, Copy)]
enum Mark {
    Centre(f32, f32, f32),
    Right(f32, f32),
}

/// How long the pointer rests on a thing that may be looked at larger before the preview's shortcut is said on it, and
/// how long that takes to come in.
const HINT_AFTER: std::time::Duration = std::time::Duration::from_millis(250);
const HINT_IN: std::time::Duration = std::time::Duration::from_millis(120);

/// The preview's shortcut said on a thing that may be looked at larger (see `ui::look`), once the pointer has rested on
/// it a moment: what it rests on, and since when.
#[derive(Clone, Copy, Default)]
pub struct Hint {
    on: Option<(Hit, std::time::Instant)>,
}

impl Hint {
    /// Followed to `now`, the pointer on `over` (none where nothing it is on may be looked at, or the shortcut is not
    /// to be said there): what it is said on, and how shown (0–1).
    pub fn step(&mut self, over: Option<Hit>, now: std::time::Instant) -> Option<(Hit, f32)> {
        let over = over.filter(|hit| hit.looks());
        if self.on.map(|(hit, _)| hit) != over {
            self.on = over.map(|hit| (hit, now));
        }
        let (hit, since) = self.on?;
        let shown = now.saturating_duration_since(since).saturating_sub(HINT_AFTER).as_secs_f32() / HINT_IN.as_secs_f32();
        (shown > 0.0).then_some((hit, shown.min(1.0)))
    }

    /// When it is to be drawn again, as it comes in (none once it is in, or with nothing to say).
    pub fn due(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        let (_, since) = self.on?;
        (now < since + HINT_AFTER + HINT_IN).then(|| (since + HINT_AFTER).max(now))
    }
}

/// Where on a thing's picture (x, y, width, height) its button's plate is (see `paint_button`), the `at`th from its top
/// right corner: beside its device's mark where it has one, the first its pin's.
fn corner_button(tile: &Tile, (x, y, w, h): (f32, f32, f32, f32), at: usize) -> (f32, f32, f32, f32) {
    let (side, inset) = match w.min(h) {
        small if small < 64.0 => (18.0, 3.0),
        small if small < 84.0 => (20.0, 5.0),
        _ => (22.0, HINT_INSET),
    };
    (x + w - inset - side - if tile.badge.is_some() { 12.0 } else { 0.0 } - at as f32 * (side + 4.0), y + inset, side, side)
}

/// A button on a thing's picture, `icon` on a plate of the skin's menus' sheet as round as its buttons are (glass's a
/// circle), with no edge drawn round it (as the lane's own buttons have none): in `ink` where it is on (its pin,
/// pinned), lit with the pointer `on` it (where it is pressed).
fn paint_button(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): (f32, f32, f32, f32), icon: Icon, ink: Option<Color>, on: bool) {
    let colours = super::menu::Colours::new(super::menu::Look::of(theme.skin, theme.dark), false);
    let radius = theme.control_radius.min(h / 2.0);
    frame.fill_rounded(colours.sheet, x, y, w, h, radius);
    if on {
        frame.fill_rounded(colours.text.alpha(0.08), x, y, w, h, radius);
    }
    let mark = ink.unwrap_or(if on { colours.text } else { colours.text.alpha(0.75) });
    frame.icon(icon, Point { x: x + w / 2.0, y: y + h / 2.0 }, (h * 0.6).min(13.0), mark);
}

/// How round the plate the preview's shortcut is said on (`tall`) is: as the skin's menus are, no rounder than 8.
fn mark_round(theme: &Theme, colours: &super::menu::Colours, tall: f32) -> f32 {
    colours.radius.min(8.0).min(tall / 2.0).min(theme.control_radius.max(4.0))
}

/// Whether a thing's picture, `small` its lesser side, has a mark in its top right corner: its pin, or its device's.
fn corner_marked(tile: &Tile, small: f32) -> bool {
    small >= 40.0 && (tile.pinned || tile.badge.is_some())
}

const HINT_TALL: f32 = 20.0;
const HINT_INSET: f32 = 6.0;
const HINT_PAD: f32 = 7.0;

/// The preview's shortcut said on a thing (`says`), as shown as `shown`: a small plate in the skin's sheet, as its
/// menus' are, at the bottom right corner of its picture (there, `room` wide: its buttons are at its top); settling into
/// place as it comes in.
fn hint_mark(frame: &dyn Canvas, theme: &Theme, says: &str, shown: f32, (right, bottom, room): (f32, f32, f32)) {
    let wide = hint_wide(frame, theme, says);
    // (Where the picture is narrower than what is said, under its middle.)
    let left = if wide + 2.0 * HINT_INSET <= room { right - HINT_INSET - wide } else { right - room / 2.0 - wide / 2.0 };
    hint_plate(frame, theme, says, shown, (left, bottom - HINT_INSET - HINT_TALL));
}

/// The words the preview's shortcut is said in.
fn hint_font(theme: &Theme) -> Font {
    Font { size: theme.small.size.min(11.5), weight: 600.0, ..theme.small }
}

/// How wide the plate the preview's shortcut (`says`) is said on is.
fn hint_wide(frame: &dyn Canvas, theme: &Theme, says: &str) -> f32 {
    2.0 * HINT_PAD + frame.measure(says, hint_font(theme))
}

/// The plate the preview's shortcut (`says`) is said on, as shown as `shown`, its corner at (`left`, `top`) once in:
/// settling into place as it comes in.
fn hint_plate(frame: &dyn Canvas, theme: &Theme, says: &str, shown: f32, (left, top): (f32, f32)) {
    let colours = super::menu::Colours::new(super::menu::Look::of(theme.skin, theme.dark), false);
    let font = hint_font(theme);
    let wide = hint_wide(frame, theme, says);
    let top = top + (1.0 - shown) * 2.0;
    let radius = mark_round(theme, &colours, HINT_TALL);
    let faded = |color: Color| color.alpha(shown);
    frame.fill_rounded(faded(colours.sheet), left, top, wide, HINT_TALL, radius);
    frame.text(says, font, faded(colours.text), left + HINT_PAD, frame.line_in(font, top, HINT_TALL), wide, Align::Start);
}

/// The mark on a thing just copied (see `copied`), as clear as `clear` (none at 0): a pill of the lane's `ink`, a tick
/// and "Copied" on it in white (the tick alone where the word does not fit).
fn copied_mark(frame: &dyn Canvas, theme: &Theme, lang: Lang, ink: Color, clear: f32, at: Mark) {
    if clear <= 0.0 {
        return;
    }
    const TALL: f32 = 22.0;
    const TICK: f32 = 13.0;
    const PAD: f32 = 9.0;
    let white = Color::hex(0xFFFFFF, clear);
    let word = lang.pick("已复制", "Copied");
    let whole = PAD + TICK + 4.0 + frame.measure(word, theme.small) + PAD;
    let (fits, middle_y) = match at {
        Mark::Centre(_, y, room) => (whole <= room, y),
        Mark::Right(_, y) => (true, y),
    };
    let wide = if fits { whole } else { TALL };
    let left = match at {
        Mark::Centre(x, ..) => x - wide / 2.0,
        Mark::Right(right, _) => right - wide,
    };
    let top = middle_y - TALL / 2.0;
    frame.fill_rounded(ink.alpha(clear), left, top, wide, TALL, TALL / 2.0);
    let tick_x = if fits { left + PAD + TICK / 2.0 } else { left + wide / 2.0 };
    frame.icon(Icon::Check, Point { x: tick_x, y: middle_y }, TICK, white);
    if fits {
        frame.text(word, theme.small, white, left + PAD + TICK + 4.0, frame.line_top(theme.small, middle_y), whole, Align::Start);
    }
}

/// What was just put on the clipboard from where it shows (see `station::run::Shown::copied`): when, and what it is
/// pressed as (a thing on the station or copied lately as either, files come lately by their entry).
pub fn copied() -> Option<(std::time::Instant, Vec<Hit>)> {
    use crate::station::run::Copied;
    let (copied, at) = crate::station::run::shown().copied.clone()?;
    Some((at, copied.into_iter().flat_map(|copied| match copied {
        Copied::Item(id) => vec![Hit::Shelf(id), Hit::Copied(id)],
        Copied::Part(id, at) => vec![Hit::Part(id, at)],
        Copied::Recent(entry) => vec![Hit::Recent(entry)],
    }).collect()))
}

/// What last came from devices nearby (see `station::run::Shown::arrived`): when, and what it is pressed as.
pub fn arrived() -> Option<(std::time::Instant, Vec<Hit>)> {
    let (ids, at) = crate::station::run::shown().arrived.clone()?;
    Some((at, ids.into_iter().map(Hit::Shelf).collect()))
}

/// A page's choices: their height, the room round each name (and the least it is narrowed to, for them all to fit), the
/// most a name takes, how far apart they are, and how far in the ends of their row fade. A tag's mark before its name, and
/// the button of its menu after it. A day's heading over its files.
const CHIP_H: f32 = 22.0;
const CHIP_PAD: f32 = 9.0;
const CHIP_PAD_LEAST: f32 = 4.0;
const CHIP_NAME: f32 = 110.0;
/// The least room a tag's name written in where it shows takes in its choice (DIPs), written empty.
const CHIP_WRITTEN_LEAST: f32 = 40.0;
const CHIP_APART: f32 = 4.0;
const CHIP_FADE: f32 = 18.0;
const CHOICE_MARK: f32 = 12.0;
const CHOICE_MARK_GAP: f32 = 4.0;
const CHIP_MORE: f32 = 18.0;
const DAY_ROW: f32 = 22.0;

/// `hit` as much of it as shows in a list's room (`x`, `y`, `w`, `h`, what it is drawn clipped to): none where none of
/// it does. (A thing half scrolled out is pressed only where it shows: else under the list's edge, on what lies there.)
fn shown_in(hit: HitBox, (x, y, w, h): (f32, f32, f32, f32)) -> Option<HitBox> {
    let (left, top) = (hit.0.max(x), hit.1.max(y));
    let (right, bottom) = ((hit.0 + hit.2).min(x + w), (hit.1 + hit.3).min(y + h));
    (right > left && bottom > top).then_some((left, top, right - left, bottom - top, hit.4))
}

/// How far out beside a list its bar reaches (DIPs from the list's edge), pressed and turned there: past its thumb
/// (drawn 6 to 8 out), short of its lane's edge (16 out at the least) and so of the panel's and a widget's.
const BAR_REACH: f32 = 10.0;

/// The thumb on the bar beside a list `tall` high, scrolled `scroll` of `most` past its room: how far down the bar it
/// is, and how long (as long a share of the bar as the room is of all the list, 12 at the least).
fn thumb_on(tall: f32, scroll: f32, most: f32) -> (f32, f32) {
    let long = (tall * tall / (tall + most)).max(12.0);
    ((tall - long) * scroll / most, long)
}

/// The bar beside a list scrolled past its room (`list`, its room from (`left`, `top`), `width` × `tall`, scrolled
/// `scroll` of `most`): where the wheel scrolls it as over the list and its thumb is dragged along it, and the thumb
/// drawn, a thin one where in all of it the room is. None where all of it shows.
#[allow(clippy::too_many_arguments)]
fn scroll_bar(frame: &dyn Canvas, theme: &Theme, list: List, (left, top, width, tall): (f32, f32, f32, f32), scroll: f32, most: f32, hits: &mut Vec<HitBox>) {
    if most > 0.0 {
        hits.push((left + width, top, BAR_REACH, tall, Hit::Bar(list, most.to_bits(), tall.to_bits())));
        let (down, long) = thumb_on(tall, scroll, most);
        frame.fill_rounded(theme.text3.alpha(0.6), left + width + 6.0, top + down, 2.0, long, 1.0);
    }
}

/// Where something dragged may be dropped on a station whose things are `width` × `tall` from (`left`, `top`): its
/// lane from its head down.
fn drop_area(left: f32, top: f32, width: f32, tall: f32) -> HitBox {
    let head = top - SHELF_GAP - HEAD - HEAD_GAP;
    (left - 4.0, head, width + 8.0, top + tall + 4.0 - head, Hit::Station)
}

/// `text` in the middle of `width` from `x`.
#[allow(clippy::too_many_arguments)]
fn centred(frame: &dyn Canvas, text: &str, font: Font, color: Color, x: f32, y: f32, width: f32) {
    let wide = frame.measure(text, font);
    frame.text(text, font, color, x + (width - wide).max(0.0) / 2.0, y, width, Align::Start);
}

pub(crate) use super::canvas::{fitted, fitted_middle};

/// What was copied lately (see `Block::Copies`) from (`left`, `top`), `width` across, in room `tall` high: its choices in
/// a row, and under them those of it chosen (what each is, its first words, and what and when under them), pressed to be
/// copied again, what is pinned of all of it first.
#[allow(clippy::too_many_arguments)]
fn paint_copies(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, (left, top, width): (f32, f32, f32), tiles: &[Tile], page: &LanePage, tall: f32, hits: &mut Vec<HitBox>) {
    use crate::station::shelf::Filter;
    let lang = scene.lang;
    let (room, tall) = under_choices(frame, scene, (left, top, width), tall, page, hits);
    if tiles.is_empty() && page.groups.pinned == 0 {
        let said = match page.tab {
            Tab::Copies(Filter::All) => lang.pick("复制的文字、图片和文件会出现在这里", "Text, pictures and files you copy appear here"),
            Tab::Copies(Filter::Pinned) => none_pinned(lang),
            Tab::Copies(Filter::Tagged(_)) => none_tagged(lang),
            _ => lang.pick("这一类没有复制的内容", "Nothing of this kind copied"),
        };
        paint_none(frame, scene.theme, room, tall, page.tab, Icon::Clipboard, said);
        return;
    }
    paint_tiles(frame, scene, ink, room, tiles, page, &[], Shows::View(page.view), tall, List::Copies, &|tile, _| tile.pressed(Hit::Copied), hits);
}

/// The widths of the process table's four measures: a share, a size, a
/// rate and a share.
const PROCESS_COLUMNS: [f32; 4] = [40.0, 52.0, 62.0, 36.0];
/// The container table's: a share, a size and two rates.
const CONTAINER_COLUMNS: [f32; 4] = [40.0, 52.0, 62.0, 62.0];

/// x and width of a table's name and its four measures, `widths` wide.
fn table_columns(left: f32, width: f32, widths: [f32; 4]) -> [(f32, f32); 5] {
    let gap = 6.0;
    let measures: f32 = widths.iter().sum::<f32>() + gap * widths.len() as f32;
    let mut columns = [(left, width - measures); 5];
    let mut x = left + width - measures + gap;
    for (i, w) in widths.iter().enumerate() {
        columns[i + 1] = (x, *w);
        x += w + gap;
    }
    columns
}

#[allow(clippy::too_many_arguments)]
fn paint_plot(frame: &dyn Canvas, scene: &Scene, ink: Ink, plot: &Plot, left: f32, top: f32, width: f32, height: f32) {
    let theme = scene.theme;
    let span = scene.prefs.chart_seconds * 1000.0;
    let pen = scene.pen_ms;
    let right = left + width;
    let bottom = top + height;
    let max = plot.max;
    let x = |t: f64| right - ((pen - t) / span) as f32 * width;
    let y = |value: f64| bottom - ((value / max).clamp(0.0, 1.0) as f32) * (height - 2.0);

    // Time rules travel with the paper.
    let rule_ms = span / 6.0;
    let mut t = (pen / rule_ms).floor() * rule_ms;
    while x(t) > left {
        // (Put on whole pixels where it is drawn, as every fill is: rounded to a whole DIP first, it jumped a pixel at a
        // time more than it moved where a DIP is not whole pixels.)
        frame.fill(theme.rule, x(t), top, 1.0, height);
        t -= rule_ms;
    }
    frame.fill(theme.rule, left, bottom, width, 1.0);

    // One sample beyond each end, so the trace runs off both sides.
    let history = scene.history;
    let Some(first) = history.iter().position(|s| s.t as f64 >= pen - span) else { return };
    let visible = &history[first.saturating_sub(1)..];
    let last = visible.last().unwrap();
    frame.clip(left, top - 2.0, width, height + 2.0);
    for (order, read) in plot.series.iter().enumerate() {
        let mut points: Vec<Option<Point>> = visible.iter().map(|s| read(s).map(|value| Point { x: x(s.t as f64), y: y(value) })).collect();
        // The pen holds its position if the next sample is late.
        if (last.t as f64) < pen {
            points.push(read(last).map(|value| Point { x: right, y: y(value) }));
        }
        // A sample without the reading breaks the line: each stretch of
        // readings is drawn on its own, the last one to the pen.
        let stretches: Vec<&[Option<Point>]> = points.split(Option::is_none).collect();
        let last_stretch = stretches.len() - 1;
        for (i, stretch) in stretches.into_iter().enumerate().filter(|(_, stretch)| !stretch.is_empty()) {
            let stretch: Vec<Point> = stretch.iter().flatten().copied().collect();
            let to_pen = i == last_stretch;
            if order == 0 {
                let mut area = stretch.clone();
                let end = stretch.last().unwrap().x;
                area.push(Point { x: if to_pen { end.max(right) } else { end }, y: bottom });
                area.push(Point { x: stretch[0].x, y: bottom });
                // The wash under the trace, fading where the skin's fades.
                let wash = if ink.wash == ink.wash_end { Fill::Solid(ink.wash) } else { Fill::Down { top, from: ink.wash, bottom, to: ink.wash_end } };
                frame.fill_shape(&area, wash);
            }
            let (color, stroke) = if order == 0 { (ink.trace, 1.5) } else { (ink.trace2, 1.0) };
            frame.stroke(&stretch, color, stroke);
            if let (0, Some(hot)) = (order, plot.hot) {
                frame.clip(left, top - 2.0, width, y(hot) - top + 2.0);
                frame.stroke(&stretch, theme.signal, stroke);
                frame.unclip();
            }
        }
    }
    frame.unclip();

    // The pen tip sits at the moment being drawn.
    let read = &plot.series[0];
    let next = visible.iter().position(|s| s.t as f64 >= pen);
    let (before, after) = match next {
        Some(0) | None => (last, last),
        Some(i) => (&visible[i - 1], &visible[i]),
    };
    let progress = if after.t == before.t { 0.0 } else { (pen - before.t as f64) / (after.t - before.t) as f64 };
    // No tip in a gap: the line is not there to have one.
    let (Some(from), Some(to)) = (read(before), read(after)) else { return };
    let value = from + (to - from) * progress;
    let color = if plot.hot.is_some_and(|hot| value > hot) { theme.signal } else { ink.trace };
    frame.fill_circle(color, Point { x: right, y: y(value) }, 2.5);
}

/// How large a slider's knob is (see `slider`): its radius in the Windows 11 look, a capsule's width in the frosted
/// glass's, and as much more of it as it grows under the pointer, its radius in the others.
const FLUENT_KNOB: f32 = 8.0;
const GLASS_KNOB: f32 = 24.0;
const GLASS_KNOB_HOVERED: f32 = 0.1;
const GLASS_RIM: f32 = 1.0;
const KNOB: f32 = 5.0;

/// How far a slider's knob reaches past its track's end, its filling all the way (half the knob, under the pointer as
/// large as it is there): the room to leave past it, before what is beside it, for the knob to stand as far from that
/// as a meter's end does.
pub(crate) fn knob_reach(theme: &Theme) -> f32 {
    match theme.skin {
        Skin::Fluent => FLUENT_KNOB,
        // (And half its rim, drawn about its edge.)
        Skin::Glass => GLASS_KNOB * (1.0 + GLASS_KNOB_HOVERED) / 2.0 + GLASS_RIM / 2.0,
        _ => KNOB,
    }
}

/// A track `track` wide from `from` along `middle`, filled `fraction` of the way in `colour`; with a knob where
/// the filling ends, where it is dragged along (`knob`: its dot's radius in the Windows 11 look, see `thumb`). In
/// that look the knob is Windows 11's own (see `thumb`); in the others, one shape with what is filled. What is filled,
/// its knob and the rest of the track are each beside the next, none over another (their colours are not solid: where
/// two lay over each other, it would show); Windows 11's knob is solid, over both.
#[allow(clippy::too_many_arguments)]
pub(crate) fn slider(frame: &dyn Canvas, theme: &Theme, colour: Color, from: f32, middle: f32, track: f32, fraction: f32, knob: Option<f32>) {
    let radius = theme.meter_radius;
    // The track's box put on whole pixels once, what is filled and what is not cut out of it (each put on pixels alone,
    // they met a pixel apart, and the knob's shape stood off the track's edges).
    let track_box = frame.on_pixels(from, middle - theme.meter_height / 2.0, track, theme.meter_height);
    let ((from, top, track, tall), (_, _, filled, _)) = (track_box, filled_part(frame, track_box, fraction, false));
    let (middle, half) = (top + tall / 2.0, tall / 2.0);
    if let (Some(dot), Skin::Fluent) = (knob, theme.skin) {
        frame.clip_part(from, top, track, tall, fraction, false);
        frame.fill_rounded(colour, from, top, track, tall, radius);
        frame.unclip();
        frame.clip(from + filled, top, track - filled, tall);
        frame.fill_rounded(theme.track, from, top, track, tall, radius);
        frame.unclip();
        let (face, edge) = if theme.dark { (Color::hex(0x454545, 1.0), Color::hex(0xffffff, 0.09)) } else { (Color::hex(0xffffff, 1.0), Color::hex(0x000000, 0.10)) };
        // (Smaller than Windows' own and the settings': the panel's track is thinner.)
        super::thumb::draw(frame, Point { x: from + filled, y: middle }, FLUENT_KNOB, dot, face, edge, colour);
        return;
    }
    // The frosted glass's: a capsule of glass across the end of what is filled, as the system's liquid glass draws its
    // sliders' (a solid dot of the ink, one with the filling, stood apart from the glass round it), a little larger
    // under the pointer and smaller held (see `thumb::Dots`).
    if let (Some(dot), Skin::Glass) = (knob, theme.skin) {
        frame.clip_part(from, top, track, tall, fraction, false);
        frame.fill_rounded(colour, from, top, track, tall, radius);
        frame.unclip();
        frame.clip(from + filled, top, track - filled, tall);
        frame.fill_rounded(theme.track, from, top, track, tall, radius);
        frame.unclip();
        // Its knob as liquid glass's: a white capsule at rest, a little larger under the pointer, and held, a clear
        // lens larger again, the bar through it and light along its rim (`dot` past 1 under the pointer, under 1 held).
        let hover = ((dot - 1.0) / 0.4).clamp(0.0, 1.0);
        let lens = ((1.0 - dot) / 0.15).clamp(0.0, 1.0);
        let grown = 1.0 + GLASS_KNOB_HOVERED * hover + 0.3 * lens;
        let (w, h) = (GLASS_KNOB * grown, 14.0 * grown);
        let (x, y) = (from + filled - w / 2.0, middle - h / 2.0);
        frame.shadow(Color::hex(0x000000, (if theme.dark { 0.4 } else { 0.2 }) * (1.0 - 0.6 * lens)), x, y, w, h, h / 2.0, 5.0, 1.5);
        if lens > 0.0 {
            // (Through the lens the bar is seen larger.)
            let big = tall * (1.0 + 0.6 * lens);
            let (inset, top) = (h / 2.0 - 0.5 * big, middle - big / 2.0);
            frame.clip(x + inset * 0.4, y, w - inset * 0.8, h);
            frame.fill(colour, x, top, from + filled - x, big);
            frame.fill(theme.track, from + filled, top, x + w - from - filled, big);
            frame.unclip();
        }
        frame.fill_rounded(Color::hex(0xFFFFFF, 1.0 - 0.88 * lens), x, y, w, h, h / 2.0);
        let rim = Fill::Down { top: y, from: Color::hex(0xFFFFFF, 0.25 + 0.6 * lens), bottom: y + h, to: Color::hex(0xFFFFFF, 0.1 + 0.25 * lens) };
        frame.stroke_rounded(rim, x, y, w, h, h / 2.0, GLASS_RIM);
        if lens > 0.0 {
            // (Its far side's light, inside it below.)
            let inner = Fill::Down { top: y, from: Color::hex(0xFFFFFF, 0.0), bottom: y + h, to: Color::hex(0xFFFFFF, 0.45 * lens) };
            frame.stroke_rounded(inner, x + 1.5, y + 1.5, w - 3.0, h - 3.0, h / 2.0 - 1.5, 1.0);
        }
        return;
    }
    if knob.is_none() {
        frame.fill_rounded(theme.track, from, top, track, tall, radius);
        if filled > 0.0 {
            frame.clip_part(from, top, track, tall, fraction, false);
            frame.fill_rounded(colour, from, top, track, tall, radius);
            frame.unclip();
        }
        return;
    }
    let knob = KNOB;
    // What is filled and its knob are one shape, drawn once: from the track's rounded end along it, round the
    // knob, and back.
    let centre = Point { x: from + filled, y: middle };
    // (Where the track's edges meet the knob.)
    let meets = (knob * knob - half * half).sqrt();
    let mut shape: Vec<Point> = Vec::new();
    if filled > meets + half {
        // Its end at the left, rounded: from its lower corner up round to its upper one.
        shape.extend((0..=8).map(|turn| {
            let angle = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * turn as f32 / 8.0;
            Point { x: from + half + half * angle.cos(), y: middle + half * angle.sin() }
        }));
        // Round the knob, from where the upper edge meets it, over, to where the lower one does.
        let start = (-half).atan2(-meets);
        let round = 2.0 * std::f32::consts::PI - 2.0 * (half / knob).asin();
        shape.extend((0..=32).map(|turn| {
            let angle = start + round * turn as f32 / 32.0;
            Point { x: centre.x + knob * angle.cos(), y: centre.y + knob * angle.sin() }
        }));
        frame.fill_shape(&shape, Fill::Solid(colour));
    } else {
        // (The knob alone, as the shape above draws it: about the same centre, not put on a pixel as a circle is,
        // which stood it half a pixel off as the level crossed into the shape.)
        let round: Vec<Point> = (0..40).map(|turn| {
            let angle = std::f32::consts::TAU * turn as f32 / 40.0;
            Point { x: centre.x + knob * angle.cos(), y: centre.y + knob * angle.sin() }
        }).collect();
        frame.fill_shape(&round, Fill::Solid(colour));
    }
    if track - filled > knob {
        frame.clip(from + filled + knob, top, track - filled - knob, tall);
        frame.fill_rounded(theme.track, from, top, track, tall, radius);
        frame.unclip();
    }
}

/// The part of `whole` that `fraction` of it fills (see `canvas::filled_part`), on `frame`'s pixels.
pub(crate) fn filled_part(frame: &dyn Canvas, whole: (f32, f32, f32, f32), fraction: f32, up: bool) -> (f32, f32, f32, f32) {
    super::canvas::filled_part(whole, fraction, up, |x, y, w, h| frame.on_pixels(x, y, w, h))
}

/// Something pressed, as the bar's are: its glyph in a square from (`left`,
/// `top`), on a plate while the pointer is over it or it is `lit`.
#[allow(clippy::too_many_arguments)]
fn pressed(frame: &dyn Canvas, scene: &Scene, hits: &mut Vec<HitBox>, hit: Hit, icon: Icon, left: f32, top: f32, lit: bool) {
    let theme = scene.theme;
    let hovered = scene.hover == Some(hit);
    if hovered || lit {
        frame.fill_rounded(theme.hover, left, top, MEDIA_ROW, MEDIA_ROW, theme.control_radius.min(MEDIA_ROW / 2.0));
    }
    frame.icon(icon, Point { x: left + MEDIA_ROW / 2.0, y: top + MEDIA_ROW / 2.0 }, 15.0, if hovered || lit { theme.text } else { theme.text2 });
    hits.push((left, top, MEDIA_ROW, MEDIA_ROW, hit));
}

fn paint_bar(frame: &dyn Canvas, scene: &Scene, layout: &Layout, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let bar = layout.bar();
    frame.key("bar");
    // Windows 11 sets the bar off as a slightly darker footer strip.
    if theme.skin == Skin::Fluent {
        frame.fill(theme.footer, bar.x, bar.y, bar.w, bar.h);
        frame.fill(theme.rule, bar.x, bar.y, bar.w, 1.0);
    }
    // Settings at the end, and the pin before it: glyphs of the system's
    // icon font, each centred in its button. A pinned pin stays lit.
    let top = bar.y + (bar.h - BUTTON) / 2.0;
    let settings = bar.x + bar.w - theme.bar_pad.1 - BUTTON;
    let pin = settings - BUTTON_GAP - BUTTON;
    let overlay = pin - BUTTON_GAP - BUTTON;
    let game = overlay - BUTTON_GAP - BUTTON;
    let uptime = scene.lang.duration(scene.latest().system.uptime_s);
    let label = if scene.lang == Lang::Zh { format!("已开机 {uptime}") } else { format!("Up {uptime}") };
    let start = bar.x + theme.bar_pad.0;
    // (No buttons: a widget of the readings' lanes, whose own are outside it. Its PCs named in the middle as the panel's
    // are, its whole bar theirs.)
    if !scene.buttons {
        paint_bar_pcs(frame, scene, bar, &label, (start, bar.x + bar.w - theme.bar_pad.1), hits);
        frame.key("");
        return;
    }
    // Another PC shown: the game mode and the overlay are this PC's, their buttons not shown.
    let buttons: &[(f32, Hit)] = if scene.remote() { &[(pin, Hit::Pin), (settings, Hit::Settings)] } else { &[(game, Hit::Game), (overlay, Hit::Overlay), (pin, Hit::Pin), (settings, Hit::Settings)] };
    // (What the bar's middle holds keeps to the left of where this PC's buttons begin, all four of them, another PC shown
    // too: it stays where it was as the panel turns from one PC to another.)
    let end = game - 8.0;
    paint_bar_pcs(frame, scene, bar, &label, (start, end), hits);
    // The overlay's: a window with a trace in it, lit while it is on.
    // And the game button before it, lit while a game shows (found, or asked for by hand), as a widget's is.
    for &(left, hit) in buttons {
        if scene.pcs.is_some() {
            frame.key(match hit {
                Hit::Game => "bar/game",
                Hit::Overlay => "bar/overlay",
                Hit::Pin => "bar/pin",
                _ => "bar/settings",
            });
        }
        hits.push(panel_button(frame, scene, hit, left, top));
    }
    frame.key("");
}

/// What the bar `bar` holds between `start` and `end` across (see `paint_bar`): where PCs are paired, their dots and the
/// name of the one shown in the middle, the uptime (`label`) at the left where it fits whole beside them (a narrow panel
/// folds it away first; a PC's page has none to say); else the uptime alone.
/// (Each thing on it a part of its own: as the panel turns from one PC to another the dots slide, the names take turns
/// and the buttons only this PC has go, the rest staying as they are.)
fn paint_bar_pcs(frame: &dyn Canvas, scene: &Scene, bar: Rect, label: &str, (start, end): (f32, f32), hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    match scene.pcs {
        Some(pcs) => {
            let from = paint_pcs(frame, scene, pcs, bar, (start, end), hits);
            let label_w = frame.measure(label, theme.small);
            if !pcs.status.page() && start + label_w + PCS_GAP <= from {
                frame.key("bar/uptime");
                frame.text(label, theme.small, theme.text2, start, frame.line_in(theme.small, bar.y, bar.h), label_w + 1.0, Align::Start);
            }
        }
        None => frame.text(label, theme.small, theme.text2, start, frame.line_in(theme.small, bar.y, bar.h), end - start, Align::Start),
    }
}

/// The parts of the bar its PCs' dots and the name of the one shown are (see `paint_bar`): the bar's own all begin
/// with `bar`.
pub const PC_DOTS: &str = "bar/dots";
pub const PC_NAME: &str = "bar/name";

/// A PC's dot on the bar across, the shown one's length, the gap between them, and the room between them all and the
/// uptime (DIPs).
const PC_DOT: f32 = 6.0;
const PC_DOT_SHOWN: f32 = 16.0;
const PC_DOT_GAP: f32 = 6.0;
const PCS_GAP: f32 = 12.0;
/// The widest the name of the PC shown is written (DIPs): a longer one shortened.
const PC_NAME_MOST: f32 = 140.0;
/// The least a PC's page is tall (DIPs): what it says, and its buttons.
const PC_PAGE_LEAST: f32 = 150.0;
/// The chevron after the name of the PC shown, and the room before it (DIPs).
const CHEVRON: f32 = 12.0;
const CHEVRON_GAP: f32 = 4.0;
/// A button on a PC's page: how tall, and how much wider than its words (DIPs).
const PC_BUTTON: f32 = 30.0;
const PC_BUTTON_PAD: f32 = 32.0;

/// The PCs of `pcs` on the bar, in the middle of `bar` and within `room` (its left and right): a dot for each (the one
/// shown long, one not reached hollow), each pressed to show its PC; and the name of the one shown, with a chevron
/// (pressed, the list of them opens), and a red dot after it where its readings stopped coming. Where the dots begin.
fn paint_pcs(frame: &dyn Canvas, scene: &Scene, pcs: &Pcs, bar: Rect, (left, right): (f32, f32), hits: &mut Vec<HitBox>) -> f32 {
    let theme = scene.theme;
    let font = theme.small;
    let count = pcs.dots.len();
    let dots_w = count.saturating_sub(1) as f32 * (PC_DOT + PC_DOT_GAP) + PC_DOT_SHOWN;
    let lost = pcs.status == PcStatus::Lost;
    let after = CHEVRON_GAP + CHEVRON + if lost { CHEVRON_GAP + PC_DOT } else { 0.0 };
    // (Room for the longest name of them and the red dot, whichever PC is shown and however it is: the dots stay where
    // they are as the panel turns from one PC to another, the name written after them.)
    let after_most = CHEVRON_GAP + CHEVRON + CHEVRON_GAP + PC_DOT;
    let room = (right - left - dots_w - PC_DOT_GAP * 2.0 - after_most).max(0.0).min(PC_NAME_MOST);
    let name = fitted(frame, pcs.name(), font, room);
    let name_w = frame.measure(&name, font);
    let names_w = pcs.dots.iter().map(|dot| frame.measure(&fitted(frame, &dot.name, font, room), font)).fold(0.0, f32::max);
    let whole = dots_w + PC_DOT_GAP * 2.0 + names_w + after_most;
    // (In the middle of the bar; nearer its start where the buttons would be reached.)
    let from = (bar.x + (bar.w - whole) / 2.0).min(right - whole).max(left);
    let middle = bar.y + bar.h / 2.0;
    let mut x = from;
    frame.key(PC_DOTS);
    for (at, dot) in pcs.dots.iter().enumerate() {
        let shown = at == pcs.shown;
        let wide = if shown { PC_DOT_SHOWN } else { PC_DOT };
        let hit = Hit::Pc(at as u8);
        let lit = scene.hover == Some(hit);
        let ink = if shown || lit { theme.text } else { theme.text3 };
        if dot.reached || shown {
            frame.fill_rounded(ink, x, middle - PC_DOT / 2.0, wide, PC_DOT, PC_DOT / 2.0);
        } else {
            frame.stroke_rounded(Fill::Solid(ink), x + 0.6, middle - PC_DOT / 2.0 + 0.6, wide - 1.2, PC_DOT - 1.2, PC_DOT / 2.0, 1.2);
        }
        // (Pressed a little round it: a dot alone is too small to find.)
        hits.push((x - PC_DOT_GAP / 2.0, bar.y, wide + PC_DOT_GAP, bar.h, hit));
        x += wide + PC_DOT_GAP;
    }
    let name_x = from + dots_w + PC_DOT_GAP * 2.0;
    let named_w = name_w + after;
    let lit = scene.hover == Some(Hit::PcName);
    let plate = BUTTON.min(bar.h);
    frame.key(PC_NAME);
    if lit {
        frame.fill_rounded(theme.hover, name_x - PC_DOT_GAP, middle - plate / 2.0, named_w + 2.0 * PC_DOT_GAP, plate, theme.control_radius.min(plate / 2.0));
    }
    frame.text(&name, font, theme.text, name_x, frame.line_in(font, bar.y, bar.h), name_w + 1.0, Align::Start);
    frame.icon(Icon::ChevronDown, Point { x: name_x + name_w + CHEVRON_GAP + CHEVRON / 2.0, y: middle }, CHEVRON, if lit { theme.text } else { theme.text2 });
    if lost {
        frame.key("bar/lost");
        frame.fill_circle(theme.signal, Point { x: name_x + name_w + CHEVRON_GAP + CHEVRON + CHEVRON_GAP + PC_DOT / 2.0, y: middle }, PC_DOT / 2.0);
    }
    hits.push((name_x - PC_DOT_GAP, middle - plate / 2.0, named_w + 2.0 * PC_DOT_GAP, plate, Hit::PcName));
    from
}

/// What keeps the PC `name` from showing its readings, as `status` has it (see `PcStatus`): it is being reached, does not
/// answer, does not let this PC view it, does not run Glance, or its readings stopped coming. Nothing where they come.
pub fn pc_said(status: PcStatus, name: &str, lang: Lang) -> Option<String> {
    Some(match (status, lang) {
        (PcStatus::Connecting, Lang::Zh) => format!("正在连接 {name}"),
        (PcStatus::Connecting, Lang::En) => format!("Connecting to {name}"),
        (PcStatus::Unreached, Lang::Zh) => format!("无法连接 {name}"),
        (PcStatus::Unreached, Lang::En) => format!("Can't reach {name}"),
        (PcStatus::Refused, Lang::Zh) => format!("{name} 不允许本机查看"),
        (PcStatus::Refused, Lang::En) => format!("{name} doesn't allow this PC to view it"),
        (PcStatus::NotRunning, Lang::Zh) => format!("{name} 上的 Glance 未运行"),
        (PcStatus::NotRunning, Lang::En) => format!("Glance isn't running on {name}"),
        (PcStatus::Lost, Lang::Zh) => format!("与 {name} 的连接已断开，正在重试"),
        (PcStatus::Lost, Lang::En) => format!("Lost connection to {name}. Retrying."),
        (PcStatus::Here | PcStatus::Current | PcStatus::Stale, _) => return None,
    })
}

/// How a widget showing another PC names it in what it shows (see `Theme::named`), DIPs: its name's line (lit under
/// the pointer, its plate), the monitor before the name, the room between them, the red dot after it where its readings
/// stopped coming, and the plate's reach past them across.
const NAME_LINE: f32 = 22.0;
const NAME_ICON: f32 = 14.0;
const NAME_GAP: f32 = 6.0;
const NAME_DOT: f32 = 7.0;
const NAME_PLATE: f32 = 6.0;
/// Under a widget's lanes or tiles, the band naming the PC (see `named_band`, `forms::named_room`): how tall, and, under
/// a small form's tiles (which have no room of their own under them), how far its line reaches up into it. On glass,
/// under the lanes, a piece of its own this tall.
pub const FOOT: f32 = 30.0;
pub const FOOT_UP: f32 = 4.0;
const FOOT_PIECE: f32 = 30.0;
/// A strip's cell naming the PC (see `strip_named`): how far in from the strip's edges it is, how far across round
/// what it holds, and after it, the line setting it off (as far after it as it is in: the line as far after the name as
/// the monitor is from the strip's edge).
const CELL_INSET: f32 = 4.0;
const CELL_PAD: f32 = 10.0;
const CELL_RULE_GAP: f32 = CELL_INSET;
/// A small mark naming the PC (see `paint_pc_mark`): how large its plate is, and its icon.
pub const MARK: f32 = 24.0;
const MARK_ICON: f32 = 15.0;

/// How tall the band under a widget's lanes naming the PC it shows is (see `Layout::named`), where it names one (see
/// `Theme::named`): on glass, the room between the lanes over it and a piece of its own; else its line and the room
/// under it. None where they have a bar under them, which names it as the panel's does (see `paint_bar`).
pub fn named_band(theme: &Theme) -> f32 {
    match theme.skin {
        _ if theme.named <= 0.0 || theme.bar_height > 0.0 => 0.0,
        Skin::Glass => theme.lane_gap + FOOT_PIECE,
        Skin::Fluent | Skin::Paper => FOOT,
    }
}

/// How wide the cell at a strip's start naming a PC is (see `paint_strip_name`), with the line after it, its name
/// `name_w` wide as it is written (no wider than `PC_NAME_MOST`): as much room after the name as before its monitor (the
/// red dot where the PC's readings stopped coming is on the monitor's corner, so that the strip keeps its size as they
/// stop and come).
pub fn strip_named(name_w: f32) -> f32 {
    CELL_INSET + CELL_PAD + NAME_ICON + NAME_GAP + name_w.min(PC_NAME_MOST) + CELL_PAD + CELL_RULE_GAP + 1.0
}

/// How wide a widget showing another PC whose state is `status` names it (see `Theme::named`), its name `name_w` wide as
/// it is written: as `strip_named` says; not where its page shows in place of its readings (see `PcStatus::page`), which
/// names it itself.
pub fn named_width(status: PcStatus, name_w: f32) -> f32 {
    if status.page() { 0.0 } else { strip_named(name_w) }
}

/// The PCs `scene` shows where it names the one it shows: a widget showing another PC (see `Theme::named`).
pub fn named_pc<'s>(scene: &Scene<'s>) -> Option<&'s Pcs> {
    scene.pcs.filter(|pcs| pcs.remote() && scene.theme.named > 0.0)
}

/// How a line naming the PC shown is drawn (see `paint_name_line`): where (`at`: its start, or `centred` its middle,
/// across; its middle down), in how much room for the name itself, with its monitor or not, in what ink, and where the
/// pointer is over it where that is not round its line alone (a strip's cell).
struct NameLine {
    at: (f32, f32),
    centred: bool,
    room: f32,
    icon: bool,
    ink: Color,
    plate: Option<Rect>,
}

/// The PC `pcs` shows named on a line as `line` says: its monitor, its name no wider than the room left (shortened in
/// its middle: its start and its end kept, its end what tells one PC from another), and where its readings stopped
/// coming a red dot (`named/lost`) on the monitor's corner, as a mark has it (after the name where there is none). Said
/// over (`Hit::PcNamed`), not pressed. How wide it is.
fn paint_name_line(frame: &dyn Canvas, scene: &Scene, pcs: &Pcs, line: NameLine, hits: &mut Vec<HitBox>) -> f32 {
    let theme = scene.theme;
    let font = theme.small;
    let icon = if line.icon { NAME_ICON + NAME_GAP } else { 0.0 };
    let lost = pcs.status == PcStatus::Lost;
    let dot = if lost && !line.icon { NAME_GAP + NAME_DOT } else { 0.0 };
    let name = fitted_middle(frame, pcs.name(), font, line.room.max(0.0));
    let name_w = frame.measure(&name, font);
    let whole = icon + name_w + dot;
    let (x, middle) = line.at;
    let left = if line.centred { x - whole / 2.0 } else { x };
    let plate = line.plate.unwrap_or(Rect { x: left - NAME_PLATE, y: middle - NAME_LINE / 2.0, w: whole + 2.0 * NAME_PLATE, h: NAME_LINE });
    frame.key("named");
    if line.icon {
        frame.icon(Icon::Monitor, Point { x: left + NAME_ICON / 2.0, y: middle }, NAME_ICON, theme.text2);
    }
    frame.text(&name, font, line.ink, left + icon, frame.line_in(font, middle - NAME_LINE / 2.0, NAME_LINE), name_w + 1.0, Align::Start);
    if lost {
        frame.key("named/lost");
        let at = if line.icon { Point { x: left + NAME_ICON - 1.0, y: middle - NAME_ICON / 2.0 + 2.0 } } else { Point { x: left + icon + name_w + NAME_GAP + NAME_DOT / 2.0, y: middle } };
        frame.fill_circle(theme.signal, at, NAME_DOT / 2.0);
    }
    frame.key("");
    hits.push((plate.x, plate.y, plate.w, plate.h, Hit::PcNamed));
    whole
}

/// The PC a widget shows named under its lanes or tiles (see `named_band`, `forms::named_room`): its monitor and name,
/// in the middle of its line (`centre`), within `room` across.
pub fn paint_foot_name(frame: &dyn Canvas, scene: &Scene, centre: (f32, f32), room: f32, hits: &mut Vec<HitBox>) {
    let Some(pcs) = named_pc(scene) else { return };
    paint_name_line(frame, scene, pcs, NameLine { at: centre, centred: true, room: room - NAME_ICON - NAME_GAP, icon: true, ink: scene.theme.text2, plate: None }, hits);
}

/// The PC a widget's strip shows named in a cell at its start, `height` tall (see `strip_named`): its monitor and name,
/// the line after it setting it off from the readings. Said over the whole cell.
pub fn paint_strip_name(frame: &dyn Canvas, scene: &Scene, height: f32, hits: &mut Vec<HitBox>) {
    let Some(pcs) = named_pc(scene) else { return };
    let theme = scene.theme;
    let cell_w = theme.named.min(strip_named(PC_NAME_MOST)) - CELL_INSET - CELL_RULE_GAP - 1.0;
    let cell = Rect { x: CELL_INSET, y: CELL_INSET, w: cell_w, h: height - 2.0 * CELL_INSET };
    // (The cell made as wide as its name is written: see `named_width`. Its room the name's own, not taken from the
    // cell's width again, which may round a little under it.)
    let room = frame.measure(pcs.name(), theme.small).min(PC_NAME_MOST);
    paint_name_line(frame, scene, pcs, NameLine { at: (CELL_INSET + CELL_PAD, height / 2.0), centred: false, room, icon: true, ink: theme.text, plate: Some(cell) }, hits);
    frame.key("named/rule");
    frame.fill(theme.rule, cell.x + cell.w + CELL_RULE_GAP, (height - NAME_LINE) / 2.0, 1.0, NAME_LINE);
    frame.key("");
}

/// The PC a widget's rail shows named under its readings, its line about `centre`, within `room` across: its name alone,
/// shortened in its middle as it must be.
pub fn paint_rail_name(frame: &dyn Canvas, scene: &Scene, centre: (f32, f32), room: f32, hits: &mut Vec<HitBox>) {
    let Some(pcs) = named_pc(scene) else { return };
    let dot = if pcs.status == PcStatus::Lost { NAME_GAP + NAME_DOT } else { 0.0 };
    paint_name_line(frame, scene, pcs, NameLine { at: centre, centred: true, room: room - dot, icon: false, ink: scene.theme.text2, plate: None }, hits);
}

/// The PC a widget too small for its name shows marked by a monitor about `centre` (its name said over it, and in the
/// pill under it: see `widget::Pill`), a red dot at its corner where its readings stopped coming. Said over
/// (`Hit::PcNamed`), not pressed.
pub fn paint_pc_mark(frame: &dyn Canvas, scene: &Scene, centre: Point, hits: &mut Vec<HitBox>) {
    let Some(pcs) = named_pc(scene) else { return };
    let theme = scene.theme;
    let plate = Rect { x: centre.x - MARK / 2.0, y: centre.y - MARK / 2.0, w: MARK, h: MARK };
    frame.key("named");
    frame.icon(Icon::Monitor, centre, MARK_ICON, theme.text2);
    if pcs.status == PcStatus::Lost {
        frame.key("named/lost");
        frame.fill_circle(theme.signal, Point { x: centre.x + MARK_ICON / 2.0 - 1.0, y: centre.y - MARK_ICON / 2.0 + 2.0 }, NAME_DOT / 2.0);
    }
    frame.key("");
    hits.push((plate.x, plate.y, plate.w, plate.h, Hit::PcNamed));
}

/// A PC's page, in the lane `area`: its mark, what keeps it from showing its readings (or that it is being reached),
/// and (but while it is being reached) Retry and View this PC.
fn paint_pc_page(frame: &dyn Canvas, scene: &Scene, area: Rect, name: &str, status: PcStatus, hits: &mut Vec<HitBox>) {
    let (theme, lang) = (scene.theme, scene.lang);
    let Some(said) = pc_said(status, name, lang).filter(|_| status.page()) else { return };
    let answers = status != PcStatus::Connecting;
    let (mark, gap) = (32.0, 14.0);
    let line = theme.body.size * 1.5;
    let whole = mark + gap + line + if answers { gap + 4.0 + PC_BUTTON } else { 0.0 };
    let (inner_x, inner_w) = (area.x + theme.pad_x, area.w - 2.0 * theme.pad_x);
    let centre = inner_x + inner_w / 2.0;
    let mut y = area.y + (area.h - whole) / 2.0;
    frame.icon(Icon::Monitor, Point { x: centre, y: y + mark / 2.0 }, mark, theme.text3);
    y += mark + gap;
    let said = fitted(frame, &said, theme.body, inner_w);
    let said_w = frame.measure(&said, theme.body);
    frame.text(&said, theme.body, theme.text, centre - said_w / 2.0, frame.line_in(theme.body, y, line), said_w + 1.0, Align::Start);
    y += line + gap + 4.0;
    if !answers {
        return;
    }
    let font = theme.small;
    let buttons = [(Hit::PcRetry, lang.pick("重试", "Retry")), (Hit::PcHome, lang.pick("查看本机", "View this PC"))];
    let widths = buttons.map(|(_, said)| frame.measure(said, font) + PC_BUTTON_PAD);
    let mut x = centre - (widths[0] + widths[1] + 8.0) / 2.0;
    let accent = super::theme::accent(theme.dark);
    let round = theme.control_radius.max(6.0);
    for ((hit, said), wide) in buttons.into_iter().zip(widths) {
        let lit = scene.hover == Some(hit);
        let (ground, words) = if hit == Hit::PcRetry { (accent, ink_on(accent)) } else { (theme.track, theme.text) };
        frame.fill_rounded(if lit { ground.alpha(0.82) } else { ground }, x, y, wide, PC_BUTTON, round);
        if lit && hit == Hit::PcHome {
            frame.fill_rounded(theme.hover, x, y, wide, PC_BUTTON, round);
        }
        let said_w = frame.measure(said, font);
        frame.text(said, font, words, x + (wide - said_w) / 2.0, frame.line_in(font, y, PC_BUTTON), said_w + 1.0, Align::Start);
        hits.push((x, y, wide, PC_BUTTON, hit));
        x += wide + 8.0;
    }
}

/// One of the panel's own buttons (the game's, the overlay's, the pin, the settings), as its bar and a rail's foot
/// show them: its glyph (the system's icon font's; the game's Glance's own icon, as on a widget's button) in a square
/// `BUTTON` wide from (`left`, `top`), on a plate while the pointer is over it or it is on (a game shown, the overlay
/// up, pinned, the settings asked from it open); the settings' marked by a dot where a newer Glance is out. Where it is pressed.
fn panel_button(frame: &dyn Canvas, scene: &Scene, hit: Hit, left: f32, top: f32) -> HitBox {
    let theme = scene.theme;
    let (icon, on, grown) = match hit {
        Hit::Game => (Icon::Game, game_shown(scene.history.last().map(std::slice::from_ref).unwrap_or_default()), 1.0),
        Hit::Overlay => (Icon::Activity, scene.overlay, 1.0),
        Hit::Pin => (Icon::Pin, scene.pinned, 1.0),
        _ => (Icon::Settings, scene.settings_lit.is_some(), scene.settings_lit.unwrap_or(1.0)),
    };
    // Under the pointer, on a plate; on (pinned, the overlay up, the game shown), in the accent (chart paper's, its
    // ink and a line under it): on a plate both ways, which was which could not be told under the pointer.
    let hovered = scene.hover == Some(hit);
    if hovered {
        frame.fill_rounded(theme.hover, left, top, BUTTON, BUTTON, theme.control_radius.min(BUTTON / 2.0));
    }
    let colour = match (on, theme.skin) {
        (true, Skin::Paper) => theme.text,
        (true, _) => super::theme::accent(theme.dark),
        (false, _) if hovered => theme.text,
        (false, _) => theme.text2,
    };
    frame.icon(icon, Point { x: left + BUTTON / 2.0, y: top + BUTTON / 2.0 }, 16.0 * grown, colour);
    if on && theme.skin == Skin::Paper {
        frame.fill(theme.text, left + BUTTON / 2.0 - 5.0, top + BUTTON - 3.0, 10.0, 1.5);
    }
    if hit == Hit::Settings && scene.newer {
        frame.fill_circle(super::theme::accent(theme.dark), Point { x: left + BUTTON - 7.0, y: top + 7.0 }, 3.0);
    }
    (left, top, BUTTON, BUTTON, hit)
}

/// What workbench lane `id` holds, for a shape of it (see `Bench`): none for another.
fn bench(scene: &Scene, id: &str) -> Option<Bench> {
    let lang = scene.lang;
    let now = crate::station::now_ms();
    Some(match id {
        "station" => {
            let shown = crate::station::run::shown();
            let folder = crate::station::folder::Folder::own();
            let tab = scene.tab.there(&shown);
            // (Each with what it holds together after it, where that is unfolded.)
            let tile = |item: &crate::station::shelf::Item, whole: fn(u64) -> Hit| Tile::with_parts(Tile::of(item, &[], &folder, lang, now), item, shown.unfolds(item.id), &folder, lang).into_iter().map(move |tile| {
                let hit = tile.pressed(whole);
                (tile, hit)
            });
            let tiles: Vec<(Tile, Hit)> = match tab {
                Tab::Shelf(_) => put_on(&shown.items).flat_map(|item| tile(item, Hit::Shelf)).collect(),
                // (Its page whole, with no headings: all that is pinned first, folded away or not. See `lane_order`.)
                Tab::Copies(filter) => crate::station::shelf::listed(&shown.items, true, filter, false).every().into_iter().flat_map(|item| tile(item, Hit::Copied)).collect(),
                Tab::Recent(filter) => Lately::every(&crate::station::recent::shown(), filter, lang, now).iter().map(|row| (row.tile(false, false), Hit::Recent(row.entry))).collect(),
            };
            Bench::Station { tiles, tab }
        }
        "notes" => Bench::Notes(crate::notes::listed().iter().map(|note| note_card(note, lang, now, BENCH_LINES)).collect()),
        "apps" => Bench::Apps(crate::station::apps::named()),
        "time" => {
            let now = text::Local::at(scene.latest().t);
            let (figure, unit) = now.time(text::twelve_hours(), lang);
            Bench::Time { figure, unit: unit.to_string(), dates: now.dates(lang, super::prefs::lunar(&scene.prefs.modules, lang)) }
        }
        "search" => Bench::Search { keys: crate::tray::search_keys() },
        "todo" => todo::bench(lang),
        "calendar" => Bench::Calendar(Box::new(calendar::shaped(scene.prefs, lang))),
        _ => return None,
    })
}

/// `text` written down, a character under another, each in the middle of `x`, from `top` down as far as `tall` (the
/// rest left off): words in a strip down.
fn text_down(frame: &dyn Canvas, text: &str, font: Font, color: Color, x: f32, top: f32, tall: f32) {
    let step = font.size * 1.18;
    let fits = ((tall / step).floor() as usize).max(1);
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    for (at, c) in chars.iter().take(fits).enumerate() {
        let one = c.to_string();
        let w = frame.measure(&one, font);
        frame.text(&one, font, color, x - w / 2.0, top + at as f32 * step, w + 1.0, Align::Start);
    }
}

/// The button that writes a new note, `side` square at (`left`, `top`).
fn paint_add(frame: &dyn Canvas, scene: &Scene, hits: &mut Vec<HitBox>, left: f32, top: f32, side: f32) {
    paint_add_on(frame, scene, hits, left, top, side, scene.theme.text);
}

/// The same, on a ground its words are `ink` on (a note's).
fn paint_add_on(frame: &dyn Canvas, scene: &Scene, hits: &mut Vec<HitBox>, left: f32, top: f32, side: f32, ink: Color) {
    let theme = scene.theme;
    let lit = scene.hover == Some(Hit::NewNote);
    if lit {
        frame.fill_rounded(theme.hover, left, top, side, side, theme.control_radius.min(side / 2.0));
    }
    frame.icon(Icon::Add, Point { x: left + side / 2.0, y: top + side / 2.0 }, (side * 0.62).min(15.0), ink.alpha(if lit { 1.0 } else { 0.72 }));
    hits.push((left, top, side, side, Hit::NewNote));
}

/// How far a page of a paged grid is turned in its list's scroll (DIPs): as far as a notch of the wheel turns a list,
/// so a notch turns a page.
pub const PAGE: f32 = TABLE_ROW * crate::panel::WHEEL_ROWS;
/// The room under a grid two rows tall or more: its pages' dots, or the name of the thing under the pointer.
const GRID_FOOT: f32 = 26.0;
/// The room under a cell for its name, where the cells are named.
const GRID_NAME: f32 = 17.0;
const GRID_GAP: f32 = 10.0;

/// A grid of things as a phone's large folder sets them: so many across and down, each cell `cell` square (its name
/// under it where `named`), its corner at (`x`, `y`), and `foot` under it.
struct Grid {
    cols: usize,
    rows: usize,
    cell: f32,
    named: bool,
    x: f32,
    y: f32,
    foot: f32,
}

impl Grid {
    /// The grid in the room `(x, y, w, h)` of cells about `near` square: as many across and down as that comes to,
    /// named where `names` says and it is three across and two down or more (smaller, the name under the pointer is said
    /// in its foot instead).
    fn in_room((x, y, w, h): (f32, f32, f32, f32), near: f32, names: bool) -> Grid {
        let gap = GRID_GAP;
        let fit = |room: f32, each: f32| (((room + gap) / (each + gap)).round().max(1.0)) as usize;
        let cols = fit(w, near);
        let foot = if fit(h, near) >= 2 { GRID_FOOT } else { 0.0 };
        let named = names && cols >= 3 && fit(h - foot, near + GRID_NAME) >= 2;
        let name = if named { GRID_NAME } else { 0.0 };
        let rows = fit(h - foot, near + name);
        let cell = ((w - (cols - 1) as f32 * gap) / cols as f32).min((h - foot - (rows - 1) as f32 * gap) / rows as f32 - name).min(near * 1.3).max(0.0);
        let (wide, tall) = (cols as f32 * cell + (cols - 1) as f32 * gap, rows as f32 * (cell + name) + (rows - 1) as f32 * gap);
        Grid { cols, rows, cell, named, x: x + (w - wide) / 2.0, y: y + (h - foot - tall) / 2.0, foot }
    }

    /// Where the `n`th cell of a page is (its corner).
    fn at(&self, n: usize) -> (f32, f32) {
        let name = if self.named { GRID_NAME } else { 0.0 };
        (self.x + (n % self.cols) as f32 * (self.cell + GRID_GAP), self.y + (n / self.cols) as f32 * (self.cell + name + GRID_GAP))
    }

    /// How far its pages are turned (in pages, part way while one slides in) by `list`'s scroll, `count` things on them.
    fn turned(&self, scene: &Scene, list: List, count: usize) -> f32 {
        let last = (pages_of(count, self.cols * self.rows).len() - 1) as f32;
        (scene.scrolls.at(list) / PAGE).clamp(0.0, last)
    }

    /// Where the `i`th of `count` things is (its cell's corner), its page `turned` as `turned` says and each page `w`
    /// wide.
    fn place(&self, count: usize, i: usize, turned: f32, w: f32) -> (f32, f32) {
        let pages = pages_of(count, self.cols * self.rows);
        let page = pages.iter().rposition(|&(from, _)| from <= i).unwrap_or(0);
        let (x, y) = self.at(i - pages[page].0);
        (x + (page as f32 - turned) * w, y)
    }

    /// The things of `count` on the page `turned` shows: from which, and how many.
    fn shown(&self, count: usize, turned: f32) -> (usize, usize) {
        pages_of(count, self.cols * self.rows)[turned.round() as usize]
    }
}

/// How `count` things go on pages of `per` cells: each page's first and how many are on it. Where they do not all go
/// on one, the last cell of each page but the last is the way to the next (holding none of them).
fn pages_of(count: usize, per: usize) -> Vec<(usize, usize)> {
    if per <= 1 {
        return (0..count.max(1)).map(|at| (at, usize::from(at < count))).collect();
    }
    let mut pages = Vec::new();
    let mut from = 0;
    loop {
        let left = count - from;
        if left <= per {
            pages.push((from, left));
            return pages;
        }
        pages.push((from, per - 1));
        from += per - 1;
    }
}

/// How tall a grid's foot's line is (its dots, a name): at the foot of its foot, the rest of it room over it.
const FOOT_LINE: f32 = 18.0;

/// The dots of `count` pages: each dot's side, the long one's length and the gap between them.
const DOT: (f32, f32, f32) = (5.0, 12.0, 4.0);

/// How wide `count` pages' dots are (see `paint_dots`) within `room`: too many to go in it, as wide as which of them
/// it is, said ("3/12"), in `font`.
fn dots_wide(frame: &dyn Canvas, count: usize, font: Font, room: f32) -> f32 {
    let (dot, long, gap) = DOT;
    let wide = count as f32 * (dot + gap) - gap + (long - dot);
    if wide <= room { wide } else { frame.measure(&format!("{count}/{count}"), font) }
}

/// `count` pages' dots in a row, its middle at (`middle`, `y`), the one `at` (between two as the pages slide) drawn
/// long; too many to go in `room`, which of them it is said, in `font`.
#[allow(clippy::too_many_arguments)]
fn paint_dots(frame: &dyn Canvas, count: usize, at: f32, middle: f32, y: f32, ink: Color, font: Font, room: f32) {
    let (dot, long, gap) = DOT;
    let wide = count as f32 * (dot + gap) - gap + (long - dot);
    if wide > room {
        let said = format!("{}/{count}", at.round() as usize + 1);
        let width = frame.measure(&said, font).min(room);
        centred(frame, &said, font, ink, middle - width / 2.0, y - font.size * 0.65, width);
        return;
    }
    let mut x = middle - wide / 2.0;
    for n in 0..count {
        let near = (1.0 - (n as f32 - at).abs()).clamp(0.0, 1.0);
        let w = dot + (long - dot) * near;
        frame.fill_rounded(ink.alpha(0.4 + 0.5 * near), x, y - dot / 2.0, w, dot, dot / 2.0);
        x += w + gap;
    }
}

/// What draws a thing of a grid: its index, its cell's corner and side, and whether its page is the one shown (only
/// that one's things are pressed, and named for a turn between forms).
type DrawCell<'a> = &'a dyn Fn(&mut Vec<HitBox>, usize, (f32, f32), f32, bool);

/// What a grid's foot says of the things in it not named under them (see `paint_grid`): the name of the one the
/// pointer is over, or one's being written in.
struct Foot<'a> {
    hovered: Option<&'a str>,
    written: Option<&'a naming::NameWritten>,
}

/// A grid (see `Grid`) of `count` things in `room`, on pages turned with `list`'s scroll (see `PAGE`): each drawn by
/// `draw`, a page sliding in as it is turned to; the last cell of a page but the last the way to the next, its next
/// four drawn small in it by `small` (as a phone's folder shows what more it holds). In its foot, the name of the thing
/// under the pointer (`hovered`), else the pages' dots.
#[allow(clippy::too_many_arguments)]
fn paint_grid(frame: &dyn Canvas, scene: &Scene, hits: &mut Vec<HitBox>, room: (f32, f32, f32, f32), grid: &Grid, count: usize, list: List, draw: DrawCell, small: &dyn Fn(usize, (f32, f32), f32), foot: Foot) {
    let theme = scene.theme;
    let (x, y, w, h) = room;
    let pages = pages_of(count, grid.cols * grid.rows);
    let most = (pages.len() - 1) as f32 * PAGE;
    let turned = grid.turned(scene, list, count);
    let shown = turned.round() as usize;
    let name = if grid.named { GRID_NAME } else { 0.0 };
    let cell = grid.cell;
    frame.clip(x, y, w, h - grid.foot);
    for (page, &(from, on)) in pages.iter().enumerate() {
        let off = page as f32 - turned;
        if off.abs() >= 1.0 {
            continue;
        }
        // (A page as wide as the grid: a swipe moves it as far as the hand moves.)
        let dx = off * w;
        let current = page == shown;
        for n in 0..on {
            let (cx, cy) = grid.at(n);
            draw(hits, from + n, (cx + dx, cy), cell, current);
        }
        // The way to the next page: a plate holding its first four, small. (A grid of one cell has no room for it: its
        // pages are turned by the wheel alone.)
        let Some(&(next, _)) = pages.get(page + 1).filter(|_| grid.cols * grid.rows > 1) else { continue };
        let (cx, cy) = grid.at(on);
        let cx = cx + dx;
        let hit = Hit::NextPage(list, most.to_bits());
        let round = face_round(theme, cell);
        frame.fill_rounded(theme.hover, cx, cy, cell, cell, round);
        if current && scene.hover == Some(hit) {
            frame.fill_rounded(theme.hover, cx, cy, cell, cell, round);
        }
        let inset = cell * 0.14;
        let side = (cell - 2.0 * inset - inset * 0.6) / 2.0;
        for k in 0..(count - next).min(4) {
            small(next + k, (cx + inset + (k % 2) as f32 * (side + inset * 0.6), cy + inset + (k / 2) as f32 * (side + inset * 0.6)), side);
        }
        if grid.named {
            let more = scene.lang.pick("还有 {} 项", "{} more").replace("{}", &(count - next).to_string());
            centred(frame, &fitted(frame, &more, theme.small, cell + GRID_GAP), theme.small, theme.text2, cx - GRID_GAP / 2.0, cy + cell + 2.0, cell + GRID_GAP);
        }
        if current {
            hits.push((cx, cy, cell, cell + name, hit));
        }
    }
    frame.unclip();
    if grid.foot > 0.0 {
        // (Low in it: what is over it apart from the grid.)
        let middle = y + h - FOOT_LINE / 2.0;
        // (A name written in where it says it: in its stead, as wide as it.)
        if let Some(written) = foot.written {
            let field = naming::field_round_words(frame, theme.small, x + naming::FIELD_OUT, frame.line_top(theme.small, middle), w - 2.0 * naming::FIELD_OUT);
            naming::paint_written(frame, theme, written, theme.small, field, naming::FIELD_OUT, true, true, room, hits);
        }
        match foot.hovered.filter(|_| foot.written.is_none()) {
            Some(said) => centred(frame, &fitted(frame, said, theme.small, w), theme.small, theme.text2, x, frame.line_top(theme.small, middle), w),
            None if pages.len() > 1 && foot.written.is_none() => paint_dots(frame, pages.len(), turned, x + w / 2.0, middle, theme.text2, theme.small, w),
            None => {}
        }
    }
    // (Last: what is on it is found first; the wheel finds this under it.)
    hits.push((x, y, w, h, Hit::Pages(list, most.to_bits())));
}

/// `text` in rows `width` wide in `font`, at most `most` of them (the last cut short with an ellipsis where it runs
/// on): broken between words, or between characters where a word is too long for a row (and in Chinese).
fn rows_of(frame: &dyn Canvas, text: &str, font: Font, width: f32, most: usize) -> Vec<String> {
    rows_within(frame, text, font, &|_| width, most)
}

/// `text` in rows as `rows_of` lays it out, each as wide as `wide` says (by its place; a row may be short of something
/// in a corner).
fn rows_within(frame: &dyn Canvas, text: &str, font: Font, wide: &dyn Fn(usize) -> f32, most: usize) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    let mut row = String::new();
    for c in text.chars() {
        let mut longer = row.clone();
        longer.push(c);
        if frame.measure(&longer, font) <= wide(rows.len()) || row.is_empty() {
            row = longer;
            continue;
        }
        // Back to the space before the word it breaks, where there is one.
        let (kept, carried) = match row.rfind(' ').filter(|_| !c.is_whitespace()) {
            Some(space) if space > 0 => (row[..space].to_string(), row[space + 1..].to_string()),
            _ => (row.clone(), String::new()),
        };
        rows.push(kept);
        // (A row past the most: the rest is not laid out, row by row, to be left off.)
        if rows.len() > most {
            break;
        }
        row = carried.trim_start().to_string();
        if !c.is_whitespace() {
            row.push(c);
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    if rows.len() > most {
        rows.truncate(most);
        let room = wide(rows.len().saturating_sub(1));
        if let Some(last) = rows.last_mut() {
            *last = fitted(frame, &format!("{last}…"), font, room).to_string();
        }
    }
    rows
}

/// A text's lines (see `Face::Text`) in at most `most` rows `width` wide, the first so many short (how many, and how wide
/// those are): each line broken into rows as `rows_of` breaks it, a new line on a new row, the last row cut short with an
/// ellipsis where more of it is left off.
fn face_rows(frame: &dyn Canvas, text: &str, font: Font, short: (usize, f32), width: f32, most: usize) -> Vec<String> {
    let wide = |row: usize| if row < short.0 { short.1 } else { width };
    let mut rows: Vec<String> = Vec::new();
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty()).peekable();
    while let Some(line) = lines.next() {
        let left = most - rows.len();
        let from = rows.len();
        let mut laid = rows_within(frame, line, font, &|row| wide(from + row), left);
        let full = rows.len() + laid.len() == most;
        if full && lines.peek().is_some() && laid.last().is_some_and(|last| !last.ends_with('…')) {
            let room = wide(from + laid.len() - 1);
            let last = laid.last_mut().unwrap();
            *last = fitted(frame, &format!("{last}…"), font, room).to_string();
        }
        rows.append(&mut laid);
        if full {
            break;
        }
    }
    rows
}

/// A workbench lane drawn as `shape` in `area` (x, y, width, height: all of it but its padding; `lane`: the whole of
/// it): the station's things and quick launch's in a grid, as a phone's large folder (see `paint_grid`); the notes,
/// the lane the note shown (it is the note, in its colour), turned through as pages; the time. Each thing is named as
/// in its whole lane, that it moves between the two as the widget is sized (see `morph`).
#[allow(clippy::too_many_arguments)]
fn paint_bench(frame: &dyn Canvas, scene: &Scene, ink: super::theme::Ink, (x, y, w, h): (f32, f32, f32, f32), lane: Rect, what: &Bench, shape: Shape, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    // What it shows kept off its edge as far as its rounded corners take, and room to breathe round it (at the lane's
    // padding alone, its things ran into the curve and it read crammed); a fifth of it at most, small.
    let radius = theme.radius.min(lane.w.min(lane.h) / 2.0);
    let inset = bench_inset(theme, (lane.w, lane.h));
    let (left, top) = (x.max(lane.x + inset), y.max(lane.y + inset));
    let (x, y, w, h) = (left, top, ((x + w).min(lane.x + lane.w - inset) - left).max(0.0), ((y + h).min(lane.y + lane.h - inset) - top).max(0.0));
    let lit = |hit: Hit| scene.hover == Some(hit);
    match what {
        Bench::Station { tiles, tab } => {
            // Its page's name and how many, its menu of the pages, over the grid where it is roomy.
            let mut room = (x, y, w, h);
            if h >= 150.0 && w >= 110.0 {
                let name = match tab {
                    Tab::Shelf(_) => scene.lang.pick("中转站", "Station"),
                    Tab::Copies(_) => scene.lang.pick("最近复制", "Copied"),
                    Tab::Recent(_) => scene.lang.pick("最近文件", "Recent"),
                };
                let count = tiles.len().to_string();
                let small = theme.small;
                let name_w = frame.measure(name, theme.title).min(w - 40.0);
                let count_w = frame.measure(&count, small);
                let chip = (x - 4.0, y, (name_w + count_w + 30.0).min(w + 4.0), TAB_H);
                if lit(Hit::StationPages) {
                    frame.fill_rounded(theme.hover, chip.0, chip.1, chip.2, chip.3, TAB_H / 2.0);
                }
                let top = frame.line_in(theme.title, y, TAB_H);
                frame.text(&fitted(frame, name, theme.title, name_w), theme.title, theme.text, x + 4.0, top, name_w + 1.0, Align::Start);
                frame.text(&count, small, theme.text3, x + 4.0 + name_w + 5.0, top + 2.0, count_w + 1.0, Align::Start);
                frame.icon(Icon::ChevronDown, Point { x: x + name_w + count_w + 18.0, y: y + TAB_H / 2.0 + 0.5 }, 9.0, theme.text2);
                hits.push((chip.0, chip.1, chip.2, chip.3, Hit::StationPages));
                room = (x, y + TAB_H + 6.0, w, h - TAB_H - 6.0);
            }
            let grid = Grid::in_room(room, 60.0, true);
            let list = match tab {
                Tab::Shelf(_) => List::Shelf,
                Tab::Copies(_) => List::Copies,
                Tab::Recent(_) => List::Recent,
            };
            let (named, footed) = (grid.named, grid.foot > 0.0);
            let draw = |hits: &mut Vec<HitBox>, at: usize, (cx, cy): (f32, f32), side: f32, current: bool| {
                let (tile, hit) = &tiles[at];
                // (Its name written in where it shows, under it: drawn so, not lit.)
                let written = scene.naming.filter(|written| named && current && written.of.names(*hit));
                if current {
                    frame.key(&tile_key(*hit));
                    if lit(*hit) && written.is_none() {
                        frame.fill_rounded(theme.hover, cx - 3.0, cy - 3.0, side + 6.0, side + 6.0 + if named { GRID_NAME } else { 0.0 }, face_round(theme, side) + 3.0);
                    }
                }
                let arriving = arriving(scene.thumbs.arrived(*hit));
                paint_face(frame, theme, ink, tile, cx, cy, side, side, arriving.0);
                arrival_glow(frame, theme, ink, arriving.1, (cx, cy, side, side));
                // (Copied by a press: marked so on its picture, as on the station's pages.)
                if current {
                    copied_mark(frame, theme, scene.lang, ink.trace, scene.thumbs.copied(*hit), Mark::Centre(cx + side / 2.0, cy + side / 2.0, side));
                }
                // (Why its name written in, under it or at the foot, was refused: on its picture, no line under it.
                // Drawn by its picture alone, its name is written in a box beside it, which says why itself.)
                if let Some(said) = scene.naming.filter(|written| current && (named || footed) && written.of.names(*hit)).and_then(|written| written.said.as_deref()) {
                    naming::paint_said_on(frame, theme, said, (cx, cy, side, side));
                }
                let shown = if named { fitted(frame, &tile.label, theme.small, side + GRID_GAP - 2.0).to_string() } else { String::new() };
                match written {
                    Some(written) => {
                        let field = naming::field_round_words(frame, theme.small, cx - GRID_GAP / 2.0 + naming::FIELD_OUT, cy + side + 2.0, side + GRID_GAP - 2.0 * naming::FIELD_OUT);
                        naming::paint_written(frame, theme, written, theme.small, field, naming::FIELD_OUT, true, true, room, hits);
                    }
                    None if named => centred(frame, &shown, theme.small, theme.text2, cx - GRID_GAP / 2.0, cy + side + 2.0, side + GRID_GAP),
                    None => {}
                }
                if current {
                    // (The count on what it holds together on its picture, pressed apart from it.)
                    if let (Grouped::Holds { count, unfolded }, Some(unfold)) = (tile.group, crate::station::Thing::of(*hit).map(Hit::Unfold)) {
                        if let Some(at) = count_on_face(frame, theme, count, unfolded, lit(unfold), (cx, cy, side, side)) {
                            hits.push((at.0, at.1, at.2, at.3, unfold));
                        }
                    }
                    frame.key("");
                    hits.push((cx, cy, side, side + if named { GRID_NAME } else { 0.0 }, *hit));
                    face_drawn(*hit, Rect { x: cx, y: cy, w: side, h: side });
                    // (Its whole name told as the pointer rests on it, where the foot does not say it.)
                    if named || !footed {
                        name_shown(hits, *hit, &tile.label, &shown);
                    }
                    // (Its name shown nowhere by it, under it nor at the foot: by its picture alone.)
                    if !named && !footed {
                        hits.push((cx, cy, side, side, Hit::Pictured));
                    }
                }
            };
            let small = |at: usize, (cx, cy): (f32, f32), side: f32| paint_face(frame, theme, ink, &tiles[at].0, cx, cy, side, side, 1.0);
            let hovered = tiles.iter().find(|(_, hit)| lit(*hit)).map(|(tile, _)| tile.label.as_str()).filter(|_| !named);
            // (Its name written in where the foot says it, of one of them not named under it.)
            let foot = scene.naming.filter(|written| !named && tiles.iter().any(|(_, hit)| written.of.names(*hit)));
            paint_grid(frame, scene, hits, room, &grid, tiles.len(), list, &draw, &small, Foot { hovered, written: foot });
        }
        Bench::Apps(apps) => {
            // (Named under their pictures where they always are, as the station's tiles are named: see `apps::always_named`.)
            let named = crate::station::apps::always_named();
            let grid = Grid::in_room((x, y, w, h), 52.0, named);
            let footed = grid.foot > 0.0;
            // (Each in its place, or on its way to it while one is dragged among them, as the list has them: see
            // `app_spot`; the one held drawn after all, its picture's middle at the pointer.)
            let turned = grid.turned(scene, List::Apps, apps.len());
            let cell = |at: usize| grid.place(apps.len(), at, turned, w);
            let held_cell = |(px, py): (f32, f32)| (px - grid.cell / 2.0, py - grid.cell / 2.0);
            let draw = |hits: &mut Vec<HitBox>, at: usize, _: (f32, f32), side: f32, current: bool| {
                let (name, target) = &apps[at];
                let Some((cx, cy)) = app_spot(scene, target, at, &cell, &held_cell) else { return };
                let hit = Hit::App(crate::station::apps::number_of(target));
                // (Its name written in where it shows, under it: drawn so, not lit.)
                let written = scene.naming.filter(|written| named && current && written.of.names(hit));
                if current {
                    if lit(hit) && written.is_none() {
                        frame.fill_rounded(theme.hover, cx - 3.0, cy - 3.0, side + 6.0, side + 6.0 + if named { GRID_NAME } else { 0.0 }, plate_round(theme, GLASS_ROW_ROUND, 3.0));
                    }
                    frame.key(&format!("app.{target}"));
                }
                paint_app(frame, theme, name, target, cx, cy, side, named);
                let shown = if named { fitted(frame, name, theme.small, side + GRID_GAP - 2.0).to_string() } else { String::new() };
                match written {
                    Some(written) => {
                        let field = naming::field_round_words(frame, theme.small, cx - GRID_GAP / 2.0 + naming::FIELD_OUT, cy + side + 2.0, side + GRID_GAP - 2.0 * naming::FIELD_OUT);
                        naming::paint_written(frame, theme, written, theme.small, field, naming::FIELD_OUT, true, true, (x, y, w, h), hits);
                    }
                    None if named => centred(frame, &shown, theme.small, theme.text2, cx - GRID_GAP / 2.0, cy + side + 2.0, side + GRID_GAP),
                    None => {}
                }
                if current {
                    frame.key("");
                    hits.push((cx, cy, side, side + if named { GRID_NAME } else { 0.0 }, hit));
                    if named || !footed {
                        name_shown(hits, hit, name, &shown);
                    }
                    // (Its name shown nowhere by it, under it nor at the foot: by its picture alone.)
                    if !named && !footed {
                        hits.push((cx, cy, side, side, Hit::Pictured));
                    }
                }
            };
            let small = |at: usize, (cx, cy): (f32, f32), side: f32| paint_app(frame, theme, &apps[at].0, &apps[at].1, cx, cy, side, named);
            let hovered = apps.iter().find(|(_, target)| lit(Hit::App(crate::station::apps::number_of(target)))).map(|(name, _)| name.as_str()).filter(|_| !named);
            // (Its name written in where the foot says it, of one of them not named under it.)
            let foot = scene.naming.filter(|written| !named && apps.iter().any(|(_, target)| written.of.names(Hit::App(crate::station::apps::number_of(target)))));
            paint_grid(frame, scene, hits, (x, y, w, h), &grid, apps.len(), List::Apps, &draw, &small, Foot { hovered, written: foot });
            if let Some((held, point)) = scene.thumbs.app_held() {
                if let Some((name, target)) = apps.iter().find(|(_, target)| target == held) {
                    let (hx, hy) = held_cell(point);
                    paint_held_app(frame, scene, name, target, hx, hy, grid.cell);
                }
            }
            // The places one dragged among them may go to on the page shown, standing still (see `Hit::AppSlot`).
            let (from, on) = grid.shown(apps.len(), turned);
            let name = if named { GRID_NAME } else { 0.0 };
            for at in from..from + on {
                let (px, py) = cell(at);
                hits.push((px, py, grid.cell, grid.cell + name, Hit::AppSlot(at as u16)));
            }
            hits.push((x, y, w, h, Hit::AppsArea));
        }
        Bench::Notes(notes) => {
            if notes.is_empty() {
                let side = MEDIA_ROW.min(w).min(h);
                paint_add(frame, scene, hits, x + (w - side) / 2.0, y + (h - side) / 2.0, side);
                return;
            }
            // The lane is the note shown, in its colour; the others turned to as pages (the wheel, a swipe, its dots),
            // one sliding in as the other goes.
            let last = (notes.len() - 1) as f32;
            let turned = (scene.scrolls.at(List::Notes) / PAGE).clamp(0.0, last);
            let note = &notes[turned.round() as usize];
            let (title_ink, _, faint) = note_inks(theme, note.colour);
            let title = Font { weight: 700.0, ..theme.body };
            let many = notes.len() > 1;
            // What the words of each leave at the end of it for the dots and a new one.
            let foot = MEDIA_ROW + if many { 14.0 } else { 0.0 } + 6.0;
            let dots_room = w / 3.0;
            let dots = if many { dots_wide(frame, notes.len(), theme.small, dots_room) + 12.0 } else { 0.0 };
            // A note's words on `frame` (its page: see below), as its shape lays them out.
            let words_of = |frame: &dyn Canvas, note: &NoteCard| {
                let (title_ink, words, _) = note_inks(theme, note.colour);
                let first = note.lines.first();
                // Its title across in as many rows as go (three at most), then its lines as far as there is room, down
                // to `bottom`.
                let across = |bottom: f32| {
                    let font = Font { size: theme.body.size - 1.0, ..title };
                    let row = font.size * 1.32;
                    let most = (((bottom - y) / row).floor() as usize).clamp(1, 3);
                    let mut top = y;
                    for line in rows_of(frame, &note.title, font, w, most) {
                        frame.text(&line, font, title_ink, x, top, w + 1.0, Align::Start);
                        top += row;
                    }
                    let small_row = theme.small.size * 1.45;
                    top += 4.0;
                    'lines: for line in &note.lines {
                        let left = ((bottom - top) / small_row).floor() as usize;
                        if left == 0 {
                            break;
                        }
                        for part in rows_of(frame, line, theme.small, w, left) {
                            frame.text(&part, theme.small, words, x, top, w + 1.0, Align::Start);
                            top += small_row;
                            if top + small_row > bottom {
                                break 'lines;
                            }
                        }
                    }
                };
                match shape {
                    Shape::Down => {
                        // Its title written down at the right, its first line beside it where two go across. (Written
                        // down only where each word of it is: Latin letters and figures one under another are not
                        // read, so such a title goes across in rows, its lines under it.)
                        let column = title.size * 1.5;
                        let tall = (h - foot).max(0.0);
                        let down = |text: &str| text.split_whitespace().all(crate::ui::music::written_down);
                        if down(&note.title) {
                            let two = first.is_some_and(|first| down(first)) && w >= 2.0 * column + 2.0;
                            let right = if two { x + w - column / 2.0 } else { x + w / 2.0 };
                            text_down(frame, &note.title, title, title_ink, right, y + 2.0, tall);
                            if let (true, Some(first)) = (two, first) {
                                text_down(frame, first, theme.small, words, right - column, y + 4.0, tall);
                            }
                        } else {
                            across(y + tall);
                        }
                    }
                    Shape::Across => {
                        // Its title over its first line.
                        let room = (w - dots - MEDIA_ROW - 8.0).max(0.0);
                        let middle = y + h / 2.0;
                        let both = first.is_some() && h >= 2.0 * LINE + 6.0;
                        let title_y = if both { middle - LINE - 1.0 } else { frame.line_top(title, middle) };
                        frame.text(&fitted(frame, &note.title, title, room), title, title_ink, x + 2.0, title_y, room, Align::Start);
                        if let (true, Some(first)) = (both, first) {
                            frame.text(&fitted(frame, first, theme.small, room), theme.small, words, x + 2.0, middle + 1.0, room, Align::Start);
                        }
                    }
                    // Too small for words: its title's first character, large.
                    Shape::Least if w.min(h) < 44.0 => {
                        let one: String = note.title.chars().take(1).collect();
                        let big = Font { size: (w.min(h) * 0.5).max(10.0), ..title };
                        centred(frame, &one, big, title_ink, x, frame.line_in(big, y, h), w);
                    }
                    // Its title and lines across.
                    Shape::Least => across(y + h - if many { LINE + 2.0 } else { 0.0 }),
                }
            };
            // Each note a page, the whole lane at rest. Turned, the pages go smaller, each whole, its own rounded edge and
            // rim round it (see `page_place`); at rest again, the one come to is the lane again. (All of it named as
            // the note shown, its clip with it: drawn again as the widget is sized, the clip is where what is in it
            // is.)
            frame.key(&format!("note.{}", note.number));
            frame.clip(lane.x, lane.y, lane.w, lane.h);
            for (page, each) in notes.iter().enumerate() {
                let off = page as f32 - turned;
                if off.abs() >= 1.0 {
                    continue;
                }
                let (scale, along, shows) = page_place(lane.w, off);
                if shows <= 0.0 || scale <= 0.0 {
                    continue;
                }
                let (left, top) = (lane.x + along, lane.y + (lane.h - lane.h * scale) / 2.0);
                // Drawn as at rest, recorded, and drawn back smaller where it is now.
                let page_frame = super::morph::Recorder::new(frame, scale, (left - lane.x * scale, top - lane.y * scale));
                note_card_fill(&page_frame, theme, each.colour, (lane.x, lane.y, lane.w, lane.h), radius, None);
                words_of(&page_frame, each);
                note_card_rim(&page_frame, theme, each.colour, (lane.x, lane.y, lane.w, lane.h), radius, std::ptr::eq(each, note) && lit(Hit::Note(each.number)));
                let parts: Vec<super::morph::Part> = page_frame.parts().iter().map(|part| part.faded(shows)).collect();
                super::morph::draw(frame, &parts);
            }
            frame.unclip();
            frame.key("");
            // Its dots and a new one where they are whichever is shown, in its ink.
            match shape {
                Shape::Down => {
                    if many {
                        paint_dots(frame, notes.len(), turned, x + w / 2.0, y + h - MEDIA_ROW - 9.0, title_ink, theme.small, w);
                    }
                    paint_add_on(frame, scene, hits, x + (w - MEDIA_ROW) / 2.0, y + h - MEDIA_ROW, MEDIA_ROW, title_ink);
                }
                Shape::Across => {
                    let middle = y + h / 2.0;
                    if many {
                        paint_dots(frame, notes.len(), turned, x + w - MEDIA_ROW - 4.0 - dots / 2.0, middle, title_ink, theme.small, dots_room);
                    }
                    paint_add_on(frame, scene, hits, x + w - MEDIA_ROW, middle - MEDIA_ROW / 2.0, MEDIA_ROW, title_ink);
                }
                // (Which of them it is in the corner.)
                Shape::Least if many && w.min(h) >= 44.0 => {
                    let said = format!("{}/{}", turned.round() as usize + 1, notes.len());
                    frame.text(&said, theme.small, faint, x, y + h - LINE, w, Align::End);
                }
                Shape::Least => {}
            }
            hits.push((lane.x, lane.y, lane.w, lane.h, Hit::Note(note.number)));
            hits.push((lane.x, lane.y, lane.w, lane.h, Hit::Pages(List::Notes, (last * PAGE).to_bits())));
        }
        Bench::Time { figure, unit, dates } => {
            let big = Font { size: theme.figure.size.min(h * 0.6).min(w / 3.2), ..theme.figure };
            match shape {
                Shape::Down => {
                    // Its hours over its minutes.
                    let (hours, minutes) = figure.split_once(':').unwrap_or((figure.as_str(), ""));
                    let big = Font { size: theme.figure.size.min(w * 0.55), ..theme.figure };
                    // (Named as its whole lane names them, that they move between the two: see `morph`.)
                    frame.key("time.value");
                    centred(frame, hours, big, theme.text, x, y + h / 2.0 - big.size * 1.1, w);
                    centred(frame, minutes, big, theme.text, x, y + h / 2.0, w);
                    if !unit.is_empty() {
                        frame.key("time.unit");
                        centred(frame, unit, theme.small, theme.text3, x, y + h / 2.0 + big.size * 1.15, w);
                    }
                    frame.key("");
                }
                _ => {
                    let shown = if unit.is_empty() { figure.clone() } else { format!("{figure} {unit}") };
                    let fig_w = frame.measure(&shown, big);
                    let date = roomy(frame, dates, theme.small, w - fig_w - 12.0);
                    let date_w = frame.measure(date, theme.small);
                    let with_date = shape == Shape::Across && fig_w + 12.0 + date_w <= w;
                    let start = x + (w - fig_w - if with_date { 12.0 + date_w } else { 0.0 }) / 2.0;
                    frame.key("time.value");
                    frame.text(&shown, big, theme.text, start, y + (h - big.size * 1.2) / 2.0, fig_w + 1.0, Align::Start);
                    if with_date {
                        frame.key("time.detail");
                        frame.text(date, theme.small, theme.text3, start + fig_w + 12.0, frame.line_in(theme.small, y, h), date_w + 1.0, Align::Start);
                    }
                    frame.key("");
                }
            }
        }
        Bench::Todo(rows, edit) => todo::paint_bench(frame, scene, (x, y, w, h), rows, edit.as_ref(), hits),
        Bench::Calendar(shaped) => calendar::paint_shaped(frame, scene, (x, y, w, h), shaped, hits),
        Bench::Search { keys } => {
            // The lane itself what is searched in, where its words fit across it; else its mark alone, a button.
            if h >= SEARCH_BOX * 0.75 && w >= SEARCH_BOX * 4.0 {
                paint_search(frame, scene, lane, keys, hits);
            } else {
                let side = (MEDIA_ROW + 8.0).min(w).min(h);
                let (left, top) = (x + (w - side) / 2.0, y + (h - side) / 2.0);
                if lit(Hit::Search) {
                    frame.fill_rounded(theme.hover, left, top, side, side, theme.control_radius.min(side / 2.0));
                }
                frame.icon(Icon::Search, Point { x: left + side / 2.0, y: top + side / 2.0 }, (side * 0.62).min(16.0), theme.text2);
                hits.push((lane.x, lane.y, lane.w, lane.h, Hit::Search));
            }
        }
    }
}

/// How tall a lane of the search is at least (DIPs, its room inside its padding), and a field to write in.
const SEARCH_BOX: f32 = 36.0;
pub(crate) const FIELD_TALL: f32 = 36.0;
/// A field's icon (DIPs across), where its middle is from the field's left, and where its words start.
pub(crate) const FIELD_ICON: f32 = 16.0;
pub(crate) const FIELD_ICON_AT: f32 = 20.0;
pub(crate) const FIELD_WORDS: f32 = 38.0;

/// The search's lane, `lane`: itself what is searched in (no box set in it, whose corners never sat with the lane's),
/// lit whole under the pointer. What it searches, and the keys that open it from anywhere at its end as far as there
/// is room, kept as far in from its edges as its corners are round. Pressed, search opens (a window to type in: the
/// panel is gone as it takes the keys, and search is the same wherever it is opened from).
fn paint_search(frame: &dyn Canvas, scene: &Scene, lane: Rect, keys: &str, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let Rect { x, y, w, h } = lane;
    let round = theme.radius.min(w.min(h) / 2.0);
    if scene.hover == Some(Hit::Search) {
        frame.fill_rounded(theme.hover, x, y, w, h, round);
    }
    let inset = round.max(theme.pad_x);
    let middle = y + h / 2.0;
    frame.icon(Icon::Search, Point { x: x + inset + FIELD_ICON / 2.0, y: middle }, FIELD_ICON, theme.text2);
    let left = x + inset + FIELD_ICON + 10.0;
    let right = x + w - inset;
    let keys_w = if keys.is_empty() { 0.0 } else { frame.measure(keys, theme.small) };
    let said = scene.lang.pick("搜索应用、设置、文件和便签", "Search apps, settings, files and notes");
    let said_w = frame.measure(said, theme.body);
    // The keys where both fit whole; else what it searches alone, shortened as far as it must be.
    let with_keys = keys_w > 0.0 && left + said_w + 16.0 + keys_w <= right;
    let room = right - left - if with_keys { keys_w + 16.0 } else { 0.0 };
    frame.text(&fitted(frame, said, theme.body, room), theme.body, theme.text3, left, frame.line_in(theme.body, y, h), room.max(0.0) + 1.0, Align::Start);
    if with_keys {
        frame.text(keys, theme.small, theme.text3, right - keys_w, frame.line_in(theme.small, y, h), keys_w + 1.0, Align::Start);
    }
    hits.push((x, y, w, h, Hit::Search));
}

/// Where a field to write in goes across a sheet whose things are `pad` in from its edge, its corners `corner` round:
/// how far it stands out past them, and how round it is. Concentric with the corners, as far in from the edge as it is
/// round (half of theirs), where the things on the sheet lie in the corners' curve; else along them, as round as a
/// control is.
pub(crate) fn field_fit(theme: &Theme, corner: f32, pad: f32) -> (f32, f32) {
    if pad < corner {
        let inset = corner / 2.0;
        (pad - inset, (corner - inset).min(FIELD_TALL / 2.0))
    } else {
        (0.0, theme.control_radius.min(FIELD_TALL / 2.0))
    }
}

/// A field to write in, `(x, y, w)` (`FIELD_TALL` high), `round`: its ground (lit under the pointer), and, written in,
/// what marks it so (Windows 11's look its accent along its foot, the others a ring of it). Its icon, at
/// `FIELD_ICON_AT`, and its words, from `FIELD_WORDS`, are the caller's.
pub(crate) fn paint_field_ground(frame: &dyn Canvas, theme: &Theme, (x, y, w): (f32, f32, f32), round: f32, lit: bool, writing: bool) {
    paint_ground(frame, theme, (x, y, w, FIELD_TALL), round, lit, writing);
}

/// The ground of what is written in, `(x, y, w, h)`, as a field's is (see `paint_field_ground`): a form of more than
/// one line's.
pub(crate) fn paint_ground(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): (f32, f32, f32, f32), round: f32, lit: bool, writing: bool) {
    frame.fill_rounded(if lit { theme.hover } else { theme.track }, x, y, w, h, round);
    if writing {
        let (mark, _) = todo::mark(theme);
        match theme.skin {
            Skin::Fluent => {
                frame.clip(x, y + h - 2.0, w, 2.0);
                frame.fill_rounded(mark, x, y, w, h, round);
                frame.unclip();
            }
            _ => frame.stroke_rounded(Fill::Solid(mark), x, y, w, h, round, 1.5),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {

    /// A widget stretched taller: each lane's charts grow only into the room its lane is given past what it takes to
    /// tell more in, so no lane is drawn past its box. (A lane that tells more taking the whole stretch, the charts of
    /// the lane over it grew by half of it all the same, over it.)
    #[test]
    fn charts_grow_only_into_their_lanes_room() {
        let theme = Theme::new(Skin::Glass, false);
        let laid = |tells: Vec<f32>| Layout::with_columns(vec![120.0, 60.0], 1, &theme).stretched((0.0, 72.0)).telling(tells);
        let fits = |layout: &Layout| layout.lanes().iter().zip(&layout.heights).zip(layout.grows()).all(|((lane, height), grow)| height + grow <= lane.h + 0.01);
        // (The lane under telling more by all the stretch: neither's charts grow.)
        let all = laid(vec![0.0, 72.0]);
        assert_eq!(all.grows(), [0.0, 0.0]);
        assert!(fits(&all));
        // (By some of it: the rest shared evenly, each lane's charts growing into its share.)
        let some = laid(vec![0.0, 30.0]);
        assert_eq!(some.grows(), [21.0, 21.0]);
        assert!(fits(&some));
        // (Neither telling more: each grows by half.)
        let none = laid(vec![0.0, 0.0]);
        assert_eq!(none.grows(), [36.0, 36.0]);
        assert!(fits(&none));
    }

    /// What the pointer is over is lit (and told of, a thread's clock and load over its cell) the same in a panel and in
    /// a widget torn off it: all but a list's rows and bar, which only scroll.
    #[test]
    fn a_thread_s_cell_is_lit_wherever_it_shows() {
        assert!(Hit::Thread(5).lights());
        assert!(Hit::AiSlot(ai::Spot::Today).lights());
        assert!(Hit::Settings.lights());
        assert!(!Hit::List(List::Processes, 0).lights());
        assert!(!Hit::Bar(List::Processes, 0, 0).lights());
    }

    /// What was copied lately as `view` shows it, all of it, nothing of it apart.
    fn copies_page(view: ShelfView) -> LanePage {
        LanePage::of(Tab::Copies(Default::default()), Groups::default(), view, &Default::default(), &[], Lang::Zh)
    }

    /// The files come lately as `view` shows them, all of them, nothing of them apart.
    fn recent_page(view: ShelfView) -> LanePage {
        LanePage::of(Tab::Recent(Default::default()), Groups::default(), view, &Default::default(), &[], Lang::Zh)
    }

    /// What is kept at hand shown by pictures alone, tagged, on the glass dark and light, at a lane's size and the rail's,
    /// and named under them as a whole lane shows them: `cargo test --features studio --lib -- --ignored
    /// kept_at_hand_tags` writes `target/kept-at-hand-tags.png`. (Pictures of real folders and files made for it under
    /// the temp folder, as the shell pictures them.)
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn kept_at_hand_tags() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let _device = crate::ui::gfx::held().unwrap();
        use crate::ui::theme::{Skin, Theme};
        let dir = std::env::temp_dir().join("glance-kept-at-hand-tags");
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["项目资料", "发票", "照片", "Downloads"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        for file in ["合同.docx", "周报.docx", "预算 2027.xlsx", "说明.txt"] {
            std::fs::write(dir.join(file), b"").unwrap();
        }
        // (A picture of its own: a sky over a hill.)
        let (pw, ph) = (64u32, 48u32);
        let photo: Vec<u8> = (0..pw * ph).flat_map(|at| if at / pw < 22 { [240, 190, 120, 255] } else { [70, 140, 80, 255] }).collect();
        crate::studio::save_png(&dir.join("海边.png"), pw, ph, &photo).unwrap();
        let mut kept: Vec<(String, String)> = ["项目资料", "发票", "照片", "Downloads", "合同.docx", "周报.docx", "预算 2027.xlsx", "说明.txt", "海边.png"]
            .iter()
            .map(|name| (std::path::Path::new(name).file_stem().unwrap().to_string_lossy().into_owned(), dir.join(name).to_string_lossy().into_owned()))
            .collect();
        kept.push(("记事本".into(), r"C:\Windows\notepad.exe".into()));
        crate::station::thumbs::start(|| {});
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let (w, h) = (20.0 + kept.len() as f32 * 64.0, 4.0 * 92.0);
        let draw = || {
            gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                for (row, (dark, side, named)) in [(true, APP_SIDE, false), (true, RAIL_SIDE, false), (false, APP_SIDE, false), (true, APP_SIDE, true)].into_iter().enumerate() {
                    let theme = Theme::new(Skin::Glass, dark);
                    let y0 = row as f32 * 92.0;
                    frame.fill(if dark { Color::hex(0x1C2030, 1.0) } else { Color::hex(0xE4E9F2, 1.0) }, 0.0, y0, w, 92.0);
                    for (at, (name, target)) in kept.iter().enumerate() {
                        let x = 20.0 + at as f32 * 64.0;
                        super::paint_app(frame, &theme, name, target, x, y0 + 20.0, side, named);
                        if named {
                            super::centred(frame, name, theme.small, theme.text2, x - 14.0, y0 + 20.0 + side + 4.0, 64.0);
                        }
                    }
                }
            })
            .expect("drawn")
        };
        // (The shell's pictures made on threads of their own: drawn again till they are.)
        for _ in 0..30 {
            let _ = draw();
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        crate::studio::save_png(&std::path::PathBuf::from(format!("{}/target/kept-at-hand-tags.png", env!("CARGO_MANIFEST_DIR"))), (w * 2.0) as u32, (h * 2.0) as u32, &draw()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The frosted glass's sliders, at rest, under the pointer and held, on a light and a dark ground:
    /// `cargo test --features studio --lib -- --ignored glass_sliders` writes `target/glass-sliders.png`.
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn glass_sliders() {
        let _device = crate::ui::gfx::held().unwrap();
        use crate::ui::theme::{Skin, Theme};
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let (w, h) = (360.0f32, 200.0f32);
        let pixels = gfx
            .draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                for (row, dark) in [false, true].into_iter().enumerate() {
                    let theme = Theme::new(Skin::Glass, dark);
                    let y0 = row as f32 * 100.0;
                    frame.fill(if dark { Color::hex(0x2A3550, 1.0) } else { Color::hex(0xC9D6E8, 1.0) }, 0.0, y0, w, 100.0);
                    for (i, dot) in [1.0f32, 1.4, 0.85].into_iter().enumerate() {
                        super::slider(frame, &theme, super::super::theme::accent(dark), 20.0, y0 + 25.0 + i as f32 * 25.0, 320.0, 0.3 + 0.2 * i as f32, Some(dot));
                    }
                }
            })
            .expect("drawn");
        crate::studio::save_png(&std::path::PathBuf::from(format!("{}/target/glass-sliders.png", env!("CARGO_MANIFEST_DIR"))), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
    }

    /// The preview's shortcut is said on a thing that may be looked at larger only once the pointer has rested on it a
    /// moment, comes in after that, and starts again on another; never on what may not be looked at.
    #[test]
    fn the_preview_is_hinted_after_a_rest() {
        use std::time::{Duration, Instant};
        let ms = |n: u64| Duration::from_millis(n);
        let start = Instant::now();
        let mut hint = Hint::default();
        assert_eq!(hint.step(Some(Hit::Shelf(1)), start), None);
        assert_eq!(hint.due(start), Some(start + HINT_AFTER));
        assert_eq!(hint.step(Some(Hit::Shelf(1)), start + ms(200)), None);
        let (on, shown) = hint.step(Some(Hit::Shelf(1)), start + HINT_AFTER + HINT_IN / 2).unwrap();
        assert_eq!(on, Hit::Shelf(1));
        assert!((shown - 0.5).abs() < 0.01, "{shown}");
        assert_eq!(hint.due(start + HINT_AFTER + HINT_IN / 2), Some(start + HINT_AFTER + HINT_IN / 2));
        assert_eq!(hint.step(Some(Hit::Shelf(1)), start + ms(2000)), Some((Hit::Shelf(1), 1.0)));
        assert_eq!(hint.due(start + ms(2000)), None);
        // (Onto another: from the start again.)
        assert_eq!(hint.step(Some(Hit::Copied(3)), start + ms(2010)), None);
        assert_eq!(hint.due(start + ms(2010)), Some(start + ms(2010) + HINT_AFTER));
        // (Onto what may not be looked at, or nothing: none, nothing due.)
        assert_eq!(hint.step(Some(Hit::Settings), start + ms(3000)), None);
        assert_eq!(hint.due(start + ms(3000)), None);
        assert_eq!(hint.step(None, start + ms(4000)), None);
    }

    /// The workbench's panel with quick launch as its rail, at the left, right and top edges (the columns), in each
    /// skin, light and dark (the rows): `cargo test --features studio --lib -- --ignored workbench_rails` writes
    /// `target/rails/<row>-<column>.png`.
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn workbench_rails() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        crate::station::thumbs::start(|| {});
        let app = |target: &str, name: &str| crate::station::apps::App { target: target.into(), name: name.into(), alias: None };
        crate::station::apps::pretend(vec![
            app(r"C:\Windows\System32
otepad.exe", "Notepad"),
            app(r"C:\Windows\explorer.exe", "Explorer"),
            app(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "Calculator"),
            app("https://github.com/lulu-loopp/glance", "github.com"),
            app(r"C:\Windows\System32\cmd.exe", "Command"),
        ]);
        crate::station::run::pretend(Vec::new(), ShelfView::Cards);
        let sides = [RailSide::Start, RailSide::End, RailSide::Bottom];
        let rows = [(Skin::Glass, false), (Skin::Fluent, false), (Skin::Fluent, true), (Skin::Paper, false), (Skin::Paper, true)];
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/rails", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        for pass in 0..2 {
            for (row, (skin, dark)) in rows.iter().enumerate() {
                let theme = Theme::new(*skin, *dark);
                let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                let seen = Seen::of(history);
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: Some(Hit::App(crate::station::apps::number_of(r"C:\Windows\explorer.exe"))), thumbs: &RESTING, pinned: true, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let lanes = vec![
                    Lane { id: "station".into(), blocks: station_lane(true, Tab::default(), Lang::Zh), ink: theme.ink("station") },
                    Lane { id: "apps".into(), blocks: apps_lane(true, false, &theme, Lang::Zh), ink: theme.ink("apps") },
                ];
                for (column, side) in sides.iter().enumerate() {
                    let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                    let layout = Layout::with_columns(vec![heights[0]], 1, &theme).with_rail(1, *side, RAIL_LEAST);
                    let (w, h) = (layout.width(), layout.height());
                    let ground = match skin {
                        Skin::Paper => theme.paper,
                        Skin::Fluent => if *dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                        Skin::Glass => Color::hex(0xE4EAF2, 1.0),
                    };
                    let pixels = gfx.draw_offscreen(((w * 1.5) as u32, (h * 1.5) as u32), 1.5, |frame| {
                        frame.fill(ground, 0.0, 0.0, w, h);
                        paint(frame, &scene, &lanes, &layout, Pass::Content);
                    }).expect("drawn");
                    if pass == 1 {
                        crate::studio::save_png(&out.join(format!("{row}-{column}.png")), (w * 1.5) as u32, (h * 1.5) as u32, &pixels).unwrap();
                    }
                }
            }
            // (The pictures made meanwhile, on the station's own thread: drawn again with them.)
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }

    /// The workbench (the time, the station, the notes, quick launch as its rail) beside the readings' panel (the
    /// processor, memory), each on its skin's ground over a wallpaper, as the panels are drawn: for each skin and its
    /// light and dark (`cargo test --features studio --lib -- --ignored workbench_looks` writes
    /// `target/looks/<skin>-<light|dark>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn workbench_looks() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        crate::station::thumbs::start(|| {});
        pretend_workbench();
        let (width, height, px) = (900u32, 760u32, 1.5f32);
        let desktop = crate::ui::wallpaper::picture(r"C:\Windows\Web\Wallpaper\Windows\img19.jpg", (width as f32 * px) as u32, (height as f32 * px) as u32).expect("wallpaper");
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        for pass in 0..2 {
            for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
                for dark in [false, true] {
                    let theme = Theme::new(skin, dark);
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(Some(4200.0), None, None))]));
                    let seen = Seen::of(history);
                    let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: history[0].t as f64, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let made = |ids: &[&str]| -> Vec<Lane> { ids.iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Full)?, ink: theme.ink(id) })).collect() };
                    let bench = made(&["search", "time", "station", "notes", "apps"]);
                    let readings = made(&["cpu", "memory"]);
                    let heights = |lanes: &[Lane]| -> Vec<f32> { lanes.iter().map(|lane| lane.height(&theme)).collect() };
                    let bench_layout = Layout::with_columns(heights(&bench)[..3].to_vec(), 1, &theme).with_rail(3, RailSide::Start, RAIL_LEAST);
                    let readings_layout = Layout::with_columns(heights(&readings), 1, &theme);
                    let pixels = gfx.draw_offscreen(((width as f32 * px) as u32, (height as f32 * px) as u32), px, |frame| {
                        if let Ok(bitmap) = desktop.bitmap(&frame.dc, px) {
                            unsafe { frame.dc.DrawBitmap(&bitmap, None, 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                        }
                        let behind = desktop.bitmap(&frame.dc, px).ok();
                        for (lanes, layout, at) in [(&bench, &bench_layout, (30.0f32, 30.0f32)), (&readings, &readings_layout, (40.0 + bench_layout.width() + 30.0, 30.0))] {
                            let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                            let picture = crate::ui::render::Picture { scene: &scene, lanes, layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                            let mut layers = crate::ui::render::PanelLayers::default();
                            let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                        }
                    }).expect("drawn");
                    if pass == 1 {
                        let name = format!("{}-{}.png", match skin { Skin::Glass => "glass", Skin::Fluent => "fluent", Skin::Paper => "paper" }, if dark { "dark" } else { "light" });
                        crate::studio::save_png(&out.join(name), (width as f32 * px) as u32, (height as f32 * px) as u32, &pixels).unwrap();
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }

    /// Widgets showing another PC beside one of this PC, on a wallpaper: its readings laid out in a column, and as tiles,
    /// a strip, a rail and a micro, each with its readings coming and with them stopped (dimmed, a red dot by its name),
    /// in each skin, light and dark
    /// (`cargo test --features studio --lib -- --ignored remote_widget_looks` writes
    /// `target/looks/remote-<skin>-<light|dark>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn remote_widget_looks() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let (width, height, px) = (1700u32, 1060u32, 1.5f32);
        let desktop = crate::ui::wallpaper::picture(r"C:\Windows\Web\Wallpaper\Windows\img19.jpg", (width as f32 * px) as u32, (height as f32 * px) as u32).expect("wallpaper");
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/looks", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let dot = |name: &str| PcDot { pc: (name != "DESKTOP-9950X").then(|| name.into()), name: name.into(), reached: true };
        let pcs = |status: PcStatus| Pcs { dots: vec![dot("DESKTOP-9950X"), dot("WEIYI-270KP")], shown: 1, status, tall: 0, wide: 0, lit: if status.dim() { crate::ui::render::DIMMED } else { 1.0 }, playing: None };
        let (current, lost) = (pcs(PcStatus::Current), pcs(PcStatus::Lost));
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [false, true] {
                // (As a widget of one lane or two is drawn, with no bar.)
                let (mut plain, mut named) = (Theme::new(skin, dark), Theme::new(skin, dark));
                (plain.bar_gap, plain.bar_height) = (0.0, 0.0);
                (named.bar_gap, named.bar_height) = (0.0, 0.0);
                named.named = strip_named(gfx.measure("WEIYI-270KP", named.small));
                // (All the readings' lanes, with the panel's bar, which names the PCs.)
                let mut barred = Theme::new(skin, dark);
                barred.named = named.named;
                let barred: &'static Theme = Box::leak(Box::new(barred));
                let (info, mut prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["cpu".to_string(), "memory".to_string()]));
                prefs.modules.iter_mut().for_each(|entry| entry.on = true);
                let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(Some(4200.0), None, None))]));
                let seen = Seen::of(history);
                let scene = |theme: &'static Theme, pcs: Option<&'static Pcs>| Scene { music_apart: false, hint: None, info: Box::leak(Box::new(info.clone())), prefs: Box::leak(Box::new(prefs.clone())), theme, lang: Lang::Zh, history, seen: Box::leak(Box::new(seen.clone())), pen_ms: history[0].t as f64, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: false, newer: false, settings_lit: None, sound_open: false, naming: None, pcs };
                let (named, plain): (&'static Theme, &'static Theme) = (Box::leak(Box::new(named)), Box::leak(Box::new(plain)));
                let (current, lost): (&'static Pcs, &'static Pcs) = (Box::leak(Box::new(current.clone())), Box::leak(Box::new(lost.clone())));
                let shown = [scene(plain, None), scene(named, Some(current)), scene(named, Some(lost))];
                let pixels = gfx.draw_offscreen(((width as f32 * px) as u32, (height as f32 * px) as u32), px, |frame| {
                    if let Ok(bitmap) = desktop.bitmap(&frame.dc, px) {
                        unsafe { frame.dc.DrawBitmap(&bitmap, None, 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                    }
                    let behind = desktop.bitmap(&frame.dc, px).ok();
                    let mut x = 30.0f32;
                    for scene in &shown {
                        let lanes = lanes(scene);
                        let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(scene.theme)).collect(), 1, scene.theme);
                        let shows = crate::ui::forms::shows(scene);
                        let sized = |small: crate::ui::forms::Small| {
                            let ((w, h), (across, down)) = (small.size_within(shows, scene.theme.radius), small.named_room(scene.theme.named));
                            (small, (w + across, h + down))
                        };
                        use crate::ui::forms::Small;
                        let (tiles, strip, rail, micro) = (sized(Small::Tiles { across: 2, down: 1 }), sized(Small::Strip { rich: false }), sized(Small::Rail), sized(Small::Micro));
                        let mut y = 30.0f32;
                        let mut put = vec![(None, (layout.width(), layout.height()), (x, y))];
                        y += layout.height() + 30.0;
                        for small in [tiles, strip, micro] {
                            put.push((Some(small), small.1, (x, y)));
                            y += small.1 .1 + 30.0;
                        }
                        put.push((Some(rail), rail.1, (x + layout.width().max(tiles.1 .0).max(strip.1 .0) + 16.0, 30.0)));
                        for (small, size, at) in put {
                            let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                            let picture = crate::ui::render::Picture { scene, lanes: &lanes, layout: &layout, small, size, at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                            let mut layers = crate::ui::render::PanelLayers::default();
                            let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                        }
                        x += layout.width().max(tiles.1 .0).max(strip.1 .0) + 16.0 + rail.1 .0 + 40.0;
                    }
                    // Under them: the readings' lanes with the bar, another PC shown and this one; and the pills beside a
                    // micro and the others, as large as the widgets' buttons.
                    let mut x = 30.0f32;
                    let here = Pcs { shown: 0, status: PcStatus::Here, ..current.clone() };
                    let here: &'static Pcs = Box::leak(Box::new(here));
                    for pcs in [current, here] {
                        let scene = scene(barred, Some(pcs));
                        let lanes = lanes(&scene);
                        let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(barred)).collect(), 1, barred);
                        let at = (x, 650.0);
                        let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                        let picture = crate::ui::render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                        let mut layers = crate::ui::render::PanelLayers::default();
                        let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                        x += layout.width() + 40.0;
                    }
                    frame.origin(0.0, 0.0);
                    let measure = |text: &str| gfx.measure(text, barred.small);
                    let mut y = 660.0f32;
                    for (name, lost) in [(Some("WEIYI-270KP"), false), (Some("本机"), false), (Some("WEIYI-270KP"), true), (None, false)] {
                        let pill = crate::ui::pill::Pill::new(current.dots.clone(), 1, lost, name, barred.small, measure);
                        pill.paint(frame, (x, y), dark, barred.text3.alpha(0.5), barred.signal);
                        for (at, button) in crate::ui::buttons::ALL.iter().enumerate() {
                            crate::ui::buttons::paint(frame, Point { x: x + 200.0 + at as f32 * 26.0, y: y + 11.0 }, *button, false, false, dark, barred.text3.alpha(0.5), 1.0);
                        }
                        y += 40.0;
                    }
                }).expect("drawn");
                let name = format!("remote-{}-{}.png", match skin { Skin::Glass => "glass", Skin::Fluent => "fluent", Skin::Paper => "paper" }, if dark { "dark" } else { "light" });
                crate::studio::save_png(&out.join(name), (width as f32 * px) as u32, (height as f32 * px) as u32, &pixels).unwrap();
            }
        }
    }

    /// For pictures: the workbench as the studio films it.
    #[cfg(feature = "studio")]
    fn pretend_workbench() {
        let props = std::path::PathBuf::from(format!("{}/target/props", env!("CARGO_MANIFEST_DIR")));
        crate::studio::pretend_workbench(Lang::Zh, &props).unwrap();
    }

    /// The workbench's lanes each a widget of its own in every shape (a strip down, one across, the least), and all
    /// four as one in each, in each skin, light and dark (`cargo test --features studio --lib -- --ignored
    /// workbench_shapes` writes `target/shapes/<skin>-<light|dark>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn workbench_shapes() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        crate::station::thumbs::start(|| {});
        pretend_workbench();
        let (width, height, px) = (1600u32, 900u32, 1.5f32);
        let desktop = crate::ui::wallpaper::picture(r"C:\Windows\Web\Wallpaper\Windows\img19.jpg", (width as f32 * px) as u32, (height as f32 * px) as u32).expect("wallpaper");
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/shapes", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let ids = ["station", "notes", "apps", "time"];
        for pass in 0..2 {
            for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
                for dark in [false, true] {
                    let mut theme = Theme::new(skin, dark);
                    (theme.bar_gap, theme.bar_height) = (0.0, 0.0);
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(Some(4200.0), None, None))]));
                    let seen = Seen::of(history);
                    let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: history[0].t as f64, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    // Each widget: its lanes, its shape, its size, where it is, and how far its notes are turned (pages).
                    type Widget<'a> = (Vec<&'a str>, Shape, (f32, f32), (f32, f32), f32);
                    let mut widgets: Vec<Widget> = Vec::new();
                    for (at, id) in ids.iter().enumerate() {
                        let x = 30.0 + at as f32 * 90.0;
                        widgets.push((vec![id], Shape::Down, (70.0, 300.0), (x, 30.0), 0.0));
                        widgets.push((vec![id], Shape::Least, (70.0, 70.0), (x, 360.0), 0.0));
                        widgets.push((vec![id], Shape::Least, (44.0, 44.0), (x + 12.0, 450.0), 0.0));
                        widgets.push((vec![id], Shape::Across, (330.0, 64.0), (420.0, 30.0 + at as f32 * 84.0), 0.0));
                    }
                    widgets.push((ids.to_vec(), Shape::Across, (640.0, 70.0), (420.0, 380.0), 0.0));
                    widgets.push((ids.to_vec(), Shape::Down, (80.0, 220.0), (790.0, 30.0), 0.0));
                    widgets.push((ids.to_vec(), Shape::Least, (120.0, 120.0), (900.0, 30.0), 0.0));
                    // The notes part way to their next page: each a whole rounded page, smaller, side by side.
                    widgets.push((vec!["notes"], Shape::Least, (150.0, 150.0), (1100.0, 30.0), 0.1));
                    widgets.push((vec!["notes"], Shape::Least, (150.0, 150.0), (1100.0, 200.0), 0.25));
                    widgets.push((vec!["notes"], Shape::Least, (150.0, 150.0), (1270.0, 200.0), 0.5));
                    widgets.push((vec!["notes"], Shape::Down, (70.0, 300.0), (1440.0, 30.0), 0.5));
                    widgets.push((vec!["notes"], Shape::Down, (70.0, 300.0), (1530.0, 30.0), 0.0));
                    widgets.push((vec!["notes"], Shape::Across, (330.0, 64.0), (1100.0, 380.0), 0.5));
                    // Search: a box across where one fits, else its mark.
                    widgets.push((vec!["search"], Shape::Across, (330.0, 64.0), (1100.0, 460.0), 0.0));
                    widgets.push((vec!["search"], Shape::Least, (70.0, 70.0), (1450.0, 460.0), 0.0));
                    widgets.push((vec!["search"], Shape::Least, (44.0, 44.0), (1540.0, 470.0), 0.0));
                    // Squares, as a phone's large folders: two by two, three by three.
                    for (at, id) in ids[..3].iter().enumerate() {
                        widgets.push((vec![id], Shape::Least, (150.0, 150.0), (30.0 + at as f32 * 170.0, 540.0), 0.0));
                        widgets.push((vec![id], Shape::Least, (300.0, 330.0), (560.0 + at as f32 * 330.0, 540.0), 0.0));
                    }
                    let pixels = gfx.draw_offscreen(((width as f32 * px) as u32, (height as f32 * px) as u32), px, |frame| {
                        if let Ok(bitmap) = desktop.bitmap(&frame.dc, px) {
                            unsafe { frame.dc.DrawBitmap(&bitmap, None, 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                        }
                        let behind = desktop.bitmap(&frame.dc, px).ok();
                        for (lane_ids, shape, size, at, turned) in &widgets {
                            let mut scrolls = Scrolls::default();
                            scrolls.hold(List::Notes, turned * PAGE, 2.0 * PAGE);
                            let scene = Scene { scrolls, ..scene };
                            let lanes: Vec<Lane> = lane_ids.iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Shape(*shape))?, ink: theme.ink(id) })).collect();
                            let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                            let layout = Layout::with_columns(heights, shape.columns(lanes.len()), &theme).fitted(*size);
                            let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                            let picture = crate::ui::render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                            let mut layers = crate::ui::render::PanelLayers::default();
                            let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                        }
                    }).expect("drawn");
                    if pass == 1 {
                        let name = format!("{}-{}.png", match skin { Skin::Glass => "glass", Skin::Fluent => "fluent", Skin::Paper => "paper" }, if dark { "dark" } else { "light" });
                        crate::studio::save_png(&out.join(name), (width as f32 * px) as u32, (height as f32 * px) as u32, &pixels).unwrap();
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }

    /// A widget of the calendar alone let go on one line rests as tall as the line wants, in each skin, whatever height
    /// it was let go at, still on one line. Let go taller, it rests as it was made.
    #[test]
    fn the_calendar_on_one_line_rests_as_tall_as_its_line() {
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            let theme = Theme::new(skin, false);
            let rested: Vec<(f32, f32)> = [40.0, 56.0, 70.0, 90.0].map(|tall| calendar_rests_at(&theme, (360.0, tall))).to_vec();
            assert!(rested.windows(2).all(|two| two[0] == two[1]), "{skin:?} {rested:?}");
            assert!(rested[0].1 < 90.0, "{skin:?} {rested:?}");
            let (wide, tall) = rested[0];
            assert_eq!(wide, 360.0);
            let (_, pad_top, pad_bottom) = bench_pads(&theme);
            let inset = bench_inset(&theme, (wide, tall));
            let room = tall - pad_top.max(inset) - pad_bottom.max(inset);
            assert!((room - calendar::STRIP_TALL).abs() < 0.5 && calendar::on_one_line(room), "{skin:?} {tall} {room}");
            assert_eq!(calendar_rests_at(&theme, (360.0, 200.0)), (360.0, 200.0));
        }
    }

    /// The calendar alone in widgets of the sizes mockup v7 shows its layouts at, and of sizes between them, over made-up
    /// events (a meeting about to begin among them), in each skin, light and dark (`cargo test --features studio --lib --
    /// --ignored calendar_widgets` writes `target/calendar/<skin>-<light|dark>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn calendar_widgets() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        pretend_workbench();
        let today = crate::todo::Day::today();
        let date = |n: i64| {
            let day = today.plus(n);
            format!("{:04}{:02}{:02}", day.year, day.month, day.day)
        };
        // (The meeting at the next quarter hour but one, today.)
        let local = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let soon = ((u32::from(local.wHour) * 60 + u32::from(local.wMinute)) / 15 + 2) * 15;
        let (soon_h, soon_m) = ((soon / 60).min(23), if soon / 60 > 23 { 45 } else { soon % 60 });
        let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        text += &format!("BEGIN:VEVENT\r\nUID:meet\r\nSUMMARY:项目例会\r\nLOCATION:https://meeting.tencent.com/dm/abc123\r\nDTSTART:{}T{soon_h:02}{soon_m:02}00\r\nDTEND:{}T{:02}{soon_m:02}00\r\nEND:VEVENT\r\n", date(0), date(0), (soon_h + 1).min(23));
        for n in 1..15 {
            for (hour, title, place) in [(8, "高等数学", "教三 201"), (14, "设计评审", "")] {
                let place = if place.is_empty() { String::new() } else { format!("LOCATION:{place}\r\n") };
                text += &format!("BEGIN:VEVENT\r\nUID:{n}-{hour}\r\nSUMMARY:{title}\r\n{place}DTSTART:{}T{hour:02}0000\r\nDTEND:{}T{:02}3500\r\nEND:VEVENT\r\n", date(n), date(n), hour + 1);
            }
        }
        text += &format!("BEGIN:VEVENT\r\nUID:trip\r\nSUMMARY:会议出差\r\nDTSTART;VALUE=DATE:{}\r\nDTEND;VALUE=DATE:{}\r\nX-GLANCE-COLOR:11\r\nEND:VEVENT\r\n", date(3), date(6));
        text += "END:VCALENDAR\r\n";
        let component = crate::calendar::ics::read(text.as_bytes()).unwrap().remove(0);
        crate::calendar::store::pretend(vec![crate::calendar::store::Calendar::of("local", "本机日历", 0x4ea1ff, crate::calendar::store::Kind::Local, true, &component, crate::calendar::store::State::Ready)]);
        calendar::choose(today);
        let (width, height, px) = (1500u32, 1000u32, 1.5f32);
        let desktop = crate::ui::wallpaper::picture(r"C:\Windows\Web\Wallpaper\Windows\img19.jpg", (width as f32 * px) as u32, (height as f32 * px) as u32).expect("wallpaper");
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/calendar", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        // Each widget: its size and where it is.
        let widgets: [((f32, f32), (f32, f32)); 9] = [
            ((330.0, 70.0), (30.0, 30.0)),
            ((620.0, 70.0), (30.0, 120.0)),
            ((300.0, 260.0), (30.0, 210.0)),
            ((240.0, 160.0), (350.0, 210.0)),
            ((340.0, 520.0), (30.0, 490.0)),
            ((260.0, 470.0), (390.0, 490.0)),
            ((640.0, 420.0), (680.0, 30.0)),
            ((520.0, 340.0), (680.0, 470.0)),
            ((760.0, 160.0), (680.0, 830.0)),
        ];
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for dark in [false, true] {
                let mut theme = Theme::new(skin, dark);
                (theme.bar_gap, theme.bar_height) = (0.0, 0.0);
                let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]).holding(crate::settings::Part::Workbench));
                let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(Some(4200.0), None, None))]));
                let seen = Seen::of(history);
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: history[0].t as f64, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let pixels = gfx.draw_offscreen(((width as f32 * px) as u32, (height as f32 * px) as u32), px, |frame| {
                    if let Ok(bitmap) = desktop.bitmap(&frame.dc, px) {
                        unsafe { frame.dc.DrawBitmap(&bitmap, None, 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                    }
                    let behind = desktop.bitmap(&frame.dc, px).ok();
                    for (size, at) in &widgets {
                        let shape = Shape::of(*size);
                        let lanes: Vec<Lane> = vec![Lane { id: "calendar".into(), blocks: lane(&scene, "calendar", Detail::Shape(shape)).unwrap(), ink: theme.ink("calendar") }];
                        let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                        let layout = Layout::with_columns(heights, 1, &theme).fitted(*size);
                        let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                        let picture = crate::ui::render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                        let mut layers = crate::ui::render::PanelLayers::default();
                        let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                    }
                }).expect("drawn");
                let name = format!("{}-{}.png", match skin { Skin::Glass => "glass", Skin::Fluent => "fluent", Skin::Paper => "paper" }, if dark { "dark" } else { "light" });
                crate::studio::save_png(&out.join(name), (width as f32 * px) as u32, (height as f32 * px) as u32, &pixels).unwrap();
            }
        }
        crate::calendar::store::pretend(Vec::new());
    }

    /// The AI component's lanes over a made-up day (see `ai::tests::lanes::accounts`): what was spent today, Claude's,
    /// ChatGPT's closed and opened, and four providers' (a balance, a plan's windows, a key refused, a key not set), in
    /// each skin, light and dark: `cargo test --features studio --lib -- --ignored
    /// ai_lanes` writes `target/ai/<skin>-<light or dark>.png`, and its dock down a side and across (the pointer on
    /// ChatGPT's ring) by the card beside it, `target/ai/<skin>-<light or dark>-dock.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn ai_lanes() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/ai", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let mut usage = ai::tests::lanes::accounts();
        let now = ai::tests::lanes::NOON;
        // (Google's two groups of models, Grok's plan and its API's balance, Cursor not signed in.)
        {
            use crate::ai::{Balance, Limit, Tool, Window as Told};
            let group = |id: &str, name: &str, used: f32| Limit {
                tool: Tool::Google,
                id: id.into(),
                name: Some(name.into()),
                plan: Some("Google AI Pro".into()),
                windows: vec![Told { minutes: 300, used, resets: Some(now + 3_600_000) }, Told { minutes: 10080, used: 12.0, resets: Some(now + 48 * 3_600_000) }],
                balance: None,
                told: now - 60_000,
            };
            usage.limits.push(group("google:gemini", "Gemini", 25.0));
            usage.limits.push(group("google:3p", "Claude and GPT", 70.0));
            usage.limits.push(Limit { tool: Tool::Grok, id: "grok".into(), name: None, plan: Some("SuperGrok".into()), windows: vec![Told { minutes: 10080, used: 30.0, resets: Some(now + 72 * 3_600_000) }], balance: None, told: now });
            let usd = Balance { currency: "USD".into(), amount: Some(10.0), today: None, since: None, spent: None };
            usage.limits.push(Limit { tool: Tool::Grok, id: "xai-api".into(), name: Some("API".into()), plan: None, windows: Vec::new(), balance: Some(usd), told: now });
            usage.unkeyed.push(Tool::Cursor);
        }
        let providers = ["ai:today", "ai:claude", "ai:codex", "ai:qwen", "ai:deepseek", "ai:glm", "ai:kimi", "ai:minimax", "ai:google", "ai:grok", "ai:cursor"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let stored = serde_json::json!({ "ai": providers });
        for skin in [Skin::Paper, Skin::Fluent, Skin::Glass] {
            for dark in [false, true] {
                let theme = Theme::new(skin, dark);
                let (info, prefs) = (info(), Prefs::default());
                let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                let seen = Seen::of(history);
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let lanes: Vec<Lane> = [("ai:today", false), ("ai:claude", false), ("ai:codex", false), ("ai:codex", true), ("ai:qwen", true), ("ai:deepseek", false), ("ai:glm", false), ("ai:kimi", false), ("ai:minimax", false), ("ai:google", false), ("ai:grok", false), ("ai:cursor", false)]
                    .into_iter()
                    .map(|(id, open)| Lane { id: id.into(), blocks: ai::lane_of(id, &prefs, Lang::Zh, Some(&usage), now, Some(open)).unwrap(), ink: theme.ink(id) })
                    .collect();
                let w = COLUMN_WIDTH;
                let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                let h: f32 = heights.iter().sum::<f32>() + 8.0 * lanes.len() as f32;
                let ground = if dark { Color::hex(0x202124, 1.0) } else { Color::hex(0xF3F3F3, 1.0) };
                let pixels = gfx
                    .draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                        frame.fill(ground, 0.0, 0.0, w, h);
                        let mut y = 0.0;
                        for (lane, height) in lanes.iter().zip(&heights) {
                            paint_lane(frame, &scene, lane, Rect { x: 0.0, y, w, h: *height }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                            y += height + 8.0;
                            frame.fill(theme.rule, 0.0, y - 4.0, w, 1.0);
                        }
                    })
                    .expect("drawn");
                let name = format!("{skin:?}-{}.png", if dark { "dark" } else { "light" });
                crate::studio::save_png(&out.join(name), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
                // The dock, down a side and across, and the card beside it.
                let held = Prefs::resolve(&stored, &[]).holding(crate::settings::Part::Ai);
                let scene = Scene { prefs: &held, hover: Some(Hit::AiSlot(ai::Spot::Ring(ai::Source::Codex))), ..scene };
                let dock = ai::dock_of(&held, Lang::Zh, Some(&usage), now);
                let (down, across) = (ai::dock_size(false, dock.slots.len(), dock.today.is_some()), ai::dock_size(true, dock.slots.len(), dock.today.is_some()));
                let card = Lane { id: "ai:codex".into(), blocks: ai::lane_of("ai:codex", &held, Lang::Zh, Some(&usage), now, None).unwrap(), ink: theme.ink("ai:codex") };
                let card_h = card.height(&theme);
                let (w, h) = ((across.0 + 16.0).max(down.0 + 16.0 + w), down.1.max(card_h) + across.1 + 24.0);
                let pixels = gfx
                    .draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                        frame.fill(ground, 0.0, 0.0, w, h);
                        frame.fill_rounded(theme.track, 0.0, 0.0, down.0, down.1, 12.0);
                        ai::draw_dock(frame, &scene, &dock, false, (0.0, 0.0, down.0, down.1));
                        paint_lane(frame, &scene, &card, Rect { x: down.0 + 16.0, y: 0.0, w: COLUMN_WIDTH, h: card_h }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                        let top = down.1.max(card_h) + 16.0;
                        frame.place(windows_numerics::Matrix3x2::translation(0.0, top));
                        frame.fill_rounded(theme.track, 0.0, 0.0, across.0, across.1, 12.0);
                        ai::draw_dock(frame, &scene, &dock, true, (0.0, 0.0, across.0, across.1));
                        frame.origin(0.0, 0.0);
                    })
                    .expect("drawn");
                let name = format!("{skin:?}-{}-dock.png", if dark { "dark" } else { "light" });
                crate::studio::save_png(&out.join(name), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
            }
        }
    }

    /// The AI component on its plate over a wallpaper, in each skin, light and dark: its lane in the panel (ChatGPT
    /// opened), and its widget across, down, as near a square as small and as roomy, and tiny:
    /// `cargo test --features studio --lib -- --ignored ai_widget` writes `target/ai-widget/<skin>-<light or dark>.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn ai_widget() {
        let _device = crate::ui::gfx::held().unwrap();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let (width, height, px) = (1400u32, 1420u32, 1.5f32);
        let desktop = crate::ui::wallpaper::picture(r"C:\Windows\Web\Wallpaper\Windows\img19.jpg", (width as f32 * px) as u32, (height as f32 * px) as u32).expect("wallpaper");
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/ai-widget", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let mut usage = ai::tests::lanes::day();
        let now = ai::tests::lanes::NOON;
        usage.limits.push(crate::ai::Limit { tool: crate::ai::Tool::Claude, id: "claude".into(), name: None, plan: Some("max".into()), windows: vec![crate::ai::Window { minutes: 300, used: 62.0, resets: Some(now + 7_200_000) }, crate::ai::Window { minutes: 10080, used: 38.0, resets: Some(now + 3 * 86_400_000) }], balance: None, told: now - 60_000 });
        let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let stored = serde_json::json!({ "ai": shown });
        let held = Prefs::resolve(&stored, &[]).holding(crate::settings::Part::Ai);
        for pass in 0..2 {
            for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
                for dark in [false, true] {
                    let mut theme = Theme::new(skin, dark);
                    (theme.bar_gap, theme.bar_height) = (0.0, 0.0);
                    let info = info();
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                    let seen = Seen::of(history);
                    let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let lane_at = |detail: Detail| Lane { id: AI_LANE.into(), blocks: ai::together(&held, Lang::Zh, Some(&usage), now, detail, |source| source == ai::Source::Codex, &theme).unwrap(), ink: theme.ink(AI_LANE) };
                    let full = lane_at(Detail::Full);
                    // (And as a top edge's panel lays it out across, Codex opened.)
                    let laid_across = held.clone().laid_across(true);
                    let across_lane = || Lane { id: AI_LANE.into(), blocks: ai::together(&laid_across, Lang::Zh, Some(&usage), now, Detail::Full, |source| source == ai::Source::Codex, &theme).unwrap(), ink: theme.ink(AI_LANE) };
                    let across_closed = || Lane { id: AI_LANE.into(), blocks: ai::together(&laid_across, Lang::Zh, Some(&usage), now, Detail::Full, |_| false, &theme).unwrap(), ink: theme.ink(AI_LANE) };
                    let across = ai::dock_size(true, 2, true);
                    let down = ai::dock_size(false, 2, true);
                    // Each: its shape, its size, where it is.
                    let widgets: Vec<(Option<Shape>, (f32, f32), (f32, f32))> = vec![
                        (None, (COLUMN_WIDTH, full.height(&theme)), (30.0, 30.0)),
                        (Some(Shape::Across), (across.0 + 40.0, across.1 + 12.0), (420.0, 30.0)),
                        (Some(Shape::Down), (down.0 + 8.0, down.1), (420.0, 140.0)),
                        (Some(Shape::Least), (156.0, 156.0), (560.0, 140.0)),
                        (Some(Shape::Least), (300.0, 240.0), (740.0, 140.0)),
                        (Some(Shape::Least), (72.0, 72.0), (560.0, 320.0)),
                        (Some(Shape::Least), (110.0, 110.0), (560.0, 420.0)),
                        (Some(Shape::Down), (84.0, 250.0), (1080.0, 420.0)),
                    ];
                    let pixels = gfx.draw_offscreen(((width as f32 * px) as u32, (height as f32 * px) as u32), px, |frame| {
                        if let Ok(bitmap) = desktop.bitmap(&frame.dc, px) {
                            unsafe { frame.dc.DrawBitmap(&bitmap, None, 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                        }
                        let behind = desktop.bitmap(&frame.dc, px).ok();
                        let laid: Vec<(Lane, (f32, f32))> = vec![(across_closed(), (30.0, 820.0)), (across_lane(), (30.0, 1040.0))];
                        for (lane, at) in laid {
                            let lanes = vec![lane];
                            let layout = Layout::with_columns(vec![lanes[0].height(&theme)], 1, &theme).widened(lanes[0].wide(&theme));
                            let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                            let picture = crate::ui::render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                            let mut layers = crate::ui::render::PanelLayers::default();
                            let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                        }
                        for (shape, size, at) in &widgets {
                            let lanes = vec![shape.map_or_else(|| lane_at(Detail::Full), |shape| lane_at(Detail::Shape(shape)))];
                            let layout = Layout::with_columns(vec![lanes[0].height(&theme)], 1, &theme).fitted(*size);
                            let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0, Y: at.1 }, desktop.digest, px));
                            let picture = crate::ui::render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                            let mut layers = crate::ui::render::PanelLayers::default();
                            let _ = layers.draw(frame, &picture, windows_numerics::Matrix3x2::translation(at.0, at.1), px);
                        }
                    }).expect("drawn");
                    if pass == 1 {
                        let name = format!("{}-{}.png", match skin { Skin::Glass => "glass", Skin::Fluent => "fluent", Skin::Paper => "paper" }, if dark { "dark" } else { "light" });
                        crate::studio::save_png(&out.join(name), (width as f32 * px) as u32, (height as f32 * px) as u32, &pixels).unwrap();
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }

    /// A day of made-up AI use, for pictures to be shown (nothing in it is anyone's): Claude Code and Codex at work on
    /// their plans' windows, the GLM Coding Plan's, and DeepSeek's balance; three models of Claude's, sessions named as
    /// a Chinese user names them.
    #[cfg(feature = "studio")]
    fn post_usage(now: u64) -> crate::ai::Usage {
        use crate::ai::{Balance, Limit, Tokens, Tool, Window};
        const HOUR: u64 = 3_600_000;
        let today = now - 21 * HOUR;
        let session = |tool: Tool, id: &str, title: &str, folder: &str, model: &str, ago: u64, spent: u64| {
            let mut session: crate::ai::Session = serde_json::from_value(serde_json::json!({
                "tool": tool, "id": id, "title": title, "folder": folder, "model": model, "last": now - ago, "spent": {}
            }))
            .unwrap();
            for back in 0..4u64 {
                session.spent.insert(crate::ai::quarter(now - ago - back * 900_000), spent / (back + 1));
            }
            session
        };
        let tokens = |input, output, cache_read, cache_write, reasoning| Tokens { input, output, cache_read, cache_write, reasoning };
        // (Each quarter hour of the day so far: quiet in the night, busy in the morning and after lunch.)
        let curve = |peak: f64, shift: f64| -> Vec<u64> {
            (0..84).map(|q| {
                let hour = q as f64 / 4.0 + shift;
                let busy = (-(hour - 10.0).powi(2) / 3.0).exp() + 0.8 * (-(hour - 15.0).powi(2) / 2.5).exp() + 0.6 * (-(hour - 20.0).powi(2) / 1.5).exp();
                (peak * busy * (0.85 + 0.3 * ((q * 37 % 11) as f64 / 11.0))) as u64
            }).collect()
        };
        let limit = |tool, plan: Option<&str>, windows, balance| Limit { tool, id: if tool == Tool::Codex { "codex".into() } else if tool == Tool::Claude { "claude".into() } else { String::new() }, name: None, plan: plan.map(String::from), windows, balance, told: now - 60_000 };
        crate::ai::Usage {
            now,
            today,
            spent_today: vec![
                (Tool::Claude, "claude-opus-5-5".into(), tokens(310_000, 420_000, 38_200_000, 1_900_000, 0)),
                (Tool::Claude, "claude-sonnet-5-5".into(), tokens(120_000, 160_000, 9_400_000, 700_000, 0)),
                (Tool::Claude, "claude-haiku-5-5".into(), tokens(60_000, 40_000, 1_300_000, 200_000, 0)),
                (Tool::Codex, "gpt-5.5-codex".into(), tokens(2_100_000, 260_000, 11_800_000, 0, 90_000)),
                (Tool::Codex, "gpt-5.5".into(), tokens(300_000, 40_000, 1_200_000, 0, 20_000)),
                (Tool::Glm, "glm-5".into(), tokens(900_000, 120_000, 4_100_000, 0, 30_000)),
            ],
            days: vec![
                (Tool::Claude, [31_000_000, 44_000_000, 12_000_000, 8_000_000, 39_000_000, 47_000_000, 52_600_000]),
                (Tool::Codex, [9_000_000, 14_000_000, 3_000_000, 2_000_000, 11_000_000, 16_000_000, 15_800_000]),
                (Tool::Glm, [2_000_000, 4_000_000, 1_000_000, 0, 3_000_000, 5_000_000, 5_200_000]),
            ],
            quarters: vec![(Tool::Claude, curve(1_900_000.0, 0.0)), (Tool::Codex, curve(560_000.0, 0.4)), (Tool::Glm, curve(190_000.0, -0.3))],
            sessions: vec![
                session(Tool::Claude, "s1", "重构登录流程", "shop-app", "claude-opus-5-5", 40_000, 2_400_000),
                session(Tool::Codex, "s2", "修复构建脚本", "shop-app", "gpt-5.5-codex", 3 * 60_000, 900_000),
                session(Tool::Claude, "s3", "给首页加深色模式", "my-blog", "claude-sonnet-5-5", 9 * 60_000, 1_300_000),
                session(Tool::Glm, "s4", "整理周报数据", "weekly", "glm-5", 25 * 60_000, 600_000),
                session(Tool::Claude, "s5", "写单元测试", "shop-app", "claude-opus-5-5", 2 * HOUR, 1_800_000),
                session(Tool::Codex, "s6", "检查依赖更新", "my-blog", "gpt-5.5-codex", 3 * HOUR, 400_000),
            ],
            limits: vec![
                limit(Tool::Claude, Some("max"), vec![Window { minutes: 300, used: 46.0, resets: Some(now + 2 * HOUR + 10 * 60_000) }, Window { minutes: 10080, used: 31.0, resets: Some(now + 3 * 24 * HOUR + 5 * HOUR) }], None),
                limit(Tool::Codex, Some("plus"), vec![Window { minutes: 300, used: 23.0, resets: Some(now + 3 * HOUR + 20 * 60_000) }, Window { minutes: 10080, used: 41.0, resets: Some(now + 4 * 24 * HOUR) }], None),
                limit(Tool::Glm, Some("pro"), vec![Window { minutes: 300, used: 18.0, resets: Some(now + HOUR + 45 * 60_000) }, Window { minutes: 43200, used: 27.0, resets: Some(now + 17 * 24 * HOUR) }], None),
                limit(Tool::DeepSeek, None, Vec::new(), Some(Balance { currency: "CNY".into(), amount: Some(86.4), today: Some(3.2), since: None, spent: None })),
            ],
            failed: Vec::new(),
            unkeyed: Vec::new(),
        }
    }

    /// The AI component's pictures for a post: Xiaohongshu's 3:4 pages (1242 by 1656, two pixels a DIP) over the dark
    /// wallpaper the studio's posts are made on, each holding the component as a page shows it, the words put on later
    /// (see the studio's xhs_ai.py): `cargo test --features studio --lib -- --ignored ai_post` writes
    /// `target/studio/xhs-ai/<page>.png`. The use shown is made up (`post_usage`).
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn ai_post() {
        let _device = crate::ui::gfx::held().unwrap();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let (width, height, px) = (1242.0f32, 1656.0f32, 2.0f32);
        let root = env!("CARGO_MANIFEST_DIR");
        let wall = format!("{root}/target/studio/wall-xhs-dark.png");
        let desktop = crate::ui::wallpaper::picture(&wall, (width * px) as u32, (height * px) as u32).expect("wallpaper");
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{root}/target/studio/xhs-ai"));
        std::fs::create_dir_all(&out).unwrap();
        // 21:00 on 2026-11-20 where this PC is (UTC-5): its sessions' times told as of an evening.
        let now = 1_795_226_400_000;
        let usage = post_usage(now);
        let shown = ["ai:today", "ai:claude", "ai:codex", "ai:glm", "ai:deepseek"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        // (A widget's plate, without the panel's bar.)
        let mut theme = Theme::new(Skin::Glass, true);
        (theme.bar_gap, theme.bar_height) = (0.0, 0.0);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let lane_at = |detail: Detail, opened: Option<ai::Source>| Lane { id: AI_LANE.into(), blocks: ai::together(&held, Lang::Zh, Some(&usage), now, detail, |source| Some(source) == opened, &theme).unwrap(), ink: theme.ink(AI_LANE) };
        let dock = ai::dock_size(true, 4, true);
        let down = ai::dock_size(false, 4, true);
        // Each page: what it holds, each its form (none: as in the panel, a source opened), its size, where, how large.
        type Piece = (Option<Shape>, Option<ai::Source>, (f32, f32), (f32, f32), f32);
        // The sizes, all drawn as large, in rows of a grid the page's width (DIPs of the widgets, from its corner):
        // the dock's strip across, a small widget beside a wide one, the dock's strip down beside a large one.
        let sizes = |dock: (f32, f32), down: (f32, f32)| -> Vec<Piece> {
            let (zoom, corner, gap) = (1.4, (84.0, 430.0), 20.0);
            let (wide, middle) = ((1242.0 - 2.0 * 84.0) / zoom, 220.0);
            let at = |x: f32, y: f32| (corner.0 + x * zoom, corner.1 + y * zoom);
            let across = dock.1 + 12.0;
            let (second, third) = (across + gap, across + gap + middle + gap);
            let small = 140.0;
            let thin = down.0 + 8.0;
            vec![
                (Some(Shape::Across), None, (wide, across), at(0.0, 0.0), zoom),
                (Some(Shape::Least), None, (small, middle), at(0.0, second), zoom),
                (Some(Shape::Least), None, (wide - small - gap, middle), at(small + gap, second), zoom),
                (Some(Shape::Down), None, (thin, down.1), at(0.0, third), zoom),
                (Some(Shape::Least), None, (wide - thin - gap, down.1), at(thin + gap, third), zoom),
            ]
        };
        let pages: Vec<(&str, Vec<Piece>)> = vec![
            ("cover", vec![(Some(Shape::Least), None, (520.0, 470.0), (84.0, 640.0), 2.06)]),
            ("sizes", sizes(dock, down)),
            ("limits", vec![(None, Some(ai::Source::Claude), (COLUMN_WIDTH, 0.0), (171.0, 440.0), 2.6)]),
            ("models", vec![(Some(Shape::Least), None, (560.0, 640.0), (117.0, 430.0), 1.8)]),
        ];
        for pass in 0..2 {
            for (name, pieces) in &pages {
                let pixels = gfx
                    .draw_offscreen(((width * px) as u32, (height * px) as u32), px, |frame| {
                        if let Ok(bitmap) = desktop.bitmap(&frame.dc, px) {
                            unsafe { frame.dc.DrawBitmap(&bitmap, None, 1.0, windows::Win32::Graphics::Direct2D::D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
                        }
                        for (shape, opened, size, at, zoom) in pieces {
                            let lanes = vec![shape.map_or_else(|| lane_at(Detail::Full, *opened), |shape| lane_at(Detail::Shape(shape), None))];
                            let layout = match shape {
                                Some(_) => Layout::with_columns(vec![lanes[0].height(&theme)], 1, &theme).fitted(*size),
                                None => Layout::with_columns(vec![lanes[0].height(&theme)], 1, &theme).widened(lanes[0].wide(&theme)),
                            };
                            let behind = desktop.bitmap(&frame.dc, px * zoom).ok();
                            let backdrop = behind.as_ref().map(|bitmap| (bitmap, windows_numerics::Vector2 { X: at.0 / zoom, Y: at.1 / zoom }, desktop.digest, px * zoom));
                            let picture = crate::ui::render::Picture { scene: &scene, lanes: &lanes, layout: &layout, small: None, size: (layout.width(), layout.height()), at: (0.0, 0.0), edge: None, backdrop, frost: 0.4, rough: false };
                            let mut layers = crate::ui::render::PanelLayers::default();
                            let local = windows_numerics::Matrix3x2::scale(*zoom, *zoom) * windows_numerics::Matrix3x2::translation(at.0, at.1);
                            let _ = layers.draw(frame, &picture, local, px * zoom);
                            println!("{name}: {:?} at {at:?}, {:.0} by {:.0} drawn {zoom} times as large", shape, layout.width() * zoom, layout.height() * zoom);
                        }
                    })
                    .expect("drawn");
                if pass == 1 {
                    crate::studio::save_png(&out.join(format!("{name}.png")), (width * px) as u32, (height * px) as u32, &pixels).unwrap();
                }
            }
            // (The first pass draws what the second shows: pictures and plates made on their own threads.)
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }

    /// A panel just laid out holds each lane in its box, its lists given way as far as they give (see `lane_least`),
    /// whatever its screen, skin and edge: an open panel lays itself out anew only as a lane comes, goes or outgrows its
    /// box (see `Opening::overflows`), never at every frame.
    #[test]
    fn a_panel_laid_out_holds_its_lanes() {
        let known: Vec<String> = ["cpu", "gpu:0", "memory", "network", "disk", "processes", "storage", "board", "battery", "devices", "system", "time"].map(String::from).to_vec();
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &known));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(Some(4.2), Some(64), Some(900.0)))]));
        let seen = Seen::of(history);
        for skin in [Skin::Glass, Skin::Paper, Skin::Fluent] {
            let theme = Theme::new(skin, false);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let heights = heights(&scene);
            let lanes: Vec<(&str, crate::ui::arrange::Heights)> = heights.iter().map(|(id, height)| (id.as_str(), *height)).collect();
            let ids: Vec<String> = heights.iter().map(|(id, _)| id.clone()).collect();
            assert!(ids.len() >= 6 && ids.iter().any(|id| id == "processes"), "{ids:?}");
            for (edge, work) in [(crate::settings::Edge::Right, (2560.0, 1400.0)), (crate::settings::Edge::Right, (1280.0, 700.0)), (crate::settings::Edge::Top, (1920.0, 1040.0)), (crate::settings::Edge::Left, (900.0, 1600.0))] {
                let opening = crate::ui::arrange::Opening::new(&theme, edge, &lanes, wide(&scene), crate::ui::forms::shows(&scene), work, None, 1.0, crate::ui::arrange::Want::Itself, seen.clone());
                assert!(opening.lays_out(&ids));
                assert!(!opening.overflows(|id, seen, detail| lane_least(&scene, id, seen, detail)), "{skin:?} {edge:?} {work:?}");
            }
        }
    }

    /// Every part of the AI component draws in any room it is given, down to none (a widget sized small lays its lanes
    /// out as narrow as that leaves them): a window's mark of the time gone by kept within its bar however short.
    #[test]
    fn every_part_of_the_ai_component_draws_however_narrow() {
        let theme = Theme::new(Skin::Glass, false);
        let (info, prefs) = (info(), Prefs::default());
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let (usage, now) = (ai::tests::lanes::accounts(), ai::tests::lanes::NOON);
        let held = Prefs::resolve(&ai::tests::found_here(), &[]).holding(crate::settings::Part::Ai);
        let mut blocks: Vec<Block> = ["ai:today", "ai:claude", "ai:codex", "ai:qwen", "ai:deepseek", "ai:glm", "ai:kimi", "ai:minimax"]
            .into_iter()
            .flat_map(|id| [false, true].map(|open| ai::lane_of(id, &prefs, Lang::Zh, Some(&usage), now, Some(open)).unwrap()))
            .flatten()
            .collect();
        blocks.extend(ai::today_card(Lang::Zh, Some(&usage)));
        blocks.extend(ai::sessions_card(&held, Lang::Zh, Some(&usage), now));
        let ai_blocks: Vec<&ai::AiBlock> = blocks.iter().filter_map(|block| if let Block::Ai(block) = block { Some(block) } else { None }).collect();
        assert!(ai_blocks.iter().any(|block| matches!(block, ai::AiBlock::Windows(windows) if windows.iter().any(|window| window.gone.is_some()))));
        for block in ai_blocks {
            for quarter in 0..=1200 {
                let width = quarter as f32 * 0.25;
                ai::paint(&Nothing, &scene, theme.ink("ai:codex"), block, (12.0, 0.0, width), &|_| {}, &mut Vec::new());
            }
        }
        // (And in a widget too small for all of it, at every size, in each form it takes.)
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        for w in (0..=1200).step_by(7) {
            for h in (0..=900).step_by(9) {
                ai::paint_shaped(&Nothing, &scene, theme.ink(AI_LANE), (dock, &[0.0, 0.5, 1.0], rich), (0.0, 0.0, w as f32, h as f32), &mut Vec::new());
            }
        }
    }

    /// The AI component is one lane, on one plate, where its first module is: what every source spent today, then each
    /// source in its order, its head telling what it spent today, each set apart from the one before, and the sessions
    /// of those shown at its foot. In a widget too small for all of it, its shape alone.
    #[test]
    fn the_ai_component_is_one_lane_on_one_plate() {
        let theme = Theme::new(Skin::Glass, false);
        let mut prefs = Prefs::default();
        prefs.modules = ["cpu", "ai:today", "gpu", "ai:claude", "memory"].map(|id| super::super::prefs::ModuleEntry { id: id.into(), on: id != "memory", items: Default::default() }).to_vec();
        assert_eq!(lane_ids(&prefs), ["cpu", AI_LANE, "gpu"]);
        let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let blocks = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Full, |source| source == ai::Source::Codex, &theme).unwrap();
        let told: Vec<String> = blocks.iter().map(told_ai).collect();
        assert_eq!(told, ["head AI 用量", "today", "apart", "Claude 10 万 Some(false)", "apart", "ChatGPT 10 万 Some(true)", "windows", "models", "pairs", "sessions", "at work 1 of 3"]);
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        assert!(matches!(shaped.as_slice(), [Block::Ai(ai::AiBlock::Shaped { shape: Shape::Least, dock, .. })] if dock.slots.len() == 2 && dock.working == 1));
        // (None of its modules on: no lane.)
        assert!(ai::together(&Prefs::default(), Lang::Zh, Some(&usage), now, Detail::Full, |_| false, &theme).is_none());
    }

    /// What a block of the AI component's lane tells, in a word or a few (see `the_ai_component_is_one_lane_on_one_plate`).
    fn told_ai(block: &Block) -> String {
        match block {
            Block::Head { title, .. } => format!("head {title}"),
            Block::Room(_) => "apart".into(),
            Block::Ai(ai::AiBlock::Head { title, aside, opened, .. }) => format!("{title} {aside} {opened:?}"),
            Block::Ai(ai::AiBlock::Working { at_work, today }) => format!("at work {at_work} of {today}"),
            Block::Ai(block) => block.kind().into(),
            _ => "other".into(),
        }
    }

    /// The AI component opened from a top edge lies across it, low and wide: what every source spent today with the
    /// sessions at work under it, beside each source's head and limits; a source opened tells what it spent by kind, by
    /// model and its sessions side by side under them, each under its mark; more sources than fit side by side go on in
    /// a row under them. Its panel is laid out as wide as that, and lower than the component is down a side, each head
    /// opening and closing where it is drawn.
    #[test]
    fn the_ai_component_lies_across_a_top_edge() {
        let theme = Theme::new(Skin::Glass, false);
        let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let lane_of = |prefs: &Prefs| Lane { id: AI_LANE.into(), blocks: ai::together(prefs, Lang::Zh, Some(&usage), now, Detail::Full, |source| source == ai::Source::Codex, &theme).unwrap(), ink: theme.ink(AI_LANE) };
        let (down, across) = (lane_of(&held), lane_of(&held.clone().laid_across(true)));
        let [Block::Across(rows)] = across.blocks.as_slice() else { panic!("not laid out across") };
        let told: Vec<Vec<(String, Vec<String>)>> = rows.iter().map(|row| row.iter().map(|part| (part.id.clone(), part.blocks.iter().map(told_ai).collect())).collect()).collect();
        let part = |id: &str, blocks: &[&str]| (id.to_string(), blocks.iter().map(|block| block.to_string()).collect::<Vec<_>>());
        assert_eq!(
            told,
            [
                vec![part("ai:today", &["head AI 用量", "today", "at work 1 of 3"]), part("ai:claude", &["Claude 10 万 Some(false)"]), part("ai:codex", &["ChatGPT 10 万 Some(true)", "windows"])],
                vec![part("ai:codex.pairs", &["今日构成  None", "pairs"]), part("ai:codex.models", &["模型  None", "models"]), part("ai:codex.sessions", &["会话  None", "sessions"])],
            ]
        );
        // As wide as three parts side by side, laid out so from a top edge, and lower than down a side.
        let wide = across.wide(&theme);
        assert_eq!((down.wide(&theme), wide), (0.0, 2.0 * theme.pad_x + 3.0 * ACROSS_COLUMN + 2.0 * ACROSS_GAP));
        let (layout, zoom) = crate::ui::arrange::arrange(&theme, crate::settings::Edge::Top, vec![across.height(&theme)], wide, (2560.0, 1400.0), None, 1.0, None);
        assert_eq!((layout.lanes()[0].w, zoom), (wide, 1.0));
        assert!(across.height(&theme) < down.height(&theme) * 0.75, "{} across, {} down", across.height(&theme), down.height(&theme));
        // Each source's head opens and closes it where it is drawn: side by side, one part's width apart.
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let hits = paint(&Nothing, &scene, &[across], &layout, Pass::Content);
        let heads: Vec<(f32, f32, f32)> = [ai::Source::Claude, ai::Source::Codex].map(|source| hits.iter().find(|hit| hit.4 == Hit::Ai(source)).map(|hit| (hit.0, hit.1, hit.2)).unwrap()).to_vec();
        let lane = layout.lanes()[0];
        let left = lane.x + theme.pad_x;
        assert_eq!(heads, [(left + ACROSS_COLUMN + ACROSS_GAP, lane.y + theme.pad_top, ACROSS_COLUMN), (left + 2.0 * (ACROSS_COLUMN + ACROSS_GAP), lane.y + theme.pad_top, ACROSS_COLUMN)]);
        // More sources than fit side by side: the rest in a row under them.
        let many = ["ai:today", "ai:claude", "ai:codex", "ai:qwen", "ai:kimi", "ai:glm"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": many }), &[]).holding(crate::settings::Part::Ai).laid_across(true);
        let blocks = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Full, |_| false, &theme).unwrap();
        let [Block::Across(rows)] = blocks.as_slice() else { panic!("not laid out across") };
        let ids: Vec<Vec<&str>> = rows.iter().map(|row| row.iter().map(|part| part.id.as_str()).collect()).collect();
        assert_eq!(ids, [vec!["ai:today", "ai:claude", "ai:codex", "ai:qwen"], vec!["ai:kimi", "ai:glm"]]);
        // A provider whose key is not set: the line saying so pressed where it is drawn, down a side and across.
        let usage = ai::tests::lanes::accounts();
        let keyless = Prefs::resolve(&ai::tests::found(&["ai:today", "ai:minimax"]), &[]).holding(crate::settings::Part::Ai);
        for prefs in [keyless.clone(), keyless.laid_across(true)] {
            let lane = Lane { id: AI_LANE.into(), blocks: ai::together(&prefs, Lang::Zh, Some(&usage), now, Detail::Full, |_| false, &theme).unwrap(), ink: theme.ink(AI_LANE) };
            let edge = if prefs.across { crate::settings::Edge::Top } else { crate::settings::Edge::Right };
            let (layout, _) = crate::ui::arrange::arrange(&theme, edge, vec![lane.height(&theme)], lane.wide(&theme), (2560.0, 1400.0), None, 1.0, None);
            let scene = Scene { prefs: &prefs, ..scene };
            let hits = paint(&Nothing, &scene, &[lane], &layout, Pass::Content);
            assert!(hits.iter().any(|hit| hit.4 == Hit::AiKey(ai::Source::MiniMax)), "across: {}", prefs.across);
        }
    }

    /// The AI component's widget too small for all of it: the dock's strip across or down where the dock fits it, else
    /// today's figure over each source's ring, roomier with the sessions at work, and today's figure alone where the
    /// rings do not fit; each spot where the pointer shows its card beside it, within the widget.
    #[test]
    fn the_ai_widget_too_small_shows_the_docks_strip_or_as_near_a_square() {
        let theme = Theme::new(Skin::Glass, false);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let prefs = Prefs::default();
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let slot = |source| ai::Slot { flag: None, faint: false, left: false, source, used: Some(0.4), figure: "40%".into(), label: String::new(), resets: String::new(), windows: Vec::new() };
        let dock = ai::Dock { today: Some("20 万".into()), slots: vec![slot(ai::Source::Claude), slot(ai::Source::Codex)], at_work: vec![ai::Source::Codex], working: 1 };
        let rich = ai::Rich::default();
        use ai::{Source, Spot};
        let every = [Spot::Today, Spot::Ring(Source::Claude), Spot::Ring(Source::Codex), Spot::Sessions].map(Hit::AiSlot).to_vec();
        let rings = [Spot::Today, Spot::Ring(Source::Claude), Spot::Ring(Source::Codex)].map(Hit::AiSlot).to_vec();
        let spots = |shape: Shape, size: (f32, f32)| {
            let mut hits = Vec::new();
            ai::paint_shaped(&Nothing, &scene, theme.ink(AI_LANE), (&dock, &[0.2, 0.6, 1.0], &rich), (30.0, 40.0, size.0, size.1), &mut hits);
            for &(x, y, w, h, _) in &hits {
                assert!(x >= 30.0 - 1e-3 && y >= 40.0 - 1e-3 && x + w <= 30.0 + size.0 + 1e-3 && y + h <= 40.0 + size.1 + 1e-3, "{shape:?} {size:?}: {:?}", (x, y, w, h));
            }
            hits.into_iter().map(|(.., hit)| hit).collect::<Vec<_>>()
        };
        let (across, down) = (ai::dock_size(true, 2, true), ai::dock_size(false, 2, true));
        assert_eq!(spots(Shape::Across, across), every);
        assert_eq!(spots(Shape::Down, (down.0 + 20.0, down.1)), every);
        // (A little narrower than designed: the strip, its slots narrower. The dock not fitting it: as near a square as
        // it is.)
        assert_eq!(spots(Shape::Across, (across.0 - 60.0, across.1)), every);
        assert_eq!(spots(Shape::Down, (down.0, down.1 - 40.0)), rings);
        assert_eq!(spots(Shape::Least, (156.0, 156.0)), rings);
        assert_eq!(spots(Shape::Least, (300.0, 240.0)), every);
        // (Today's figure first, the sources' turned to after it, by the wheel or its dots.)
        assert_eq!(spots(Shape::Least, (72.0, 72.0)), [Hit::AiSlot(Spot::Today), Hit::AiPage(0), Hit::AiPage(1), Hit::AiPage(2), Hit::AiPages(3, true)]);
    }

    /// The AI component's widget, at every size from the least to large, in every look and both languages, writes no
    /// words over others: what each source spent by model, as near a square with its rings over the lists (the owner
    /// saw a model's name and its figure written over each other, the list in half its ring's room), and everything
    /// else it tells.
    #[test]
    fn the_ai_widget_writes_no_words_over_others() {
        use crate::ui::morph::Recorder;
        let mut over = Vec::new();
        for (skin, lang) in [(Skin::Glass, Lang::Zh), (Skin::Fluent, Lang::En), (Skin::Paper, Lang::Zh)] {
            let theme = Theme::new(skin, true);
            let info = info();
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
            let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
            let shaped = ai::together(&held, lang, Some(&usage), now, Detail::Shape(Shape::Across), |_| false, &theme).unwrap();
            let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
            for w in (60..=1000).step_by(7) {
                for h in (40..=900).step_by(7) {
                    let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
                    ai::paint_shaped(&recorder, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, w as f32, h as f32), &mut Vec::new());
                    let words: Vec<(String, (f32, f32, f32, f32))> = recorder.parts().iter().flat_map(|part| part.words()).collect();
                    for (at, (one, a)) in words.iter().enumerate() {
                        // (Over each other more than a DIP across, and more than a few down: the boxes of two lines one
                        // under another reach a little into each other.)
                        if let Some((other, b)) = words[at + 1..].iter().find(|(_, b)| a.0.max(b.0) + 1.0 < (a.0 + a.2).min(b.0 + b.2) && a.1.max(b.1) + 4.0 < (a.1 + a.3).min(b.1 + b.3)) {
                            over.push(format!("{skin:?} {w} by {h}: {one:?} {a:?} over {other:?} {b:?}"));
                        }
                    }
                }
            }
        }
        // (Told apart by what is written over what, wherever it is.)
        let mut kinds: Vec<String> = Vec::new();
        for line in &over {
            let quoted: Vec<&str> = line.split('"').collect();
            let said: String = format!("{} / {}", quoted.get(1).unwrap_or(&""), quoted.get(3).unwrap_or(&"")).chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
            if !kinds.iter().any(|kind| kind.ends_with(&said)) {
                kinds.push(format!("{line} :: {said}"));
            }
        }
        assert!(over.is_empty(), "{} words over others, {} kinds, the first of each: {:#?}", over.len(), kinds.len(), &kinds[..kinds.len().min(30)]);
    }

    /// The AI component's widget sized a DIP at a time, wider at several heights and taller at several widths: wherever
    /// it is laid out alike (`ai::arranged`), it draws the same parts, each no more than a few DIPs from where it was;
    /// where any of them would leap, or come or go, it is laid out otherwise, and a widget turns into that as into
    /// another form (see `widget::Readings::show`). (Laid out otherwise without a turn, its parts leapt as the owner
    /// sized it, unlike any other widget's.)
    #[test]
    fn the_ai_widget_is_laid_out_otherwise_wherever_its_parts_would_leap() {
        use crate::ui::morph::Recorder;
        let mut forms = std::collections::HashSet::new();
        let mut leaps = Vec::new();
        for (skin, lang) in [(Skin::Glass, Lang::Zh), (Skin::Fluent, Lang::En)] {
        let theme = Theme::new(skin, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let shaped = ai::together(&held, lang, Some(&usage), now, Detail::Shape(Shape::Across), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        let told = (dock, mounted.as_slice(), rich.as_ref());
        let ink = theme.ink(AI_LANE);
        // How it is laid out `w` by `h`, and where each of its parts is drawn, by their names, in the order drawn.
        let drawn = |(w, h): (f32, f32)| {
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            ai::paint_shaped(&recorder, &scene, ink, told, (0.0, 0.0, w, h), &mut Vec::new());
            let mut parts: Vec<(String, (f32, f32, f32, f32))> = recorder.parts().iter().filter_map(|part| Some((part.key.clone()?, part.extent()?))).collect();
            parts.sort_by(|a, b| a.0.cmp(&b.0));
            (ai::arranged(&Nothing, &scene, ink, told, (0.0, 0.0, w, h)), parts)
        };
        // (As far as a part moves at most for a DIP the widget is sized by, laid out alike: a part in the middle of it
        // half a DIP, one at its far end one, today's figure growing with it a little more.)
        const LEAP: f32 = 3.0;
        let paths: Vec<Vec<(f32, f32)>> = [50.0, 84.0, 106.0, 160.0, 240.0, 400.0, 613.0]
            .into_iter()
            .map(|h| (60..=1000).map(|w| (w as f32, h)).collect())
            .chain([110.0, 200.0, 320.0, 500.0, 761.0, 830.0].into_iter().map(|w| (40..=900).map(|h| (w, h as f32)).collect()))
            .collect();
        for path in paths {
            let mut last = drawn(path[0]);
            for (n, &size) in path.iter().enumerate().skip(1) {
                let now = drawn(size);
                forms.insert(format!("{:?}", now.0.as_ref().map(std::mem::discriminant)));
                if now.0 == last.0 {
                    let names = |parts: &[(String, (f32, f32, f32, f32))]| parts.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
                    if names(&now.1) != names(&last.1) {
                        leaps.push(format!("{skin:?} {:?} -> {size:?}, {:?}: parts {:?} -> {:?}", path[n - 1], now.0, names(&last.1), names(&now.1)));
                    } else if let Some(((name, was), (_, is))) = last.1.iter().zip(&now.1).find(|((_, was), (_, is))| (was.0 - is.0).abs().max((was.1 - is.1).abs()).max((was.2 - is.2).abs()).max((was.3 - is.3).abs()) > LEAP) {
                        leaps.push(format!("{skin:?} {:?} -> {size:?}, {:?}: {name} {was:?} -> {is:?}", path[n - 1], now.0));
                    }
                }
                last = now;
            }
        }
        }
        // (Sized so, it takes more than a few of its forms.)
        assert!(forms.len() >= 5, "{forms:?}");
        assert!(leaps.is_empty(), "{} leaps, the first: {:#?}", leaps.len(), &leaps[..leaps.len().min(12)]);
    }

    /// The AI component's widget shows more the larger it is made, each form drawn only a little larger than designed
    /// (see `ai::paint_shaped`). Sized as the owner sized it (830 by 400), no spot of it as tall as it:
    /// it was the dock's strip stretched to fill it, its spots as tall as the widget and far apart, and nothing more.
    /// Made taller, what each source spent by model, then its sessions a row at a time, never its sessions without what
    /// was spent by model, all of it within the widget. A strip made wider, and the dock down a side made taller, its
    /// spots kept together in the middle and no farther apart than so far, each slot down telling each of its windows.
    /// As near a square, its rings side by side. Tall and narrow, its parts one over another with their limits.
    #[test]
    fn the_ai_widget_shows_more_as_it_is_made_larger() {
        let theme = Theme::new(Skin::Glass, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Across), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        let spots = |size: (f32, f32)| {
            let mut hits = Vec::new();
            ai::paint_shaped(&Nothing, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, size.0, size.1), &mut hits);
            hits.into_iter().filter(|hit| matches!(hit.4, Hit::AiSlot(_))).map(|(x, y, w, h, _)| (x, y, w, h)).collect::<Vec<_>>()
        };
        // As the owner sized it: no spot as tall as it, its parts side by side fitting it.
        assert!(spots((830.0, 400.0)).iter().all(|spot| spot.3 < 200.0), "{:?}", spots((830.0, 400.0)));
        assert!(ai::board_of(rich, &theme, Lang::Zh, (830.0, 400.0)).is_some());
        // Made taller: what each source spent by model, then its sessions, all within it.
        let told = |h: f32| {
            let board = ai::board_of(rich, &theme, Lang::Zh, (830.0, h))?;
            let blocks: Vec<&Block> = board.lanes().flat_map(|lane| &lane.blocks).collect();
            let models = blocks.iter().any(|block| matches!(block, Block::Ai(ai::AiBlock::Models(_))));
            let sessions: usize = blocks.iter().map(|block| if let Block::Ai(ai::AiBlock::Sessions(rows)) = block { rows.len() } else { 0 }).sum();
            let tall = board.tall();
            assert!(tall <= h - theme.pad_top - theme.pad_bottom + 1e-3, "{h}: {tall}");
            Some((models, sessions))
        };
        let grown: Vec<(bool, usize)> = (150..=900).step_by(10).filter_map(|h| told(h as f32)).collect();
        assert!(grown.windows(2).all(|pair| pair[0].0 <= pair[1].0 && pair[0].1 <= pair[1].1), "{grown:?}");
        assert!(grown.iter().all(|&(models, sessions)| models || sessions == 0), "{grown:?}");
        assert_eq!((grown[0], *grown.last().unwrap()), ((false, 0), (true, 3)), "{grown:?}");
        // A strip made wider, and the dock down made taller: its spots together in the middle.
        let together = |spots: &[(f32, f32, f32, f32)], across: bool, (w, h): (f32, f32), most: f32| {
            let (start, end) = if across { (spots[0].0, w - spots[3].0 - spots[3].2) } else { (spots[0].1, h - spots[3].1 - spots[3].3) };
            assert!((start - end).abs() < 1e-3, "{start} {end}");
            for pair in spots.windows(2) {
                let apart = if across { pair[1].0 - pair[0].0 - pair[0].2 } else { pair[1].1 - pair[0].1 - pair[0].3 };
                assert!((0.0..=most + 1e-3).contains(&apart), "{apart}");
            }
        };
        let strip = spots((1400.0, 84.0));
        assert_eq!(strip.len(), 4);
        assert!(strip.iter().all(|spot| spot.3 <= ai::BAR_HEIGHT));
        together(&strip, true, (1400.0, 84.0), ai::STRIP_GAP);
        let down = spots((110.0, 900.0));
        together(&down, false, (110.0, 900.0), ai::DOWN_GAP);
        // (Each slot taller, telling the windows of the source with the most of them.)
        assert!(down[2].3 > 92.0, "{down:?}");
        // As near a square: its rings side by side, not one over another, in every way it lays out so.
        for w in (300..=900).step_by(10) {
            for h in (200..=900).step_by(10) {
                for plan in 0..4 {
                    let mut hits = Vec::new();
                    if ai::paint_least(&Nothing, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, w as f32, h as f32), (plan, false), &mut hits).is_some() {
                        let rings: Vec<f32> = hits.iter().filter(|hit| matches!(hit.4, Hit::AiSlot(ai::Spot::Ring(_)))).map(|hit| hit.1).collect();
                        assert!(rings.windows(2).all(|pair| pair[0] == pair[1]), "{w} by {h}, {plan}: {rings:?}");
                    }
                }
            }
        }
        // Tall and narrow: its parts one over another, with their limits, within it.
        let column = ai::column_of(rich, &theme, Lang::Zh, (320.0, 680.0)).expect("one over another");
        assert!(column.blocks.iter().any(|block| matches!(block, Block::Ai(ai::AiBlock::Windows(_)))));
        assert!(column.height(&theme) <= 680.0);
    }

    /// The AI component's widget tells what each source spent by model before its sessions at every size (the owner's
    /// choice), and wide and low its rings, not today's figure alone. As the owner sized it, 761 by 613, as near a square,
    /// it listed its sessions under its rings and told nothing of what was spent by model; 500 by 203, it gave its rings
    /// no room under the head and showed today's figure alone. Made larger, wider or taller, it tells no less: what was
    /// spent by model never gone, and never fewer things told while it is so (a little narrower than the dock's strip, 530
    /// by 95, it showed today's figure alone, where 562 by 70 showed the strip, and a little taller than the strip as near
    /// a square it told less than the strip). Too small for every source, it turns through them (see
    /// `the_ai_widget_too_small_for_its_sources_turns_through_them`): made larger, it holds them all before it tells
    /// more of one.
    #[test]
    fn the_ai_widget_tells_its_models_before_its_sessions() {
        let theme = Theme::new(Skin::Glass, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let shown = ["ai:today", "ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        let models: Vec<&str> = rich.parts.iter().filter_map(|part| match &part.models {
            Some(ai::AiBlock::Models(rows)) => Some(rows.iter().map(|row| row.0.as_str())),
            _ => None,
        }).flatten().collect();
        let sessions: Vec<&str> = rich.sessions.iter().map(|row| row.0.as_str()).collect();
        assert!(!models.is_empty() && !sessions.is_empty());
        // (Sessions at work, as the owner's were.)
        let mut dock = ai::Dock { working: 2, ..dock.clone() };
        // (And a source with a balance, as the owner's three were.)
        dock.slots.push(ai::Slot { flag: None, faint: false, left: false, source: ai::Source::DeepSeek, used: None, figure: "$4.3".into(), label: "余额".into(), resets: String::new(), windows: Vec::new() });
        let dock = &dock;
        let drawn = |size: (f32, f32)| {
            let said = Said::default();
            let mut hits = Vec::new();
            ai::paint_shaped(&said, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, size.0, size.1), &mut hits);
            let texts = said.0.into_inner();
            let rings = hits.iter().filter(|hit| matches!(hit.4, Hit::AiSlot(ai::Spot::Ring(_)))).count();
            let told = texts.iter().filter(|text| !text.trim().is_empty()).count();
            // (Its sources all shown: not turned through, and not today's figure alone.)
            let turned = hits.iter().any(|hit| matches!(hit.4, Hit::AiPages(..)));
            let every = !turned && (rings > 0 || dock.slots.iter().any(|slot| texts.iter().any(|text| text == slot.source.name(Lang::Zh))));
            (models.iter().any(|name| texts.iter().any(|text| text == name)), sessions.iter().any(|title| texts.iter().any(|text| text == title)), rings, told, every)
        };
        // As the owner sized it: what was spent by model, and then its sessions.
        assert_eq!(drawn((761.0, 613.0)).0, true, "{:?}", drawn((761.0, 613.0)));
        // Wide and low: its rings.
        assert_eq!(drawn((500.0, 203.0)).2, dock.slots.len());
        assert_eq!(drawn((530.0, 95.0)).2, dock.slots.len());
        let sizes: Vec<(f32, f32)> = (60..=1300).step_by(20).flat_map(|w| (40..=950).step_by(15).map(move |h| (w as f32, h as f32))).collect();
        let all: std::collections::HashMap<(u32, u32), (bool, bool, usize)> = sizes
            .iter()
            .map(|&(w, h)| {
                let (models, sessions, _, told, every) = drawn((w, h));
                assert!(models || !sessions, "{w} by {h}: its sessions without what was spent by model");
                ((w as u32, h as u32), (every, models, told))
            })
            .collect();
        for (&(w, h), &says) in &all {
            for larger in [(w + 20, h), (w, h + 15)] {
                if let Some(&more) = all.get(&larger) {
                    assert!(more >= says, "{w} by {h} tells {says:?}, {larger:?} larger tells {more:?}");
                }
            }
        }
    }

    /// What is kept at hand shown by a picture alone (no name with it) is told apart from others of its kind: one shown
    /// by a picture others of its kind share (a folder, a file shown by its kind's icon, a picture saved with no thumbnail
    /// to be had, a shortcut to a folder) carries a tag of its name's first two characters (the user's folders and
    /// documents all looked the same on the edge's rail, and two documents of a kind with thumbnails, saved without one,
    /// still did); a file shown by its own thumbnail, a program by its icon, and one named beside its picture, none.
    #[test]
    fn what_is_kept_at_hand_shown_alone_is_told_apart() {
        assert_eq!(tag_of("项目资料"), "项目");
        assert_eq!(tag_of("预算 2027"), "预算");
        assert_eq!(tag_of("2027 年预算"), "年预");
        assert_eq!(tag_of("Downloads"), "Do");
        assert_eq!(tag_of("tax returns 2026"), "TR");
        assert_eq!(tag_of("my-notes"), "MN");
        assert_eq!(tag_of("2027"), "20");
        use windows::core::{Interface, HSTRING};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        crate::station::thumbs::start(|| {});
        let dir = crate::settings::local_dir().join("kept-at-hand");
        let _ = std::fs::remove_dir_all(&dir);
        let folder = dir.join("项目资料");
        std::fs::create_dir_all(&folder).unwrap();
        let kind = dir.join("周报.glancetest");
        std::fs::write(&kind, b"").unwrap();
        // (A picture with a thumbnail, and one of the same kind with none to be had.)
        let (photo, blank) = (dir.join("海边.bmp"), dir.join("空白.bmp"));
        // (A bitmap 64 × 48, rows bottom first: a hill under a sky.)
        let (w, h) = (64u32, 48u32);
        let mut bitmap = Vec::new();
        bitmap.extend_from_slice(b"BM");
        bitmap.extend_from_slice(&(54 + w * h * 3).to_le_bytes());
        bitmap.extend_from_slice(&[0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
        bitmap.extend_from_slice(&w.to_le_bytes());
        bitmap.extend_from_slice(&h.to_le_bytes());
        bitmap.extend_from_slice(&[1, 0, 24, 0]);
        bitmap.extend_from_slice(&[0; 24]);
        for row in 0..h {
            for _ in 0..w {
                bitmap.extend_from_slice(if row < 26 { &[80, 140, 70] } else { &[230, 180, 120] });
            }
        }
        std::fs::write(&photo, bitmap).unwrap();
        std::fs::write(&blank, b"").unwrap();
        let link = dir.join("项目.lnk");
        unsafe {
            let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shortcut.SetPath(&HSTRING::from(folder.as_os_str())).unwrap();
            shortcut.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(link.as_os_str()), true).unwrap();
        }
        let theme = Theme::new(Skin::Glass, true);
        let said = |target: &std::path::Path, name: &str, named: bool| {
            let said = Said::default();
            paint_app(&said, &theme, name, &target.to_string_lossy(), 0.0, 0.0, 36.0, named);
            said.0.into_inner()
        };
        // (Looked at, and the thumbnail made, on threads of their own: asked again till they are.)
        let began = std::time::Instant::now();
        while crate::station::thumbs::thumbnail(&photo, APP_PIXELS).is_none() && began.elapsed() < std::time::Duration::from_secs(20) {
            let _ = crate::station::thumbs::thumbnail(&blank, APP_PIXELS);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // (Its tag among what is drawn: the mark of its kind is drawn with words too, where its icon is not made yet.)
        let tagged = |target: &std::path::Path, name: &str, named: bool| said(target, name, named).contains(&tag_of(name));
        assert!(tagged(&folder, "项目资料", false) && tagged(&kind, "周报", false) && tagged(&blank, "空白", false) && tagged(&link, "项目", false));
        assert!(!tagged(&photo, "海边", false), "shown by its thumbnail");
        for (target, name) in [(&folder, "项目资料"), (&kind, "周报"), (&blank, "空白"), (&link, "项目")] {
            assert!(!tagged(target, name, true), "{name}: named beside");
        }
        assert!(said(std::path::Path::new(r"C:\Windows\notepad.exe"), "Notepad", false).iter().all(|text| text != "No"));
        // (Too small for one: none.)
        let small = Said::default();
        paint_app(&small, &theme, "项目资料", &folder.to_string_lossy(), 0.0, 0.0, TAG_LEAST - 1.0, false);
        assert!(small.0.into_inner().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The AI component's widget too small for any form that holds every source shows today's figure and as many
    /// sources' rings as fit beside it, the rest turned round to by the wheel, a source a notch (past the last, the first
    /// again, and back from the first to the last: it stopped at the last, and the owner asked for them to go on round),
    /// and dots telling which are shown of how many, a press on one turning to it. A source's ring shows its card as the
    /// pointer rests on it. As the owner sized it, 379 by 106 with three sources, it showed today's figure alone, then a
    /// source whole a page at a time: it holds all three, as a strip. Made larger, it tells no less; holding them all, it
    /// shows no dots and the wheel turns nothing. Too small for more than one figure, today's is the first page and the
    /// sources' come after it (with today shown, it showed that alone and turned to none).
    #[test]
    fn the_ai_widget_too_small_for_its_sources_turns_through_them() {
        let theme = Theme::new(Skin::Glass, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let shown = ["ai:today", "ai:claude", "ai:codex", "ai:deepseek"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        assert_eq!(dock.slots.len(), 3);
        let titles: Vec<String> = dock.slots.iter().map(|slot| slot.source.name(Lang::Zh).to_string()).collect();
        let drawn = |size: (f32, f32), scrolls: Scrolls| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls, tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let said = Said::default();
            let mut hits = Vec::new();
            ai::paint_shaped(&said, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, size.0, size.1), &mut hits);
            (said.0.into_inner(), hits)
        };
        // The sources whose rings are drawn (each with its card under the pointer), from the left.
        let rings = |hits: &[HitBox]| -> Vec<usize> {
            let mut drawn: Vec<(f32, usize)> = hits
                .iter()
                .filter_map(|hit| match hit.4 {
                    Hit::AiSlot(ai::Spot::Ring(source)) => Some((hit.0, dock.slots.iter().position(|slot| slot.source == source)?)),
                    _ => None,
                })
                .collect();
            drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
            drawn.into_iter().map(|(_, at)| at).collect()
        };
        // As the owner sized it: every source beside today's, none turned to.
        let (texts, hits) = drawn((379.0, 106.0), Scrolls::default());
        assert_eq!(rings(&hits), [0, 1, 2], "{texts:?}");
        assert!(texts.iter().any(|text| text == "今日") && !hits.iter().any(|hit| matches!(hit.4, Hit::AiPages(..))), "{texts:?}");
        // Narrower: today's and two of them, the third turned to by the wheel; its dots, each to be pressed.
        const NARROW: (f32, f32) = (260.0, 80.0);
        let (texts, hits) = drawn(NARROW, Scrolls::default());
        assert_eq!(rings(&hits), [0, 1], "{texts:?}");
        assert!(texts.iter().any(|text| text == "今日"), "{texts:?}");
        assert!(hits.iter().any(|hit| hit.4 == Hit::AiPages(3, false)), "turned round");
        assert_eq!(hits.iter().filter(|hit| matches!(hit.4, Hit::AiPage(_))).count(), 3);
        // A notch of the wheel over it: the next source first, and the next, then the first again; and back, the last.
        let mut scrolls = Scrolls::default();
        let over: Vec<Hit> = under(&hits, (150.0, 40.0)).map(|hit| hit.4).collect();
        for (notch, (delta, first)) in [(-120, 1), (-120, 2), (-120, 0), (-120, 1), (120, 0), (120, 2), (120, 1)].into_iter().enumerate() {
            assert!(wheel(&mut scrolls, &over, delta, false));
            // (Its slide done.)
            while scrolls.ease(1.0 / 60.0, crate::panel::SCROLL_EASE) {}
            let (_, hits) = drawn(NARROW, scrolls);
            assert_eq!(rings(&hits), [first, (first + 1) % 3], "notch {notch}");
        }
        // Halfway from the last on to the first: the last going, the first and the second coming in after it.
        let mut scrolls = Scrolls::default();
        scrolls.hold(List::AiSources, 2.5 * PAGE, f32::MAX);
        let (_, hits) = drawn(NARROW, scrolls);
        assert_eq!(rings(&hits), [2, 0, 1]);
        // The smallest: today's figure, then each source's, then today's again.
        let (texts, hits) = drawn((120.0, 80.0), Scrolls::default());
        assert!(texts.iter().any(|text| text == "今日"), "{texts:?}");
        assert!(hits.iter().any(|hit| hit.4 == Hit::AiPages(4, true)));
        let over: Vec<Hit> = under(&hits, (60.0, 40.0)).map(|hit| hit.4).collect();
        let mut scrolls = Scrolls::default();
        for slot in dock.slots.iter().map(Some).chain([None]) {
            assert!(wheel(&mut scrolls, &over, -120, false));
            while scrolls.ease(1.0 / 60.0, crate::panel::SCROLL_EASE) {}
            let (texts, _) = drawn((120.0, 80.0), scrolls);
            match slot {
                Some(slot) => assert!(texts.iter().any(|text| text.starts_with(slot.source.name(Lang::Zh))) && texts.contains(&slot.figure), "{texts:?}"),
                None => assert!(texts.iter().any(|text| text == "今日"), "{texts:?}"),
            }
        }
        // Made larger, it tells no less (wider, sources side by side; taller, when each window starts again, then what
        // was spent by model), and holds them all before it tells more of one: once it does, it is not turned through.
        let told = |size: (f32, f32)| {
            let (texts, hits) = drawn(size, Scrolls::default());
            (!hits.iter().any(|hit| matches!(hit.4, Hit::AiPages(..))), texts.iter().filter(|text| !text.trim().is_empty()).count())
        };
        for w in (380..=700).step_by(20) {
            for h in (100..=260).step_by(10) {
                let (w, h) = (w as f32, h as f32);
                for larger in [(w + 20.0, h), (w, h + 10.0)] {
                    assert!(told(larger) >= told((w, h)), "{w} by {h} tells {:?}, {larger:?} larger tells {:?}", told((w, h)), told(larger));
                }
            }
        }
        // Wide enough for all of them: no dots, and the wheel turns nothing.
        let (texts, hits) = drawn((900.0, 106.0), Scrolls::default());
        assert!(titles.iter().all(|title| texts.iter().any(|text| text.starts_with(title.as_str()))), "{texts:?}");
        assert!(!hits.iter().any(|hit| matches!(hit.4, Hit::AiPages(..))));
    }

    /// The AI component's widget low and wide shows every source's ring and figure beside today's, not today's figure
    /// alone (as the owner saw it at 260, 330 and 420 by 50 and by 80), what each figure is of where it is wide enough;
    /// too narrow for all of them, as many as fit beside today's, the rest turned to by the wheel. Made wider or taller,
    /// it tells no less: it holds more of its sources before it tells more of one.
    #[test]
    fn the_ai_widget_low_and_wide_shows_its_sources() {
        let theme = Theme::new(Skin::Glass, false);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let shown = ["ai:today", "ai:claude", "ai:codex", "ai:deepseek"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        assert_eq!(dock.slots.len(), 3);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // What it draws: its texts, how many sources' rings, and whether it is turned through.
        let drawn = |(w, h): (f32, f32)| {
            let said = Said::default();
            let mut hits = Vec::new();
            ai::paint_shaped(&said, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, w, h), &mut hits);
            let keys = said.1.into_inner();
            let rings = dock.slots.iter().filter(|slot| keys.contains(&format!("{}.ring", slot.source.id()))).count();
            let turned = hits.iter().any(|hit| matches!(hit.4, Hit::AiPages(..)));
            (said.0.into_inner(), rings, turned, hits)
        };
        let today = dock.today.clone().expect("today shown");
        for h in [50.0, 80.0] {
            // Wide enough: every source, and today's, none turned to. (330 wide holds them all in the fonts drawn, see
            // the studio's pictures; measured here a character at a time, a little wider.)
            for w in [420.0, 520.0, 780.0] {
                let (texts, rings, turned, _) = drawn((w, h));
                assert_eq!((rings, turned), (3, false), "{w} by {h}: {texts:?}");
                assert!(texts.contains(&today) && dock.slots.iter().all(|slot| texts.contains(&slot.figure)), "{w} by {h}: {texts:?}");
            }
            // Wider, what each figure is of.
            let (texts, ..) = drawn((420.0, h));
            assert!(dock.slots.iter().all(|slot| slot.label.is_empty() || texts.contains(&slot.label)), "420 by {h}: {texts:?}");
            // Too narrow for all of them: today's and as many as fit, the rest turned to.
            for w in [260.0, 330.0] {
                let (texts, rings, turned, hits) = drawn((w, h));
                assert!(rings >= 2 && texts.contains(&today), "{w} by {h}: {rings} {texts:?}");
                assert!(rings == 3 || (turned && hits.iter().any(|hit| hit.4 == Hit::AiPages(3, false))), "{w} by {h}");
            }
        }
        // As low as the room a widget 50 high has in the Windows 11 skin (its plate keeps 16 of it): the same.
        let (texts, rings, turned, _) = drawn((420.0, 34.0));
        assert_eq!((rings, turned), (3, false), "{texts:?}");
        // Made wider or taller, it tells no less: all of them before more of one, then as many things told.
        let told = |size: (f32, f32)| {
            let (texts, rings, turned, _) = drawn(size);
            (!turned, rings, texts.iter().filter(|text| !text.trim().is_empty()).count())
        };
        for w in (160..=800).step_by(20) {
            for h in (30..=124).step_by(2) {
                let (w, h) = (w as f32, h as f32);
                for larger in [(w + 20.0, h), (w, h + 4.0)] {
                    assert!(told(larger) >= told((w, h)), "{w} by {h} tells {:?}, {larger:?} larger tells {:?}", told((w, h)), told(larger));
                }
            }
        }
    }

    /// The AI component's widget with its parts side by side puts each part after the first row under the column that
    /// ends highest: as the owner's was, 640 by 500, DeepSeek's (a balance alone) was on a row of its own under Claude's
    /// part, the room under the shorter part of today's left empty. Every part's head drawn as high as the column it is
    /// in lets it be, at every size where its parts are side by side.
    #[test]
    fn the_ai_widget_side_by_side_leaves_no_room_under_a_short_part() {
        let theme = Theme::new(Skin::Glass, false);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let shown = ["ai:today", "ai:claude", "ai:codex", "ai:deepseek"].map(|id| serde_json::json!({ "id": id, "on": true }));
        let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let shaped = ai::together(&held, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // The heads of its parts (today's, then each source's by name) where they are drawn, and everything drawn.
        let heads = ["AI 用量".to_string()].into_iter().chain(dock.slots.iter().map(|slot| slot.source.name(Lang::Zh).to_string())).collect::<Vec<String>>();
        let drawn = |(w, h): (f32, f32)| {
            let said = Said::default();
            ai::paint_shaped(&said, &scene, theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, w, h), &mut Vec::new());
            said.3.into_inner()
        };
        let mut side_by_side = 0;
        for (w, h) in (480..=900).step_by(40).flat_map(|w| (300..=700).step_by(40).map(move |h| (w as f32, h as f32))) {
            let texts = drawn((w, h));
            let placed: Vec<(f32, f32)> = heads.iter().filter_map(|head| texts.iter().find(|text| &text.0 == head).map(|text| (text.1, text.2))).collect();
            let columns: Vec<f32> = placed.iter().fold(Vec::new(), |mut columns, &(x, _)| {
                if !columns.iter().any(|&at: &f32| (at - x).abs() < 1.0) {
                    columns.push(x);
                }
                columns
            });
            // (Its parts side by side, some under others.)
            if placed.len() < heads.len() || columns.len() < 2 || columns.len() == placed.len() {
                continue;
            }
            side_by_side += 1;
            let top = placed.iter().map(|&(_, y)| y).fold(f32::MAX, f32::min);
            // Where what is drawn in the column of the head at `column` ends above `y`: the foot of the lowest thing drawn
            // above it. (A column starts at its heads' marks, before their names.)
            let ends = |column: f32, y: f32| {
                const MARK: f32 = 24.0;
                let next = columns.iter().copied().filter(|&other| other > column + 1.0).fold(f32::MAX, f32::min);
                texts.iter().filter(|drawn| drawn.1 >= column - MARK && drawn.1 < next - MARK && drawn.3 <= y).map(|drawn| drawn.3).fold(f32::MIN, f32::max)
            };
            for &(x, y) in placed.iter().filter(|&&(_, y)| y > top + 1.0) {
                // Right under what is above it in its column, as far as two rows of parts are apart. (Laid out in rows,
                // it was under the tallest of the row before, the room under the shorter ones empty.)
                let room = y - ends(x, y);
                assert!(room <= ACROSS_ROW_GAP + HEAD, "{w} by {h}: the head at {x}, {y} is {room} under what is above it");
            }
        }
        assert!(side_by_side > 0);
    }

    /// "Today" (what every source spent today) switched off is drawn nowhere: in no form of the widget at any size, in
    /// neither dock, nor in the room either is sized for. The widget too small for more than one figure shows a source's
    /// figure (its tightest window's share used) in its place, the others turned to by the wheel, not a lone "0".
    #[test]
    fn today_switched_off_is_drawn_nowhere() {
        let theme = Theme::new(Skin::Glass, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let prefs = |today: bool| {
            let shown = [("ai:today", today), ("ai:claude", true), ("ai:codex", true), ("ai:deepseek", true)].map(|(id, on)| serde_json::json!({ "id": id, "on": on }));
            Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai)
        };
        let (on, off) = (prefs(true), prefs(false));
        assert!(ai::shows_today(&on) && !ai::shows_today(&off));
        let figure = ai::dock_of(&on, Lang::Zh, Some(&usage), now).today.expect("shown");
        let dock = ai::dock_of(&off, Lang::Zh, Some(&usage), now);
        assert_eq!(dock.today, None);
        // (Drawn under its keys, "ai:today", and as its figure where none of the sources' is the same.)
        let today_in = |keys: &[String]| keys.iter().any(|key| key.starts_with("ai:today"));
        assert!(!dock.slots.iter().any(|slot| slot.figure == figure));
        let scene = |prefs, scrolls| Scene { music_apart: false, hint: None, info: &info, prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls, tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // Its docks, each as large as it is sized for: one spot fewer, no "Today" among them.
        for across in [true, false] {
            let room = ai::dock_size(across, dock.slots.len(), false);
            assert!(room.0 + room.1 < ai::dock_size(across, dock.slots.len(), true).0 + ai::dock_size(across, dock.slots.len(), true).1);
            let said = Said::default();
            let hits = ai::draw_dock(&said, &scene(&off, Scrolls::default()), &dock, across, (0.0, 0.0, room.0, room.1));
            let keys = said.1.into_inner();
            assert!(!today_in(&keys) && !said.0.into_inner().contains(&figure), "{across} {keys:?}");
            assert!(!hits.iter().any(|hit| hit.4 == Hit::AiSlot(ai::Spot::Today)), "{across}");
        }
        assert_eq!(crate::ui::forms::Small::ladder(crate::ui::forms::shows(&scene(&off, Scrolls::default()))), [false, true].map(|across| crate::ui::forms::Small::Dock { across, today: false }));
        // The widget at every size.
        let shaped = ai::together(&off, Lang::Zh, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
        let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
        let drawn = |size: (f32, f32), scrolls: Scrolls| {
            let said = Said::default();
            let mut hits = Vec::new();
            ai::paint_shaped(&said, &scene(&off, scrolls), theme.ink(AI_LANE), (dock, mounted, rich), (0.0, 0.0, size.0, size.1), &mut hits);
            (said.0.into_inner(), hits, said.1.into_inner())
        };
        for w in (60..=900).step_by(20) {
            for h in (40..=700).step_by(20) {
                let (texts, _, keys) = drawn((w as f32, h as f32), Scrolls::default());
                assert!(!today_in(&keys) && !texts.contains(&figure), "{w} by {h}: {keys:?} {texts:?}");
            }
        }
        // Too small for more than one figure: the first source's (its ring, its figure), then the next by the wheel.
        let shows = |keys: &[String], n: usize| keys.iter().any(|key| *key == format!("{}.value", dock.slots[n].source.id()));
        let (texts, hits, keys) = drawn((120.0, 80.0), Scrolls::default());
        assert!(texts.contains(&dock.slots[0].figure) && shows(&keys, 0) && !shows(&keys, 1), "{texts:?} {keys:?}");
        let under: Vec<Hit> = under(&hits, (60.0, 40.0)).map(|hit| hit.4).collect();
        let mut scrolls = Scrolls::default();
        assert!(wheel(&mut scrolls, &under, -120, false));
        while scrolls.ease(1.0 / 60.0, crate::panel::SCROLL_EASE) {}
        let (texts, _, keys) = drawn((120.0, 80.0), scrolls);
        assert!(texts.contains(&dock.slots[1].figure) && shows(&keys, 1) && !shows(&keys, 0), "{texts:?} {keys:?}");
    }

    /// The AI widget draws nothing past its edges, at any size, in either language, with every source shown: the smallest
    /// form's words (a source's name and its window's, "Codex · Weekly left", in a widget 80 wide) and its page dots (ten
    /// sources' a column 84 DIPs tall, in a widget 40 tall) went past them.
    #[test]
    fn the_ai_widget_draws_within_itself() {
        let theme = Theme::new(Skin::Glass, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        for today in [true, false] {
            let shown = [("ai:today", today), ("ai:claude", true), ("ai:codex", true), ("ai:deepseek", true)].map(|(id, on)| serde_json::json!({ "id": id, "on": on }));
            let held = Prefs::resolve(&serde_json::json!({ "ai": shown }), &[]).holding(crate::settings::Part::Ai);
            for lang in [Lang::Zh, Lang::En] {
                let shaped = ai::together(&held, lang, Some(&usage), now, Detail::Shape(Shape::Least), |_| false, &theme).unwrap();
                let [Block::Ai(ai::AiBlock::Shaped { dock, mounted, rich, .. })] = shaped.as_slice() else { panic!("not shaped") };
                // (Every source, each told by its window's share left, named as long as the longest.)
                let mut dock = dock.clone();
                let like = dock.slots[0].clone();
                let missing: Vec<ai::Source> = ai::SOURCES.iter().copied().filter(|source| !dock.slots.iter().any(|slot| slot.source == *source)).collect();
                dock.slots.extend(missing.into_iter().map(|source| ai::Slot { source, ..like.clone() }));
                for slot in &mut dock.slots {
                    slot.label = lang.pick("每周剩余", "Weekly left").into();
                }
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &held, theme: &theme, lang, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                for w in (60..=420).step_by(20) {
                    for h in (40..=320).step_by(20) {
                        let (w, h) = (w as f32, h as f32);
                        let reach = Reach { shadows_left_out: true, ..Reach::default() };
                        let mut hits = Vec::new();
                        ai::paint_shaped(&reach, &scene, theme.ink(AI_LANE), (&dock, mounted, rich), (0.0, 0.0, w, h), &mut hits);
                        let (left, top, right, bottom) = reach.reach.get().expect("drawn");
                        assert!(left >= -0.5 && top >= -0.5 && right <= w + 0.5 && bottom <= h + 0.5, "{} today {today}, {w} by {h}: drawn over {:?}", lang.pick("zh", "en"), (left, top, right, bottom));
                    }
                }
            }
        }
    }

    /// The widget's sources (and today's figure before them, where it is a page) turn round: a notch of the wheel past
    /// the last turns to the first, a notch back from the first to the last, kept within a turn however often they go
    /// round. Turned to the last, then made wider, two to a page, the last stays the one shown first (the first after
    /// it), and a notch back turns to the one before it at once.
    #[test]
    fn the_ai_widget_turns_its_sources_round() {
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<String>>();
        for pages in [ids(&["ai:claude", "ai:codex", "ai:deepseek"]), ids(&[ai::TODAY_PAGE, "ai:claude", "ai:codex"])] {
            let under = [Hit::AiPages(pages.len() as u32, pages[0] == ai::TODAY_PAGE)];
            let mut scrolls = Scrolls::default();
            let mut shown = SourceShown::of(None);
            keep_source(&mut scrolls, &mut shown, &pages);
            let mut turned = |delta: i16| {
                assert!(wheel(&mut scrolls, &under, delta, false));
                keep_source(&mut scrolls, &mut shown, &pages);
                let to = scrolls.to(List::AiSources);
                assert!((0.0..3.0 * PAGE).contains(&to), "{to}");
                shown.id().unwrap().to_string()
            };
            let on: Vec<String> = (0..7).map(|_| turned(-120)).collect();
            assert_eq!(on, [1, 2, 0, 1, 2, 0, 1].map(|at| pages[at].clone()));
            let back: Vec<String> = (0..4).map(|_| turned(120)).collect();
            assert_eq!(back, [0, 2, 1, 0].map(|at| pages[at].clone()));
        }
        // Made wider at the last: kept there.
        let sources = ids(&["ai:claude", "ai:codex", "ai:deepseek"]);
        let mut scrolls = Scrolls::default();
        let mut shown = SourceShown::of(None);
        scrolls.hold(List::AiSources, 2.0 * PAGE, f32::MAX);
        assert!(keep_source(&mut scrolls, &mut shown, &sources));
        assert!(!keep_source(&mut scrolls, &mut shown, &sources));
        assert_eq!((scrolls.to(List::AiSources), shown.id()), (2.0 * PAGE, Some("ai:deepseek")));
        assert!(wheel(&mut scrolls, &[Hit::AiPages(3, false)], 120, false));
        assert_eq!(scrolls.to(List::AiSources), PAGE);
    }

    /// The widget's sources turned through stay on the source shown first as their order changes, go back to the first
    /// where it is switched off, and are put back on the source the widget was kept on.
    #[test]
    fn the_ai_widget_keeps_the_source_it_shows() {
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<String>>();
        let mut scrolls = Scrolls::default();
        // Put back on the one it was kept on.
        let mut shown = SourceShown::of(Some("ai:codex".into()));
        assert!(!keep_source(&mut scrolls, &mut shown, &ids(&["ai:claude", "ai:codex", "ai:deepseek"])));
        assert_eq!((scrolls.to(List::AiSources), shown.id()), (PAGE, Some("ai:codex")));
        // Its order changed: held on it where it is now.
        assert!(!keep_source(&mut scrolls, &mut shown, &ids(&["ai:codex", "ai:claude", "ai:deepseek"])));
        assert_eq!((scrolls.to(List::AiSources), shown.id()), (0.0, Some("ai:codex")));
        // Turned by the wheel: the next one kept.
        scrolls.turn_round(List::AiSources, PAGE, PAGE);
        assert!(keep_source(&mut scrolls, &mut shown, &ids(&["ai:codex", "ai:claude", "ai:deepseek"])));
        assert_eq!(shown.id(), Some("ai:claude"));
        // Switched off: the first.
        assert!(keep_source(&mut scrolls, &mut shown, &ids(&["ai:codex", "ai:deepseek"])));
        assert_eq!((scrolls.to(List::AiSources), shown.id()), (0.0, Some("ai:codex")));
    }

    /// A widget kept on what every source spent today, in its smallest form, is put back on it as Glance starts; made
    /// larger, all its sources shown, and small again, it is on the one it was on.
    #[test]
    fn the_ai_widget_is_put_back_on_today() {
        let sources = || vec!["ai:claude".to_string(), "ai:codex".to_string()];
        let turned = |today: bool| vec![(0.0, 0.0, 80.0, 60.0, Hit::AiPages(3, today))];
        let all_shown: Vec<HitBox> = vec![(0.0, 0.0, 80.0, 60.0, Hit::AiSlot(ai::Spot::Today))];
        let mut scrolls = Scrolls::default();
        let mut shown = SourceShown::of(Some(ai::TODAY_PAGE.into()));
        let mut frame = |hits: &[HitBox]| {
            let changed = ai::pages(hits, &shown, sources()).is_some_and(|pages| keep_source(&mut scrolls, &mut shown, &pages));
            (changed, scrolls.to(List::AiSources), shown.id().unwrap().to_string())
        };
        // (Nothing drawn yet; drawn, today's the first page.)
        assert_eq!(frame(&[]), (false, 0.0, ai::TODAY_PAGE.to_string()));
        assert_eq!(frame(&turned(true)), (false, 0.0, ai::TODAY_PAGE.to_string()));
        assert_eq!(frame(&all_shown), (false, 0.0, ai::TODAY_PAGE.to_string()));
        assert_eq!(frame(&turned(true)), (false, 0.0, ai::TODAY_PAGE.to_string()));
        // (In a form whose pages are the sources alone: the first of them.)
        assert_eq!(frame(&turned(false)), (true, 0.0, "ai:claude".to_string()));
        // Kept on a source, one page on once today's is the first page.
        assert_eq!(frame(&turned(true)), (false, PAGE, "ai:claude".to_string()));
        assert_eq!(ai::pages(&turned(true), &SourceShown::of(None), Vec::new()), None);
    }

    /// A canvas that draws nothing, measuring as `Nothing` does (or, given a device, as its words are written: see
    /// `Said::measured`), and keeps every text it is asked to draw (and every key what it draws is drawn under), and
    /// where each text begins and ends across, and its top (its fifth).
    #[derive(Default)]
    struct Said(std::cell::RefCell<Vec<String>>, std::cell::RefCell<Vec<String>>, std::cell::RefCell<Vec<f32>>, std::cell::RefCell<Vec<(String, f32, f32, f32)>>, std::cell::RefCell<Vec<(String, f32, f32, f32)>>, Option<std::rc::Rc<crate::ui::gfx::Gfx>>);

    impl Said {
        /// One measuring words as `gfx` writes them, in the fonts Glance ships.
        fn measured(gfx: std::rc::Rc<crate::ui::gfx::Gfx>) -> Self {
            Said(Default::default(), Default::default(), Default::default(), Default::default(), Default::default(), Some(gfx))
        }
    }

    impl Said {
        /// A line or shape through `points` drawn: its left, its top and its foot (see `Said`'s fourth).
        fn drew(&self, points: &[Point]) {
            let fold = |pick: fn(&Point) -> f32, f: fn(f32, f32) -> f32, from: f32| points.iter().map(pick).fold(from, f);
            self.3.borrow_mut().push((String::new(), fold(|p| p.x, f32::min, f32::MAX), fold(|p| p.y, f32::min, f32::MAX), fold(|p| p.y, f32::max, f32::MIN)));
        }
    }

    impl Canvas for Said {
        fn key(&self, key: &str) {
            self.1.borrow_mut().push(key.to_string());
        }
        fn text(&self, text: &str, font: Font, _: Color, x: f32, y: f32, width: f32, align: Align) {
            self.0.borrow_mut().push(text.to_string());
            self.3.borrow_mut().push((text.to_string(), x, y, y + font.size));
            // (Where it is written: from its box's start, or ending at its box's end.)
            let measured = self.measure(text, font);
            let left = match align {
                Align::Start => x,
                Align::End => x + width - measured,
            };
            self.4.borrow_mut().push((text.to_string(), left, left + measured, y));
        }
        fn markdown(&self, _: &str, _: Font, _: super::super::canvas::Inks, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
            0.0
        }
        fn measure(&self, text: &str, font: Font) -> f32 {
            self.5.as_ref().map_or_else(|| Nothing.measure(text, font), |gfx| gfx.measure(text, font))
        }
        fn baseline(&self, font: Font) -> (f32, f32) {
            self.5.as_ref().map_or_else(|| Nothing.baseline(font), |gfx| gfx.baseline(font))
        }
        fn ink(&self, text: &str, font: Font) -> (f32, f32) {
            self.5.as_ref().map_or_else(|| Nothing.ink(text, font), |gfx| gfx.ink(text, font))
        }
        fn clip(&self, _: f32, _: f32, _: f32, _: f32) {}
        fn unclip(&self) {}
        fn fill(&self, _: Color, x: f32, y: f32, _: f32, h: f32) {
            self.3.borrow_mut().push((String::new(), x, y, y + h));
        }
        fn fill_rounded(&self, _: Color, x: f32, y: f32, _: f32, h: f32, _: f32) {
            self.3.borrow_mut().push((String::new(), x, y, y + h));
        }
        fn fill_circle(&self, _: Color, centre: Point, radius: f32) {
            self.3.borrow_mut().push((String::new(), centre.x - radius, centre.y - radius, centre.y + radius));
        }
        fn stroke(&self, points: &[Point], _: Color, _: f32) {
            self.drew(points);
        }
        fn stroke_dashed(&self, points: &[Point], _: Color, _: f32) {
            self.drew(points);
        }
        fn fill_shape(&self, points: &[Point], _: Fill) {
            self.drew(points);
        }
        fn stroke_rounded(&self, _: Fill, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn shadow(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn frosted(&self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {}
        fn arc(&self, centre: Point, radius: f32, _: f32, sweep: f32, _: Color, _: f32) {
            self.2.borrow_mut().push(sweep);
            self.3.borrow_mut().push((String::new(), centre.x - radius, centre.y - radius, centre.y + radius));
        }
        fn icon(&self, _: super::super::icons::Icon, _: Point, _: f32, _: Color) {}
        fn mark(&self, _: super::super::marks::Mark, _: Point, _: f32, _: Color, _: f32) {}
        fn picture_within(&self, _: &super::super::canvas::Picture, _: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {}
    }

    /// The AI component's limits told by how much of each is left (the setting "Limits shown": "Left", kept as
    /// `aiLeft`): each window's figure as what is left, said so where it fits, its bar drawn to it and the mark of how
    /// much of it has gone by drawn as how much is to come; the dock's ring drawn to what is left of the tightest window
    /// and its figure that, of that window's name and "left". Still drawn hot as it is used up, and told as before where
    /// it is not chosen.
    #[test]
    fn ai_limits_told_by_what_is_left() {
        let theme = Theme::new(Skin::Glass, true);
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let (usage, now) = (ai::tests::lanes::day(), ai::tests::lanes::NOON);
        let prefs = |left: bool| {
            let shown = ["ai:claude", "ai:codex"].map(|id| serde_json::json!({ "id": id, "on": true }));
            Prefs::resolve(&serde_json::json!({ "ai": shown, "aiLeft": left }), &[]).holding(crate::settings::Part::Ai)
        };
        let scene = |prefs| Scene { music_apart: false, hint: None, info: &info, prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // Codex's windows: five hours 62% used, 0.6 of it gone by; a week 95% used; a day started again, none used.
        let windows = |prefs: &Prefs| match ai::lane_of("ai:codex", prefs, Lang::Zh, Some(&usage), now, Some(false)).unwrap().as_slice() {
            [_, Block::Ai(block @ ai::AiBlock::Windows(windows))] => (block.clone(), windows.clone()),
            blocks => panic!("{} blocks", blocks.len()),
        };
        let told = |scene: &Scene, block: &ai::AiBlock| {
            let said = Said::default();
            ai::paint(&said, scene, theme.ink(AI_LANE), block, (0.0, 0.0, 300.0), &|_| {}, &mut Vec::new());
            said.0.into_inner()
        };
        let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let (left, used) = (prefs(true), prefs(false));
        let (on_left, on_used) = (scene(&left), scene(&used));
        let (block, shown) = windows(&left);
        assert!(near(shown[0].shown(), 0.38) && near(shown[0].mark().unwrap(), 0.4) && near(shown[1].shown(), 0.05) && near(shown[2].shown(), 1.0), "{shown:?}");
        assert!(shown[1].used >= 0.9);
        let texts = told(&on_left, &block);
        for figure in ["剩余 38%", "剩余 5%", "剩余 100%"] {
            assert!(texts.iter().any(|text| text == figure), "{figure} in {texts:?}");
        }
        let (block, shown) = windows(&used);
        assert!(near(shown[0].shown(), 0.62) && near(shown[0].mark().unwrap(), 0.6), "{shown:?}");
        let texts = told(&on_used, &block);
        assert!(texts.iter().any(|text| text == "62%") && !texts.iter().any(|text| text.contains("剩余")), "{texts:?}");
        // The dock: Codex's ring and figure, its week the tightest.
        let codex = |scene: &Scene| {
            let dock = ai::dock_of(scene.prefs, Lang::Zh, Some(&usage), now);
            let slot = dock.slots.iter().find(|slot| slot.source == ai::Source::Codex).unwrap().clone();
            let said = Said::default();
            let one = ai::Dock { slots: vec![slot.clone()], ..dock };
            let (w, h) = ai::dock_size(false, 1, one.today.is_some());
            ai::draw_dock(&said, scene, &one, false, (0.0, 0.0, w, h));
            (slot, said.2.into_inner())
        };
        let (slot, arcs) = codex(&on_left);
        assert_eq!((slot.figure.as_str(), slot.label.as_str()), ("5%", "每周剩余"));
        assert!(slot.used.is_some_and(|used| used >= 0.9));
        assert!(arcs.iter().any(|sweep| near(*sweep, std::f32::consts::TAU * 0.05)), "{arcs:?}");
        let (slot, arcs) = codex(&on_used);
        assert_eq!((slot.figure.as_str(), slot.label.as_str()), ("95%", "每周"));
        assert!(arcs.iter().any(|sweep| near(*sweep, std::f32::consts::TAU * 0.95)), "{arcs:?}");
    }

    /// The AI component's dock offers a card for what every source spent today at its start and for the sessions at
    /// work at its end, as for each source's ring between them: each spot is where it is drawn, down a side and across.
    #[test]
    fn the_ai_dock_offers_a_card_for_today_its_rings_and_its_sessions() {
        let theme = Theme::new(Skin::Glass, false);
        let (info, prefs) = (info(), Prefs::default());
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let slot = |source| ai::Slot { flag: None, faint: false, left: false, source, used: Some(0.4), figure: "40%".into(), label: String::new(), resets: String::new(), windows: Vec::new() };
        let dock = ai::Dock { today: Some("20 万".into()), slots: vec![slot(ai::Source::Claude), slot(ai::Source::Codex)], at_work: vec![ai::Source::Codex], working: 1 };
        let spots = |hits: Vec<HitBox>| hits.into_iter().map(|(x, y, w, h, hit)| (hit, (x, y, w, h))).collect::<Vec<_>>();
        use ai::{Source, Spot};
        let (w, h) = ai::dock_size(true, 2, true);
        let across = spots(ai::draw_dock(&Nothing, &scene, &dock, true, (0.0, 0.0, w, h)));
        assert_eq!(across.iter().map(|(hit, _)| *hit).collect::<Vec<_>>(), [Spot::Today, Spot::Ring(Source::Claude), Spot::Ring(Source::Codex), Spot::Sessions].map(Hit::AiSlot));
        assert_eq!((across[0].1, across[3].1), ((12.0, 0.0, 76.0, h), (12.0 + 76.0 + 2.0 * 120.0, 0.0, 76.0, h)));
        let (w, h) = ai::dock_size(false, 2, true);
        let down = spots(ai::draw_dock(&Nothing, &scene, &dock, false, (0.0, 0.0, w, h)));
        assert_eq!(down.iter().map(|(hit, _)| *hit).collect::<Vec<_>>(), [Spot::Today, Spot::Ring(Source::Claude), Spot::Ring(Source::Codex), Spot::Sessions].map(Hit::AiSlot));
        assert_eq!((down[0].1, down[3].1), ((0.0, 12.0, w, 42.0), (0.0, 12.0 + 42.0 + 2.0 * 92.0, w, 50.0)));
        // (Every spot within the dock, none over another.)
        for spots in [&across, &down] {
            for pair in spots.windows(2) {
                let ((_, a), (_, b)) = (pair[0], pair[1]);
                assert!(a.0 + a.2 <= b.0 + 1e-3 || a.1 + a.3 <= b.1 + 1e-3, "{a:?} {b:?}");
            }
        }
    }

    /// The volume and what plays's track, both all the way, in each skin, dark (as the knob stands off the figure past
    /// it): `cargo test --features studio --lib -- --ignored sliders_full` writes `target/sliders/<skin>.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn sliders_full() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/sliders", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        for skin in [Skin::Paper, Skin::Fluent, Skin::Glass] {
            let theme = Theme::new(skin, true);
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let lane = Lane { id: "time".into(), blocks: vec![Block::Sound { level: 100, muted: false, output: None, open: false }, Block::Progress { at: 225, length: 225, seekable: true }], ink: theme.ink("time") };
            let (w, h) = (COLUMN_WIDTH, lane.height(&theme) + 16.0);
            let pixels = gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                frame.fill(Color::hex(0x202124, 1.0), 0.0, 0.0, w, h);
                paint_lane(frame, &scene, &lane, Rect { x: 0.0, y: 0.0, w, h }, (0.0, 0.0), Pass::Content, &mut Vec::new());
            }).expect("drawn");
            crate::studio::save_png(&out.join(format!("{skin:?}.png")), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
        }
    }

    /// The disk lane with three drives, their readings in columns, in each skin, dark, as wide as a panel's column and
    /// as a narrow widget: `cargo test --features studio --lib -- --ignored disk_drives` writes `target/disk/<skin>-<width>.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn disk_drives() {
        use crate::reading::{DriveRate, DriveTemperature};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/disk", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let info = StaticInfo { drives: vec!["WDC WD80EAZZ-00BKLB0".into(), "Sandisk Optimus GX PRO 850X".into(), "Samsung SSD 990 PRO 2TB".into()], drive_ids: vec![0, 1, 2], ..info() };
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(Sample {
            disk_read: Some(257.0 * 1024.0),
            disk_write: Some(3.4 * 1024.0 * 1024.0),
            drive_rates: vec![
                DriveRate { id: 0, read: Some(0.0), write: Some(0.0) },
                DriveRate { id: 1, read: Some(257.0 * 1024.0), write: Some(3.4 * 1024.0 * 1024.0) },
                DriveRate { id: 2, read: Some(1.2 * 1024.0 * 1024.0 * 1024.0), write: Some(12.0) },
            ],
            drive_temps: [(0, 31.0), (1, 36.0), (2, 39.0)].map(|(id, celsius)| DriveTemperature { id, name: String::new(), celsius }).to_vec(),
            ..sample(None, None, None)
        })]));
        let seen = Seen::of(history);
        let prefs = Prefs::resolve(&serde_json::Value::Null, &["disk".to_string()]);
        for skin in [Skin::Paper, Skin::Fluent, Skin::Glass] {
            let theme = Theme::new(skin, true);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let lane = Lane { id: "disk".into(), blocks: lane(&scene, "disk", Detail::Full).unwrap(), ink: theme.ink("disk") };
            for w in [COLUMN_WIDTH, 300.0] {
                let h = lane.height(&theme) + 16.0;
                let pixels = gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                    frame.fill(Color::hex(0x202124, 1.0), 0.0, 0.0, w, h);
                    for pass in [Pass::Plots, Pass::Content] {
                        paint_lane(frame, &scene, &lane, Rect { x: 0.0, y: 0.0, w, h }, (0.0, 0.0), pass, &mut Vec::new());
                    }
                }).expect("drawn");
                crate::studio::save_png(&out.join(format!("{skin:?}-{w}.png")), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
            }
        }
    }

    /// The devices' lane with two devices and with four (Glass, light) as each of its forms draws it (rings, rows,
    /// named), and as forms drafted to compare (bars as a drive's, facts as a module's, closer rings), with the memory
    /// and storage lanes to judge them by: `cargo test --features studio --lib -- --ignored devices_forms` writes
    /// `target/devices/<form>-<count>.png`, `memory.png` and `storage.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn devices_forms() {
        use crate::reading::{DeviceSample, DeviceVia};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/devices", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let device = |name: &str, kind: DeviceKind, via: DeviceVia, level: Option<u8>, charging: bool| DeviceSample { key: name.into(), name: name.into(), kind, via, level, charging, container: None };
        let all = vec![
            device("WAVE 75", DeviceKind::Keyboard, DeviceVia::Receiver, Some(35), false),
            device("MX Master 4", DeviceKind::Mouse, DeviceVia::Logitech, Some(40), false),
            device("WH-1000XM5", DeviceKind::Headphones, DeviceVia::Bluetooth, Some(15), false),
            device("Xbox Wireless Controller", DeviceKind::Gamepad, DeviceVia::Xbox, Some(80), true),
        ];
        let info = info();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(Sample { devices: all.clone(), ..sample(None, None, None) })]));
        let seen = Seen::of(history);
        let prefs = Prefs::resolve(&serde_json::Value::Null, &["devices".to_string(), "memory".to_string()]);
        let theme = Theme::new(Skin::Glass, false);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // A device's row as a drafted form draws it from (`left`, `top`), `width` across: its icon and name where a
        // label goes, then a bar of its charge and its figure at the end ("bars", as a drive's row in Storage), or its
        // figure where a value goes ("facts", as a module's facts). Low, the signal colour, charging, a bolt.
        fn drafted(frame: &dyn Canvas, theme: &Theme, ink: Ink, device: &DeviceSample, bars: bool, (left, top, width): (f32, f32, f32)) {
            const ICON: f32 = 14.0;
            const ICON_GAP: f32 = 7.0;
            let read = device.level.is_some();
            frame.icon(device_icon(device.kind), Point { x: left + ICON / 2.0, y: top + LINE / 2.0 }, ICON, if read { theme.text2 } else { theme.text3 });
            let words = left + ICON + ICON_GAP;
            let name = crate::ui::canvas::fitted(frame, &device.name, theme.small, LABEL - ICON - ICON_GAP);
            frame.text(&name, theme.small, theme.text2, words, top, LABEL - ICON - ICON_GAP, Align::Start);
            let figure = device.level.map_or(UNREAD.to_string(), |level| format!("{level}%"));
            let low = device.low();
            let bolt = |x: f32| {
                let points: Vec<Point> = BOLT.iter().map(|(bx, by)| Point { x: x + bx * 1.3, y: top + LINE / 2.0 + by * 1.3 }).collect();
                frame.fill_shape(&points, Fill::Solid(ink.trace));
            };
            let plot_left = left + LABEL + LABEL_GAP;
            if bars {
                let widest = frame.measure("100%", theme.small);
                let wide = frame.measure(&figure, theme.small);
                frame.text(&figure, theme.small, if low { theme.signal } else { theme.text2 }, left, top, width, Align::End);
                if device.charging {
                    bolt(left + width - wide - 7.0);
                }
                let bar_width = left + width - widest - 14.0 - LABEL_GAP - plot_left;
                let bar_y = top + (LINE - theme.meter_height) / 2.0;
                let (bx, by, bw, bh) = frame.on_pixels(plot_left, bar_y, bar_width, theme.meter_height);
                frame.fill_rounded(theme.track, bx, by, bw, bh, theme.meter_radius);
                let fraction = device.level.unwrap_or(0) as f32 / 100.0;
                if fraction > 0.0 {
                    frame.clip_part(plot_left, bar_y, bar_width, theme.meter_height, fraction, false);
                    frame.fill_rounded(if low { theme.signal } else { ink.trace }, bx, by, bw, bh, theme.meter_radius);
                    frame.unclip();
                }
            } else {
                frame.text(&figure, theme.small, if low { theme.signal } else { theme.text }, plot_left, top, width, Align::Start);
                if device.charging {
                    bolt(plot_left + frame.measure(&figure, theme.small) + 8.0);
                }
            }
        }
        let save = |lane: &Lane, rows: &dyn Fn(&dyn Canvas, f32), tall: f32, name: String| {
            let (w, h) = (COLUMN_WIDTH, lane.height(&theme) + tall);
            let pixels = gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                frame.fill(Color::hex(0xFBFBFB, 1.0), 0.0, 0.0, w, h);
                paint_lane(frame, &scene, lane, Rect { x: 0.0, y: 0.0, w, h }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                rows(frame, theme.pad_top + lane.blocks.iter().map(Block::height).sum::<f32>());
            }).expect("drawn");
            crate::studio::save_png(&out.join(format!("{name}.png")), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
        };
        let ink = theme.ink("devices");
        let width = COLUMN_WIDTH - 2.0 * theme.pad_x;
        for count in [2usize, 4] {
            let devices = &all[..count];
            let rings = Lane { id: "devices".into(), blocks: vec![head("设备", "", "", false), Block::Devices { devices: devices.to_vec(), rings: true, full: true }], ink };
            save(&rings, &|_, _| {}, 0.0, format!("rings-{count}"));
            // (As drawn now with more devices than a row of rings holds, or two alike, and as a widget made larger
            // tells each.)
            let rows = Lane { id: "devices".into(), blocks: vec![head("设备", "", "", false), Block::Devices { devices: devices.to_vec(), rings: false, full: true }], ink };
            save(&rows, &|_, _| {}, 0.0, format!("rows-{count}"));
            let bare = Lane { id: "devices".into(), blocks: vec![head("设备", "", "", false)], ink };
            let named = |frame: &dyn Canvas, top: f32| paint_devices(frame, &scene, ink, devices, Devices::Named(1), (theme.pad_x, top, width), &|_| {});
            save(&bare, &named, count as f32 * (DEVICE_NAMED_GAP + DEVICE_NAMED), format!("named-{count}"));
            // (The rows of small rings drawn as close as the bars' rows: a smaller ring, its name up to its figure.)
            let close = |frame: &dyn Canvas, top: f32| {
                const RING: (f32, f32, f32) = (20.0, 2.0, 11.0);
                let figure = frame.measure("100%", theme.small);
                for (i, device) in devices.iter().enumerate() {
                    let row_top = top + i as f32 * (LINE + 8.0);
                    device_ring(frame, &theme, ink, device, Point { x: theme.pad_x + RING.0 / 2.0, y: row_top + LINE / 2.0 }, RING);
                    let words = theme.pad_x + RING.0 + 8.0;
                    frame.text(&device.name, theme.small, theme.text2, words, row_top, theme.pad_x + width - figure - 8.0 - words, Align::Start);
                    frame.text(&format!("{}%", device.level.unwrap_or(0)), theme.small, if device.low() { theme.signal } else { theme.text2 }, theme.pad_x, row_top, width, Align::End);
                }
            };
            save(&bare, &close, count as f32 * (LINE + 8.0) - 8.0, format!("close-{count}"));
            for (bars, step) in [(true, LINE + 8.0), (false, LINE + FACT_GAP)] {
                let rows = |frame: &dyn Canvas, top: f32| {
                    for (i, device) in devices.iter().enumerate() {
                        drafted(frame, &theme, ink, device, bars, (theme.pad_x, top + i as f32 * step, width));
                    }
                };
                save(&bare, &rows, count as f32 * step - (step - LINE), format!("{}-{count}", if bars { "bars" } else { "facts" }));
            }
        }
        let meter = |label: &str, fraction: f32, value: &str, gap: f32| Block::Meter { label: label.into(), fraction, value: value.into(), hot: false, gap, opens: None };
        let storage = Lane {
            id: "storage".into(),
            blocks: vec![head("存储", "", "", false), meter("C:", 0.58, "347 / 600 GB", 0.0), meter("D:", 0.24, "303 / 1262 GB", 8.0), meter("E:", 0.68, "1275 / 1863 GB", 8.0), meter("F:", 0.21, "1564 / 7452 GB", 8.0)],
            ink: theme.ink("storage"),
        };
        save(&storage, &|_, _| {}, 0.0, "storage".into());
        let facts = |rows: &[(&str, &str)]| Block::Facts { rows: rows.iter().map(|(label, value)| (label.to_string(), value.to_string(), false)).collect(), gap: 0.0, presses: Vec::new() };
        let memory = Lane { id: "memory".into(), blocks: vec![head("内存", "2 × 32 GB DDR5-6000", "", false), facts(&[("频率", "6000 MT/s"), ("内存条 1", "40 °C"), ("内存条 2", "36 °C")])], ink: theme.ink("memory") };
        save(&memory, &|_, _| {}, 0.0, "memory".into());
    }

    /// The network lane's gateway row as its name gives way to the word saying it was copied, frame by frame (Glass,
    /// dark): `cargo test --features studio --lib -- --ignored copied_row` writes `target/copied/<ms>.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn copied_row() {
        use crate::reading::NetworkInfo;
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/copied", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let info = info();
        let network = NetworkInfo { name: "Ethernet".into(), model: "Realtek".into(), ipv4: Some("10.0.0.19".into()), ipv6: None, gateway: Some("10.0.0.1".into()), link_bps: 0, wifi: None };
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(Sample { network: Some(network), ..sample(None, None, None) })]));
        let seen = Seen::of(history);
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &["network".to_string()]);
        prefs.set_item("network", "address", true);
        prefs.set_item("network", "gateway", true);
        let theme = Theme::new(Skin::Glass, true);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let start = std::time::Instant::now();
        Address::Gateway.noted_copied(start);
        for ms in [0u64, 40, 80, 120, 160, 200, 240, 1000, 1300, 1380, 1440, 1500] {
            let now = start + std::time::Duration::from_millis(ms);
            let mut blocks = lane(&scene, "network", Detail::Full).unwrap();
            // (As drawn at `ms` after the copy: the lane is built at the time it is drawn.)
            if let Some(Block::Facts { presses, .. }) = blocks.last_mut() {
                presses.iter_mut().for_each(|press| press.2 = if let Hit::Address(address) = press.1 { address.said(now) } else { 0 });
            }
            let lane = Lane { id: "network".into(), blocks, ink: theme.ink("network") };
            let (w, h) = (COLUMN_WIDTH, lane.height(&theme) + 8.0);
            let pixels = gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                frame.fill(Color::hex(0x202124, 1.0), 0.0, 0.0, w, h);
                paint_lane(frame, &scene, &lane, Rect { x: 0.0, y: 0.0, w, h }, (0.0, 0.0), Pass::Content, &mut Vec::new());
            }).expect("drawn");
            crate::studio::save_png(&out.join(format!("{ms:04}.png")), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
        }
    }

    /// The notes' lane as a deck, cards and a list (the columns) in each skin, light and dark (the rows):
    /// `cargo test --features studio --lib -- --ignored notes_lanes` writes `target/notes/<row>-<column>.png`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn notes_lanes() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        use crate::notes::{Colour, Note};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let now = crate::station::now_ms();
        let note = |name: &str, text: &str, colour: Colour, ago_min: u64| Note { name: name.into(), text: text.into(), colour, stamp: crate::notes::store::Stamp { bytes: 0, written_ms: now - ago_min * 60_000, digest: 0 } };
        crate::notes::pretend(vec![
            note("a.md", "# 本周要做的事
- [x] 发布 0.3.13，回复 issue 17
- [ ] 中转站：**三种视图**的设计确认
- [ ] 便签输入法试验
周五前合并 `feature/station`", Colour::Blue, 3),
            note("b.md", "显卡价格记录
5070 Ti 京东 6299", Colour::Yellow, 60 * 20),
            note("c.md", "周末开车听的歌
- 敢爱敢做", Colour::Green, 60 * 50),
            note("d.md", "家里网络
路由器管理地址 192.168.31.1", Colour::Pink, 60 * 200),
            note("e.md", "读书笔记：设计心理学
好的设计让人一眼看出怎么用", Colour::Purple, 60 * 300),
        ]);
        let views = [crate::settings::NotesView::Deck, crate::settings::NotesView::Cards, crate::settings::NotesView::List];
        let rows = [(Skin::Glass, false), (Skin::Fluent, true), (Skin::Paper, false)];
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let out = std::path::PathBuf::from(format!("{}/target/notes", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        for (row, (skin, dark)) in rows.iter().enumerate() {
            let theme = Theme::new(*skin, *dark);
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: Some(Hit::Note(crate::notes::number_of("c.md"))), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            for (column, view) in views.iter().enumerate() {
                let mut blocks = notes_lane(true, Lang::Zh);
                if let Some(Block::Notes { view: shown, .. }) = blocks.last_mut() {
                    *shown = *view;
                }
                let lane = Lane { id: "notes".into(), blocks, ink: theme.ink("notes") };
                let (w, h) = (COLUMN_WIDTH, lane.height(&theme));
                let ground = match skin {
                    Skin::Paper => theme.paper,
                    Skin::Fluent => if *dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                    Skin::Glass => Color::hex(0xE4EAF2, 1.0),
                };
                let pixels = gfx.draw_offscreen(((w * 1.5) as u32, (h * 1.5) as u32), 1.5, |frame| {
                    frame.fill(ground, 0.0, 0.0, w, h);
                    paint_lane(frame, &scene, &lane, Rect { x: 0.0, y: 0.0, w, h }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                }).expect("drawn");
                crate::studio::save_png(&out.join(format!("{row}-{column}.png")), (w * 1.5) as u32, (h * 1.5) as u32, &pixels).unwrap();
            }
        }
    }

    /// The station's lane in each skin, light and dark (the rows), as cards, a list, pictures, what was copied lately,
    /// and Recent files as pictures and as a list, files come together a row (the columns), holding files of this
    /// repository as Explorer pictures them, text and links (one under the pointer in each, the preview's shortcut said
    /// on it):
    /// `cargo test --features studio --lib -- --ignored station_pages` writes `target/station-pages.png`.
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn station_pages() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        use crate::station::shelf::{Item, What};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let file = |name: &str| std::path::PathBuf::from(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).components().collect::<std::path::PathBuf>();
        let file_at = file;
        let now = crate::station::now_ms();
        let item = |id: u64, what: What, copied: bool, ago_min: u64| Item { id, what, added_ms: now - ago_min * 60_000, pinned: id == 2, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let items = || vec![
            item(10, What::Files { paths: vec![file("README.zh-CN.md")], kept: Vec::new() }, true, 2),
            item(11, What::Link { url: "https://glancepc.com/app".into() }, true, 9),
            item(12, What::Text { text: "cargo build --profile fast".into() }, true, 30),
            item(1, What::Files { paths: vec![file("icons/128x128@2x.png")], kept: Vec::new() }, false, 400),
            item(2, What::Text { text: "会议改到周四下午三点
地点：二楼小会议室
记得带上季度报表".into() }, false, 180),
            item(3, What::Link { url: "https://github.com/lulu-loopp/glance/releases".into() }, false, 60),
            item(4, What::Files { paths: vec![file("Cargo.toml"), file("README.md"), file("LICENSE")], kept: Vec::new() }, false, 20),
            item(5, What::Files { paths: vec![file("docs/images")], kept: Vec::new() }, false, 3),
            item(6, What::Files { paths: vec![file("docs/images/banner-zh.webp")], kept: Vec::new() }, false, 1),
        ];
        crate::station::thumbs::start(|| {});
        {
            use crate::station::recent::{Came, Kind};
            let came = |file: u128, name: &str, ago_min: u64, bytes: u64, kind: Kind, site: Option<&str>| Came::of(crate::station::recent::Key { drive: 'C', file }, file_at(name), now - ago_min * 60_000, bytes, kind).downloaded_from(site);
            let mut files = vec![
                came(1, "docs/images/banner-zh.webp", 3, 182_000, Kind::Screenshot, None),
                came(2, "Cargo.toml", 25, 6_100_000, Kind::Archive, Some("github.com")),
                came(3, "README.zh-CN.md", 70, 21_000, Kind::Document, None),
                came(4, "icons/128x128@2x.png", 26 * 60, 5_600_000, Kind::Picture, Some("wallhaven.cc")),
                came(5, "README.md", 4 * 24 * 60, 64_000, Kind::Document, None),
            ];
            // Pictures copied into one folder together, a second apart.
            let names = ["banner-zh.webp", "desktop-zh.webp", "looks-zh.webp", "music.webp", "widgets-zh.webp", "workbench-zh.webp"];
            for (at, name) in names.iter().enumerate() {
                let mut came = came(20 + at as u128, &format!("docs/images/{name}"), 0, 300_000, Kind::Picture, None);
                came.came_ms = now - 40 * 60_000 + at as u64 * 1_000;
                files.push(came);
            }
            files.sort_by_key(|came| std::cmp::Reverse(came.came_ms));
            crate::station::recent::pretend(files);
        }
        let (pages, lanes) = ([ShelfView::Cards, ShelfView::List, ShelfView::Large], 6);
        let (lane_w, lane_h) = (COLUMN_WIDTH, 360.0);
        let rows = [(Skin::Glass, false), (Skin::Glass, true), (Skin::Fluent, false), (Skin::Fluent, true), (Skin::Paper, false), (Skin::Paper, true)];
        let (w, h) = (lanes as f32 * (lane_w + 12.0), rows.len() as f32 * (lane_h + 12.0));
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let draw = || gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
            frame.fill(Color::hex(0x7A8CA6, 1.0), 0.0, 0.0, w, h);
            for (row, (skin, dark)) in rows.iter().enumerate() {
                let theme = Theme::new(*skin, *dark);
                for column in 0..lanes {
                    let (x, y) = (column as f32 * (lane_w + 12.0) + 6.0, row as f32 * (lane_h + 12.0) + 6.0);
                    crate::station::run::pretend(items(), pages[if column == 5 { 1 } else { column.min(2) }]);
                    let tab = match column {
                        3 => Tab::Copies(Default::default()),
                        4 | 5 => Tab::Recent(Default::default()),
                        _ => Tab::default(),
                    };
                    let ground = match skin {
                        Skin::Paper => theme.paper,
                        Skin::Fluent => if *dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                        Skin::Glass => if *dark { Color::hex(0x2A3550, 0.92) } else { Color::hex(0xE4EAF2, 0.9) },
                    };
                    frame.fill_rounded(ground, x, y, lane_w, lane_h, theme.radius);
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                    let seen = Seen::of(history);
                    let hover = match column {
                        0 => Some(Hit::Shelf(3)),
                        1 => Some(Hit::Shelf(4)),
                        2 => Some(Hit::Shelf(1)),
                        3 => Some(Hit::Copied(11)),
                        4 => Some(Hit::Recent(crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file: 2 }))),
                        5 => Some(Hit::Recent(crate::station::recent::Entry::Burst(Default::default(), crate::station::recent::Key { drive: 'C', file: 25 }))),
                        _ => None,
                    };
                    // (What is under the pointer with the preview's shortcut said on it, as after a rest there.)
                    let hint = hover.map(|hit| (hit, 1.0, "Ctrl+Q"));
                    let scene = Scene { music_apart: false, hint, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab, hover, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let lane = Lane { id: "station".into(), blocks: station_lane(true, tab, Lang::Zh), ink: theme.ink("station") };
                    let area = Rect { x, y, w: lane_w, h: lane.height(&theme) };
                    paint_lane(frame, &scene, &lane, area, (0.0, 0.0), Pass::Content, &mut Vec::new());
                }
            }
        }).expect("drawn");
        // (The pictures made meanwhile, on the station's own thread: drawn again with them.)
        let _ = draw();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let pixels = draw();
        crate::studio::save_png(&std::path::PathBuf::from(format!("{}/target/station-pages.png", env!("CARGO_MANIFEST_DIR"))), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
    }

    /// The devices nearby at the station's foot in each skin, light and dark (the rows): rising, one under the pointer,
    /// dimmed (what is dragged may not leave this PC), a sending waiting, going, sent, none found yet, one waiting under
    /// the pointer (to be cancelled), and one asking for a PIN (the columns): `cargo test --features studio --lib -- --ignored send_strip` writes `target/send-strip.png`.
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn send_strip() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        use crate::nearby::Sending;
        use crate::station::send::{ChipShown, Shown};
        let _pretending = crate::pretending();
        use crate::station::shelf::{Item, What};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let file = |name: &str| std::path::PathBuf::from(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).components().collect::<std::path::PathBuf>();
        let now = crate::station::now_ms();
        let item = |id: u64, what: What, ago_min: u64| Item { id, what, added_ms: now - ago_min * 60_000, pinned: false, copied: false, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let items = || vec![
            item(1, What::Files { paths: vec![file("icons/128x128@2x.png")], kept: Vec::new() }, 400),
            item(2, What::Text { text: "会议改到周四下午三点\n地点：二楼小会议室".into() }, 180),
            item(3, What::Link { url: "https://github.com/lulu-loopp/glance/releases".into() }, 60),
            item(4, What::Files { paths: vec![file("Cargo.toml"), file("README.md")], kept: Vec::new() }, 20),
            item(5, What::Files { paths: vec![file("docs/images/banner-zh.webp")], kept: Vec::new() }, 1),
        ];
        crate::station::thumbs::start(|| {});
        let chip = |alias: &str, kind: &str, grown: f32, lit: bool, sending: Option<(Sending, f32)>| ChipShown { key: crate::station::send::key_of(alias), alias: alias.into(), kind: Some(kind.into()), grown, lit, sending };
        let three = |over: bool, sending: Option<(Sending, f32)>| vec![
            chip("Galaxy Z Fold6", "mobile", if over { 1.0 } else { 0.0 }, over, sending),
            chip("iPhone 15", "mobile", 0.0, false, None),
            chip("MacBook Air", "desktop", 0.0, false, None),
        ];
        let states = [
            Shown { up: 0.55, open: true, stays_here: false, chips: three(false, None) },
            Shown { up: 1.0, open: true, stays_here: false, chips: three(true, None) },
            Shown { up: 1.0, open: false, stays_here: true, chips: three(false, None) },
            Shown { up: 1.0, open: false, stays_here: false, chips: three(false, Some((Sending::Waiting, 0.0))) },
            Shown { up: 1.0, open: false, stays_here: false, chips: three(false, Some((Sending::Going { done: 46, of: 100 }, 0.0))) },
            Shown { up: 1.0, open: false, stays_here: false, chips: three(false, Some((Sending::Sent, 1.0))) },
            Shown { up: 1.0, open: true, stays_here: false, chips: Vec::new() },
            // (Under the pointer as it waits: to be cancelled. Asking for a PIN.)
            Shown { up: 1.0, open: false, stays_here: false, chips: three(false, Some((Sending::Waiting, 0.0))) },
            Shown { up: 1.0, open: false, stays_here: false, chips: three(false, Some((Sending::Pin { tried: 0 }, 0.0))) },
        ];
        let hovered = |column: usize| (column == 7).then(|| Hit::SendTo(crate::station::send::key_of("Galaxy Z Fold6")));
        let (lane_w, lane_h) = (COLUMN_WIDTH, 360.0);
        let rows = [(Skin::Glass, false), (Skin::Glass, true), (Skin::Fluent, false), (Skin::Fluent, true), (Skin::Paper, false), (Skin::Paper, true)];
        let (w, h) = (states.len() as f32 * (lane_w + 12.0), rows.len() as f32 * (lane_h + 12.0));
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let draw = || gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
            frame.fill(Color::hex(0x7A8CA6, 1.0), 0.0, 0.0, w, h);
            for (row, (skin, dark)) in rows.iter().enumerate() {
                let theme = Theme::new(*skin, *dark);
                for (column, state) in states.iter().enumerate() {
                    let (x, y) = (column as f32 * (lane_w + 12.0) + 6.0, row as f32 * (lane_h + 12.0) + 6.0);
                    crate::station::run::pretend(items(), ShelfView::Cards);
                    crate::station::send::pretend(Some(state.clone()));
                    let ground = match skin {
                        Skin::Paper => theme.paper,
                        Skin::Fluent => if *dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                        Skin::Glass => if *dark { Color::hex(0x2A3550, 0.92) } else { Color::hex(0xE4EAF2, 0.9) },
                    };
                    frame.fill_rounded(ground, x, y, lane_w, lane_h, theme.radius);
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                    let seen = Seen::of(history);
                    let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: hovered(column), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let lane = Lane { id: "station".into(), blocks: station_lane(true, Tab::default(), Lang::Zh), ink: theme.ink("station") };
                    let area = Rect { x, y, w: lane_w, h: lane.height(&theme) };
                    paint_lane(frame, &scene, &lane, area, (0.0, 0.0), Pass::Content, &mut Vec::new());
                }
            }
        }).expect("drawn");
        // (The pictures made meanwhile, on the station's own thread: drawn again with them.)
        let _ = draw();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let pixels = draw();
        crate::station::send::pretend(None);
        crate::studio::save_png(&std::path::PathBuf::from(format!("{}/target/send-strip.png", env!("CARGO_MANIFEST_DIR"))), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
    }

    /// A station's page, whose drawing is kept while what it shows is the same (see `render::PanelLayers::draw_on`), is
    /// told to be drawn again as the devices nearby at its foot change: a device lit, then not, and the strip gone. Not
    /// told, a device stayed lit on the screen up to a second after the pointer left it.
    #[test]
    fn a_station_is_drawn_again_as_its_strip_changes() {
        use crate::station::send::{pretend, ChipShown, Shown};
        use std::hash::{DefaultHasher, Hash, Hasher};
        let _pretending = crate::pretending();
        let pages = [
            Block::Shelf { tiles: Vec::new(), page: LanePage::default(), shows: Shows::Row, tall: 100.0, said: None, over: false },
            Block::Copies { tiles: Vec::new(), page: copies_page(ShelfView::Cards), tall: 100.0 },
            Block::Recent { rows: Vec::new(), page: recent_page(ShelfView::Cards), tall: 100.0, nowhere: false },
        ];
        let hashed = |block: &Block| {
            let mut hasher = DefaultHasher::new();
            block.hash(&mut hasher);
            hasher.finish()
        };
        let strip = |lit: bool| Shown { up: 1.0, open: true, stays_here: false, chips: vec![ChipShown { key: 1, alias: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), grown: 1.0, lit, sending: None }] };
        for page in &pages {
            pretend(Some(strip(true)));
            let lit = hashed(page);
            assert_eq!(hashed(page), lit, "drawn again with nothing changed");
            pretend(Some(strip(false)));
            let left = hashed(page);
            assert_ne!(left, lit, "a device let go of by the pointer still drawn lit");
            pretend(None);
            assert_ne!(hashed(page), left, "the strip gone still drawn");
        }
    }

    /// The network module tells its IPv4 and IPv6 addresses and its gateway (each as it has been seen), a press on each
    /// one it has now copying it; the one copied says so in place of its name for a while, then its name again.
    #[test]
    fn the_network_tells_its_addresses_a_press_copies() {
        use super::*;
        use crate::reading::NetworkInfo;
        let network = |ipv6: Option<&str>| NetworkInfo { name: "Ethernet".into(), model: "Realtek".into(), ipv4: Some("10.0.0.19".into()), ipv6: ipv6.map(str::to_string), gateway: Some("10.0.0.1".into()), link_bps: 0, wifi: None };
        let info = info();
        let theme = Theme::new(Skin::Glass, true);
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &["network".to_string()]);
        prefs.set_item("network", "address", true);
        prefs.set_item("network", "gateway", true);
        let facts = |history: &'static [Arc<Sample>], seen: &Seen| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let blocks = lane(&scene, "network", Detail::Full).unwrap();
            blocks.into_iter().find_map(|block| if let Block::Facts { rows, presses, .. } = block { Some((rows.into_iter().map(|(name, value, _)| format!("{name}: {value}")).collect::<Vec<_>>(), presses)) } else { None }).unwrap()
        };
        let leak = |sample: Sample| -> &'static [Arc<Sample>] { Box::leak(Box::new([Arc::new(sample)])) };
        let both = leak(Sample { network: Some(network(Some("2603:6010::19"))), ..sample(None, None, None) });
        let seen = Seen::of(both);
        let (rows, presses) = facts(both, &seen);
        let at = |name: &str| rows.iter().position(|row| row.starts_with(name)).unwrap();
        assert_eq!(rows[at("IPv4")..=at("网关")], ["IPv4: 10.0.0.19", "IPv6: 2603:6010::19", "网关: 10.0.0.1"]);
        assert_eq!(presses.iter().map(|(row, hit, _)| (*row, *hit)).collect::<Vec<_>>(), [(at("IPv4"), Hit::Address(Address::V4)), (at("IPv6"), Hit::Address(Address::V6)), (at("网关"), Hit::Address(Address::Gateway))]);
        // (The IPv6 address gone, as seen before: its line stays, unread, and a press on it does nothing.)
        let (rows, presses) = facts(leak(Sample { network: Some(network(None)), ..sample(None, None, None) }), &seen);
        assert!(rows.contains(&"IPv6: —".to_string()));
        assert!(!presses.iter().any(|(_, hit, _)| *hit == Hit::Address(Address::V6)));
        // (Never seen: no line.)
        let none = leak(Sample { network: Some(network(None)), ..sample(None, None, None) });
        assert!(!facts(none, &Seen::of(none)).0.iter().any(|row| row.starts_with("IPv6")));
        // Copied: said so over its name, coming over it and giving it back eased (drawn each frame meanwhile), held
        // between, till `COPIED_FOR` has gone by.
        let now = std::time::Instant::now();
        Address::Gateway.noted_copied(now);
        let said = |at: std::time::Duration| Address::Gateway.said(now + at);
        assert_eq!((said(std::time::Duration::ZERO), said(COPIED_FADE), said(COPIED_FOR / 2), said(COPIED_FOR)), (0, 255, 255, 0));
        assert!((1..255).contains(&said(COPIED_FADE / 2)) && (1..255).contains(&said(COPIED_FOR - COPIED_FADE / 2)));
        assert!(said(COPIED_FADE / 4) < said(COPIED_FADE / 2) && said(COPIED_FOR - COPIED_FADE / 4) < said(COPIED_FOR - COPIED_FADE / 2));
        assert_eq!(Address::V4.said(now + COPIED_FADE), 0);
        assert_eq!(copied_due(now), Some(now + COPIED_FRAME));
        assert_eq!(copied_due(now + COPIED_FADE), Some(now + COPIED_FOR - COPIED_FADE));
        assert_eq!(copied_due(now + COPIED_FOR - COPIED_FADE), Some(now + COPIED_FOR - COPIED_FADE + COPIED_FRAME));
        assert_eq!(copied_due(now + COPIED_FOR), None);
    }

    /// With more than one drive, each drive's line tells its reading and writing (by the drive's number: one not read
    /// tells only its temperature, or that it is not read) and its temperature, each as switched on; with neither switched on there are no lines of drives.
    #[test]
    fn each_drive_tells_its_reading_and_writing() {
        use super::*;
        use crate::reading::{DriveRate, DriveTemperature};
        let info = StaticInfo { drives: vec!["NVMe".into(), "USB".into()], drive_ids: vec![0, 2], ..info() };
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(Sample {
            drive_rates: vec![DriveRate { id: 0, read: Some(3.0 * 1024.0 * 1024.0), write: Some(0.0) }, DriveRate { id: 1, read: Some(1.0), write: Some(1.0) }],
            drive_temps: vec![DriveTemperature { id: 0, name: "NVMe".into(), celsius: 41.0 }],
            ..sample(None, None, None)
        })]));
        let theme = Theme::new(Skin::Glass, true);
        let seen = Seen::of(history);
        let rows = |off: &[&str]| {
            let mut prefs = Prefs::resolve(&serde_json::Value::Null, &["disk".to_string()]);
            for name in off {
                prefs.set_item("disk", name, false);
            }
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let blocks = lane(&scene, "disk", Detail::Full).unwrap();
            let rows = blocks.into_iter().find_map(|block| if let Block::Columns { rows, .. } = block { Some(rows) } else { None }).unwrap();
            // Each row's cells, by column: "" for an empty one.
            rows.into_iter()
                .map(|(name, cells)| format!("{name}: {}", cells.iter().map(|cell| cell.as_ref().map_or(String::new(), |cell| [cell.lead.as_str(), &cell.value].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>().join(" | ")))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&[]), ["NVMe: 读 3.0 MB/s | 写 0 B/s | 41 °C", "USB: — |  | "]);
        assert_eq!(rows(&["drives"]), ["NVMe: 读 3.0 MB/s | 写 0 B/s", "USB: — | "]);
        assert_eq!(rows(&["rates"]), ["NVMe: 41 °C", "USB: —"]);
        assert!(rows(&["rates", "drives"]).is_empty());
    }

    /// Readings set in columns line up down the rows: each column's words before its readings start at one place,
    /// its values end at one place, past the widest of them; an empty cell leaves its column where it is, a column
    /// empty in every row takes no room, and the gaps narrow (not below the least) where the room is short.
    #[test]
    fn columns_line_up_down_the_rows() {
        use super::*;
        let cell = |lead: &str, value: &str| Some(Cell { lead: lead.into(), value: value.into(), hot: false });
        let rows = vec![
            ("WDC".to_string(), vec![cell("读", "0 B/s"), cell("写", "0 B/s"), None, cell("", "31 °C")]),
            ("Sandisk".to_string(), vec![cell("读", "257 KB/s"), cell("写", "3.4 MB/s"), None, cell("", "36 °C")]),
            ("USB".to_string(), vec![None, None, None, cell("", "—")]),
        ];
        // Ten DIPs a character.
        let measure = |text: &str| text.chars().count() as f32 * 10.0;
        let at = columns(&rows, 400.0, 0.0, measure);
        // 读 + gap, then the widest read value (257 KB/s, 8 chars), the gap (at most the most), and on.
        assert_eq!(at[0], (0.0, 10.0 + LEAD_GAP + 80.0));
        assert_eq!(at[1], (at[0].1 + COLUMN_GAP, at[0].1 + COLUMN_GAP + 10.0 + LEAD_GAP + 80.0));
        assert_eq!(at[2], (at[1].1 + COLUMN_GAP, at[1].1 + COLUMN_GAP));
        assert_eq!(at[3], (at[1].1 + COLUMN_GAP, at[1].1 + COLUMN_GAP + 50.0));
        // Given less, they fill the room: the last ends where it does.
        let used = 2.0 * (10.0 + LEAD_GAP + 80.0) + 50.0;
        let tight = columns(&rows, used + 2.0 * 8.0, 0.0, measure);
        assert_eq!((tight[0].0, tight[1].0 - tight[0].1, tight[3].1), (0.0, 8.0, used + 16.0));
        // Short even with the least gaps: those kept, and they start before the room, by what it is short (no more
        // than they may borrow).
        let short = columns(&rows, used, 40.0, measure);
        assert_eq!((short[0].0, short[1].0 - short[0].1, short[3].1), (-2.0 * COLUMN_GAP_LEAST, COLUMN_GAP_LEAST, used));
        let shorter = columns(&rows, used - 100.0, 40.0, measure);
        assert_eq!(shorter[0].0, -40.0);
    }

    /// The storage lane tells each folder in its order under its drives, with its size (said, where that is not known),
    /// those of one name with the folder or drive each is in, and takes a folder dragged anywhere on it; with no drives
    /// switched on it tells the folders alone, and with neither there is none.
    #[test]
    fn the_storage_lane_tells_its_folders() {
        use super::*;
        use crate::folders::{Folder, Held};
        let _device = crate::ui::gfx::held().unwrap();
        let _pretending = crate::pretending();
        let folder = |path: &str, bytes: Option<u64>, away: bool| Folder { path: path.into(), name: path.rsplit('\\').next().unwrap().into(), held: bytes.map(|bytes| Held { bytes, files: 1, largest: Vec::new() }), away, days: Vec::new() };
        let told = [folder(r"D:\项目", Some(3 << 30), false), folder(r"C:\备份\项目", None, false), folder(r"C:\下载", Some(5 << 20), true)];
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(Sample { volumes: vec![crate::reading::VolumeSample { name: "C:".into(), used: 1 << 30, total: 2 << 30 }], ..sample(None, None, None) })]));
        let bare: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let theme = Theme::new(Skin::Glass, true);
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let drawn = |history: &'static [Arc<Sample>], folders: &[Folder]| {
            crate::folders::pretend(folders.to_vec());
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["storage".to_string()]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let lane = Lane { id: "storage".into(), blocks: lane(&scene, "storage", Detail::Full)?, ink: theme.ink("storage") };
            let (width, tall) = (COLUMN_WIDTH, lane.height(&theme));
            let mut hits = Vec::new();
            gfx.draw_offscreen((width as u32, tall.ceil() as u32), 1.0, |frame| paint_lane(frame, &scene, &lane, Rect { x: 0.0, y: 0.0, w: width, h: tall }, (0.0, 0.0), Pass::Content, &mut hits)).expect("drawn");
            let rows = lane.blocks.iter().find_map(|block| if let Block::Folders { rows, .. } = block { Some(format!("{rows:?}")) } else { None }).unwrap();
            Some((rows, hits, (width, tall)))
        };
        let number = |path: &str| Hit::Folder(crate::folders::number_of(path));
        let (rows, hits, (width, tall)) = drawn(history, &told).unwrap();
        let of = |hits: &[HitBox]| hits.iter().map(|hit| hit.4).filter(|hit| matches!(hit, Hit::Drive(_) | Hit::Folder(_))).collect::<Vec<_>>();
        assert_eq!(of(&hits), [Hit::Drive('C'), number(r"D:\项目"), number(r"C:\备份\项目"), number(r"C:\下载")]);
        for said in ["3.0 GB", "正在统计", "不可用", r#"within: Some("D:")"#, r#"within: Some("备份")"#] {
            assert!(rows.contains(said), "{said}: {rows}");
        }
        // Each in the lane, none over another, under the drives; all the lane where a folder may be let go, under them.
        let boxes: Vec<&HitBox> = hits.iter().filter(|hit| matches!(hit.4, Hit::Drive(_) | Hit::Folder(_))).collect();
        assert!(boxes.windows(2).all(|two| two[0].1 + two[0].3 <= two[1].1 + 0.01), "{boxes:?}");
        assert!(boxes.iter().all(|hit| hit.0 >= 0.0 && hit.0 + hit.2 <= width && hit.1 + hit.3 <= tall));
        let last = hits.last().unwrap();
        assert_eq!((last.4, (last.2, last.3)), (Hit::FoldersArea, (width, tall)));
        assert_eq!(Hit::FoldersArea.lands(), Some(crate::station::run::Lands::Folders));
        assert!(!Hit::FoldersArea.takes_press() && Hit::Folder(1).takes_press());
        // The folders alone; neither; the drives alone, as ever, and a folder taken all the same.
        assert_eq!(of(&drawn(bare, &told[..1]).unwrap().1), [number(r"D:\项目")]);
        assert!(drawn(bare, &[]).is_none());
        let (_, hits, _) = drawn(history, &[]).unwrap();
        assert_eq!(of(&hits), [Hit::Drive('C')]);
        assert!(hits.iter().any(|hit| hit.4 == Hit::FoldersArea));
    }

    /// Folders as the storage lane tells them, and the card of one: under the drives (two of one name, one being counted,
    /// one not there), a folder dragged over, with no drives, and a lane with none, in each skin:
    /// `cargo test --features studio --lib -- --ignored folders_in_storage`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn folders_in_storage() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        use super::super::{hover_card, menu};
        use crate::folders::{Folder, Held};
        let _pretending = crate::pretending();
        let gb = |gb: f64| (gb * (1u64 << 30) as f64) as u64;
        let today = crate::folders::today();
        let folder = |path: &str, size: Option<f64>, days: &[f64]| Folder {
            path: path.into(),
            name: path.rsplit('\\').next().unwrap().into(),
            held: size.map(|size| Held { bytes: gb(size), files: 412_880, largest: vec![("target".into(), gb(size * 0.6)), ("素材".into(), gb(size * 0.2)), ("一个名称很长的归档文件夹，包含以前各年的项目文件.zip".into(), gb(size * 0.1))] }),
            away: false,
            days: days.iter().enumerate().map(|(at, size)| (today - (days.len() - 1 - at) as i64, gb(*size))).collect(),
        };
        let folders = || vec![
            folder(r"C:\Users\示例\Downloads", Some(38.2), &[36.6, 36.6, 37.1, 37.1, 36.2, 37.8, 38.2, 38.2]),
            folder(r"D:\游戏", Some(412.6), &[388.3, 388.3, 401.0, 412.2]),
            folder(r"D:\项目", Some(96.4), &[99.5, 99.7, 99.9, 98.2, 97.6, 96.9, 96.4, 96.4]),
            folder(r"C:\备份\项目", None, &[]),
            folder(r"D:\素材\2024 至 2026 年拍摄的全部照片与视频", Some(1260.0), &[1260.0]),
            Folder { away: true, ..folder(r"F:\影片", Some(12.0), &[12.0]) },
        ];
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(Sample { volumes: vec![crate::reading::VolumeSample { name: "C:".into(), used: 612 << 30, total: 930 << 30 }, crate::reading::VolumeSample { name: "D:".into(), used: 1270 << 30, total: 1863 << 30 }], ..sample(None, None, None) })]));
        let bare: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let columns: [(&'static [Arc<Sample>], Vec<Folder>, Option<usize>, bool); 4] = [(history, folders(), Some(2), false), (history, folders()[..2].to_vec(), None, true), (bare, folders()[..3].to_vec(), Some(0), false), (history, Vec::new(), None, true)];
        let out = std::env::var("GLANCE_SHOTS").map_or_else(|_| std::path::PathBuf::from(format!("{}/target", env!("CARGO_MANIFEST_DIR"))), std::path::PathBuf::from);
        let _ = std::fs::create_dir_all(&out);
        let (lane_w, lane_h) = (COLUMN_WIDTH, 320.0);
        for (skin, name) in [(Skin::Glass, "folders-glass.png"), (Skin::Fluent, "folders-windows11.png"), (Skin::Paper, "folders-paper.png")] {
            let (w, h) = (6.0 * (lane_w + 36.0), 2.0 * (lane_h + 36.0) + 12.0);
            let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
            let pixels = gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                frame.fill(Color::hex(0x7A8CA6, 1.0), 0.0, 0.0, w, h);
                for (row, dark) in [false, true].into_iter().enumerate() {
                    let theme = Theme::new(skin, dark);
                    let ground = match skin {
                        Skin::Paper => theme.paper,
                        Skin::Fluent => if dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                        Skin::Glass => if dark { Color::hex(0x2A3550, 0.92) } else { Color::hex(0xE4EAF2, 0.9) },
                    };
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["storage".to_string()]));
                    let y = row as f32 * (lane_h + 36.0) + 24.0;
                    for (column, (history, told, hover, over)) in columns.iter().enumerate() {
                        let x = column as f32 * (lane_w + 36.0) + 24.0;
                        crate::folders::pretend(told.clone());
                        crate::station::run::pretend_folders_over(*over);
                        let seen = Seen::of(history);
                        let hover = hover.map(|at| Hit::Folder(crate::folders::number_of(&told[at].path)));
                        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                        let Some(blocks) = lane(&scene, "storage", Detail::Full) else { continue };
                        let lane = Lane { id: "storage".into(), blocks, ink: theme.ink("storage") };
                        let tall = lane.height(&theme);
                        frame.fill_rounded(ground, x, y, lane_w, tall, theme.radius);
                        paint_lane(frame, &scene, &lane, Rect { x, y, w: lane_w, h: tall }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                    }
                    // Its cards: over a week, and since less; not there.
                    crate::folders::pretend(folders());
                    let seen = Seen::of(history);
                    let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                    let mut top = y;
                    for (at, x) in [(2, 4.0), (5, 4.0), (1, 5.0)] {
                        let x = x * (lane_w + 36.0) + 24.0;
                        if x > 5.0 * lane_w {
                            top = y;
                        }
                        let card = folders::card(&scene, crate::folders::number_of(&folders()[at].path)).unwrap();
                        let area = Layout::with_columns(vec![card.height(&theme)], 1, &theme).lanes()[0];
                        let (plate, shift) = hover_card::sheet_of(&theme, area);
                        frame.within(windows_numerics::Matrix3x2::translation(x, top), |frame| {
                            menu::plain(frame, menu::Look::of(skin, dark), 0.0, plate, hover_card::round(&theme, plate), |frame| {
                                if skin == Skin::Glass {
                                    frame.fill_rounded(ground, 0.0, 0.0, plate.0, plate.1, theme.radius);
                                }
                                hover_card::write(frame, &scene, &card, area, shift);
                            });
                        });
                        top += plate.1 + 14.0;
                    }
                }
            }).expect("drawn");
            crate::studio::save_png(&out.join(name), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
        }
    }

    /// Recently copied with some of it pinned and tagged, in each skin, light and dark (a row each): all of it, what is
    /// pinned first (shown, folded away, as cards), what is pinned alone (by a tag, its pin under the pointer, more tags
    /// than fit, nothing of a tag). Written to the folder `GLANCE_SHOTS` names (else `target`), a picture for each
    /// skin: `cargo test --features studio --lib -- --ignored copied_and_pinned`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn copied_and_pinned() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        use crate::station::shelf::{Filter, Item, Tag, What};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let file = |name: &str| std::path::PathBuf::from(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).components().collect::<std::path::PathBuf>();
        let now = crate::station::now_ms();
        let item = |id: u64, what: What, ago_min: u64, tags: &[u32], pinned: bool| Item { id, what, added_ms: now - ago_min * 60_000, pinned, copied: true, stays_here: false, own_bytes: 0, from: None, used_ms: if pinned { now - (ago_min / 2) * 60_000 } else { 0 }, tags: tags.to_vec(), held: false, freed_ms: 0, alone: false };
        let put = |id: u64, what: What, ago_min: u64, tags: &[u32], pinned: bool| Item { copied: false, ..item(id, what, ago_min, tags, pinned) };
        let text = |text: &str| What::Text { text: text.into() };
        let items = || vec![
            item(1, text("您好，收到了，今天下班前给您答复。"), 9000, &[1], true),
            item(2, text("cargo build --profile fast --bin glance"), 4000, &[2], true),
            item(3, What::Link { url: "https://glancepc.com/app".into() }, 2000, &[], true),
            item(4, text("麻烦把地址和联系电话发我一下，谢谢。"), 1400, &[1], true),
            item(5, text("git log --oneline -20"), 900, &[2, 3], true),
            item(10, What::Files { paths: vec![file("README.zh-CN.md")], kept: Vec::new() }, 50, &[], false),
            item(11, What::Link { url: "https://github.com/lulu-loopp/glance/releases".into() }, 30, &[], false),
            item(12, text("会议改到周四下午三点"), 9, &[], false),
            item(13, text("二楼小会议室"), 2, &[3], false),
            put(20, What::Files { paths: vec![file("icons/128x128@2x.png")], kept: Vec::new() }, 400, &[3], true),
            put(21, text("会议改到周四下午三点\n地点：二楼小会议室"), 180, &[], false),
            put(22, What::Link { url: "https://github.com/lulu-loopp/glance/releases".into() }, 60, &[1, 3], false),
            put(23, What::Files { paths: vec![file("docs/images/banner-zh.webp")], kept: Vec::new() }, 1, &[], false),
        ];
        {
            use crate::station::recent::{Came, Key, Kind, Marks};
            let came = |at: u128, name: &str, ago_min: u64, kind: Kind, pinned: bool, tags: &[u32]| Came::of(Key { drive: 'C', file: at }, file(name), now - ago_min * 60_000, 64_000, kind).marked(Marks { pinned, tags: tags.to_vec(), freed_ms: 0 });
            crate::station::recent::pretend(vec![
                came(1, "docs/images/banner-zh.webp", 3, Kind::Screenshot, false, &[]),
                came(2, "Cargo.toml", 25, Kind::Archive, false, &[2]),
                came(3, "README.zh-CN.md", 70, Kind::Document, true, &[1, 3]),
                came(4, "README.md", 26 * 60, Kind::Document, false, &[]),
                came(5, "icons/128x128@2x.png", 5 * 24 * 60, Kind::Picture, true, &[]),
            ]);
        }
        let recent = |at: u128| crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file: at });
        let tags = |names: &[&str]| names.iter().enumerate().map(|(at, name)| Tag { id: at as u32 + 1, name: (*name).into() }).collect::<Vec<_>>();
        let few = || tags(&["常用回复", "命令", "项目"]);
        let many = || tags(&["常用回复", "命令", "项目", "地址", "发票抬头", "代码片段"]);
        crate::station::thumbs::start(|| {});
        use crate::settings::{PinsFolded, StationPage};
        use crate::station::{recent::Filter as Lately, Thing};
        let open = PinsFolded::default;
        let folded = || {
            let mut folded = PinsFolded::default();
            folded.turn(StationPage::Copies);
            folded
        };
        let columns = [
            (Tab::Copies(Filter::All), ShelfView::List, few(), open(), Some(Hit::Copied(12)), 0.0),
            (Tab::Copies(Filter::All), ShelfView::List, few(), folded(), Some(Hit::PinsHead(StationPage::Copies)), 0.0),
            (Tab::Copies(Filter::All), ShelfView::Cards, few(), open(), Some(Hit::Copied(13)), 0.0),
            (Tab::Copies(Filter::All), ShelfView::Large, few(), open(), Some(Hit::PinThing(Thing::Item(4))), 0.0),
            (Tab::Copies(Filter::Pinned), ShelfView::List, few(), open(), Some(Hit::TagThing(Thing::Item(4))), 0.0),
            (Tab::Copies(Filter::Tagged(2)), ShelfView::List, many(), open(), Some(Hit::TagMore(2)), 60.0),
            (Tab::Shelf(Filter::All), ShelfView::Cards, few(), open(), Some(Hit::Shelf(22)), 0.0),
            (Tab::Shelf(Filter::All), ShelfView::List, few(), open(), Some(Hit::Shelf(20)), 0.0),
            (Tab::Shelf(Filter::Tagged(2)), ShelfView::List, few(), open(), None, 0.0),
            (Tab::Recent(Lately::All), ShelfView::List, few(), open(), Some(Hit::Recent(recent(2))), 0.0),
            (Tab::Recent(Lately::All), ShelfView::Cards, few(), open(), Some(Hit::PinThing(Thing::Recent(recent(5)))), 0.0),
            (Tab::Recent(Lately::Tagged(1)), ShelfView::List, few(), open(), None, 0.0),
        ];
        let (lane_w, lane_h) = (COLUMN_WIDTH, 430.0);
        let out = std::env::var("GLANCE_SHOTS").map_or_else(|_| std::path::PathBuf::from(format!("{}/target", env!("CARGO_MANIFEST_DIR"))), std::path::PathBuf::from);
        let _ = std::fs::create_dir_all(&out);
        for (skin, name) in [(Skin::Glass, "pinned-glass.png"), (Skin::Fluent, "pinned-windows11.png"), (Skin::Paper, "pinned-paper.png")] {
            let (w, h) = (columns.len() as f32 * (lane_w + 24.0), 2.0 * (lane_h + 24.0) + 12.0);
            let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
            let draw = || gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                frame.fill(Color::hex(0x7A8CA6, 1.0), 0.0, 0.0, w, h);
                for (row, dark) in [false, true].into_iter().enumerate() {
                    let theme = Theme::new(skin, dark);
                    let ground = match skin {
                        Skin::Paper => theme.paper,
                        Skin::Fluent => if dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                        Skin::Glass => if dark { Color::hex(0x2A3550, 0.92) } else { Color::hex(0xE4EAF2, 0.9) },
                    };
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                    let seen = Seen::of(history);
                    let y = row as f32 * (lane_h + 24.0) + 12.0;
                    for (column, (tab, view, tags, folded, hover, across)) in columns.iter().enumerate() {
                        let x = column as f32 * (lane_w + 24.0) + 12.0;
                        crate::station::run::pretend(items(), *view);
                        crate::station::run::pretend_tags(tags.clone(), folded.clone());
                        let mut scrolls = Scrolls::default();
                        scrolls.set(List::Choices, *across);
                        frame.fill_rounded(ground, x, y, lane_w, lane_h, theme.radius);
                        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls, tab: *tab, hover: *hover, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                        let lane = Lane { id: "station".into(), blocks: station_lane(true, *tab, Lang::Zh), ink: theme.ink("station") };
                        frame.clip(x, y, lane_w, lane_h);
                        paint_lane(frame, &scene, &lane, Rect { x, y, w: lane_w, h: lane.height(&theme) }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                        frame.unclip();
                    }
                }
            }).expect("drawn");
            let _ = draw();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let pixels = draw();
            crate::studio::save_png(&out.join(name), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
        }
    }

    /// What is pinned of a page is laid out first, apart: its heading, the first of it, the way to all of it where there
    /// is more, then the rest under theirs, or, in days, under those. Folded away only the headings are left of it, and
    /// with nothing pinned nothing is apart.
    #[test]
    fn what_is_pinned_is_laid_out_first() {
        let list = Shows::View(ShelfView::List);
        let (plain, whole) = shelf_places(list, 5, 324.0, 300.0);
        assert_eq!(grouped_places(list, 5, Groups::default(), &[], 324.0, 300.0), (plain, whole, Vec::new()));
        let (places, whole, headings) = grouped_places(list, 5, Groups { first: 3, pinned: 4, folded: false, under: 0 }, &[], 324.0, 300.0);
        assert_eq!(headings.iter().map(|one| one.1).collect::<Vec<_>>(), [Heading::Pinned, Heading::More, Heading::Rest]);
        let under = |at: usize| places[at].y + places[at].h;
        assert_eq!(headings[0].0, 0.0);
        assert!(places[0].y >= HEADING && headings[1].0 >= under(2) && headings[2].0 >= headings[1].0 + HEADING && places[3].y >= headings[2].0 + HEADING && whole >= under(4));
        // (All of it listed: no way to the rest of it.)
        let (_, _, headings) = grouped_places(list, 5, Groups { first: 3, pinned: 3, folded: false, under: 0 }, &[], 324.0, 300.0);
        assert_eq!(headings.iter().map(|one| one.1).collect::<Vec<_>>(), [Heading::Pinned, Heading::Rest]);
        let (places, _, headings) = grouped_places(list, 2, Groups { first: 0, pinned: 4, folded: true, under: 0 }, &[], 324.0, 300.0);
        assert_eq!(headings, [(0.0, Heading::Pinned), (HEADING, Heading::Rest)]);
        assert_eq!(places[0].y, 2.0 * HEADING + shelf_places(list, 1, 324.0, 300.0).0[0].y);
        // In days: each day over its own, none over what is pinned.
        let (places, whole, headings) = grouped_places(list, 4, Groups { first: 1, pinned: 1, folded: false, under: 0 }, &["今天", "今天", "昨天"], 324.0, 300.0);
        assert_eq!(headings.iter().map(|one| one.1).collect::<Vec<_>>(), [Heading::Pinned, Heading::Day("今天"), Heading::Day("昨天")]);
        assert!(headings[1].0 >= places[0].y + places[0].h && places[1].y >= headings[1].0 + DAY_ROW && headings[2].0 >= places[2].y + places[2].h && places[3].y >= headings[2].0 + DAY_ROW && whole >= places[3].y + places[3].h);
        let (_, _, headings) = grouped_places(list, 2, Groups::default(), &["今天", "昨天"], 324.0, 300.0);
        assert_eq!(headings.iter().map(|one| one.1).collect::<Vec<_>>(), [Heading::Day("今天"), Heading::Day("昨天")]);
    }

    /// Files come lately pinned (or no longer) turn the lane from how it was drawn, files come together moving as one,
    /// named the same whichever filter found them. Files come as they come do not.
    #[test]
    fn recent_files_pinned_move_to_their_place() {
        use crate::station::recent::{Came, Entry, Filter, Key, Kind, Marks};
        let t = 1_760_800_000_000;
        let came = |file: u128, pinned: bool| Came::of(Key { drive: 'D', file }, format!(r"D:\Phone\{file}.jpg").into(), t + file as u64 * 1_000, 1, Kind::Picture).marked(Marks { pinned, ..Default::default() });
        let files = |pinned: bool, more: bool| {
            let mut files: Vec<Came> = (1..=6).map(|file| came(file, pinned)).chain(more.then(|| came(9, false))).collect();
            files.extend((20..=21).map(|file| Came::of(Key { drive: 'C', file }, format!(r"C:\Docs\{file}.pdf").into(), t + 600_000 + file as u64 * 100_000, 1, Kind::Document)));
            files.sort_by_key(|came| std::cmp::Reverse(came.came_ms));
            files
        };
        crate::station::run::pretend(Vec::new(), ShelfView::List);
        crate::station::recent::pretend(files(false, false));
        let before = crate::station::Drawn::now();
        // (As the page lists them: see `lane_order`.)
        let row = || {
            let files = crate::station::recent::shown();
            let listed = crate::station::recent::page(&files, Filter::All, false);
            listed.first.iter().chain(&listed.rest).map(|(filter, row)| Hit::Recent(Entry::of_row(row, *filter))).find(|hit| matches!(hit, Hit::Recent(Entry::Burst(..)))).unwrap()
        };
        let was = row();
        crate::station::recent::pretend(files(false, true));
        assert!(!crate::station::Drawn::now().moved_from(&before));
        crate::station::recent::pretend(files(true, false));
        assert!(crate::station::Drawn::now().moved_from(&before));
        let now = row();
        assert!(was != now && tile_key(was) == tile_key(now));
    }

    /// What is on any page of the lane is pinned and tagged by its buttons, on its line and on its card alike: both there
    /// as the pointer is over it (or over one of them), a pinned one's pin always, pressed before the thing and within it.
    /// A right click on one is on the thing.
    #[test]
    fn a_thing_is_pinned_and_tagged_by_its_buttons() {
        use crate::station::{recent::{Entry, Key}, shelf::{Item, What}, Thing};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Glass, true), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let scene = |hover| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let items = |copied: bool| [1, 2, 3].map(|id: u64| Item { id, what: What::Text { text: "a".into() }, added_ms: id, pinned: id == 1, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false });
        let entry = |file: u128| Entry::File(Key { drive: 'C', file });
        let folder = crate::station::folder::Folder::own();
        let ink = theme.ink("station");
        for page in [Tab::default(), Tab::Copies(Default::default()), Tab::Recent(Default::default())] {
            let hit = |id: u64| match page {
                Tab::Shelf(_) => Hit::Shelf(id),
                Tab::Copies(_) => Hit::Copied(id),
                Tab::Recent(_) => Hit::Recent(entry(id as u128)),
            };
            let thing = |id: u64| Thing::of(hit(id)).unwrap();
            let held = items(page == Tab::Copies(Default::default()));
            for view in [ShelfView::List, ShelfView::Cards, ShelfView::Large] {
                let buttons = |hover: Option<Hit>| {
                    let mut hits = Vec::new();
                    let tiles: Vec<Tile> = held.iter().map(|item| Tile::of(item, &[], &folder, Lang::Zh, 0)).collect();
                    match page {
                        Tab::Shelf(_) => paint_shelf(&Nothing, &scene(hover), ink, (0.0, 0.0, 324.0), &tiles, &LanePage::default(), Shows::View(view), STATION_TALL, None, false, &mut hits),
                        Tab::Copies(_) => paint_copies(&Nothing, &scene(hover), ink, (0.0, 0.0, 324.0), &tiles, &copies_page(view), STATION_TALL, &mut hits),
                        Tab::Recent(_) => {
                            let rows: Vec<Lately> = (1..=3).map(|file| Lately { entry: entry(file), day: "今天", label: "a".into(), about: String::new(), when: String::new(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: file == 1, tags: Vec::new(), group: Grouped::Alone }).collect();
                            paint_recent(&Nothing, &scene(hover), ink, (0.0, 0.0, 324.0), &rows, &recent_page(view), STATION_TALL, false, &mut hits);
                        }
                    }
                    let mut found = Vec::new();
                    for (at, button) in hits.iter().enumerate().filter(|(_, one)| matches!(one.4, Hit::PinThing(_) | Hit::TagThing(_))) {
                        let of = button.4.button_of(&held).unwrap();
                        let line = hits.iter().position(|one| one.4 == of).unwrap();
                        assert!(at < line, "{page:?} {view:?}: the thing is pressed before its button");
                        let all = hits[line];
                        assert!(button.0 >= all.0 && button.1 >= all.1 && button.0 + button.2 <= all.0 + all.2 + 4.0 && button.1 + button.3 <= all.1 + all.3, "{page:?} {view:?}: {button:?} out of {all:?}");
                        found.push(button.4);
                    }
                    found
                };
                assert_eq!(buttons(None), [Hit::PinThing(thing(1))], "{page:?} {view:?}");
                assert_eq!(buttons(Some(hit(2))), [Hit::PinThing(thing(1)), Hit::PinThing(thing(2)), Hit::TagThing(thing(2))], "{page:?} {view:?}");
                assert_eq!(buttons(Some(Hit::TagThing(thing(3)))), [Hit::PinThing(thing(1)), Hit::PinThing(thing(3)), Hit::TagThing(thing(3))], "{page:?} {view:?}");
                assert_eq!(buttons(Some(Hit::PinThing(thing(1)))), [Hit::PinThing(thing(1)), Hit::TagThing(thing(1))], "{page:?} {view:?}");
            }
        }
    }

    /// The preview's shortcut is said on the thing the pointer rests on, in every form of every page of the lane: once,
    /// within the thing, and on a line clear of its buttons (its picture too small to hold it there).
    #[test]
    fn the_preview_shortcut_is_said_on_lines_as_on_cards() {
        use crate::station::{recent::{Entry, Key}, shelf::{Item, What}};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Glass, true), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let scene = |hover: Hit| Scene { music_apart: false, hint: Some((hover, 1.0, "Ctrl+Q")), info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: Some(hover), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let items = |copied: bool| [1, 2, 3].map(|id: u64| Item { id, what: What::Text { text: "a".into() }, added_ms: id, pinned: false, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false });
        let entry = |file: u128| Entry::File(Key { drive: 'C', file });
        let folder = crate::station::folder::Folder::own();
        let ink = theme.ink("station");
        for page in [Tab::default(), Tab::Copies(Default::default()), Tab::Recent(Default::default())] {
            let hit = match page {
                Tab::Shelf(_) => Hit::Shelf(2),
                Tab::Copies(_) => Hit::Copied(2),
                Tab::Recent(_) => Hit::Recent(entry(2)),
            };
            let held = items(page == Tab::Copies(Default::default()));
            for view in [ShelfView::List, ShelfView::Cards, ShelfView::Large] {
                let (said, mut hits) = (Said::default(), Vec::new());
                let tiles: Vec<Tile> = held.iter().map(|item| Tile::of(item, &[], &folder, Lang::Zh, 0)).collect();
                match page {
                    Tab::Shelf(_) => paint_shelf(&said, &scene(hit), ink, (0.0, 0.0, 324.0), &tiles, &LanePage::default(), Shows::View(view), STATION_TALL, None, false, &mut hits),
                    Tab::Copies(_) => paint_copies(&said, &scene(hit), ink, (0.0, 0.0, 324.0), &tiles, &copies_page(view), STATION_TALL, &mut hits),
                    Tab::Recent(_) => {
                        let rows: Vec<Lately> = (1..=3).map(|file| Lately { entry: entry(file), day: "今天", label: "a".into(), about: String::new(), when: "10:13".into(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }).collect();
                        paint_recent(&said, &scene(hit), ink, (0.0, 0.0, 324.0), &rows, &recent_page(view), STATION_TALL, false, &mut hits);
                    }
                }
                let marks: Vec<(f32, f32)> = said.3.borrow().iter().filter(|(text, ..)| text == "Ctrl+Q").map(|(_, x, y, _)| (*x, *y)).collect();
                assert_eq!(marks.len(), 1, "{page:?} {view:?}");
                let (x, y) = marks[0];
                let right = x + Nothing.measure("Ctrl+Q", hint_font(&theme));
                let thing = hits.iter().find(|one| one.4 == hit).unwrap();
                assert!(x >= thing.0 && right <= thing.0 + thing.2 && y >= thing.1 && y <= thing.1 + thing.3, "{page:?} {view:?}: ({x}, {y}) out of {thing:?}");
                if view == ShelfView::List {
                    for button in hits.iter().filter(|one| matches!(one.4, Hit::PinThing(_) | Hit::TagThing(_))) {
                        assert!(right <= button.0, "{page:?}: the shortcut runs into {button:?}");
                    }
                }
            }
        }
    }

    /// A name written in where it shows is drawn in its thing's name's stead, in every form of every page of the lane
    /// (lines, cards, a row of pictures): once, in the thing's room, a press there its own (found before the thing),
    /// the preview's shortcut not said on it though the pointer rests there; why what was written was refused said
    /// with it, once. Another thing's name is not written in.
    #[test]
    fn a_name_written_in_where_it_shows_is_drawn_in_its_stead() {
        use crate::station::{recent::{Entry, Key}, shelf::{Item, What}};
        use naming::{NameWritten, Named};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Glass, true), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let items = |copied: bool| [1, 2, 3].map(|id: u64| Item { id, what: What::Text { text: "a".into() }, added_ms: id, pinned: false, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false });
        let entry = |file: u128| Entry::File(Key { drive: 'C', file });
        let folder = crate::station::folder::Folder::own();
        let ink = theme.ink("station");
        let shapes = |page: Tab| match page {
            Tab::Shelf(_) => vec![Shows::View(ShelfView::List), Shows::View(ShelfView::Cards), Shows::View(ShelfView::Large), Shows::Row],
            _ => vec![Shows::View(ShelfView::List), Shows::View(ShelfView::Cards), Shows::View(ShelfView::Large)],
        };
        for page in [Tab::default(), Tab::Copies(Default::default()), Tab::Recent(Default::default())] {
            let (hit, of) = match page {
                Tab::Shelf(_) => (Hit::Shelf(2), Named::Item(2)),
                Tab::Copies(_) => (Hit::Copied(2), Named::Item(2)),
                Tab::Recent(_) => (Hit::Recent(entry(2)), Named::Recent(entry(2))),
            };
            for shows in shapes(page) {
                for refused in [false, true] {
                    let written = NameWritten { of, text: "新名字.txt".encode_utf16().collect(), caret: 3, anchor: 0, caret_on: true, said: refused.then(|| "此位置已有同名的项目".to_string()) };
                    let scene = Scene { music_apart: false, hint: Some((hit, 1.0, "Ctrl+Q")), info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: page, hover: Some(hit), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: Some(&written), pcs: None };
                    let (said, mut hits) = (Said::default(), Vec::new());
                    let held = items(page == Tab::Copies(Default::default()));
                    let tiles: Vec<Tile> = held.iter().map(|item| Tile::of(item, &[], &folder, Lang::Zh, 0)).collect();
                    let view = match shows {
                        Shows::View(view) => view,
                        Shows::Row => ShelfView::Cards,
                    };
                    match page {
                        Tab::Shelf(_) => paint_shelf(&said, &scene, ink, (0.0, 0.0, 324.0), &tiles, &LanePage::default(), shows, STATION_TALL, None, false, &mut hits),
                        Tab::Copies(_) => paint_copies(&said, &scene, ink, (0.0, 0.0, 324.0), &tiles, &copies_page(view), STATION_TALL, &mut hits),
                        Tab::Recent(_) => {
                            let rows: Vec<Lately> = (1..=3).map(|file| Lately { entry: entry(file), day: "今天", label: "a".into(), about: String::new(), when: "10:13".into(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }).collect();
                            paint_recent(&said, &scene, ink, (0.0, 0.0, 324.0), &rows, &recent_page(view), STATION_TALL, false, &mut hits);
                        }
                    }
                    let texts = said.3.borrow();
                    let count = |starts: &str| texts.iter().filter(|(text, ..)| text.starts_with(starts)).count();
                    assert_eq!(count("新名字"), 1, "{page:?} {shows:?}");
                    assert_eq!(count("Ctrl+Q"), 0, "{page:?} {shows:?}: the shortcut said on it");
                    assert_eq!(count("此位置"), usize::from(refused), "{page:?} {shows:?}");
                    let naming_at = hits.iter().position(|one| one.4 == Hit::Naming).expect("pressed apart");
                    let thing_at = hits.iter().position(|one| one.4 == hit).unwrap();
                    assert!(naming_at < thing_at, "{page:?} {shows:?}: found after the thing");
                    let (field, thing) = (hits[naming_at], hits[thing_at]);
                    let within = |near: f32| field.0 >= thing.0 - near && field.0 + field.2 <= thing.0 + thing.2 + near && field.1 >= thing.1 && field.1 + field.3 <= thing.1 + thing.3 + 0.01;
                    // (On a line, its field over the line's own room round it: out past its words as far as it is.)
                    assert!(within(if matches!(shows, Shows::View(ShelfView::List)) { naming::FIELD_OUT } else { 0.0 }), "{page:?} {shows:?}: {field:?} out of {thing:?}");
                    assert_eq!(hits.iter().filter(|one| one.4 == Hit::Naming).count(), 1);
                }
            }
        }
    }

    /// A tag's name written in where it shows is drawn in its choice's stead, the choice as wide as what is written (no
    /// narrower than a few characters), a press there its own (found before the choice), its menu's button put away.
    #[test]
    fn a_tag_s_name_written_in_where_it_shows_is_drawn_in_its_choice() {
        use crate::station::{run::Shown, shelf::{Filter, Item, Tag, What}};
        use naming::{NameWritten, Named};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Glass, false), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let items = vec![Item { id: 1, what: What::Text { text: "a".into() }, added_ms: 1, pinned: false, copied: true, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: vec![1, 2], held: false, freed_ms: 0, alone: false }];
        let shown = Shown { items, tags: vec![Tag { id: 1, name: "新建标签".into() }, Tag { id: 2, name: "旅行".into() }], ..Default::default() };
        let tab = Tab::Copies(Filter::Tagged(1));
        let page = LanePage::of(tab, Groups::default(), ShelfView::List, &shown, &[], Lang::Zh);
        let drawn = |text: &str| {
            let written = NameWritten { of: Named::Tag(1), text: text.encode_utf16().collect(), caret: 0, anchor: 0, caret_on: true, said: None };
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab, hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: Some(&written), pcs: None };
            let (said, mut hits) = (Said::default(), Vec::new());
            paint_choices(&said, &scene, (0.0, 0.0, 324.0), &page, &mut hits);
            let texts: Vec<String> = said.3.borrow().iter().map(|(text, ..)| text.clone()).collect();
            (texts, hits)
        };
        let (texts, hits) = drawn("工作资料");
        assert!(texts.iter().any(|text| text == "工作资料") && !texts.iter().any(|text| text == "新建标签"));
        assert!(texts.iter().any(|text| text == "旅行"), "another tag's name as it is");
        let naming_at = hits.iter().position(|one| one.4 == Hit::Naming).expect("pressed apart");
        let chip_at = hits.iter().position(|one| one.4 == Hit::Tab(tab)).unwrap();
        assert!(naming_at < chip_at);
        assert!(!hits.iter().any(|one| one.4 == Hit::TagMore(1)), "its menu's button put away");
        let wide = |hits: &[HitBox]| hits.iter().find(|one| one.4 == Hit::Tab(tab)).unwrap().2;
        let (_, longer) = drawn("工作资料和旅行照片");
        assert!(wide(&longer) > wide(&hits), "as wide as what is written");
        let (_, empty) = drawn("");
        assert!(wide(&empty) >= CHIP_WRITTEN_LEAST);
        // (On the choice's own ground: no field's ground under the words, over the choice's.)
        use crate::ui::morph::{Op, Recorder};
        let written = NameWritten { of: Named::Tag(1), text: "工作".encode_utf16().collect(), caret: 0, anchor: 2, caret_on: true, said: None };
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab, hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: Some(&written), pcs: None };
        let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
        paint_choices(&recorder, &scene, (0.0, 0.0, 324.0), &page, &mut Vec::new());
        let ops: Vec<Op> = recorder.parts().into_iter().flat_map(|part| part.ops).collect();
        assert!(!ops.iter().any(|op| matches!(op, Op::Rounded { color, .. } if *color == theme.track)), "a field's ground over the choice's");
    }

    /// The name of what is kept at hand written in where it shows is drawn under its picture in its stead, a press there
    /// its own (found before it); where it is drawn by its picture alone, it is told so (see `named_on_screen`), and no
    /// name is written in there.
    #[test]
    fn a_name_kept_at_hand_is_written_under_its_picture_or_told_pictured() {
        use naming::{NameWritten, Named};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Glass, false), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let apps = vec![("记事本".to_string(), "shell:notepad-for-naming".to_string()), ("文档".to_string(), "shell:documents-for-naming".to_string())];
        let number = crate::station::apps::number_of(&apps[0].1);
        let written = NameWritten { of: Named::App(number), text: "笔记".encode_utf16().collect(), caret: 2, anchor: 0, caret_on: true, said: None };
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: Some(&written), pcs: None };
        for named in [true, false] {
            let (said, mut hits) = (Said::default(), Vec::new());
            paint_apps(&said, &scene, (0.0, 0.0, 324.0), &apps, apps_tall(1, named), named, false, &mut hits);
            let texts: Vec<String> = said.3.borrow().iter().map(|(text, ..)| text.clone()).collect();
            let at_naming = hits.iter().position(|one| one.4 == Hit::Naming);
            let at_app = hits.iter().position(|one| one.4 == Hit::App(number)).unwrap();
            let on_screen: Vec<((f32, f32, f32, f32), Hit)> = hits.iter().map(|one| ((one.0, one.1, one.2, one.3), one.4)).collect();
            if named {
                assert!(texts.iter().any(|text| text == "笔记") && !texts.iter().any(|text| text == "记事本"));
                assert!(texts.iter().any(|text| text == "文档"));
                assert!(at_naming.unwrap() < at_app);
                assert_eq!(named_on_screen(&on_screen, Named::App(number)).map(|(_, alone)| alone), Some(false));
            } else {
                assert!(at_naming.is_none() && !texts.iter().any(|text| text == "笔记"));
                assert_eq!(named_on_screen(&on_screen, Named::App(number)).map(|(_, alone)| alone), Some(true));
            }
        }
    }

    /// The choices over a page: what is on the station has none while nothing there is pinned or tagged (nor shown by
    /// either), what was copied always has what is pinned among them, the files come lately while anything is. Its tags
    /// are those its own things have, and one nothing has anywhere, on every page.
    #[test]
    fn a_page_has_its_own_choices() {
        use crate::station::{recent::{self, Came, Key, Kind, Marks}, run::Shown, shelf::{Filter, Item, Tag, What}};
        let item = |id: u64, copied: bool, pinned: bool, tags: &[u32]| Item { id, what: What::Text { text: "a".into() }, added_ms: id, pinned, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: tags.to_vec(), held: false, freed_ms: 0, alone: false };
        let came = |pinned: bool, tags: &[u32]| Came::of(Key { drive: 'C', file: 1 }, "C:/a.txt".into(), 1, 1, Kind::Document).marked(Marks { pinned, tags: tags.to_vec(), freed_ms: 0 });
        let tags = |ids: &[u32]| ids.iter().map(|id| Tag { id: *id, name: format!("标签{id}") }).collect::<Vec<_>>();
        let names = |tab: Tab, shown: &Shown, files: &[Came]| Choice::of(tab, shown, files, Lang::Zh).into_iter().map(|choice| choice.name).collect::<Vec<_>>();
        let none = Shown { items: vec![item(1, false, false, &[]), item(2, true, false, &[])], ..Default::default() };
        assert!(names(Tab::default(), &none, &[came(false, &[])]).is_empty());
        assert_eq!(names(Tab::Copies(Filter::All), &none, &[]), ["全部", "已固定", "文字", "图片", "文件"]);
        assert_eq!(names(Tab::Recent(recent::Filter::All), &none, &[came(false, &[])]), ["全部", "下载", "截图", "文档", "图片和视频"]);
        // (What it shows, whatever is there: the way back from it.)
        assert_eq!(names(Tab::Shelf(Filter::Pinned), &none, &[]), ["全部", "已固定"]);
        assert_eq!(names(Tab::Recent(recent::Filter::Pinned), &none, &[]), ["全部", "已固定", "下载", "截图", "文档", "图片和视频"]);
        let some = Shown { items: vec![item(1, false, false, &[1]), item(2, true, false, &[2, 1])], tags: tags(&[1, 2, 3, 4]), ..Default::default() };
        let files = [came(true, &[3])];
        assert_eq!(names(Tab::default(), &some, &files), ["全部", "标签1", "标签4"]);
        assert_eq!(names(Tab::Copies(Filter::All), &some, &files), ["全部", "已固定", "标签1", "标签2", "标签4", "文字", "图片", "文件"]);
        assert_eq!(names(Tab::Recent(recent::Filter::All), &some, &files), ["全部", "已固定", "标签3", "标签4", "下载", "截图", "文档", "图片和视频"]);
        assert_eq!(names(Tab::Shelf(Filter::Tagged(2)), &some, &files), ["全部", "标签1", "标签2", "标签4"]);
        let pinned = Shown { items: vec![item(1, false, true, &[])], ..Default::default() };
        assert_eq!(names(Tab::default(), &pinned, &[]), ["全部", "已固定"]);
        // (A tag nothing has, with nothing on the station pinned or tagged: there too, for it to be taken away.)
        let unused = Shown { tags: tags(&[5]), ..none };
        assert_eq!(names(Tab::default(), &unused, &[came(false, &[])]), ["全部", "标签5"]);
    }

    /// A page's choices more than fit are turned across by the wheel, fading at the ends past which there are more. The
    /// tag shown has the button of its menu, pressed apart from it and within it, no other has.
    #[test]
    fn choices_more_than_fit_are_turned_across() {
        use crate::station::{run::Shown, shelf::{Filter, Item, Tag, What}};
        use crate::ui::morph::{Op, Recorder};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Paper, true), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let drawn = |filter: Filter, tags: u32, across: f32| {
            let mut scrolls = Scrolls::default();
            scrolls.set(List::Choices, across);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls, tab: Tab::Copies(filter), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let items = vec![Item { id: 1, what: What::Text { text: "a".into() }, added_ms: 1, pinned: false, copied: true, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: (1..=tags).collect(), held: false, freed_ms: 0, alone: false }];
            let shown = Shown { items, tags: (1..=tags).map(|id| Tag { id, name: format!("标签名称{id}") }).collect(), ..Default::default() };
            let page = LanePage::of(Tab::Copies(filter), Groups::default(), ShelfView::List, &shown, &[], Lang::Zh);
            let (recorder, mut hits) = (Recorder::new(&Nothing, 1.0, (0.0, 0.0)), Vec::new());
            paint_choices(&recorder, &scene, (0.0, 0.0, 324.0), &page, &mut hits);
            let fades = recorder.parts().into_iter().flat_map(|part| part.ops).find_map(|op| if let Op::Clip { fades, .. } = op { Some(fades) } else { None });
            (hits, fades)
        };
        let tagged = |hits: &[HitBox]| hits.iter().filter_map(|hit| if let Hit::Tab(Tab::Copies(Filter::Tagged(tag))) = hit.4 { Some(tag) } else { None }).collect::<Vec<_>>();
        let turns = |hits: &[HitBox]| hits.iter().any(|hit| matches!(hit.4, Hit::List(List::Choices, _)));
        let (few, fades) = drawn(Filter::All, 0, 0.0);
        assert!(!turns(&few) && fades.is_none() && few.iter().all(|hit| hit.4.tag().is_none()));
        let (many, fades) = drawn(Filter::Tagged(1), 12, 0.0);
        assert!(turns(&many) && tagged(&many).contains(&1) && !tagged(&many).contains(&12));
        assert_eq!(fades, Some((0.0, CHIP_FADE)));
        assert!(many.iter().all(|hit| hit.0 >= 0.0 && hit.0 + hit.2 <= 324.0), "{many:?}");
        let buttons: Vec<&HitBox> = many.iter().filter(|hit| matches!(hit.4, Hit::TagMore(_))).collect();
        assert_eq!(buttons.iter().map(|hit| hit.4).collect::<Vec<_>>(), [Hit::TagMore(1)]);
        let (at, chip) = many.iter().enumerate().find(|(_, hit)| hit.4 == Hit::Tab(Tab::Copies(Filter::Tagged(1)))).unwrap();
        assert!(many.iter().position(|hit| hit.4 == Hit::TagMore(1)).unwrap() < at);
        let button = buttons[0];
        assert!(button.0 > chip.0 && button.0 + button.2 < chip.0 + chip.2 && button.1 > chip.1 && button.1 + button.3 < chip.1 + chip.3 && button.2 == button.3);
        // (As far in from its end as from its top.)
        assert_eq!(chip.0 + chip.2 - button.0 - button.2, button.1 - chip.1);
        let (middle, fades) = drawn(Filter::Tagged(1), 12, 200.0);
        assert_eq!(fades, Some((CHIP_FADE, CHIP_FADE)));
        assert!(turns(&middle));
        let (turned, fades) = drawn(Filter::All, 12, 9_000.0);
        assert_eq!(fades, Some((CHIP_FADE, 0.0)));
        assert!(turned.iter().any(|hit| hit.4 == Hit::Tab(Tab::Copies(Filter::Files))) && !tagged(&turned).contains(&1));
    }

    /// A choice just lit, and a tag just made, out of sight in their row: turned to, whole and clear of where the row
    /// fades. One in sight already, and a tag there since another page was shown, turn nothing.
    #[test]
    fn a_choice_just_come_is_brought_into_sight() {
        use crate::station::shelf::Filter;
        let row = |tags: &[u32]| -> Vec<HitBox> {
            let tabs = [Tab::Copies(Filter::All), Tab::Copies(Filter::Pinned)].into_iter().chain(tags.iter().map(|tag| Tab::Copies(Filter::Tagged(*tag)))).chain([Tab::Copies(Filter::Files)]);
            let mut hits: Vec<HitBox> = tabs.enumerate().map(|(at, tab)| (0.0, 0.0, 0.0, 0.0, Hit::Choice(tab, (at as f32 * 60.0).to_bits(), 56.0f32.to_bits()))).collect();
            let most = (hits.len() as f32 * 60.0 - 4.0 - 200.0).max(0.0);
            hits.push((0.0, 0.0, 200.0, CHIP_H, Hit::List(List::Choices, most.to_bits())));
            hits
        };
        let (mut scrolls, mut shown) = (Scrolls::default(), ChoiceShown::default());
        let all = Tab::Copies(Filter::All);
        assert!(!show_choice(&mut scrolls, &mut shown, &row(&[1, 2, 3]), all));
        assert_eq!(scrolls.to(List::Choices), 0.0);
        // One made (the fifth tag, from 360 to 416): shown, clear of the fade, though another is lit.
        assert!(show_choice(&mut scrolls, &mut shown, &row(&[1, 2, 3, 4, 5]), all));
        assert_eq!(scrolls.to(List::Choices), 416.0 + CHOICE_CLEAR - 200.0);
        // (Once: turned away from by the wheel, it is not turned to again.)
        scrolls.turn(List::Choices, -9_000.0, 9_000.0);
        assert!(!show_choice(&mut scrolls, &mut shown, &row(&[1, 2, 3, 4, 5]), all));
        assert_eq!(scrolls.to(List::Choices), 0.0);
        // One lit at the row's end: to its end.
        assert!(show_choice(&mut scrolls, &mut shown, &row(&[1, 2, 3, 4, 5]), Tab::Copies(Filter::Files)));
        assert_eq!(scrolls.to(List::Choices), 8.0 * 60.0 - 4.0 - 200.0);
        // Back to the first: to its beginning.
        assert!(show_choice(&mut scrolls, &mut shown, &row(&[1, 2, 3, 4, 5]), all));
        assert_eq!(scrolls.to(List::Choices), 0.0);
        // Another page's tags, there as it is turned to: none is turned to.
        let mut other = ChoiceShown { lit: Some(Tab::default()), all: vec![Tab::default()] };
        assert!(!show_choice(&mut scrolls, &mut other, &row(&[1, 2, 3, 4, 5]), all));
    }

    /// A thing's tags stand before what it is under its name, each on its pill, as many as its room holds, the first
    /// always, what it is after them where there is room for it.
    #[test]
    fn a_thing_s_tags_stand_before_what_it_is() {
        use crate::ui::morph::{Op, Recorder};
        let theme = Theme::new(Skin::Paper, false);
        let said = |tags: &[&str], room: f32| {
            let tile = Tile { id: 1, label: "a".into(), about: "18 字 · 昨天".into(), when: None, face: Face::Link, pinned: false, tags: tags.iter().map(|tag| tag.to_string()).collect(), badge: None, part: None, group: Grouped::Alone };
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            paint_about(&recorder, &theme, &tile, 10.0, 0.0, room);
            let ops: Vec<Op> = recorder.parts().into_iter().flat_map(|part| part.ops).collect();
            let pills = ops.iter().filter(|op| matches!(op, Op::Rounded { .. })).count();
            for op in &ops {
                if let Op::Rounded { x, w, .. } = op {
                    assert!(*x >= 10.0 && x + w <= 10.0 + room + 0.01, "{op:?}");
                }
            }
            (pills, ops.iter().filter_map(|op| if let Op::Text { text, .. } = op { Some(text.to_string()) } else { None }).collect::<Vec<_>>())
        };
        let about = "18 字 · 昨天".to_string();
        assert_eq!(said(&[], 200.0), (0, vec![about.clone()]));
        assert_eq!(said(&["命令", "项目"], 200.0), (2, vec!["命令".to_string(), "项目".to_string(), about]));
        // (Room for a figure alone of it: none of it. For "18 字", that.)
        let pills = said(&["命令"], 200.0).1.len();
        assert_eq!(pills, 2);
        let least = (20..200).find(|room| said(&["命令"], *room as f32).1.len() == 2).unwrap();
        let begun = said(&["命令"], least as f32).1[1].clone();
        assert!(begun.starts_with("18 字"), "{begun}");
        let (pills, words) = said(&["一个很长很长的标签名称", "项目"], 60.0);
        assert!(pills == 1 && !words.contains(&"项目".to_string()), "{words:?}");
    }

    /// Things chosen together on the station's lane in each skin, light and dark (a row each): on the station as cards
    /// and as a list, copied lately, files come lately, each with some chosen and one under the pointer, and, carried
    /// off together, a card and a row, the plates behind them and the count of files that land. Written to the folder
    /// `GLANCE_SHOTS` names (else `target`), a picture for each skin:
    /// `cargo test --features studio --lib -- --ignored chosen_together`.
    #[test]
    #[ignore = "writes pictures to look at"]
    #[cfg(feature = "studio")]
    fn chosen_together() {
        let _device = crate::ui::gfx::held().unwrap();
        use super::*;
        let _pretending = crate::pretending();
        use crate::station::recent::{Came, Entry, Key, Kind};
        use crate::station::shelf::{Item, What};
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let file = |name: &str| std::path::PathBuf::from(format!("{}/{name}", env!("CARGO_MANIFEST_DIR"))).components().collect::<std::path::PathBuf>();
        let now = crate::station::now_ms();
        let item = |id: u64, what: What, copied: bool, ago_min: u64| Item { id, what, added_ms: now - ago_min * 60_000, pinned: false, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let items = || vec![
            item(10, What::Files { paths: vec![file("README.zh-CN.md")], kept: Vec::new() }, true, 2),
            item(11, What::Link { url: "https://glancepc.com/app".into() }, true, 9),
            item(12, What::Text { text: "cargo build --profile fast".into() }, true, 30),
            item(13, What::Text { text: "会议改到周四下午三点".into() }, true, 50),
            item(1, What::Files { paths: vec![file("icons/128x128@2x.png")], kept: Vec::new() }, false, 400),
            item(2, What::Text { text: "会议改到周四下午三点\n地点：二楼小会议室".into() }, false, 180),
            item(3, What::Link { url: "https://github.com/lulu-loopp/glance/releases".into() }, false, 60),
            item(4, What::Files { paths: vec![file("Cargo.toml"), file("README.md"), file("LICENSE")], kept: Vec::new() }, false, 20),
            item(5, What::Files { paths: vec![file("docs/images")], kept: Vec::new() }, false, 3),
            item(6, What::Files { paths: vec![file("docs/images/banner-zh.webp")], kept: Vec::new() }, false, 1),
        ];
        crate::station::thumbs::start(|| {});
        let came = |at: u128, name: &str, ago_min: u64, kind: Kind| Came::of(Key { drive: 'C', file: at }, file(name), now - ago_min * 60_000, 64_000, kind);
        crate::station::recent::pretend(vec![came(1, "docs/images/banner-zh.webp", 3, Kind::Screenshot), came(2, "Cargo.toml", 25, Kind::Archive), came(3, "README.zh-CN.md", 70, Kind::Document), came(4, "README.md", 200, Kind::Document)]);
        let recent = |at: u128| Hit::Recent(Entry::File(Key { drive: 'C', file: at }));
        // Each column: the page, how it shows, what is chosen on it, what is under the pointer, the last two, carried.
        let columns = [
            (Tab::default(), ShelfView::Cards, vec![Hit::Shelf(2), Hit::Shelf(3), Hit::Shelf(4)], Some(Hit::Shelf(3))),
            (Tab::default(), ShelfView::List, vec![Hit::Shelf(4), Hit::Shelf(2)], Some(Hit::Shelf(5))),
            (Tab::Copies(Default::default()), ShelfView::List, vec![Hit::Copied(11), Hit::Copied(12), Hit::Copied(13)], Some(Hit::Copied(12))),
            (Tab::Recent(Default::default()), ShelfView::List, vec![recent(2), recent(3)], Some(recent(1))),
        ];
        let carried = [(ShelfView::Cards, vec![Hit::Shelf(4), Hit::Shelf(2), Hit::Shelf(3)], 5), (ShelfView::List, vec![Hit::Copied(11), Hit::Copied(13)], 2)];
        let (lane_w, lane_h) = (COLUMN_WIDTH, 300.0);
        let out = std::env::var("GLANCE_SHOTS").map_or_else(|_| std::path::PathBuf::from(format!("{}/target", env!("CARGO_MANIFEST_DIR"))), std::path::PathBuf::from);
        let _ = std::fs::create_dir_all(&out);
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            let lanes = columns.len() + carried.len();
            // (Room past the last for its plates behind it and its count.)
            let (w, h) = (lanes as f32 * (lane_w + 24.0) + 72.0, 2.0 * (lane_h + 24.0) + 12.0);
            let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
            let draw = || gfx.draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                frame.fill(Color::hex(0x7A8CA6, 1.0), 0.0, 0.0, w, h);
                for (row, dark) in [false, true].into_iter().enumerate() {
                    let theme = Theme::new(skin, dark);
                    let ground = match skin {
                        Skin::Paper => theme.paper,
                        Skin::Fluent => if dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF3F5F8, 1.0) },
                        Skin::Glass => if dark { Color::hex(0x2A3550, 0.92) } else { Color::hex(0xE4EAF2, 0.9) },
                    };
                    let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                    let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                    let seen = Seen::of(history);
                    let y = row as f32 * (lane_h + 24.0) + 12.0;
                    for (column, (tab, view, chosen, hover)) in columns.iter().enumerate() {
                        let x = column as f32 * (lane_w + 24.0) + 12.0;
                        crate::station::run::pretend(items(), *view);
                        let mut dots = super::super::thumb::Dots::new();
                        dots.mark_chosen(chosen.clone());
                        frame.fill_rounded(ground, x, y, lane_w, lane_h, theme.radius);
                        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: *tab, hover: *hover, thumbs: &dots, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                        let lane = Lane { id: "station".into(), blocks: station_lane(true, *tab, Lang::Zh), ink: theme.ink("station") };
                        frame.clip(x, y, lane_w, lane_h);
                        paint_lane(frame, &scene, &lane, Rect { x, y, w: lane_w, h: lane.height(&theme) }, (0.0, 0.0), Pass::Content, &mut Vec::new());
                        frame.unclip();
                    }
                    // Carried together: what is drawn of the one pressed, on its plate, the others behind it, each what it is.
                    for (at, (view, together, count)) in carried.iter().enumerate() {
                        let x = (columns.len() + at) as f32 * (lane_w + 24.0) + 12.0;
                        crate::station::run::pretend(items(), *view);
                        let tab = if matches!(together[0], Hit::Copied(_)) { Tab::Copies(Default::default()) } else { Tab::default() };
                        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab, hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                        let lane = Lane { id: "station".into(), blocks: station_lane(true, tab, Lang::Zh), ink: theme.ink("station") };
                        let mut hits = Vec::new();
                        let area = Rect { x: 0.0, y: 0.0, w: lane_w, h: lane.height(&theme) };
                        paint_lane(&super::super::morph::Recorder::new(frame, 1.0, (0.0, 0.0)), &scene, &lane, area, (0.0, 0.0), Pass::Content, &mut hits);
                        let recorder = super::super::morph::Recorder::new(frame, 1.0, (0.0, 0.0));
                        paint_lane(&recorder, &scene, &lane, area, (0.0, 0.0), Pass::Content, &mut Vec::new());
                        let recorded = recorder.parts();
                        let pad = crate::carry::PAD;
                        let tiles: Vec<(Vec<super::super::morph::Part>, (f32, f32))> = together
                            .iter()
                            .filter_map(|hit| {
                                let &(hx, hy, hw, hh, _) = hits.iter().find(|one| one.4 == *hit)?;
                                let key = tile_key(*hit);
                                Some((recorded.iter().filter(|part| part.key.as_deref() == Some(key.as_str())).map(|part| part.moved((-hx, -hy))).collect(), (hw + 2.0 * pad, hh + 2.0 * pad)))
                            })
                            .collect();
                        let tiles: Vec<(&[super::super::morph::Part], (f32, f32))> = tiles.iter().map(|(parts, plate)| (parts.as_slice(), *plate)).collect();
                        frame.origin(x + 12.0, y + 80.0);
                        crate::carry::paint_stack(frame, crate::ui::menu::Look::of(skin, dark), &tiles, 1.0, Some(*count));
                        frame.origin(0.0, 0.0);
                    }
                }
            }).expect("drawn");
            // (The pictures made meanwhile, on the station's own thread: drawn again with them.)
            let _ = draw();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let pixels = draw();
            let name = match skin {
                Skin::Glass => "chosen-glass.png",
                Skin::Fluent => "chosen-windows11.png",
                Skin::Paper => "chosen-paper.png",
            };
            crate::studio::save_png(&out.join(name), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
        }
    }
    use super::*;

    #[test]
    fn splits_lanes_into_the_shortest_columns() {
        let heights = [100.0, 200.0, 50.0, 150.0];
        assert_eq!(split(&heights, 1, 0.0), (vec![0], 500.0));
        // [100, 200] | [50, 150] beats [100] | [200, 50, 150].
        assert_eq!(split(&heights, 2, 0.0), (vec![0, 2], 300.0));
        assert_eq!(split(&heights, 3, 0.0).1, 200.0);
        // Gaps count between the lanes of a column, not after the last.
        assert_eq!(split(&heights, 2, 8.0), (vec![0, 2], 308.0));
        assert_eq!(split(&[], 1, 8.0), (vec![0], 0.0));
    }

    #[test]
    fn lays_out_a_panel_with_no_lanes() {
        let theme = Theme::new(Skin::Paper, false);
        let layout = Layout::new(Vec::new(), 1000.0, 3, &theme);
        assert_eq!(layout.columns, 1);
        assert!(layout.lanes().is_empty());
        assert_eq!(layout.height(), theme.bar_height);
    }

    #[test]
    fn takes_the_fewest_columns_that_fit() {
        let theme = Theme::new(Skin::Paper, false);
        let bar = theme.bar_height;
        let heights = vec![300.0, 300.0, 300.0];
        assert_eq!(Layout::new(heights.clone(), 900.0 + bar, 3, &theme).columns, 1);
        assert_eq!(Layout::new(heights.clone(), 700.0, 3, &theme).columns, 2);
        // Too short for even the most columns: the most, to be zoomed out.
        assert_eq!(Layout::new(heights, 200.0, 2, &theme).columns, 2);
    }

    #[test]
    fn deals_lanes_into_level_columns() {
        let theme = Theme::new(Skin::Glass, false);
        let layout = Layout::new(vec![100.0, 200.0, 50.0, 150.0], 400.0, 2, &theme);
        let boxes = layout.lanes();
        assert_eq!(layout.columns, 2);
        assert_eq!(boxes[2].x, COLUMN_WIDTH + theme.column_gap);
        // Both columns end at the same line.
        let end = |r: &Rect| r.y + r.h;
        assert_eq!(end(&boxes[1]), end(&boxes[3]));
        assert_eq!(layout.width(), 2.0 * COLUMN_WIDTH + theme.column_gap);
    }

    pub(crate) fn sample(clock: Option<f32>, battery: Option<u8>, fan: Option<f32>) -> Sample {
        use crate::reading::*;
        Sample {
            t: 0,
            cpu: Some(10.0),
            threads: vec![Some(10.0); 4],
            ghz: Some(3.0),
            kinds_ghz: Vec::new(),
            cpu_utility: None,
            threads_ghz: Vec::new(),
            memory: MemorySample { used: 1 << 30, committed: 1 << 30, commit_limit: 1 << 31, cached: 0 },
            gpus: vec![GpuSample { usage: Some(5.0), engines: Some(Vec::new()), mem_used: Some(0), shared_used: Some(0), temp: Some(50.0), hot_spot: None, memory_temp: None, clock_mhz: clock, fan_rpm: None, power: None, asleep: false }],
            net_down: Some(0.0),
            net_up: Some(0.0),
            net_total_down: 0,
            net_total_up: 0,
            ping_ms: None,
            ping_loss: None,
            network: None,
            disk_read: Some(0.0),
            disk_write: Some(0.0),
            drive_rates: Vec::new(),
            disk_active: Some(0.0),
            volumes: Vec::new(),
            processes: Vec::new(),
            system: SystemSample { uptime_s: 60, processes: 1, threads: 1, handles: 1 },
            battery: battery.map(|percent| BatterySample { percent, charging: false, plugged: false, seconds_left: None, watts: None, health: None }),
            cpu_sensors: None,
            board: fan.map(|rpm| BoardSensors { temps: Vec::new(), fans: vec![("1".into(), rpm)] }),
            drive_temps: Vec::new(),
            dimm_temps: Vec::new(),
            mic_muted: None,
            game: None,
            wsl: None,
            docker: None,
            devices: Vec::new(),
        }
    }

    pub(crate) fn info() -> StaticInfo {
        use crate::reading::GpuInfo;
        StaticInfo {
            cpu_name: "CPU".into(),
            memory_modules: None,
            memory_speed: None,
            drives: Vec::new(),
            drive_ids: Vec::new(),
            network_adapter: None,
            board: "Board".into(),
            threads: 4,
            mem_total: 1 << 32,
            gpus: vec![GpuInfo { slot: 0, identity: String::new(), name: "GPU".into(), mem_total: 1 << 30, shared_total: 0, integrated: false }],
            found: Vec::new(),
        }
    }

    /// The facts of a lane: label and value of each row (of a row in columns, its cells told, each its words and value,
    /// apart by " · ").
    fn facts(blocks: &[Block]) -> Vec<(String, String)> {
        blocks
            .iter()
            .flat_map(|block| match block {
                Block::Facts { rows, .. } => rows.iter().map(|(label, value, _)| (label.clone(), value.clone())).collect(),
                Block::Columns { rows, .. } => rows
                    .iter()
                    .map(|(label, cells)| {
                        let told = cells.iter().flatten().map(|cell| [cell.lead.as_str(), &cell.value].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "));
                        (label.clone(), told.collect::<Vec<_>>().join(" · "))
                    })
                    .collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn tags_the_thread_pointed_at() {
        let (info, prefs, theme) = (info(), Prefs::default(), Theme::new(Skin::Paper, false));
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let mut read = sample(None, None, None);
        read.threads_ghz = vec![Some(5.0), Some(4.5), Some(5.4), Some(4.2)];
        let history = leak(vec![read]);
        let seen = Box::leak(Box::new(Seen::of(history)));
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let cpu = lane(&scene, "cpu", Detail::Full).unwrap();
        let tags: Vec<&String> = cpu.iter().filter_map(|block| if let Block::Threads(cells) = block { Some(cells.iter().map(|(_, _, tag)| tag)) } else { None }).flatten().collect();
        assert_eq!(tags[2], "Thread 3 · 5.40 GHz · 10%");
    }

    #[test]
    fn shows_each_kind_of_cores_clock() {
        let (info, prefs, theme) = (info(), Prefs::default(), Theme::new(Skin::Paper, false));
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let scene = |history: &'static [Arc<Sample>]| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // Big and little cores: each kind's clock, in place of the one clock.
        let mut hybrid = sample(None, None, None);
        hybrid.kinds_ghz = vec![Some(5.2), None];
        let cpu = lane(&scene(leak(vec![hybrid])), "cpu", Detail::Full).unwrap();
        let shown = facts(&cpu);
        assert!(shown.contains(&("P-core clock".into(), "5.20 GHz".into())) && shown.contains(&("E-core clock".into(), UNREAD.into())));
        assert!(!shown.iter().any(|(label, _)| label == "Clock"));
    }

    #[test]
    fn keeps_a_reading_in_place_while_it_is_missing() {
        let (info, prefs, theme) = (info(), Prefs::default(), Theme::new(Skin::Paper, false));
        let scene = |history: &'static [Arc<Sample>]| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        // The GPU's clock, the battery and a fan read a moment ago, and not now.
        let history = leak(vec![sample(Some(1350.0), Some(80), Some(900.0)), sample(None, None, None)]);
        let gpu = lane(&scene(history), "gpu:0", Detail::Full).unwrap();
        assert!(facts(&gpu).contains(&("Clock".into(), UNREAD.into())));
        let battery = lane(&scene(history), "battery", Detail::Full).expect("the battery lane stays");
        assert!(matches!(&battery[1], Block::Readout { figure, .. } if figure == UNREAD));
        let board = lane(&scene(history), "board", Detail::Full).expect("the board lane stays");
        assert_eq!(facts(&board), vec![("Fan 1".to_string(), UNREAD.to_string())]);
        // Read again: shown.
        let history = leak(vec![sample(None, None, None), sample(Some(1350.0), Some(80), Some(900.0))]);
        assert!(facts(&lane(&scene(history), "gpu:0", Detail::Full).unwrap()).contains(&("Clock".into(), "1350 MHz".into())));
        // Never read in the span: no row, no lane.
        let history = leak(vec![sample(None, None, None), sample(None, None, None)]);
        assert!(!facts(&lane(&scene(history), "gpu:0", Detail::Full).unwrap()).iter().any(|(label, _)| label == "Clock"));
        assert!(lane(&scene(history), "battery", Detail::Full).is_none());
        assert!(lane(&scene(history), "board", Detail::Full).is_none());
    }

    /// A card whose driver tells how warm its memory is has a row of it after its hot spot, red past the temperature
    /// set as hot, as the hot spot's: kept while it goes unread a moment, none on a card that has not told it, and
    /// none with its switch off.
    #[test]
    fn tells_the_memorys_temperature_where_the_card_does() {
        let (info, theme) = (info(), Theme::new(Skin::Paper, false));
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let warm = |memory: Option<f32>| {
            let mut read = sample(None, None, None);
            (read.gpus[0].hot_spot, read.gpus[0].memory_temp) = (Some(60.0), memory);
            read
        };
        let rows = |history: &'static [Arc<Sample>], prefs: &Prefs, lang| -> Vec<(String, String, bool)> {
            let seen = Box::leak(Box::new(Seen::of(history)));
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs, theme: &theme, lang, history, seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            lane(&scene, "gpu:0", Detail::Full).unwrap().into_iter().flat_map(|block| match block {
                Block::Facts { rows, .. } => rows.into_iter().map(|(label, value, hot)| (label, value, hot)).collect(),
                _ => Vec::new(),
            }).collect()
        };
        let prefs = Prefs::default();
        let told = rows(leak(vec![warm(Some(72.0))]), &prefs, Lang::Zh);
        assert_eq!(told[..2], [("热点温度".into(), "60 °C".into(), false), ("显存温度".into(), "72 °C".into(), false)]);
        assert!(rows(leak(vec![warm(Some(96.0))]), &prefs, Lang::En).contains(&("VRAM temperature".into(), "96 °C".into(), true)));
        assert!(rows(leak(vec![warm(Some(72.0)), warm(None)]), &prefs, Lang::En).contains(&("VRAM temperature".into(), UNREAD.into(), false)));
        assert!(!rows(leak(vec![warm(None)]), &prefs, Lang::Zh).iter().any(|(label, ..)| label == "显存温度"));
        let mut off = Prefs::resolve(&serde_json::Value::Null, &["gpu:0".to_string()]);
        assert!(off.shows("gpu:0", "memtemp"));
        off.set_item("gpu:0", "memtemp", false);
        assert!(!rows(leak(vec![warm(Some(72.0))]), &off, Lang::Zh).iter().any(|(label, ..)| label == "显存温度"));
    }

    /// A GPU built into the processor tells as its memory what it may take of the system's with the little its firmware
    /// set aside (not that little alone, as Windows tells its "dedicated" memory: 0 / 128 MB on an Intel one at work),
    /// and has no row of shared memory apart. A card of its own tells its own, and the system's it borrows apart.
    #[test]
    fn a_gpu_built_into_the_processor_tells_the_memory_it_uses() {
        let (mb, gb) = (1u64 << 20, 1u64 << 30);
        let (prefs, theme) = (Prefs::default(), Theme::new(Skin::Paper, false));
        let mut read = sample(None, None, None);
        read.gpus[0].mem_used = Some(0);
        read.gpus[0].shared_used = Some(512 * mb);
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(read)]));
        let told = |integrated: bool, mem_total: u64| {
            let mut info = info();
            info.gpus[0] = crate::reading::GpuInfo { mem_total, shared_total: 16 * gb, integrated, ..info.gpus[0].clone() };
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let blocks = lane(&scene, "gpu:0", Detail::Full).unwrap();
            let meter = blocks.iter().find_map(|block| match block {
                Block::Meter { label, fraction, value, .. } if label == "VRAM" => Some((*fraction, value.clone())),
                _ => None,
            });
            (meter.expect("its memory told"), facts(&blocks).into_iter().any(|(label, _)| label == "Shared"))
        };
        let ((fraction, value), shared) = told(true, 128 * mb);
        assert_eq!((value, shared), (text::usage(512 * mb, 16 * gb + 128 * mb), false));
        assert!((fraction - 512.0 / (16.0 * 1024.0 + 128.0)).abs() < 1e-6);
        let ((fraction, value), shared) = told(false, 8 * gb);
        assert_eq!((value, shared, fraction), (text::usage(0, 8 * gb), true, 0.0));
    }

    /// A GPU asleep says so where its temperature goes, not that its temperature is missing. Awake again,
    /// its temperature is there again.
    #[test]
    fn a_gpu_asleep_says_so() {
        let (info, prefs, theme) = (info(), Prefs::default(), Theme::new(Skin::Paper, false));
        let scene = |history: &'static [Arc<Sample>], lang| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let asleep = || {
            let mut read = sample(Some(1350.0), None, None);
            read.gpus[0] = crate::reading::GpuSample { usage: Some(0.0), engines: Some(Vec::new()), mem_used: Some(0), shared_used: Some(0), asleep: true, ..Default::default() };
            read
        };
        let corner = |history, lang| match lane(&scene(history, lang), "gpu:0", Detail::Full).unwrap().remove(0) {
            Block::Head { aside, .. } => aside,
            _ => unreachable!("a lane begins with its head"),
        };
        let history = leak(vec![sample(Some(1350.0), None, None), asleep()]);
        assert_eq!(corner(history, Lang::En), "Sleeping");
        assert_eq!(corner(history, Lang::Zh), "已休眠");
        // Asleep since it was first seen: so all the same.
        assert_eq!(corner(leak(vec![asleep()]), Lang::En), "Sleeping");
        assert_eq!(corner(leak(vec![asleep(), sample(Some(1350.0), None, None)]), Lang::En), "50 °C");
    }

    #[test]
    fn tells_readings_apart_by_what_they_are_of() {
        use crate::reading::{CpuSensors, DriveTemperature};
        let (info, prefs, theme) = (info(), Prefs::default(), Theme::new(Skin::Paper, false));
        let scene = |history: &'static [Arc<Sample>]| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let with = |ccds: Vec<(usize, f32)>, drives: Vec<(u32, f32)>| {
            let mut s = sample(None, None, None);
            s.cpu_sensors = Some(CpuSensors { temp: Some(50.0), ccds, power: None, graphics_power: None });
            s.drive_temps = drives.into_iter().map(|(id, celsius)| DriveTemperature { id, name: "SSD".into(), celsius }).collect();
            s
        };
        // Two drives of one model: a row each.
        let history = leak(vec![with(Vec::new(), vec![(0, 35.0), (1, 95.0)])]);
        let disk = facts(&lane(&scene(history), "disk", Detail::Full).unwrap());
        assert_eq!(&disk[..2], [("SSD".to_string(), "35 °C".to_string()), ("SSD".to_string(), "95 °C".to_string())]);
        // A drive that gives no temperature (a SATA one unread) has its row
        // all the same, by its name.
        let mut two = self::info();
        two.drives = vec!["NVMe".into(), "SATA".into()];
        two.drive_ids = vec![0, 1];
        let history = leak(vec![with(Vec::new(), vec![(0, 35.0)])]);
        let scene_two = Scene { music_apart: false, hint: None, info: &two, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let disk = facts(&lane(&scene_two, "disk", Detail::Full).unwrap());
        assert_eq!(&disk[..2], [("NVMe".to_string(), "35 °C".to_string()), ("SATA".to_string(), UNREAD.to_string())]);
        // The first chiplet missed this time: the second's reading stays its own.
        let history = leak(vec![with(vec![(0, 40.0), (1, 95.0)], Vec::new()), with(vec![(1, 95.0)], Vec::new())]);
        let cpu = facts(&lane(&scene(history), "cpu", Detail::Full).unwrap());
        assert!(cpu.contains(&("CCD 1".into(), UNREAD.into())));
        assert!(cpu.contains(&("CCD 2".into(), "95 °C".into())));
    }

    /// The CPU's lane shows its fan, of the board's, once seen turning; others as switched, each by its name.
    #[test]
    fn wsl_and_docker_show_only_while_they_run() {
        use crate::reading::{DockerSample, WslSample};
        let (info, theme) = (info(), Theme::new(Skin::Paper, false));
        let prefs = Prefs::resolve(&serde_json::json!({"modules": [{"id": "wsl", "on": true}, {"id": "docker", "on": true}]}), &["wsl".to_string(), "docker".to_string()]);
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let with = |wsl: WslSample, docker: DockerSample| {
            let mut s = sample(None, None, None);
            (s.wsl, s.docker) = (Some(wsl), Some(docker));
            s
        };
        let running = || with(WslSample::Running { distros: Some(vec!["Ubuntu".into()]), cpu: Some(3.0), used: Some(1 << 30), total: Some(1 << 33), gpu: None }, DockerSample::Running { context: "default".into(), containers: Vec::new() });
        let stopped = || with(WslSample::Stopped, DockerSample::Stopped { context: "default".into() });
        let shown = |seen: &'static Seen, history: &'static [Arc<Sample>]| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            lanes(&scene).into_iter().map(|lane| lane.id).filter(|id| id == "wsl" || id == "docker").collect::<Vec<_>>()
        };
        let seen_of = |history: &'static [Arc<Sample>]| -> &'static Seen { Box::leak(Box::new(Seen::of(history))) };
        // Not running, not there (nor installed): no lane.
        let history = leak(vec![stopped()]);
        assert!(shown(seen_of(history), history).is_empty());
        let history = leak(vec![with(WslSample::Missing, DockerSample::Unsupported { context: "remote".into(), host: "ssh://x".into() })]);
        assert!(shown(seen_of(history), history).is_empty());
        // Running: their lanes.
        let history = leak(vec![running()]);
        assert_eq!(shown(seen_of(history), history), ["wsl", "docker"]);
        // Stopped since, a panel up meanwhile laid out anew holding what it held: none (see `Seen::join`); laid out
        // afresh, none.
        let history = leak(vec![running(), stopped()]);
        let up = Box::leak(Box::new(Seen::of(&history[..1]).join(&Seen::of(history), &info)));
        assert!(shown(up, history).is_empty());
        assert!(shown(seen_of(history), history).is_empty());
        // Come to run while a panel laid out without them is up: theirs are its news.
        let up = Seen::of(&history[1..]);
        let news: Vec<crate::ui::seen::Item> = ["wsl", "docker"].iter().flat_map(|id| up.news(&Seen::of(&history[..1]), id, &info)).collect();
        assert_eq!(news, [crate::ui::seen::Item::Wsl, crate::ui::seen::Item::Docker]);
    }

    #[test]
    fn the_cpu_shows_its_fan() {
        let (info, theme) = (info(), Theme::new(Skin::Paper, false));
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let fans = |read: &[(&str, f32)]| {
            let mut s = sample(None, None, None);
            s.board = Some(crate::reading::BoardSensors { temps: Vec::new(), fans: read.iter().map(|(n, rpm)| (n.to_string(), *rpm)).collect() });
            s
        };
        let cpu_fans = |prefs: &Prefs, history: &'static [Arc<Sample>]| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            facts(&lane(&scene, "cpu", Detail::Full).unwrap()).into_iter().filter(|(_, value)| value.ends_with("RPM") || value == UNREAD).collect::<Vec<_>>()
        };
        let prefs = Prefs::default();
        // Its own, turning: as "Fan"; the case's not.
        assert_eq!(cpu_fans(&prefs, leak(vec![fans(&[("cpu_fan", 1200.0), ("system_fan_1", 800.0)])])), vec![("Fan".to_string(), "1200 RPM".to_string())]);
        // A header with none on it: none.
        assert!(cpu_fans(&prefs, leak(vec![fans(&[("cpu_fan", 0.0), ("system_fan_1", 800.0)])])).is_empty());
        // Seen turning, and stopped since: kept, at 0.
        assert_eq!(cpu_fans(&prefs, leak(vec![fans(&[("cpu_fan", 900.0)]), fans(&[("cpu_fan", 0.0)])])), vec![("Fan".to_string(), "0 RPM".to_string())]);
        // A pump switched on beside it: each by its name.
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &["cpu".to_string()]);
        prefs.set_item("cpu", "fans:system_fan_4_pump", true);
        let history = leak(vec![fans(&[("cpu_fan", 1200.0), ("system_fan_4_pump", 2800.0)])]);
        assert_eq!(cpu_fans(&prefs, history).len(), 2);
        // The group off: none.
        prefs.set_item("cpu", "fans", false);
        assert!(cpu_fans(&prefs, history).is_empty());
    }

    /// What is on the station as its tiles show it: a web address by its site and path, files by the first's name with
    /// how many more, text by its words in a line and its first lines on its face; under each, what it is and when.
    #[test]
    fn the_station_shows_what_it_holds() {
        use crate::station::shelf::{Item, What};
        let folder = crate::station::folder::Folder::at(std::path::PathBuf::from("C:/station"));
        let now = 1_760_800_000_000;
        let item = |what: What| Item { id: 1, what, added_ms: now - 5 * 60_000, pinned: false, copied: false, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let link = Tile::of(&item(What::Link { url: "https://example.com/a/b?c".into() }), &[], &folder, Lang::En, now);
        assert_eq!((link.label.as_str(), &link.face, link.about.as_str()), ("example.com/a/b?c", &Face::Link, "Link · 5 min ago"));
        let files = Tile::of(&item(What::Files { paths: vec!["D:/x/report.pdf".into(), "D:/x/b.txt".into()], kept: Vec::new() }), &[], &folder, Lang::Zh, now);
        assert_eq!((files.label.as_str(), files.about.as_str()), ("report.pdf", "2 个文件 · 5 分钟前"));
        assert!(matches!(files.face, Face::Picture { more: 1, .. }));
        let text = Tile::of(&item(What::Text { text: "one

 two 
three
four
five
six
seven".into() }), &[], &folder, Lang::Zh, now);
        assert_eq!((text.label.as_str(), text.about.as_str()), ("one two three four five six seven", "27 字 · 5 分钟前"));
        assert_eq!(text.face, Face::Text("one
 two 
three
four
five
six
seven".into()));
    }

    /// A picture is asked for at as many pixels as it covers where it is drawn, rounded up to a step: never fewer (a
    /// card's face, 140 DIPs at 150%, was asked for at 128 px and drawn blurred over 210).
    #[test]
    fn a_picture_is_asked_for_at_the_pixels_it_covers() {
        struct At(f32);
        impl Canvas for At {
            fn text(&self, _: &str, _: Font, _: Color, _: f32, _: f32, _: f32, _: Align) {}
            fn markdown(&self, _: &str, _: Font, _: super::super::canvas::Inks, _: f32, _: f32, _: f32, _: f32, _: f32) {}
            fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
                0.0
            }
            fn measure(&self, _: &str, _: Font) -> f32 {
                0.0
            }
            fn baseline(&self, font: Font) -> (f32, f32) {
                (font.size, 0.0)
            }
            fn ink(&self, _: &str, _: Font) -> (f32, f32) {
                (0.0, 0.0)
            }
            fn clip(&self, _: f32, _: f32, _: f32, _: f32) {}
            fn unclip(&self) {}
            fn fill(&self, _: Color, _: f32, _: f32, _: f32, _: f32) {}
            fn fill_rounded(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32) {}
            fn fill_circle(&self, _: Color, _: Point, _: f32) {}
            fn stroke(&self, _: &[Point], _: Color, _: f32) {}
            fn stroke_dashed(&self, _: &[Point], _: Color, _: f32) {}
            fn fill_shape(&self, _: &[Point], _: Fill) {}
            fn stroke_rounded(&self, _: Fill, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
            fn shadow(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
            fn frosted(&self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {}
            fn arc(&self, _: Point, _: f32, _: f32, _: f32, _: Color, _: f32) {}
            fn icon(&self, _: Icon, _: Point, _: f32, _: Color) {}
            fn mark(&self, _: super::super::marks::Mark, _: Point, _: f32, _: Color, _: f32) {}
            fn picture_within(&self, _: &super::super::canvas::Picture, _: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {}
            fn pixels_per_dip(&self) -> f32 {
                self.0
            }
        }
        for (scale, side) in [(1.0, 56.0), (1.5, 140.0), (2.0, 140.0), (2.25, 333.0), (3.0, 1.0)] {
            let asked = picture_pixels(&At(scale), side);
            assert!((asked as f32) >= side * scale && (asked as f32) < side * scale + PICTURE_STEP as f32 && asked % PICTURE_STEP == 0, "{side} DIPs at {scale}: {asked}");
        }
    }

    /// A text's face: a line longer than the tile is wide goes on in the rows under it, not cut short where it holds
    /// more rows; the last row the tile holds ends in an ellipsis where more is left off, whether of a line or after it.
    #[test]
    fn a_text_face_is_broken_into_rows() {
        let font = Font::new(super::super::canvas::Family::Segoe, 10.0, 400.0);
        // (Six DIPs a character: ten to a row 61 wide.)
        assert_eq!(face_rows(&Nothing, "把起点钉放开 4/4 都解得出", font, (0, 61.0), 61.0, 4), ["把起点钉放开 4/4", "都解得出"]);
        assert_eq!(face_rows(&Nothing, "abc\n\n  def  \nghi", font, (0, 61.0), 61.0, 4), ["abc", "def", "ghi"]);
        assert_eq!(face_rows(&Nothing, "abc\ndef\nghi", font, (0, 61.0), 61.0, 2), ["abc", "def…"]);
        assert_eq!(face_rows(&Nothing, "aaaaaaaaaabbbbbbbbbbcccccccccc", font, (0, 61.0), 61.0, 2), ["aaaaaaaaaa", "bbbbbbbbb…"]);
        // (Short of a pin, the first row only.)
        assert_eq!(face_rows(&Nothing, "aaaaaaaaaabbbbbbbbbb", font, (1, 37.0), 61.0, 3), ["aaaaaa", "aaaabbbbbb", "bbbb"]);
        // (So many rows short, over a new line too, the last of them cut short to its own room.)
        assert_eq!(face_rows(&Nothing, "aaaaaaaaaabbbbbbbbbb", font, (2, 37.0), 61.0, 3), ["aaaaaa", "aaaabb", "bbbbbbbb"]);
        assert_eq!(face_rows(&Nothing, "ab\naaaaaaaabbbb", font, (2, 37.0), 61.0, 3), ["ab", "aaaaaa", "aabbbb"]);
        assert_eq!(face_rows(&Nothing, "ab\naaaaaaaabbbb", font, (2, 37.0), 61.0, 2), ["ab", "aaaaa…"]);
        assert!(face_rows(&Nothing, "abc", font, (0, 61.0), 61.0, 0).is_empty());
    }

    /// A thing on the station pinned, the panel turning from how it was drawn into how it is: everything it draws is
    /// named (a part drawn unnamed is told from no other, and fades out as its like fades in: the whole panel dimmed
    /// as it turned, the volume's row too), the lanes above the station drawn as they are all the way, the thing pinned
    /// on its way from where it was to where it goes.
    #[test]
    fn a_panel_turning_as_a_thing_is_pinned_moves_it_and_leaves_the_rest_as_it_is() {
        use crate::station::shelf::{Item, What};
        use crate::ui::morph::{Op, Part, Recorder};
        let (info, prefs, theme, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), Theme::new(Skin::Glass, true), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let items = |pinned: bool| (1..=4u64).map(|id| Item { id, what: What::Text { text: format!("text {id}") }, added_ms: id, pinned: id == 2 && pinned, copied: false, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false }).collect::<Vec<_>>();
        let drawn = |pinned: bool| {
            crate::station::run::pretend(items(pinned), ShelfView::Cards);
            let lanes: Vec<Lane> = crate::ui::prefs::WORKBENCH.iter().filter_map(|id| Some(Lane { blocks: lane(&scene, id, Detail::Full)?, ink: theme.ink(id), id: id.to_string() })).collect();
            let layout = Layout::with_columns(lanes.iter().map(|lane| lane.height(&theme)).collect(), 1, &theme);
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            paint(&recorder, &scene, &lanes, &layout, Pass::Content);
            paint(&recorder, &scene, &lanes, &layout, Pass::Plots);
            recorder.parts()
        };
        let (from, to) = (drawn(false), drawn(true));
        assert!(from.iter().chain(&to).all(|part| part.key.is_some()), "unnamed: {:?}", to.iter().filter(|part| part.key.is_none()).map(|part| &part.ops).collect::<Vec<_>>());
        let mid = crate::ui::morph::between(&from, &to, 0.5);
        let above = |part: &&Part| part.key.as_deref().is_some_and(|key| key.starts_with("search") || key.starts_with("time"));
        assert!(to.iter().filter(above).count() > 1);
        assert_eq!(mid.iter().filter(above).collect::<Vec<_>>(), to.iter().filter(above).collect::<Vec<_>>(), "the lanes above the station as they are");
        let first_text = |parts: &[Part]| {
            let tile = parts.iter().find(|part| part.key.as_deref() == Some(&tile_key(Hit::Shelf(2)))).expect("the thing pinned drawn");
            tile.ops.iter().find_map(|op| if let Op::Text { x, y, .. } = op { Some((*x, *y)) } else { None }).unwrap()
        };
        let (was, goes, on_its_way) = (first_text(&from), first_text(&to), first_text(&mid));
        assert_ne!(was, goes, "pinned: put elsewhere");
        let between = |a: f32, b: f32, m: f32| (a.min(b)..=a.max(b)).contains(&m);
        assert!(between(was.0, goes.0, on_its_way.0) && between(was.1, goes.1, on_its_way.1) && on_its_way != goes, "{was:?} {on_its_way:?} {goes:?}");
    }

    /// The devices' lane shows only while a device is connected. Listed (as unchosen), a row for each, compact or not.
    /// Shown as rings: their rings alone while each is told by its icon (four at most, no two alike), else a row for
    /// each, and compact, their rings alone whatever they are. Nothing of it is lit under the pointer (no hit).
    #[test]
    fn devices_show_while_connected_as_rings_or_rows() {
        let (info, theme) = (info(), Theme::new(Skin::Paper, false));
        // (On unless switched off, as a module new to the settings is.)
        let listed = Prefs::resolve(&serde_json::json!({}), &["devices".to_string()]);
        assert_eq!(listed.devices.form, DevicesForm::Rows);
        let prefs = Prefs::resolve(&serde_json::json!({ "devices": { "form": "rings" } }), &["devices".to_string()]);
        assert_eq!(prefs.devices.form, DevicesForm::Rings);
        // (What it is shown as is drawn from: a cached layer is drawn afresh as it is chosen.)
        let drawn_key = |prefs: &Prefs| {
            let mut key = std::collections::hash_map::DefaultHasher::new();
            prefs.hash_drawn(&mut key);
            key.finish()
        };
        assert_ne!(drawn_key(&listed), drawn_key(&prefs));
        let leak = |history: Vec<Sample>| -> &'static [Arc<Sample>] { Box::leak(history.into_iter().map(Arc::new).collect()) };
        let with = |devices: Vec<DeviceSample>| {
            let mut s = sample(None, None, None);
            s.devices = devices;
            s
        };
        let scene = |history: &'static [Arc<Sample>]| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let drawn = |devices: Vec<DeviceSample>, detail| lane(&scene(leak(vec![with(devices)])), "devices", detail).map(|blocks| blocks.into_iter().find_map(|block| if let Block::Devices { rings, full, .. } = block { Some((rings, full)) } else { None }).unwrap());
        // None connected: no lane.
        assert!(lanes(&scene(leak(vec![with(Vec::new())]))).iter().all(|lane| lane.id != "devices"));
        assert_eq!(drawn(Vec::new(), Detail::Full), None);
        // Headphones, a keyboard, a mouse, a controller: each told by its icon, rings alone.
        let four = vec![device("a", DeviceKind::Headphones, 10, false), device("b", DeviceKind::Keyboard, 70, false), device("c", DeviceKind::Mouse, 26, false), device("d", DeviceKind::Gamepad, 55, true)];
        // Listed: rows, compact too.
        let listed_scene = Scene { prefs: &listed, ..scene(leak(vec![with(four.clone())])) };
        let listed_drawn = |detail| lane(&listed_scene, "devices", detail).unwrap().into_iter().find_map(|block| if let Block::Devices { rings, full, .. } = block { Some((rings, full)) } else { None });
        assert_eq!((listed_drawn(Detail::Full), listed_drawn(Detail::Compact)), (Some((false, true)), Some((false, false))));
        assert!(lanes(&scene(leak(vec![with(four.clone())]))).iter().any(|lane| lane.id == "devices"));
        assert_eq!(drawn(four.clone(), Detail::Full), Some((true, true)));
        // A fifth, or two alike: a row for each.
        let mut five = four.clone();
        five.push(device("e", DeviceKind::Speaker, 90, false));
        assert_eq!(drawn(five.clone(), Detail::Full), Some((false, true)));
        assert_eq!(drawn(vec![device("a", DeviceKind::Mouse, 50, false), device("b", DeviceKind::Mouse, 60, false)], Detail::Full), Some((false, true)));
        // A device joined since the lane was laid out (not among what it holds) is not drawn into it: it is taken in
        // where it fits (see `Opening::grow`), else at the next opening.
        let history = leak(vec![with(four.clone())]);
        let mut held = Seen::of(history);
        held.devices.retain(|(key, ..)| key != "b");
        let laid = Scene { seen: Box::leak(Box::new(held)), ..scene(history) };
        let shown = lane(&laid, "devices", Detail::Full).unwrap().into_iter().find_map(|block| if let Block::Devices { devices, .. } = block { Some(devices) } else { None }).unwrap();
        assert_eq!(shown.iter().map(|device| device.key.as_str()).collect::<Vec<_>>(), ["a", "c", "d"]);
        // Compact: rings alone, however many and whatever they are.
        assert_eq!(drawn(five.clone(), Detail::Compact), Some((true, false)));
        // As tall as it draws them: rings in rows of four, each its charge under it, or rows, each a ring and a name.
        let block = |devices: &[DeviceSample], rings| Block::Devices { devices: devices.to_vec(), rings, full: true };
        assert_eq!(block(&four, true).height(), 10.0 + 46.0 + 6.0 + LINE);
        assert_eq!(block(&five, true).height(), 10.0 + 2.0 * (46.0 + 6.0 + LINE) + 12.0);
        assert_eq!(block(&five, false).height(), 5.0 * (6.0 + 28.0));
        // Nothing lit under the pointer: drawn, it is pressed nowhere.
        let history = leak(vec![with(five.clone())]);
        let scene = scene(history);
        let lane = Lane { id: "devices".into(), blocks: lane(&scene, "devices", Detail::Full).unwrap(), ink: theme.ink("devices") };
        let mut hits = Vec::new();
        paint_lane(&Nothing, &scene, &lane, Rect { x: 0.0, y: 0.0, w: 300.0, h: 400.0 }, (0.0, 0.0), Pass::Content, &mut hits);
        assert!(hits.is_empty(), "{hits:?}");
    }

    /// A lane with all of it, given more room than it was laid out for, tells more of each device (what it is reached
    /// by, under its name) where its room holds them so: a widget made taller never shows less. Given what it was laid
    /// out for, it draws them as laid out (one device's ring alone, though its named row would fit there). Compact,
    /// never.
    #[test]
    fn devices_are_told_more_of_given_more_room() {
        let named = |count: usize| count as f32 * (DEVICE_NAMED_GAP + DEVICE_NAMED);
        let rows = 3.0 * (DEVICE_ROW_GAP + DEVICE_ROW);
        let rings = |count: usize| DEVICE_RINGS_TOP + rings_tall(count);
        assert_eq!(Devices::of(false, true, 3, rows, rows, 300.0, 300.0), Devices::Rows);
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3), 300.0, 300.0), Devices::Rings);
        assert_eq!(Devices::of(false, true, 3, rows, named(3), 300.0, 300.0), Devices::Named(1));
        assert_eq!(Devices::of(true, true, 3, rings(3), named(3), 300.0, 300.0), Devices::Named(1));
        // Given more, not enough for named rows: as laid out.
        assert_eq!(Devices::of(false, true, 3, rows, named(3) - 10.0, 300.0, 300.0), Devices::Rows);
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3) + 20.0, 300.0, 300.0), Devices::Rings);
        // One device: its named row shorter than its ring alone, which it keeps unless given more.
        assert!(named(1) < rings(1));
        assert_eq!(Devices::of(true, true, 1, rings(1), rings(1), 300.0, 300.0), Devices::Rings);
        assert_eq!(Devices::of(true, true, 1, rings(1), rings(1) + 1.0, 300.0, 300.0), Devices::Named(1));
        assert_eq!(Devices::of(true, false, 3, rings(3), 1000.0, 300.0, 300.0), Devices::Rings);
        // A widget made larger by less than named rows one under another take, and much wider (the owner's devices
        // widget: three, 60 more tall, about 650 across): named side by side, as many columns as fit across.
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3) + 60.0, 650.0, 650.0), Devices::Named(3));
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3) + 60.0, 430.0, 430.0), Devices::Named(2));
        assert_eq!(Devices::of(true, true, 5, rings(5), rings(5) + 60.0, 650.0, 650.0), Devices::Named(3));
        // (Never more columns than devices: a lone one's named row takes the whole width.)
        assert_eq!(Devices::of(true, true, 1, rings(1), rings(1) + 60.0, 650.0, 650.0), Devices::Named(1));
        // Not wide enough for two: one under another, where they fit.
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3) + 60.0, 300.0, 300.0), Devices::Rings);
    }

    /// A lane with all of it made wider and no taller (a devices widget widened) names its devices where their rows
    /// fit in the height it has: a name tells more than a larger ring would. Where they do not fit, its rings as laid
    /// out; as wide as it was laid out, as laid out.
    #[test]
    fn devices_are_named_given_more_width() {
        let rings = |count: usize| DEVICE_RINGS_TOP + rings_tall(count);
        let laid = 300.0;
        // One device, a little wider: its named row in its ring's height.
        assert_eq!(Devices::of(true, true, 1, rings(1), rings(1), 340.0, laid), Devices::Named(1));
        // Three, wide enough for each a column: named side by side in the height of their row of rings.
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3), 650.0, laid), Devices::Named(3));
        // Three, wide enough for two columns only: two rows of names are taller than the rings' row, so rings.
        assert_eq!(Devices::of(true, true, 3, rings(3), rings(3), 430.0, laid), Devices::Rings);
        // As wide as laid out: as laid out.
        assert_eq!(Devices::of(true, true, 1, rings(1), rings(1), laid, laid), Devices::Rings);
        // Compact (not with all of it): never named.
        assert_eq!(Devices::of(true, false, 1, rings(1), rings(1), 650.0, laid), Devices::Rings);
    }

    /// Named devices in columns: each column the same width, side by side with room between, filled a row at a time.
    #[test]
    fn named_devices_go_in_columns() {
        use super::super::morph::{Op, Recorder};
        let (info, theme) = (info(), Theme::new(Skin::Paper, false));
        let prefs = Prefs::resolve(&serde_json::json!({}), &["devices".to_string()]);
        let history: &'static [Arc<Sample>] = Box::leak(vec![Arc::new(sample(None, None, None))].into_boxed_slice());
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: Box::leak(Box::new(Seen::of(history))), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let devices = [device("a", DeviceKind::Headphones, 100, false), device("b", DeviceKind::Keyboard, 42, false), device("c", DeviceKind::Mouse, 40, false), device("d", DeviceKind::Gamepad, 70, false)];
        let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
        paint_devices(&recorder, &scene, theme.ink("devices"), &devices, Devices::Named(3), (10.0, 0.0, 648.0), &|_| {});
        let centres: Vec<Point> = recorder.parts().into_iter().flat_map(|part| part.ops).filter_map(|op| if let Op::Icon { centre, .. } = op { Some(centre) } else { None }).collect();
        let across = (648.0 - 2.0 * DEVICE_NAMED_APART) / 3.0;
        let (first, rows) = (10.0 + DEVICE_NAMED_RING.0 / 2.0, DEVICE_NAMED_GAP + DEVICE_NAMED);
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert_eq!(centres.len(), 4);
        for (i, centre) in centres.iter().enumerate() {
            assert!(near(centre.x, first + (i % 3) as f32 * (across + DEVICE_NAMED_APART)), "{i}: {centres:?}");
            assert!(near(centre.y, centres[0].y + (i / 3) as f32 * rows), "{i}: {centres:?}");
        }
    }

    /// A device's ring: its track all round and its charge from the top clockwise as far as it goes, in the lane's
    /// ink, in the signal colour at a fifth or less (charging, not). Charging, a gap at the top with the bolt in it,
    /// the track and the charge both starting past it.
    #[test]
    fn a_device_ring_is_drawn_as_its_charge() {
        use std::f32::consts::TAU;
        use super::super::morph::{Op, Recorder};
        let theme = Theme::new(Skin::Glass, true);
        let ink = theme.ink("devices");
        let drawn = |device: &DeviceSample| {
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            device_ring(&recorder, &theme, ink, device, Point { x: 50.0, y: 50.0 }, DEVICE_RING);
            let ops: Vec<Op> = recorder.parts().into_iter().flat_map(|part| part.ops).collect();
            let arcs: Vec<(f32, f32, Color)> = ops.iter().filter_map(|op| if let Op::Arc { from, sweep, color, .. } = op { Some((*from, *sweep, *color)) } else { None }).collect();
            let bolt = ops.iter().any(|op| matches!(op, Op::Shape { .. }));
            let icon = ops.iter().find_map(|op| if let Op::Icon { icon: Icon::Headphones, color, .. } = op { Some(*color) } else { None });
            (arcs, bolt, icon)
        };
        let arcs = |level, charging| {
            let (arcs, bolt, icon) = drawn(&device("a", DeviceKind::Headphones, level, charging));
            (arcs, bolt, icon == Some(theme.text))
        };
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        // Half charged: the track all round, the charge half of it from the top, in the lane's ink.
        let (half, bolt, icon) = arcs(50, false);
        assert!(icon && !bolt);
        assert_eq!(half.len(), 2);
        assert!(close(half[0].0, 0.0) && half[0].1 >= TAU && half[0].2 == theme.track);
        assert!(close(half[1].0, 0.0) && close(half[1].1, TAU / 2.0) && half[1].2 == ink.trace);
        // Full: all round. A fifth: in the signal colour, but not charging at a fifth.
        assert!(arcs(100, false).0[1].1 >= TAU - 1e-4);
        assert_eq!(arcs(20, false).0[1].2, theme.signal);
        assert_eq!(arcs(21, false).0[1].2, ink.trace);
        // Charging: a gap at the top (the track and the charge start past it, the track ends short of it), the bolt.
        let (charging, bolt, _) = arcs(100, true);
        assert!(bolt);
        let (track, charge) = (charging[0], charging[1]);
        assert!(charge.0 > 0.0 && track.0 > charge.0);
        assert!(track.0 + track.1 < TAU - charge.0 && charge.0 + charge.1 < TAU);
        assert_eq!(charge.2, ink.trace);
        // Its charge not read (joined, but not answering yet): the track alone, its icon dimmed.
        let (unread, bolt, icon) = drawn(&DeviceSample { level: None, ..device("a", DeviceKind::Headphones, 50, false) });
        assert!(!bolt && unread.len() == 1 && unread[0].2 == theme.track && unread[0].1 >= TAU);
        assert_eq!(icon, Some(theme.text3));
        assert!(!DeviceSample { level: None, ..device("a", DeviceKind::Headphones, 50, false) }.low());
    }

    pub(crate) fn device(key: &str, kind: DeviceKind, level: u8, charging: bool) -> DeviceSample {
        DeviceSample { key: key.into(), name: key.into(), kind, via: DeviceVia::Bluetooth, level: Some(level), charging, container: None }
    }

    /// A canvas that draws nothing, measuring text as so many DIPs a character: for what is drawn's places alone.
    pub(crate) struct Nothing;

    impl Canvas for Nothing {
        fn text(&self, _: &str, _: Font, _: Color, _: f32, _: f32, _: f32, _: Align) {}
        fn markdown(&self, _: &str, _: Font, _: super::super::canvas::Inks, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
            0.0
        }
        fn measure(&self, text: &str, font: Font) -> f32 {
            MEASURED.with(|measured| measured.set(measured.get() + 1));
            MEASURED_CHARACTERS.with(|measured| measured.set(measured.get() + text.chars().count()));
            text.chars().count() as f32 * font.size * 0.6
        }
        fn baseline(&self, font: Font) -> (f32, f32) {
            (font.size, font.size * 0.25)
        }
        fn ink(&self, _: &str, font: Font) -> (f32, f32) {
            (font.size * 0.2, font.size)
        }
        fn clip(&self, _: f32, _: f32, _: f32, _: f32) {}
        fn unclip(&self) {}
        fn fill(&self, _: Color, _: f32, _: f32, _: f32, _: f32) {}
        fn fill_rounded(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn fill_circle(&self, _: Color, _: Point, _: f32) {}
        fn stroke(&self, _: &[Point], _: Color, _: f32) {}
        fn stroke_dashed(&self, _: &[Point], _: Color, _: f32) {}
        fn fill_shape(&self, _: &[Point], _: Fill) {}
        fn stroke_rounded(&self, _: Fill, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn shadow(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn frosted(&self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {}
        fn arc(&self, _: Point, _: f32, _: f32, _: f32, _: Color, _: f32) {}
        fn icon(&self, _: super::super::icons::Icon, _: Point, _: f32, _: Color) {}
        fn mark(&self, _: super::super::marks::Mark, _: Point, _: f32, _: Color, _: f32) {}
        fn picture_within(&self, _: &super::super::canvas::Picture, _: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {}
    }

    thread_local! {
        /// How many texts `Nothing` was asked to measure.
        static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// How many characters they held in all.
        static MEASURED_CHARACTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// What `f` gives, and how many texts it had `Nothing` measure, and of how many characters in all.
    fn measuring<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
        MEASURED.with(|measured| measured.set(0));
        MEASURED_CHARACTERS.with(|measured| measured.set(0));
        let made = f();
        (made, MEASURED.with(|measured| measured.get()), MEASURED_CHARACTERS.with(|measured| measured.get()))
    }

    /// A text cut short to fit, as it was cut one character at a time: the longest start, its spaces at the end left
    /// off, that fits with the ellipsis after it.
    fn fitted_one_by_one(frame: &dyn Canvas, text: &str, font: Font, room: f32) -> String {
        if frame.measure(text, font) <= room {
            return text.to_string();
        }
        let mut kept: Vec<char> = text.chars().collect();
        loop {
            kept.pop();
            let cut = format!("{}…", kept.iter().collect::<String>().trim_end());
            if kept.is_empty() || frame.measure(&cut, font) <= room {
                return cut;
            }
        }
    }

    /// A long text copied is cut short to a row in a few measures, each of little more than the row holds (each
    /// measure a layout of what it measures: one by one, 88 copied took 3.4 s to draw, and the station's pages as long
    /// to show), as it was cut one by one.
    #[test]
    fn a_long_text_is_cut_short_in_a_few_measures() {
        let font = Font::new(super::super::canvas::Family::Segoe, 12.0, 400.0);
        let long = "电磁波 transmission line 的不同结构 Two-wire parallel plate ".repeat(120);
        let (cut, measured, characters) = measuring(|| fitted(&Nothing, &long, font, 260.0).into_owned());
        assert_eq!(cut, fitted_one_by_one(&Nothing, &long, font, 260.0));
        assert!(measured <= 16, "{measured} measures for {} characters", long.chars().count());
        assert!(characters <= 20 * cut.chars().count(), "{characters} characters measured for a row of {}", cut.chars().count());
        for (text, room) in [("", 10.0), ("", -1.0), ("short", 260.0), ("short", 36.0), ("a b  c   d", 30.0), ("a b  c   d", 7.2), ("a b  c   d", 50.0), ("  lead", 25.0), ("字字字字字", 3.0), ("x", 0.0), ("abcdefgh  i", 70.0)] {
            assert_eq!(fitted(&Nothing, text, font, room), fitted_one_by_one(&Nothing, text, font, room), "{text:?} in {room}");
        }
    }

    /// A long text in rows, at most so many: laid out as far as those rows, not row by row to its end.
    #[test]
    fn rows_of_a_long_text_stop_at_the_most() {
        let font = Font::new(super::super::canvas::Family::Segoe, 12.0, 400.0);
        let long = "a note with a great many words in it ".repeat(200);
        let (rows, measured, _) = measuring(|| rows_of(&Nothing, &long, font, 120.0, 2));
        assert_eq!(rows.len(), 2);
        assert!(rows[1].ends_with('…'), "{rows:?}");
        assert!(measured < 200, "{measured} measures for {} characters", long.chars().count());
    }

    /// A canvas that draws nothing, keeping the box all it drew reaches (a shadow as far as its blur shows, what is
    /// clipped no further than its clip).
    #[derive(Default)]
    struct Reach {
        /// The clips begun and not ended.
        clips: std::cell::RefCell<Vec<(f32, f32, f32, f32)>>,
        reach: std::cell::Cell<Option<(f32, f32, f32, f32)>>,
        /// What it was given to write.
        said: std::cell::RefCell<Vec<String>>,
        /// Where each was written from (its left).
        said_at: std::cell::RefCell<Vec<(String, f32)>>,
        /// Shadows left out of the reach (soft, they reach past what casts them).
        shadows_left_out: bool,
    }

    impl Reach {
        /// The box (left, top, right, bottom) drawn over.
        fn drew(&self, (left, top, right, bottom): (f32, f32, f32, f32)) {
            let (left, top, right, bottom) = self.clips.borrow().iter().fold((left, top, right, bottom), |(l, t, r, b), &(cx, cy, cw, ch)| (l.max(cx), t.max(cy), r.min(cx + cw), b.min(cy + ch)));
            if right <= left || bottom <= top {
                return;
            }
            self.reach.set(Some(match self.reach.get() {
                Some((l, t, r, b)) => (l.min(left), t.min(top), r.max(right), b.max(bottom)),
                None => (left, top, right, bottom),
            }));
        }

        fn drew_box(&self, x: f32, y: f32, w: f32, h: f32) {
            self.drew((x, y, x + w, y + h));
        }

        fn drew_points(&self, points: &[Point], width: f32) {
            let fold = |pick: fn(&Point) -> f32, f: fn(f32, f32) -> f32, from: f32| points.iter().map(pick).fold(from, f);
            self.drew((fold(|p| p.x, f32::min, f32::MAX) - width / 2.0, fold(|p| p.y, f32::min, f32::MAX) - width / 2.0, fold(|p| p.x, f32::max, f32::MIN) + width / 2.0, fold(|p| p.y, f32::max, f32::MIN) + width / 2.0));
        }
    }

    impl Canvas for Reach {
        fn text(&self, text: &str, font: Font, _: Color, x: f32, y: f32, width: f32, align: Align) {
            self.said.borrow_mut().push(text.to_string());
            let wide = Nothing.measure(text, font).min(width);
            let from = match align {
                Align::Start => x,
                Align::End => x + width - wide,
            };
            self.said_at.borrow_mut().push((text.to_string(), from));
            if !text.trim().is_empty() {
                self.drew_box(from, y, wide, font.size * 1.3);
            }
        }
        fn markdown(&self, text: &str, _: Font, _: super::super::canvas::Inks, x: f32, y: f32, w: f32, h: f32, _: f32) {
            if !text.trim().is_empty() {
                self.drew_box(x, y, w, h);
            }
        }
        fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
            0.0
        }
        fn measure(&self, text: &str, font: Font) -> f32 {
            Nothing.measure(text, font)
        }
        fn baseline(&self, font: Font) -> (f32, f32) {
            Nothing.baseline(font)
        }
        fn ink(&self, text: &str, font: Font) -> (f32, f32) {
            Nothing.ink(text, font)
        }
        fn clip(&self, x: f32, y: f32, w: f32, h: f32) {
            self.clips.borrow_mut().push((x, y, w, h));
        }
        fn unclip(&self) {
            self.clips.borrow_mut().pop();
        }
        fn fill(&self, _: Color, x: f32, y: f32, w: f32, h: f32) {
            self.drew_box(x, y, w, h);
        }
        fn fill_rounded(&self, _: Color, x: f32, y: f32, w: f32, h: f32, _: f32) {
            self.drew_box(x, y, w, h);
        }
        fn fill_circle(&self, _: Color, centre: Point, radius: f32) {
            self.drew_box(centre.x - radius, centre.y - radius, 2.0 * radius, 2.0 * radius);
        }
        fn stroke(&self, points: &[Point], _: Color, width: f32) {
            self.drew_points(points, width);
        }
        fn stroke_dashed(&self, points: &[Point], _: Color, width: f32) {
            self.drew_points(points, width);
        }
        fn fill_shape(&self, points: &[Point], _: Fill) {
            self.drew_points(points, 0.0);
        }
        fn stroke_rounded(&self, _: Fill, x: f32, y: f32, w: f32, h: f32, _: f32, line: f32) {
            self.drew_box(x - line / 2.0, y - line / 2.0, w + line, h + line);
        }
        fn shadow(&self, _: Color, x: f32, y: f32, w: f32, h: f32, _: f32, blur: f32, drop: f32) {
            if self.shadows_left_out {
                return;
            }
            self.drew_box(x - 2.0 * blur, y - 2.0 * blur + drop, w + 4.0 * blur, h + 4.0 * blur);
        }
        fn frosted(&self, x: f32, y: f32, w: f32, h: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {
            self.drew_box(x, y, w, h);
        }
        fn arc(&self, centre: Point, radius: f32, _: f32, _: f32, _: Color, width: f32) {
            let r = radius + width / 2.0;
            self.drew_box(centre.x - r, centre.y - r, 2.0 * r, 2.0 * r);
        }
        fn icon(&self, _: super::super::icons::Icon, centre: Point, size: f32, _: Color) {
            self.drew_box(centre.x - size / 2.0, centre.y - size / 2.0, size, size);
        }
        fn mark(&self, _: super::super::marks::Mark, centre: Point, size: f32, _: Color, _: f32) {
            self.drew_box(centre.x - size / 2.0, centre.y - size / 2.0, size, size);
        }
        fn picture_within(&self, _: &super::super::canvas::Picture, at: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {
            self.drew_box(at.0, at.1, at.2, at.3);
        }
    }

    /// The panel's settings' button is lit (in the accent, as the pin pinned is) while the settings asked from it are open, the
    /// pointer away from it: they pour back into a button that shows where they came from. Else it is drawn plain.
    #[test]
    fn the_settings_button_is_lit_while_the_settings_asked_from_it_are_open() {
        struct Icons(std::cell::RefCell<Vec<Color>>, std::cell::Cell<usize>);
        impl Canvas for Icons {
            fn text(&self, _: &str, _: Font, _: Color, _: f32, _: f32, _: f32, _: Align) {}
            fn markdown(&self, _: &str, _: Font, _: super::super::canvas::Inks, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
            0.0
        }
            fn measure(&self, text: &str, font: Font) -> f32 {
                text.chars().count() as f32 * font.size * 0.6
            }
            fn baseline(&self, font: Font) -> (f32, f32) {
                (font.size, font.size * 0.25)
            }
            fn ink(&self, _: &str, font: Font) -> (f32, f32) {
                (font.size * 0.2, font.size)
            }
            fn clip(&self, _: f32, _: f32, _: f32, _: f32) {}
            fn unclip(&self) {}
            fn fill(&self, _: Color, _: f32, _: f32, _: f32, _: f32) {}
            fn fill_rounded(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32) {
                self.1.set(self.1.get() + 1);
            }
            fn fill_circle(&self, _: Color, _: Point, _: f32) {}
            fn stroke(&self, _: &[Point], _: Color, _: f32) {}
            fn stroke_dashed(&self, _: &[Point], _: Color, _: f32) {}
            fn fill_shape(&self, _: &[Point], _: Fill) {}
            fn stroke_rounded(&self, _: Fill, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
            fn shadow(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
            fn frosted(&self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {}
            fn arc(&self, _: Point, _: f32, _: f32, _: f32, _: Color, _: f32) {}
            fn icon(&self, _: super::super::icons::Icon, _: Point, _: f32, color: Color) {
                self.0.borrow_mut().push(color);
            }
            fn mark(&self, _: super::super::marks::Mark, _: Point, _: f32, _: Color, _: f32) {}
            fn picture_within(&self, _: &super::super::canvas::Picture, _: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {}
        }
        let theme = Theme::new(Skin::Fluent, true);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let drawn = |settings_open: bool| {
            let settings_lit = settings_open.then_some(1.0);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit, sound_open: false, naming: None, pcs: None };
            let icons = Icons(Default::default(), Default::default());
            panel_button(&icons, &scene, Hit::Settings, 0.0, 0.0);
            (icons.0.into_inner(), icons.1.get())
        };
        let accent = super::super::theme::accent(true);
        assert_eq!(drawn(true), (vec![accent], 0));
        assert_eq!(drawn(false), (vec![theme.text2], 0));
    }

    /// A line sung drawn gliding into its place says so to the window that drew it (drawn again at the next frame);
    /// drawn at rest, or by a window that shows none, it says nothing: only what shows the line is drawn as often as
    /// it glides (every window was, while any line glided anywhere).
    #[test]
    fn only_a_gliding_line_drawn_asks_for_frames() {
        let theme = Theme::new(Skin::Fluent, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let drawn = |done: f32| {
            let glide = Glide { done, was: "the line before".into() };
            let lane = Lane { id: "time".into(), blocks: vec![Block::Lyric { line: "the line sung".into(), under: String::new(), said: false, glide }], ink: theme.ink("time") };
            gliding_drawn();
            paint_lane(&Nothing, &scene, &lane, Rect { x: 0.0, y: 0.0, w: 300.0, h: 100.0 }, (0.0, 0.0), Pass::Content, &mut Vec::new());
            gliding_drawn()
        };
        assert!(drawn(0.4), "gliding");
        assert!(!drawn(1.0), "at rest");
        // (Nothing drawn since: nothing glides.)
        assert!(!gliding_drawn());
    }

    /// A thing on the station whose name does not fit says its whole name as the pointer comes over it, in every view
    /// (its name as the station holds it now, none kept of what was drawn: renamed, it says its new name, gone, none);
    /// one whose name fits says nothing, and a press on either still finds it.
    #[test]
    fn a_shortened_name_is_said_whole() {
        let _pretending = crate::pretending();
        let theme = Theme::new(Skin::Fluent, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let long = "Bliss_v2.1.1_(Chocapic13_Shaders_edit).zip";
        let saved = |id: u64, name: &str| crate::station::shelf::Item {
            id,
            what: crate::station::shelf::What::Saved { file: format!("{id}.zip"), name: name.into(), words: false },
            added_ms: 0,
            pinned: false,
            copied: false,
            stays_here: false,
            own_bytes: 0,
            from: None,
            used_ms: 0,
            tags: Vec::new(),
            held: false,
            freed_ms: 0,
            alone: false,
        };
        let held = vec![saved(1, long), saved(2, "a.md")];
        crate::station::run::pretend(held.clone(), ShelfView::Cards);
        let folder = crate::station::folder::Folder::own();
        let tiles: Vec<Tile> = held.iter().map(|item| Tile::of(item, &[], &folder, Lang::En, 0)).collect();
        for shows in [Shows::View(ShelfView::Cards), Shows::View(ShelfView::List), Shows::View(ShelfView::Large), Shows::Row] {
            let mut hits = Vec::new();
            paint_shelf(&Nothing, &scene, theme.ink("station"), (0.0, 0.0, 324.0), &tiles, &LanePage::default(), shows, STATION_TALL, None, false, &mut hits);
            assert_eq!(named(&hits, Hit::Shelf(1), Lang::En).as_deref(), Some(long), "{shows:?}");
            assert_eq!(named(&hits, Hit::Shelf(2), Lang::En), None, "{shows:?}");
            let (x, y, w, h, _) = *hits.iter().find(|hit| hit.4 == Hit::Shelf(1)).unwrap();
            assert_eq!(hits.iter().find(|(hx, hy, hw, hh, _)| x + w / 2.0 >= *hx && x + w / 2.0 < hx + hw && y + h / 2.0 >= *hy && y + h / 2.0 < hy + hh).map(|hit| hit.4), Some(Hit::Shelf(1)), "{shows:?}");
            let renamed = format!("{long}.renamed");
            crate::station::run::pretend(vec![saved(1, &renamed), saved(2, "a.md")], ShelfView::Cards);
            assert_eq!(named(&hits, Hit::Shelf(1), Lang::En), Some(renamed), "{shows:?}");
            crate::station::run::pretend(vec![saved(2, "a.md")], ShelfView::Cards);
            assert_eq!(named(&hits, Hit::Shelf(1), Lang::En), None, "{shows:?}");
            crate::station::run::pretend(held.clone(), ShelfView::Cards);
        }
    }

    /// The things a page of the station's lane lists, in its order: those put on it the newest first, those copied
    /// lately of the filter shown the newest first, what was put on the clipboard together, each marked copied.
    #[test]
    fn a_pages_things_are_in_its_order() {
        use crate::station::shelf::{Filter, Item, What};
        let item = |id: u64, what: What, copied: bool| Item { id, what, added_ms: id, pinned: false, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let words = |text: &str| What::Text { text: text.into() };
        let items = vec![
            item(1, words("a"), false),
            item(2, words("b"), true),
            item(3, What::Link { url: "https://a.b".into() }, true),
            item(4, What::Picture { file: "4.png".into(), name: String::new() }, true),
            item(5, words("c"), false),
        ];
        crate::station::run::pretend(items.clone(), crate::settings::ShelfView::Cards);
        assert_eq!(lane_order(Tab::default(), true), [Hit::Shelf(5), Hit::Shelf(1)]);
        assert_eq!(lane_order(Tab::Copies(Filter::All), true), [Hit::Copied(4), Hit::Copied(3), Hit::Copied(2)]);
        assert_eq!(lane_order(Tab::Copies(Filter::Words), true), [Hit::Copied(3), Hit::Copied(2)]);
        // (What is pinned first, on its page alone. In a row of all that is on the station, as it came.)
        let pinned = |id: u64, copied: bool, at: bool, tags: &[u32]| Item { pinned: at, tags: tags.to_vec(), ..item(id, words("d"), copied) };
        crate::station::run::pretend(vec![pinned(1, false, true, &[]), pinned(2, true, true, &[]), pinned(3, false, false, &[7]), pinned(4, true, false, &[7]), pinned(5, false, false, &[])], crate::settings::ShelfView::Cards);
        crate::station::run::pretend_tags(vec![crate::station::shelf::Tag { id: 7, name: "项目".into() }], Default::default());
        assert_eq!(lane_order(Tab::default(), true), [Hit::Shelf(1), Hit::Shelf(5), Hit::Shelf(3)]);
        assert_eq!(lane_order(Tab::Copies(Filter::All), true), [Hit::Copied(2), Hit::Copied(4)]);
        assert_eq!(lane_order(Tab::Shelf(Filter::Pinned), true), [Hit::Shelf(1)]);
        assert_eq!(lane_order(Tab::Shelf(Filter::Tagged(7)), true), [Hit::Shelf(3)]);
        // (A tag there is no more: all of the page.)
        assert_eq!(lane_order(Tab::Shelf(Filter::Tagged(8)), true), lane_order(Tab::default(), true));
        assert_eq!(row_order(), [Hit::Shelf(5), Hit::Shelf(3), Hit::Shelf(1)]);
        // (Under its headings, the first pinned alone, or, folded away, none. In a grid of its things, all, first.)
        crate::station::run::pretend((1..=6).map(|id| pinned(id, true, id > 1, &[])).collect(), crate::settings::ShelfView::Cards);
        let copies = |ids: &[u64]| ids.iter().map(|id| Hit::Copied(*id)).collect::<Vec<_>>();
        assert_eq!(lane_order(Tab::Copies(Filter::All), true), copies(&[6, 5, 4, 1]));
        assert_eq!(lane_order(Tab::Copies(Filter::All), false), copies(&[6, 5, 4, 3, 2, 1]));
        crate::station::run::pretend_tags(Vec::new(), crate::settings::PinsFolded { copies: true, ..Default::default() });
        assert_eq!(lane_order(Tab::Copies(Filter::All), true), copies(&[1]));
        assert_eq!(lane_order(Tab::Copies(Filter::All), false), copies(&[6, 5, 4, 3, 2, 1]));
        crate::station::run::pretend(items, crate::settings::ShelfView::Cards);
        crate::station::run::pretend_copied(vec![crate::station::run::Copied::Item(2), crate::station::run::Copied::Item(5)]);
        assert_eq!(copied().map(|(_, hits)| hits), Some(vec![Hit::Shelf(2), Hit::Copied(2), Hit::Shelf(5), Hit::Copied(5)]));
    }

    /// The pointer is on a list of things that may be chosen together over one of them or between them, the list
    /// known by one of its things, those on the station and those copied lately below them each a list of their own.
    #[test]
    fn the_list_under_the_pointer_is_found_by_its_room() {
        let hits: Vec<HitBox> = vec![
            (0.0, 0.0, 300.0, 30.0, Hit::Tab(Tab::default())),
            (10.0, 40.0, 60.0, 60.0, Hit::Shelf(1)),
            (80.0, 40.0, 60.0, 60.0, Hit::Shelf(2)),
            (10.0, 110.0, 60.0, 60.0, Hit::Shelf(3)),
            (10.0, 200.0, 280.0, 30.0, Hit::Copied(7)),
            (10.0, 240.0, 280.0, 30.0, Hit::Copied(8)),
        ];
        assert_eq!(list_at(&hits, 100.0, 140.0), Some(Hit::Shelf(1)));
        assert_eq!(list_at(&hits, 20.0, 50.0), Some(Hit::Shelf(1)));
        assert_eq!(list_at(&hits, 200.0, 235.0), Some(Hit::Copied(7)));
        assert_eq!(list_at(&hits, 200.0, 50.0), None);
        assert_eq!(list_at(&hits, 100.0, 10.0), None);
        assert_eq!(list_at(&hits, 100.0, 185.0), None);
        assert_eq!(list_at(&hits[..1], 10.0, 10.0), None);
    }

    /// What holds files together shows how many at its end, a button: unfolded by it, each of them is a line of its own
    /// under it, in its order (pressed, dragged, looked at by itself), after it in the lane's order, in from it on one
    /// faint ground with it; folded again, they are gone. Looked at, it shows each of them by itself, given each alone.
    #[test]
    fn what_holds_files_together_unfolds_each_its_own() {
        use crate::station::run::Given;
        use crate::station::shelf::{Filter, Item, What};
        use crate::station::Thing;
        use crate::ui::morph::{Op, Recorder};
        let folder = std::env::temp_dir().join("glance-unfolds-each");
        std::fs::create_dir_all(&folder).unwrap();
        let paths: Vec<std::path::PathBuf> = ["a.png", "b.png", "c.png"].iter().map(|name| folder.join(name)).collect();
        for path in &paths {
            std::fs::write(path, b"x").unwrap();
        }
        let item = |id: u64, what: What| Item { id, what, added_ms: 0, pinned: false, copied: false, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        // (Listed the newest first: the last put on it.)
        crate::station::run::pretend(vec![item(2, What::Text { text: "words".into() }), item(1, What::Files { paths: paths.clone(), kept: Vec::new() })], ShelfView::List);
        let tab = Tab::Shelf(Filter::All);
        let theme = Theme::new(Skin::Fluent, false);
        let ink = theme.ink("station");
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let drawn = |hover: Option<Hit>| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab, hover, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let lane = Lane { id: "station".into(), blocks: station_lane(true, tab, Lang::En), ink };
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            let mut hits = Vec::new();
            paint_lane(&recorder, &scene, &lane, Rect { x: 0.0, y: 0.0, w: COLUMN_WIDTH, h: lane.height(&theme) }, (0.0, 0.0), Pass::Content, &mut hits);
            (hits, recorder.parts())
        };
        // What is drawn of `hit`: where its name is written from, and whether anything is laid in the lane's ink under it.
        let of = |parts: &[crate::ui::morph::Part], hit: Hit| {
            let ops: Vec<Op> = parts.iter().filter(|part| part.key.as_deref() == Some(tile_key(hit).as_str())).flat_map(|part| part.ops.clone()).collect();
            // (Its name first on its line, what it is under it: the leftmost of its words.)
            let written = ops.iter().filter_map(|op| if let Op::Text { x, .. } = op { Some(*x) } else { None }).reduce(f32::min).expect("its name");
            // (In the lane's ink however faint: its hue.)
            let inked = ops.iter().any(|op| matches!(op, Op::Rounded { color, .. } | Op::Fill { color, .. } if (color.r, color.g, color.b) == (ink.trace.r, ink.trace.g, ink.trace.b)));
            (written, inked)
        };
        let boxed = |hits: &[HitBox], hit: Hit| hits.iter().find(|one| one.4 == hit).copied();
        // Folded: one line, the count at its end, within it; where it stays as the pointer comes on the line, its buttons
        // come before it (it moved aside for them, and a press meant for it pinned the line).
        let (hits, _) = drawn(None);
        let (line, count) = (boxed(&hits, Hit::Shelf(1)).expect("its line"), boxed(&hits, Hit::Unfold(Thing::Item(1))).expect("its count"));
        assert!(count.0 > line.0 + line.2 / 2.0 && count.0 + count.2 <= line.0 + line.2 + 0.01 && count.1 >= line.1 && count.1 + count.3 <= line.1 + line.3, "{count:?} on {line:?}");
        for hover in [Hit::Shelf(1), Hit::Unfold(Thing::Item(1))] {
            let (lit, _) = drawn(Some(hover));
            assert_eq!(boxed(&lit, Hit::Unfold(Thing::Item(1))), Some(count), "{hover:?}");
            let pin = boxed(&lit, Hit::PinThing(Thing::Item(1))).expect("its pin");
            assert!(pin.0 + pin.2 <= count.0, "{pin:?} before {count:?}");
            // (A button as its buttons are: how many it holds is said under its name.)
            assert!((pin.2 - count.2).abs() < 0.01 && (pin.3 - count.3).abs() < 0.01, "{pin:?} as {count:?}");
        }
        assert!(!hits.iter().any(|hit| matches!(hit.4, Hit::Part(..))));
        assert_eq!(lane_order(tab, true), [Hit::Shelf(1), Hit::Shelf(2)]);
        // Unfolded: each a line under it, in from it, in order, the next thing after them; told apart by that alone, with
        // no ground nor line in the lane's ink under them or it (one was not in keeping with the panel's look).
        crate::station::run::pretend_unfolded(vec![1], Vec::new());
        let (hits, drawing) = drawn(None);
        let parts: Vec<HitBox> = (0..3).map(|at| boxed(&hits, Hit::Part(1, at)).expect("a line of its own")).collect();
        let (line, next) = (boxed(&hits, Hit::Shelf(1)).unwrap(), boxed(&hits, Hit::Shelf(2)).unwrap());
        assert!(parts[0].1 >= line.1 + line.3 - 0.01 && parts[1].1 > parts[0].1 && parts[2].1 > parts[1].1 && next.1 >= parts[2].1 + parts[2].3 - 0.01);
        let (whole, whole_inked) = of(&drawing, Hit::Shelf(1));
        assert!(!whole_inked);
        for at in 0..3 {
            let (written, inked) = of(&drawing, Hit::Part(1, at));
            assert!((written - whole - PART_INDENT).abs() < 0.01 && !inked, "{at}: {written} after {whole}");
        }
        assert!(drawing.iter().all(|part| !part.key.as_deref().is_some_and(|key| key.ends_with(".ground"))));
        assert_eq!(lane_order(tab, true), [Hit::Shelf(1), Hit::Part(1, 0), Hit::Part(1, 1), Hit::Part(1, 2), Hit::Shelf(2)]);
        assert!(Hit::Part(1, 1).drags() && Hit::Part(1, 1).looks());
        // Each with its own buttons on its line as the pointer comes on it, as any thing on the station has (pinned or
        // tagged, it is taken out of what holds it: see `Thing::Part`).
        let (lit, _) = drawn(Some(Hit::Part(1, 1)));
        for button in [Hit::PinThing(Thing::Part(1, 1)), Hit::TagThing(Thing::Part(1, 1))] {
            let at = boxed(&lit, button).unwrap_or_else(|| panic!("{button:?}"));
            assert!(at.1 >= parts[1].1 - 0.01 && at.1 + at.3 <= parts[1].1 + parts[1].3 + 0.01, "{button:?} {at:?} on {:?}", parts[1]);
            assert_eq!(button.button_of(&[]), Some(Hit::Part(1, 1)));
        }
        // Looked at: each by itself; one of them alone, the file, given by itself.
        let whole = looked_at(Hit::Shelf(1), None, Lang::En).unwrap();
        let crate::ui::look::Shows::Files(together) = &whole.shows else { panic!("{:?}", whole.shows) };
        assert_eq!(together.iter().map(|one| (one.path.clone(), one.given.clone())).collect::<Vec<_>>(), (0..3).map(|at| (paths[at].clone(), Given::Part(1, at))).collect::<Vec<_>>());
        let one = looked_at(Hit::Part(1, 1), None, Lang::En).unwrap();
        assert_eq!((one.shows, one.given), (crate::ui::look::Shows::File(paths[1].clone()), Some(Given::Part(1, 1))));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Files come together on Recent files' page, unfolded: each of them a row of its own under theirs, in their order,
    /// the last told so; folded, none.
    #[test]
    fn files_come_together_unfold_each_its_own() {
        use crate::station::recent::{Came, Entry, Filter, Key, Kind};
        let now = 1_760_800_000_000;
        let came = |file: u128, ago_s: u64| Came::of(Key { drive: 'D', file }, std::path::PathBuf::from(format!(r"D:\Phone\DCIM\{file}.jpg")), now - ago_s * 1000, 1_000, Kind::Picture);
        let mut files: Vec<Came> = (1..=5).map(|file| came(file, 600 - file as u64)).collect();
        files.sort_by_key(|came| std::cmp::Reverse(came.came_ms));
        crate::station::run::pretend(Vec::new(), ShelfView::List);
        let (rows, _) = Lately::page(&files, Filter::All, false, &[], Lang::En, now);
        assert_eq!(rows.iter().map(|row| row.group).collect::<Vec<_>>(), [Grouped::Holds { count: 5, unfolded: false }]);
        crate::station::run::pretend_unfolded(Vec::new(), files.iter().map(|came| came.key).collect());
        let (rows, groups) = Lately::page(&files, Filter::All, false, &[], Lang::En, now);
        assert_eq!(rows.iter().map(|row| (row.entry, row.group)).collect::<Vec<_>>(), [
            (Entry::Burst(Filter::All, Key { drive: 'D', file: 5 }), Grouped::Holds { count: 5, unfolded: true }),
            (Entry::File(Key { drive: 'D', file: 5 }), Grouped::Within),
            (Entry::File(Key { drive: 'D', file: 4 }), Grouped::Within),
            (Entry::File(Key { drive: 'D', file: 3 }), Grouped::Within),
            (Entry::File(Key { drive: 'D', file: 2 }), Grouped::Within),
            (Entry::File(Key { drive: 'D', file: 1 }), Grouped::Within),
        ]);
        assert_eq!(groups.under, 0);
    }

    /// Files come together on Recent files' page: one row, "N files · folder", in the folder (and how large together),
    /// with the newest's time and picture and how many more, as a list and as cards. A press on it finds them as the
    /// page's filter shows them. A file come alone is its own row.
    #[test]
    fn files_come_together_are_one_row() {
        use crate::station::recent::{Came, Entry, Filter, Key, Kind};
        let now = 1_760_800_000_000;
        let came = |file: u128, path: &str, ago_s: u64, kind: Kind| Came::of(Key { drive: 'D', file }, std::path::PathBuf::from(path), now - ago_s * 1000, 1_000_000, kind);
        let mut files: Vec<Came> = (1..=6).map(|file| came(file, &format!(r"D:\Phone\DCIM\{file}.jpg"), 600 - file as u64, Kind::Picture)).collect();
        files.push(came(9, r"D:\Documents\a.pdf", 60, Kind::Document));
        files.sort_by_key(|came| std::cmp::Reverse(came.came_ms));
        let (rows, groups) = Lately::page(&files, Filter::All, false, &[], Lang::En, now);
        assert_eq!(groups, Groups::default());
        assert_eq!(rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(), ["a.pdf", "6 files · DCIM"]);
        let together = &rows[1];
        assert_eq!((together.entry, together.more, together.path.clone()), (Entry::Burst(Filter::All, Key { drive: 'D', file: 6 }), 5, std::path::PathBuf::from(r"D:\Phone\DCIM\6.jpg")));
        assert_eq!(together.about, format!(r"Phone\DCIM · {}", text::bytes(6_000_000.0)));
        assert_eq!(together.when, text::since(now - 594_000, now, Lang::En));
        assert_eq!(Lately::page(&files, Filter::All, false, &[], Lang::Zh, now).0[1].label, "6 个文件 · DCIM");
        assert_eq!(rows[0].entry, Entry::File(Key { drive: 'D', file: 9 }));
        let theme = Theme::new(Skin::Fluent, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        for view in [ShelfView::List, ShelfView::Cards] {
            let mut hits = Vec::new();
            paint_recent(&Nothing, &scene, theme.ink("station"), (0.0, 0.0, 324.0), &rows, &recent_page(view), STATION_TALL, false, &mut hits);
            let found: Vec<Hit> = hits.iter().map(|hit| hit.4).filter(|hit| matches!(hit, Hit::Recent(_))).collect();
            assert_eq!(found, [Hit::Recent(rows[0].entry), Hit::Recent(together.entry)], "{view:?}");
        }
        assert_eq!(rows[1].tile(false, false).face, Face::Picture { path: std::path::PathBuf::from(r"D:\Phone\DCIM\6.jpg"), more: 5 });
    }

    /// On a station, a list of what was copied, Recent files, long enough to scroll: a press on a thing finds the
    /// thing, not the list it is on.
    #[test]
    fn a_press_on_a_list_finds_its_thing() {
        let theme = Theme::new(Skin::Paper, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let ink = theme.ink("station");
        let tile = |id: u64| Tile { id, label: format!("{id}"), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone };
        let first = |hits: &[HitBox], x: f32, y: f32| hits.iter().find(|(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h).map(|hit| hit.4);
        let many: Vec<Tile> = (1..=40).map(tile).collect();
        for shows in [Shows::View(ShelfView::Cards), Shows::View(ShelfView::List), Shows::View(ShelfView::Large)] {
            let mut hits = Vec::new();
            paint_shelf(&Nothing, &scene, ink, (0.0, 0.0, 324.0), &many, &LanePage::default(), shows, STATION_TALL, None, false, &mut hits);
            assert_eq!(first(&hits, 10.0, 10.0), Some(Hit::Shelf(1)), "{shows:?}");
        }
        let mut hits = Vec::new();
        paint_copies(&Nothing, &scene, ink, (0.0, 0.0, 324.0), &many, &copies_page(ShelfView::List), STATION_TALL, &mut hits);
        let row = hits.iter().find(|hit| hit.4 == Hit::Copied(1)).copied().unwrap();
        assert_eq!(first(&hits, row.0 + 5.0, row.1 + 5.0), Some(Hit::Copied(1)));
        let rows: Vec<Lately> = (1..=40).map(|file| Lately { entry: crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file }), day: "Today", label: String::new(), about: String::new(), when: String::new(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }).collect();
        let mut hits = Vec::new();
        paint_recent(&Nothing, &scene, ink, (0.0, 0.0, 324.0), &rows, &recent_page(ShelfView::List), STATION_TALL, false, &mut hits);
        let row = hits.iter().find(|hit| hit.4 == Hit::Recent(crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file: 1 }))).copied().unwrap();
        assert_eq!(first(&hits, row.0 + 5.0, row.1 + 5.0), Some(Hit::Recent(crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file: 1 }))));
    }

    /// A list scrolled part way, each of its things pressed only where it shows: none reaches past the list's room
    /// (onto what lies under it), on the station's pages, the notes' views and quick launch.
    #[test]
    fn a_thing_half_shown_is_pressed_only_where_it_shows() {
        let theme = Theme::new(Skin::Fluent, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let mut scrolls = Scrolls::default();
        for list in [List::Shelf, List::Copies, List::Recent, List::Notes, List::Apps] {
            scrolls.turn(list, 17.0, 1000.0);
        }
        for _ in 0..200 {
            scrolls.ease(1.0, 0.1);
        }
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls, tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let ink = theme.ink("station");
        let tile = |id: u64| Tile { id, label: format!("{id}"), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone };
        let many: Vec<Tile> = (1..=40).map(tile).collect();
        let within = |hits: &[HitBox], top: f32, tall: f32, what: &str| {
            for hit in hits.iter().filter(|hit| matches!(hit.4, Hit::Shelf(_) | Hit::Copied(_) | Hit::Recent(_) | Hit::Note(_) | Hit::App(_) | Hit::AddApp)) {
                assert!(hit.1 >= top - 0.01 && hit.1 + hit.3 <= top + tall + 0.01, "{what}: {hit:?} past {top}..{}", top + tall);
            }
        };
        let (top, width) = (100.0, 320.0);
        for shows in [Shows::View(ShelfView::Cards), Shows::View(ShelfView::List), Shows::View(ShelfView::Large)] {
            let mut hits = Vec::new();
            paint_shelf(&Nothing, &scene, ink, (0.0, top, width), &many, &LanePage::default(), shows, STATION_TALL, None, false, &mut hits);
            within(&hits, top, STATION_TALL, &format!("{shows:?}"));
        }
        let mut hits = Vec::new();
        paint_copies(&Nothing, &scene, ink, (0.0, top, width), &many, &copies_page(ShelfView::List), STATION_TALL, &mut hits);
        within(&hits, top, STATION_TALL, "copies");
        let rows: Vec<Lately> = (1..=40).map(|file| Lately { entry: crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file }), day: "Today", label: String::new(), about: String::new(), when: String::new(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }).collect();
        let mut hits = Vec::new();
        paint_recent(&Nothing, &scene, ink, (0.0, top, width), &rows, &recent_page(ShelfView::List), STATION_TALL, false, &mut hits);
        within(&hits, top + CHIP_H + 6.0, STATION_TALL - CHIP_H - 6.0, "recent");
        let notes: Vec<NoteCard> = (0..13).map(|at| NoteCard { number: at, title: format!("{at}"), lines: vec!["a".into()], when: String::new(), colour: Default::default(), held: super::Held::Not }).collect();
        for view in [crate::settings::NotesView::Deck, crate::settings::NotesView::Cards, crate::settings::NotesView::List] {
            let mut hits = Vec::new();
            paint_notes(&Nothing, &scene, (0.0, top, width), &notes, view, NOTES_TALL, &mut hits);
            within(&hits, top, NOTES_TALL, &format!("{view:?}"));
        }
        let apps: Vec<(String, String)> = (0..14).map(|at| (format!("{at}"), format!("C:/{at}.exe"))).collect();
        let mut hits = Vec::new();
        paint_apps(&Nothing, &scene, (0.0, top, width), &apps, apps_tall(APP_ROWS, true), true, false, &mut hits);
        within(&hits, top, APP_ROWS as f32 * APP_CELL_H + (APP_ROWS - 1) as f32 * APP_GAP, "apps");
    }

    /// The station's pages: side by side where they fit; where they do not (a narrow widget), one with its menu of
    /// them all, not each cut to a letter.
    #[test]
    fn the_station_s_pages_are_one_menu_where_they_do_not_fit() {
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            let theme = Theme::new(skin, false);
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::Copies(Default::default()), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let (mut wide, mut narrow) = (Vec::new(), Vec::new());
            paint_tabs(&Nothing, &scene, (0.0, 0.0, COLUMN_WIDTH - 2.0 * theme.pad_x), Tab::Copies(Default::default()), 3, true, true, ShelfView::List, &mut wide);
            // (Measured here as so many DIPs a character, narrower than Chinese is: narrower than the least, for that.)
            paint_tabs(&Nothing, &scene, (0.0, 0.0, 130.0), Tab::Copies(Default::default()), 3, true, true, ShelfView::List, &mut narrow);
            assert_eq!(wide.iter().filter(|hit| matches!(hit.4, Hit::Tab(_))).count(), 3, "{skin:?}");
            assert!(narrow.iter().any(|hit| hit.4 == Hit::StationPages) && !narrow.iter().any(|hit| matches!(hit.4, Hit::Tab(_))), "{skin:?}");
            assert!(narrow.iter().any(|hit| hit.4 == Hit::StationView), "{skin:?}");
            // Something dragged over a page's tab shows that page there; over the menu of the pages, the station's.
            use crate::station::run::Lands;
            let pages = |hits: &[HitBox]| -> Vec<Lands> { hits.iter().filter_map(|hit| hit.4.lands()).filter(|lands| matches!(lands, Lands::Pages(_))).collect() };
            assert_eq!(pages(&wide), [Lands::Pages(Tab::default()), Lands::Pages(Tab::Copies(Default::default())), Lands::Pages(Tab::Recent(Default::default()))], "{skin:?}");
            assert_eq!(pages(&narrow), [Lands::Pages(Tab::default())], "{skin:?}");
        }
    }

    /// A workbench laid out again for a size (a widget sized): as large as that, narrower and shorter than designed
    /// too; its station's things flowing across the width it has, its list shown in the height left, down to its least.
    #[test]
    fn a_workbench_is_laid_out_again_for_its_size() {
        let theme = Theme::new(Skin::Glass, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let heights: Vec<f32> = heights(&scene).iter().map(|(_, h)| h[0]).collect();
        let designed = Layout::with_columns(heights.clone(), 1, &theme).giving(gives(&scene));
        assert!(designed.least_height() < designed.height());
        for size in [(designed.width() - 100.0, designed.height() - 80.0), (designed.width() + 150.0, designed.height() + 120.0)] {
            let layout = designed.clone().fitted(size);
            assert!((layout.width() - size.0).abs() < 0.01 && (layout.height() - size.1).abs() < 0.01, "{size:?}");
            assert!((layout.lanes()[0].w - size.0 + 2.0 * 0.0).abs() < 60.0);
        }
        let narrow = designed.clone().fitted((240.0, designed.height()));
        let wide = designed.clone().fitted((designed.width() + 150.0, designed.height()));
        assert!(narrow.flow(&theme).0 < wide.flow(&theme).0, "{:?} {:?}", narrow.flow(&theme), wide.flow(&theme));
    }

    /// A workbench made shorter or taller than designed: only its lanes with a list at their foot (the station's, the
    /// notes') are drawn shorter or taller, each by no more than it gives; the time's and quick launch's are as
    /// designed (made shorter evenly, the time's music was drawn over the station's tabs). Its least is each list given
    /// way, and lanes never overlap.
    #[test]
    fn a_workbench_made_shorter_takes_it_from_its_lists() {
        let theme = Theme::new(Skin::Paper, false);
        let heights = vec![200.0, 300.0, 250.0, 120.0];
        let list = |shorter: f32| Give { shorter, grows: true };
        let gives = vec![Give::default(), list(150.0), list(100.0), Give::default()];
        let designed = Layout::with_columns(heights.clone(), 1, &theme).giving(gives.clone());
        assert!((designed.height() - designed.least_height() - 250.0).abs() < 0.01, "least {}", designed.least_height());
        for change in [-200.0, -240.0, -250.0, 0.0, 90.0] {
            let layout = designed.clone().fitted((designed.width(), designed.height() + change));
            let lanes = layout.lanes();
            assert_eq!(lanes[0].h, 200.0, "{change}: the time's lane");
            assert_eq!(lanes[3].h, 120.0, "{change}: quick launch's lane");
            for at in [1, 2] {
                assert!(lanes[at].h >= heights[at] - gives[at].shorter - 0.01, "{change}: lane {at} past its least ({})", lanes[at].h);
            }
            assert!((lanes.iter().map(|lane| lane.h).sum::<f32>() - heights.iter().sum::<f32>() - change).abs() < 0.01, "{change}");
            for pair in lanes.windows(2) {
                assert!(pair[0].y + pair[0].h <= pair[1].y + 0.01, "{change}: lanes overlap");
            }
        }
        // Made shorter by more than the notes give in an even share: they give all of theirs, the station the rest.
        let lanes = designed.clone().fitted((designed.width(), designed.height() - 240.0)).lanes();
        assert!((lanes[2].h - 150.0).abs() < 0.01 && (lanes[1].h - 160.0).abs() < 0.01, "{} {}", lanes[1].h, lanes[2].h);
        // Lanes not told what they give take an even share.
        let even = Layout::with_columns(heights.clone(), 1, &theme);
        let lanes = even.clone().fitted((even.width(), even.height() + 40.0)).lanes();
        assert!(lanes.iter().zip(&heights).all(|(lane, h)| (lane.h - h - 10.0).abs() < 0.01));
    }

    /// A panel's column taller than its lanes need (another column longer, or the panel made larger): its lanes whose
    /// list grows take it, a short list (a to-do list of two, which gives nothing) among them, and the search's field,
    /// the time's readings and a calendar whose day holds no more than it shows are drawn as designed, not stretched.
    #[test]
    fn a_column_made_taller_gives_it_to_its_lists_alone() {
        let theme = Theme::new(Skin::Glass, false);
        // (Search, time, station; calendar, to-dos.)
        let heights = vec![80.0, 150.0, 400.0, 360.0, 90.0];
        let gives = vec![Give::default(), Give::default(), Give { shorter: 200.0, grows: true }, Give { shorter: 139.0, grows: false }, Give { shorter: 0.0, grows: true }];
        let layout = Layout::with_columns(heights.clone(), 2, &theme).stretched((0.0, 120.0)).giving(gives);
        let lanes = layout.lanes();
        assert_eq!((lanes[0].h, lanes[1].h), (80.0, 150.0), "search and time as designed");
        assert_eq!(lanes[3].h, 360.0, "the calendar as designed");
        assert!(lanes[2].h > 400.0 && lanes[4].h > 90.0, "{} {}", lanes[2].h, lanes[4].h);
        // Each column ends at the same line.
        let foot = |at: usize| lanes[at].y + lanes[at].h;
        assert!((foot(2) - foot(4)).abs() < 0.01, "{} {}", foot(2), foot(4));
    }

    /// A grid's pages: as many as go on one, else each but the last a cell short (that cell the way to the next).
    #[test]
    fn a_grid_s_things_go_on_pages() {
        assert_eq!(pages_of(9, 9), [(0, 9)]);
        assert_eq!(pages_of(13, 9), [(0, 8), (8, 5)]);
        assert_eq!(pages_of(10, 4), [(0, 3), (3, 3), (6, 4)]);
        assert_eq!(pages_of(3, 1), [(0, 1), (1, 1), (2, 1)]);
        assert_eq!(pages_of(0, 4), [(0, 0)]);
    }

    /// Pages turned by the wheel come to a page: a notch turns one, a touchpad's small turns go on to the next once
    /// they come to half a page, and never past the last.
    #[test]
    fn pages_are_turned_to_a_page() {
        let mut scrolls = Scrolls::default();
        scrolls.turn_pages(List::Apps, PAGE, PAGE, 2.0 * PAGE);
        assert_eq!(scrolls.to[List::Apps as usize], PAGE);
        scrolls.turn_pages(List::Apps, PAGE * 0.3, PAGE, 2.0 * PAGE);
        assert_eq!(scrolls.to[List::Apps as usize], PAGE);
        scrolls.turn_pages(List::Apps, PAGE * 0.3, PAGE, 2.0 * PAGE);
        assert_eq!(scrolls.to[List::Apps as usize], 2.0 * PAGE);
        scrolls.turn_pages(List::Apps, 5.0 * PAGE, PAGE, 2.0 * PAGE);
        assert_eq!(scrolls.to[List::Apps as usize], 2.0 * PAGE);
        scrolls.turn_pages(List::Apps, -PAGE, PAGE, 2.0 * PAGE);
        assert_eq!(scrolls.to[List::Apps as usize], PAGE);
    }

    /// Pages swiped: held where the hand is, then let go, on to the page nearest; flicked, the next that way (from
    /// a little way along, either way); never past the first or the last.
    #[test]
    fn pages_swiped_come_to_a_page() {
        let mut scrolls = Scrolls::default();
        let most = 3.0 * PAGE;
        scrolls.hold(List::Notes, 0.4 * PAGE, most);
        assert_eq!(scrolls.at(List::Notes), 0.4 * PAGE);
        scrolls.let_go_pages(List::Notes, 0.0, PAGE, most);
        assert_eq!(scrolls.to[List::Notes as usize], 0.0);
        scrolls.hold(List::Notes, 0.6 * PAGE, most);
        scrolls.let_go_pages(List::Notes, 0.0, PAGE, most);
        assert_eq!(scrolls.to[List::Notes as usize], PAGE);
        scrolls.hold(List::Notes, 1.1 * PAGE, most);
        scrolls.let_go_pages(List::Notes, 1.0, PAGE, most);
        assert_eq!(scrolls.to[List::Notes as usize], 2.0 * PAGE);
        scrolls.hold(List::Notes, 1.9 * PAGE, most);
        scrolls.let_go_pages(List::Notes, -1.0, PAGE, most);
        assert_eq!(scrolls.to[List::Notes as usize], PAGE);
        scrolls.hold(List::Notes, 9.0 * PAGE, most);
        assert_eq!(scrolls.at(List::Notes), most);
        scrolls.let_go_pages(List::Notes, 1.0, PAGE, most);
        assert_eq!(scrolls.to[List::Notes as usize], most);
        scrolls.hold(List::Notes, -PAGE, most);
        scrolls.let_go_pages(List::Notes, -1.0, PAGE, most);
        assert_eq!(scrolls.to[List::Notes as usize], 0.0);
    }

    /// A press on a note, or on a program kept at hand, names it, not its place: the list changed before the press is
    /// let go (a note written in elsewhere, a program moved), it is still the one pressed.
    #[test]
    fn a_press_names_what_it_was_on_as_the_list_changes() {
        use crate::notes::{Colour, Note};
        let _pretending = crate::pretending();
        let note = |name: &str| Note { name: name.into(), text: name.into(), colour: Colour::Blue, stamp: crate::notes::store::Stamp { bytes: 0, written_ms: 0, digest: 0 } };
        crate::notes::pretend(vec![note("pressed-a.md"), note("pressed-b.md")]);
        let card = note_card(&crate::notes::shown()[0], Lang::En, 0, 1);
        crate::notes::pretend(vec![note("pressed-b.md"), note("pressed-a.md")]);
        assert_eq!(crate::notes::named(card.number).as_deref(), Some("pressed-a.md"));
        crate::notes::pretend(vec![note("pressed-b.md")]);
        assert_eq!(crate::notes::named(card.number), None, "gone: nothing opened");
        let app = |target: &str| crate::station::apps::App { target: target.into(), name: target.into(), alias: None };
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let theme = Theme::new(Skin::Glass, false);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let apps: Vec<(String, String)> = ["C:/pressed-a.exe", "C:/pressed-b.exe"].iter().map(|target| (target.to_string(), target.to_string())).collect();
        let mut hits = Vec::new();
        paint_apps(&Nothing, &scene, (0.0, 0.0, 300.0), &apps, apps_tall(APP_ROWS, true), true, false, &mut hits);
        let first = hits.iter().find_map(|hit| if let Hit::App(number) = hit.4 { Some(number) } else { None }).unwrap();
        crate::station::apps::pretend(vec![app("C:/pressed-b.exe"), app("C:/pressed-a.exe")]);
        assert_eq!(crate::station::apps::numbered(first).map(|app| app.target).as_deref(), Some("C:/pressed-a.exe"));
    }

    /// The notes turned through by pages: the note shown stays shown as their order changes (written in, it comes
    /// first), wherever it goes; turned by hand, the note turned to is; one opened beside them is turned to.
    #[test]
    fn the_note_shown_stays_as_their_order_changes() {
        use crate::notes::{Colour, Note};
        let note = |name: &str| Note { name: name.into(), text: name.into(), colour: Colour::Blue, stamp: crate::notes::store::Stamp { bytes: 0, written_ms: 0, digest: 0 } };
        let order = |names: &[&str]| names.iter().map(|name| note(name)).collect::<Vec<Note>>();
        let (mut scrolls, mut shown) = (Scrolls::default(), NoteShown::default());
        let shows = |scrolls: &Scrolls| (scrolls.at(List::Notes) / PAGE, scrolls.to(List::Notes) / PAGE);
        let abc = order(&["a", "b", "c"]);
        keep_note(&mut scrolls, &mut shown, &abc, None);
        // Turned by hand to the third.
        scrolls.turn_pages(List::Notes, 2.0 * PAGE, PAGE, 2.0 * PAGE);
        keep_note(&mut scrolls, &mut shown, &abc, None);
        assert_eq!(shows(&scrolls).1, 2.0);
        // It written in: first now, and shown there at once.
        scrolls.ease(10.0, 0.1);
        keep_note(&mut scrolls, &mut shown, &order(&["c", "a", "b"]), None);
        assert_eq!(shows(&scrolls), (0.0, 0.0));
        // Another written in elsewhere: it stays shown, second now.
        keep_note(&mut scrolls, &mut shown, &order(&["b", "c", "a"]), None);
        assert_eq!(shows(&scrolls), (1.0, 1.0));
        // One opened beside: turned to (sliding there).
        keep_note(&mut scrolls, &mut shown, &order(&["b", "c", "a"]), Some("a"));
        assert_eq!(shows(&scrolls).1, 2.0);
        // A new one written beside, first kept: turned to.
        keep_note(&mut scrolls, &mut shown, &order(&["new", "b", "c", "a"]), Some("new"));
        assert_eq!(shows(&scrolls).1, 0.0);
        // The one shown taken away: the page it was on.
        scrolls.ease(10.0, 0.1);
        keep_note(&mut scrolls, &mut shown, &order(&["b", "c", "a"]), None);
        assert_eq!(shows(&scrolls).1, 0.0);
    }

    /// A lane's pages as they are turned: the one turned to whole at rest, the lane; all along, the two turned
    /// between each whole within the lane and apart (the gap between them and round them half way); the one turned from smaller as
    /// it goes, the one turned to larger as it comes.
    #[test]
    fn pages_turned_stay_whole_within_the_lane() {
        for wide in [44.0, 70.0, 150.0, 330.0] {
            assert_eq!(page_place(wide, 0.0), (1.0, 0.0, 1.0));
            let mut last: Option<(f32, f32)> = None;
            for step in 0..=40 {
                let turned = step as f32 / 40.0;
                let (from, to) = (page_place(wide, -turned), page_place(wide, 1.0 - turned));
                for (scale, left, _) in [from, to] {
                    assert!(scale <= 1.0 + 1e-6 && left >= -1e-3 && left + scale * wide <= wide + 1e-3, "{wide} at {turned}: {scale} from {left}");
                }
                // (One gone to nothing is nowhere.)
                if from.0 > 0.0 && to.0 > 0.0 {
                    assert!(from.1 + from.0 * wide <= to.1 + 1e-3, "{wide} at {turned}: they meet");
                }
                if let Some((was_from, was_to)) = last {
                    assert!(from.0 <= was_from + 1e-6 && to.0 >= was_to - 1e-6, "{wide} at {turned}");
                }
                last = Some((from.0, to.0));
            }
            let ((a, a_left, _), (b, b_left, _)) = (page_place(wide, -0.5), page_place(wide, 0.5));
            assert!((a - b).abs() < 1e-6 && (b_left - (a_left + a * wide) - PAGE_GAP).abs() < 1e-3);
            assert!((a_left - PAGE_GAP).abs() < 1e-3 && (wide - b_left - b * wide - PAGE_GAP).abs() < 1e-3);
        }
    }

    /// Pages' dots too many for their room: which of them it is said instead, within it.
    #[test]
    fn too_many_dots_are_said() {
        let font = Theme::new(Skin::Glass, false).small;
        for (count, room) in [(3, 120.0), (23, 120.0), (113, 200.0), (40, 30.0)] {
            let reach = Reach::default();
            paint_dots(&reach, count, 0.0, room / 2.0, 10.0, Color::hex(0, 1.0), font, room);
            let (left, _, right, _) = reach.reach.get().unwrap();
            assert!(left >= -0.01 && right <= room + 0.01, "{count} in {room}: {left} to {right}");
        }
    }

    /// A workbench widget made smaller than all of it fits in, at any size down to the least, in every skin: what it
    /// shows (each lane in the shape its room is) all within it, and a form of its own saved and read back alike.
    #[test]
    #[cfg(feature = "studio")]
    fn a_workbench_in_a_shape_keeps_within_it() {
        let _pretending = crate::pretending();
        pretend_workbench();
        let ids = ["station", "notes", "apps", "time", "search"];
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            let mut theme = Theme::new(skin, false);
            (theme.bar_gap, theme.bar_height) = (0.0, 0.0);
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            for held in [&ids[..1], &ids[1..2], &ids[2..3], &ids[3..4], &ids[4..], &ids[..]] {
                for w in [40.0, 56.0, 80.0, 130.0, 200.0, 420.0] {
                    for h in [40.0, 56.0, 80.0, 130.0, 260.0, 500.0] {
                        let shape = Shape::of((w, h));
                        assert_eq!(crate::ui::arrange::Form::from_key(&crate::ui::arrange::Form::Lanes { detail: Detail::Shape(shape), columns: 2 }.key()), Some(crate::ui::arrange::Form::Lanes { detail: Detail::Shape(shape), columns: 2 }));
                        let lanes: Vec<Lane> = held.iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Shape(shape))?, ink: theme.ink(id) })).collect();
                        assert_eq!(lanes.len(), held.len());
                        let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                        let layout = Layout::with_columns(heights, shape.columns(lanes.len()), &theme).fitted((w, h));
                        assert!((layout.width() - w).abs() < 0.01 && (layout.height() - h).abs() < 0.01);
                        let reach = Reach::default();
                        for (x, y, hw, hh, hit) in paint(&reach, &scene, &lanes, &layout, Pass::Content) {
                            assert!(x >= -0.01 && y >= -0.01 && x + hw <= w + 0.01 && y + hh <= h + 0.01, "{skin:?} {held:?} {w}×{h}: {hit:?} at {x},{y} {hw}×{hh}");
                        }
                        // (Nor what is drawn: a shadow past its edge is cut off square there. A line on its edge goes
                        // half a line over.)
                        if let Some((left, top, right, bottom)) = reach.reach.get() {
                            assert!(left >= -1.0 && top >= -1.0 && right <= w + 1.0 && bottom <= h + 1.0, "{skin:?} {held:?} {w}×{h}: drawn over {left},{top} to {right},{bottom}");
                        }
                    }
                }
            }
        }
    }

    /// Another PC's time, once what plays there is known: its clock where it is (its own time zone), what plays there
    /// and how loud, on its output, its controls pressed where it lets this PC control them. No lines of its music.
    #[test]
    fn another_pcs_time_shows_its_clock_and_what_plays_there() {
        let _pretending = crate::pretending();
        let theme = Theme::new(Skin::Fluent, false);
        let ids = ["cpu", "time", "system"].map(String::from);
        let (info, mut prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &ids));
        prefs.modules.iter_mut().for_each(|entry| entry.on = true);
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let mut seen = Seen::of(history);
        seen.note_playing((true, true, true, false));
        let dot = |name: &str| PcDot { pc: (name != "HERE").then(|| name.into()), name: name.into(), reached: true };
        // (03:04 UTC on 2026-11-30: 12:04 where it is, nine hours east.)
        let now = crate::playing::Now { title: "Song".into(), artist: "Singer".into(), app: "Player".into(), playing: true, volume: Some(30), timeline: Some(crate::playing::Timeline { at: 61.0, length: 200.0, seekable: true }), players: 2, ..Default::default() };
        let there = |control| PlayedThere { now: now.clone(), clock: 1_796_007_840_000, offset_min: 540, output: Some("Headphones".into()), control };
        let pcs = |playing| Pcs { dots: vec![dot("HERE"), dot("LAB")], shown: 1, status: PcStatus::Current, tall: 0, wide: 0, lit: 1.0, playing };
        let shown = |pcs: &Pcs| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: Some(pcs) };
            (shown_ids(&scene), lane(&scene, "time", Detail::Full).unwrap_or_default())
        };
        // (Not known yet: no time lane.)
        assert_eq!(shown(&pcs(None)).0, ["cpu", "system"]);
        let (ids, blocks) = shown(&pcs(Some(there(true))));
        assert_eq!(ids, ["cpu", "time", "system"]);
        assert!(blocks.iter().any(|block| matches!(block, Block::Readout { figure, .. } if figure == "12:04")));
        assert!(blocks.iter().any(|block| matches!(block, Block::Sound { level: 30, output: Some(output), .. } if output == "Headphones")));
        assert!(blocks.iter().any(|block| matches!(block, Block::Playing { title, players: 2, .. } if title == "Song")));
        assert!(blocks.iter().any(|block| matches!(block, Block::Progress { at: 61, length: 200, seekable: true })));
        assert!(!blocks.iter().any(|block| matches!(block, Block::Lyric { .. })));
    }

    /// The station's head's menu button, on each page, found first by a press on it (a menu opens), in every skin.
    #[test]
    fn the_station_s_menu_button_is_found_first() {
        for skin in [Skin::Glass, Skin::Fluent, Skin::Paper] {
            for tab in [Tab::default(), Tab::Copies(Default::default()), Tab::Recent(Default::default())] {
                let theme = Theme::new(skin, false);
                let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                let seen = Seen::of(history);
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab, hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let lanes: Vec<Lane> = ["station"].iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Full)?, ink: theme.ink(id) })).collect();
                let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                let layout = Layout::with_columns(heights, 1, &theme);
                let hits = paint(&Nothing, &scene, &lanes, &layout, Pass::Content);
                let Some(&(x, y, w, h, _)) = hits.iter().find(|hit| hit.4 == Hit::StationView) else { panic!("{skin:?} {tab:?}: no button") };
                let (px, py) = (x + w / 2.0, y + h / 2.0);
                let first = hits.iter().find(|(hx, hy, hw, hh, _)| px >= *hx && px < hx + hw && py >= *hy && py < hy + hh).map(|hit| hit.4);
                assert_eq!(first, Some(Hit::StationView), "{skin:?} {tab:?}");
            }
        }
    }

    /// Every small form writes all of its readings inside itself, from the size it is designed at to the widest it is
    /// drawn, however wide its figures run (both rates as wide as they are written, every load full, in either language
    /// and every skin, with the disk's rates shown or not): the short strip, designed 70 DIPs a reading, wrote its
    /// network's rates past its edge at 340 to 420 wide (seen 11-30).
    #[test]
    fn every_small_form_writes_within_itself() {
        use crate::ui::forms;
        let info = info();
        let mut wide = sample(Some(2850.0), None, None);
        wide.cpu = Some(100.0);
        wide.gpus[0].usage = Some(100.0);
        wide.gpus[0].temp = Some(100.0);
        // (The widest a rate is written short: "88.8M", see `text::rate`.)
        let widest = Some(88.8 * 1024.0 * 1024.0);
        (wide.net_down, wide.net_up, wide.disk_read, wide.disk_write) = (widest, widest, widest, widest);
        wide.memory.used = 1 << 32;
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(wide)]));
        let seen = Seen::of(history);
        // (Measured as the words are written, in the fonts Glance ships: a guess at their widths let the strip's run past.)
        // (Kept off its edges, as every form lays its readings in from them.)
        const EDGE_CLEAR: f32 = 8.0;
        let gfx = crate::ui::gfx::held().unwrap();
        // (What shows of them: the disk's rates are in no strip, though they count in its size.)
        let shown: [&[&str]; 5] = [&["time", "cpu", "gpu:0", "memory", "network", "disk"], &["cpu", "gpu:0", "memory", "network", "disk"], &["cpu", "gpu:0", "memory", "network"], &["cpu", "memory", "network"], &["network", "disk"]];
        for (ids, skin) in shown.iter().flat_map(|ids| [Skin::Fluent, Skin::Paper, Skin::Glass].map(|skin| (ids, skin))) {
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            let mut prefs = Prefs::resolve(&serde_json::Value::Null, &ids);
            prefs.modules.iter_mut().for_each(|entry| entry.on = ids.contains(&entry.id));
            let prefs = &prefs;
            let theme = Theme::new(skin, false);
            for lang in [Lang::Zh, Lang::En] {
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs, theme: &theme, lang, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: false, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let shows = forms::shows(&scene);
                for small in forms::Small::ladder(shows) {
                    let designed = small.size_within(shows, theme.radius);
                    let stretch = small.stretch();
                    for grown in [0.0, 0.25, 0.5, 0.75, 1.0] {
                        let size = (designed.0 + stretch.0 * grown, designed.1 + stretch.1 * grown);
                        let said = Said::measured((*gfx).clone());
                        forms::paint(&said, &scene, small, size);
                        for (text, x, right, _) in said.4.borrow().iter() {
                            assert!(*x >= EDGE_CLEAR && *right <= size.0 - EDGE_CLEAR, "{ids:?} {skin:?} {} {small:?} at {size:?}: {text:?} from {x} to {right}", lang.pick("zh", "en"));
                        }
                        // (Nor over one another: the words on a line, each after the one before it.)
                        let mut lines: Vec<(f32, f32, f32, String)> = said.4.borrow().iter().filter(|word| !word.0.trim().is_empty()).map(|(text, x, right, top)| (*top, *x, *right, text.clone())).collect();
                        // (A line by its top to the half DIP: words on it are set to the pixel apart.)
                        lines.iter_mut().for_each(|word| word.0 = (word.0 * 2.0).round());
                        lines.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
                        for pair in lines.windows(2).filter(|pair| pair[0].0 == pair[1].0) {
                            assert!(pair[1].1 >= pair[0].2 - 0.5, "{ids:?} {skin:?} {small:?} at {size:?}: {:?} over {:?} in {:?}", pair[1], pair[0], lines);
                        }
                    }
                }
            }
        }
    }

    /// A widget showing another PC names it in itself (as the mockup approved on 2026-11-30): its lanes with no bar under
    /// them (a lane's alone) in a band under them, which its layout leaves room for (the lanes where they were, the room
    /// under them moved down for it); its small forms each at the edge `forms::named_room` gives (a strip in a cell at its start, tiles and a corner
    /// at their foot, a rail under its readings, a micro by a monitor after its rings). Its monitor and name, and where its
    /// readings stopped coming a red dot by it; said over (`Hit::PcNamed`), not pressed: such a widget is turned by the wheel. This PC's
    /// widgets, and the panel, name none.
    #[test]
    fn a_widget_showing_another_pc_names_it_in_itself() {
        use crate::ui::forms;
        let _pretending = crate::pretending();
        let (info, mut prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["cpu".to_string(), "memory".to_string()]));
        prefs.modules.iter_mut().for_each(|entry| entry.on = true);
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let dot = |name: &str| PcDot { pc: (name != "HERE").then(|| name.into()), name: name.into(), reached: true };
        let pcs = |status| Pcs { dots: vec![dot("HERE"), dot("LAB")], shown: 1, status, tall: 0, wide: 0, lit: 1.0, playing: None };
        let (current, lost) = (pcs(PcStatus::Current), pcs(PcStatus::Lost));
        let inside = |hit: &HitBox, band: Rect| {
            let (x, y) = (hit.0 + hit.2 / 2.0, hit.1 + hit.3 / 2.0);
            x >= band.x && x <= band.x + band.w && y >= band.y && y <= band.y + band.h
        };
        // (As a widget of one lane is dressed: no bar under its lanes. All of them have the panel's bar, which names it:
        // see `a_widget_with_a_bar_names_its_pcs_there`.)
        let barless = |skin| {
            let mut theme = Theme::new(skin, false);
            (theme.bar_gap, theme.bar_height) = (0.0, 0.0);
            theme
        };
        for skin in [Skin::Fluent, Skin::Paper, Skin::Glass] {
            let plain = barless(skin);
            let mut theme = barless(skin);
            theme.named = strip_named(Nothing.measure("LAB", theme.small));
            let band = named_band(&theme);
            assert!(band > 0.0 && named_band(&plain) == 0.0, "{skin:?}");
            let (bare, named) = (Layout::with_columns(vec![100.0, 80.0], 1, &plain), Layout::with_columns(vec![100.0, 80.0], 1, &theme));
            assert_eq!((named.height(), named.bar().y), (bare.height() + band, bare.bar().y + band), "{skin:?}");
            assert_eq!(named.lanes(), bare.lanes(), "{skin:?}");
            let last = *named.lanes().last().unwrap();
            assert_eq!((named.named(), bare.named()), (Some(Rect { x: 0.0, y: last.y + last.h, w: named.width(), h: band }), None), "{skin:?}");
            // (On glass, a piece of its own under the lanes, as wide as they are, as far from them as they are from each
            // other.)
            if skin == Skin::Glass {
                let piece = named.named_piece().unwrap();
                assert_eq!((piece.y, piece.x, piece.w), (last.y + last.h + theme.lane_gap, last.x, last.w), "{skin:?}");
            }
            // (Laid out for the room it is given too: the band out of it.)
            assert_eq!(named.clone().fitted((300.0, 400.0)).height(), 400.0, "{skin:?}");
            let scene = |theme: &'static Theme, pcs: Option<&'static Pcs>| Scene { music_apart: false, hint: None, info: Box::leak(Box::new(info.clone())), prefs: Box::leak(Box::new(prefs.clone())), theme, lang: Lang::En, history, seen: Box::leak(Box::new(seen.clone())), pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: false, newer: false, settings_lit: None, sound_open: false, naming: None, pcs };
            let (theme, plain): (&'static Theme, &'static Theme) = (Box::leak(Box::new(theme)), Box::leak(Box::new(plain)));
            let (current, lost): (&'static Pcs, &'static Pcs) = (Box::leak(Box::new(current.clone())), Box::leak(Box::new(lost.clone())));
            let drawn = |scene: &Scene, small: Option<(forms::Small, (f32, f32))>, layout: &Layout| {
                let said = Said::default();
                let hits = match small {
                    Some((small, size)) => forms::paint(&said, scene, small, size),
                    None => paint(&said, scene, &lanes(scene), layout, Pass::Content),
                };
                let (words, keys) = (said.0.borrow().clone(), said.1.borrow().clone());
                (words, keys, hits)
            };
            // Its lanes: named under them.
            let (words, keys, hits) = drawn(&scene(theme, Some(current)), None, &named);
            assert!(words.contains(&"LAB".to_string()) && keys.contains(&"named".to_string()) && !keys.contains(&"named/lost".to_string()), "{skin:?} {words:?} {keys:?}");
            let name = hits.iter().find(|hit| hit.4 == Hit::PcNamed).expect("named");
            assert!(inside(name, named.named().unwrap()), "{skin:?}: {name:?}");
            let (_, keys, _) = drawn(&scene(theme, Some(lost)), None, &named);
            assert!(keys.contains(&"named/lost".to_string()), "{skin:?}");
            let (words, keys, hits) = drawn(&scene(plain, None), None, &bare);
            assert!(!words.contains(&"LAB".to_string()) && !keys.contains(&"named".to_string()) && !hits.iter().any(|hit| hit.4 == Hit::PcNamed), "{skin:?}");
            // Its small forms: each named at its edge, in the room given for that.
            let shows = forms::shows(&scene(theme, Some(current)));
            for small in [forms::Small::Tiles { across: 2, down: 1 }, forms::Small::Corner, forms::Small::Tall, forms::Small::Strip { rich: false }, forms::Small::Rail, forms::Small::Micro] {
                let within = small.size_within(shows, theme.radius);
                let (across, down) = small.named_room(theme.named);
                assert!(across > 0.0 || down > 0.0, "{skin:?} {small:?}");
                assert_eq!(small.named_room(plain.named), (0.0, 0.0), "{skin:?} {small:?}");
                let size = (within.0 + across, within.1 + down);
                let (area, at) = small.named_apart(size, theme.named);
                let at = at.expect("room for the name");
                assert_eq!((area.w, area.h), within, "{skin:?} {small:?}");
                let (words, keys, hits) = drawn(&scene(theme, Some(current)), Some((small, size)), &named);
                let name = hits.iter().find(|hit| hit.4 == Hit::PcNamed).unwrap_or_else(|| panic!("{skin:?} {small:?}: {hits:?}"));
                assert!(inside(name, at), "{skin:?} {small:?}: {name:?} in {at:?}");
                // (Written out but on a micro, which marks it by a monitor alone: its name in the pill under it.)
                assert_eq!(words.contains(&"LAB".to_string()), small != forms::Small::Micro, "{skin:?} {small:?} {words:?}");
                assert!(keys.contains(&"named".to_string()) && !keys.contains(&"named/lost".to_string()), "{skin:?} {small:?}");
                let (_, keys, _) = drawn(&scene(theme, Some(lost)), Some((small, size)), &named);
                assert!(keys.contains(&"named/lost".to_string()), "{skin:?} {small:?}");
                // (A strip's cell: as much room after the name as before its monitor, its readings coming or not.)
                if matches!(small, forms::Small::Strip { .. }) {
                    for pcs in [current, lost] {
                        let said = Said::default();
                        let hits = forms::paint(&said, &scene(theme, Some(pcs)), small, size);
                        let cell = *hits.iter().find(|hit| hit.4 == Hit::PcNamed).unwrap();
                        let x = said.3.borrow().iter().find(|word| word.0 == "LAB").map(|word| word.1).unwrap();
                        let after = cell.0 + cell.2 - (x + Nothing.measure("LAB", theme.small));
                        assert!((after - CELL_PAD).abs() < 0.01 && cell.0 == CELL_INSET, "{skin:?} {:?}: {after} after the name", pcs.status);
                        // (The line after it as far from the name as the monitor is from the strip's edge.)
                        assert_eq!(after + CELL_RULE_GAP, cell.0 + CELL_PAD, "{skin:?}");
                    }
                }
                let (words, keys, hits) = drawn(&scene(plain, None), Some((small, within)), &bare);
                assert!(!words.contains(&"LAB".to_string()) && !keys.contains(&"named".to_string()) && !hits.iter().any(|hit| hit.4 == Hit::PcNamed), "{skin:?} {small:?}");
            }
        }
        // (Not over a PC's page, which names the PC itself: its readings stopped coming, named still.)
        for status in [PcStatus::Connecting, PcStatus::Unreached, PcStatus::Refused, PcStatus::NotRunning] {
            assert_eq!(named_width(status, 50.0), 0.0, "{status:?}");
        }
        for status in [PcStatus::Current, PcStatus::Stale, PcStatus::Lost] {
            assert_eq!(named_width(status, 50.0), strip_named(50.0), "{status:?}");
        }
        // (A press on it opens the list of the PCs.)
        assert!(!Hit::PcNamed.takes_press() && !Hit::PcNamed.opens_menu());
        // (What keeps another PC's readings, said over its name or on its page.)
        assert_eq!(pc_said(PcStatus::Lost, "LAB", Lang::Zh).as_deref(), Some("与 LAB 的连接已断开，正在重试"));
        assert_eq!(pc_said(PcStatus::Refused, "LAB", Lang::Zh).as_deref(), Some("LAB 不允许本机查看"));
        assert_eq!(pc_said(PcStatus::Current, "LAB", Lang::Zh), None);
    }

    /// A widget of all the readings' lanes, with the panel's bar under them, names the PCs it may show in that bar as the
    /// panel does (as the owner asked on 2026-11-30): no band under its lanes, the PCs' dots and the name of the one
    /// shown in the bar's middle, each dot pressed to show its PC and the name to list them, this PC shown or another.
    #[test]
    fn a_widget_with_a_bar_names_its_pcs_there() {
        let _pretending = crate::pretending();
        let (info, mut prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["cpu".to_string(), "memory".to_string()]));
        prefs.modules.iter_mut().for_each(|entry| entry.on = true);
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let dot = |name: &str| PcDot { pc: (name != "HERE").then(|| name.into()), name: name.into(), reached: true };
        let pcs = |shown, status| Pcs { dots: vec![dot("HERE"), dot("LAB"), dot("STUDY")], shown, status, tall: 0, wide: 0, lit: 1.0, playing: None };
        for skin in [Skin::Fluent, Skin::Paper, Skin::Glass] {
            let plain = Theme::new(skin, false);
            let mut theme = Theme::new(skin, false);
            theme.named = strip_named(Nothing.measure("LAB", theme.small));
            assert_eq!(named_band(&theme), 0.0, "{skin:?}");
            let (bare, named) = (Layout::with_columns(vec![100.0, 80.0], 1, &plain), Layout::with_columns(vec![100.0, 80.0], 1, &theme));
            assert_eq!((named.height(), named.named()), (bare.height(), None), "{skin:?}");
            for (pcs, name) in [(pcs(1, PcStatus::Current), "LAB"), (pcs(0, PcStatus::Here), "HERE")] {
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: false, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: Some(&pcs) };
                let lanes = lanes(&scene);
                let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
                let layout = Layout::with_columns(vec![heights.iter().sum::<f32>()], 1, &theme);
                let said = Said::default();
                let hits = paint(&said, &scene, &lanes, &layout, Pass::Content);
                let bar = layout.bar();
                let in_bar = |hit: Hit| hits.iter().find(|one| one.4 == hit).is_some_and(|one| one.1 >= bar.y && one.1 + one.3 <= bar.y + bar.h + 0.5);
                assert!([Hit::Pc(0), Hit::Pc(1), Hit::Pc(2), Hit::PcName].into_iter().all(in_bar), "{skin:?} {name}: {hits:?}");
                let (words, keys) = (said.0.borrow().clone(), said.1.borrow().clone());
                assert!(words.iter().any(|word| word == name) && words.iter().any(|word| word.starts_with("Up ")), "{skin:?} {name}: {words:?}");
                assert!(!keys.contains(&"named".to_string()), "{skin:?} {name}");
            }
        }
    }

    /// Another PC shown: its readings' lanes alone (its GPUs' with them), none of what only this PC can say; a PC's
    /// page alone in their place, as tall and as wide as it was given, Retry and View this PC on it. The bar shows the PCs' dots
    /// and the name of the one shown; showing another, without the game's and the overlay's buttons. The wheel turns
    /// past PCs not reached, round past the last.
    #[test]
    fn a_pc_shown_shows_its_readings_alone_and_its_bar_its_pcs() {
        let _pretending = crate::pretending();
        let theme = Theme::new(Skin::Fluent, false);
        let ids = ["cpu", "gpu:0", "memory", "time", "storage", "system"].map(String::from);
        let (info, mut prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &ids));
        prefs.modules.iter_mut().for_each(|entry| entry.on = true);
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let dot = |name: &str, reached| PcDot { pc: (name != "HERE").then(|| name.into()), name: name.into(), reached };
        let pcs = |shown, status| Pcs { dots: vec![dot("HERE", true), dot("LAB", false), dot("STUDY", true)], shown, status, tall: 240, wide: 700, lit: if status.dim() { crate::ui::render::DIMMED } else { 1.0 }, playing: None };
        let (here, there, page) = (pcs(0, PcStatus::Here), pcs(2, PcStatus::Current), pcs(1, PcStatus::Unreached));
        let scene = |pcs: Option<&Pcs>| -> Vec<(Vec<String>, Vec<Hit>)> {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs };
            let lanes = lanes(&scene);
            let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
            let layout = Layout::with_columns(vec![heights.iter().sum::<f32>()], 1, &theme);
            let hits = paint(&Nothing, &scene, &lanes, &layout, Pass::Content).into_iter().map(|hit| hit.4).collect();
            vec![(shown_ids(&scene), hits)]
        };
        let [(ids_here, hits_here)] = &scene(Some(&here))[..] else { unreachable!() };
        let [(ids_there, hits_there)] = &scene(Some(&there))[..] else { unreachable!() };
        let [(ids_page, hits_page)] = &scene(Some(&page))[..] else { unreachable!() };
        assert_eq!(ids_here, &lane_ids(&prefs));
        assert_eq!(ids_there, &["cpu", "gpu:0", "memory", "storage", "system"]);
        assert_eq!(ids_page, &[PC_LANE]);
        for hits in [hits_here, hits_there, hits_page] {
            assert!([Hit::Pc(0), Hit::Pc(1), Hit::Pc(2), Hit::PcName, Hit::Pin, Hit::Settings].iter().all(|hit| hits.contains(hit)), "{hits:?}");
        }
        assert!(hits_here.contains(&Hit::Game) && hits_here.contains(&Hit::Overlay));
        assert!(!hits_there.contains(&Hit::Game) && !hits_there.contains(&Hit::Overlay));
        assert!(hits_page.contains(&Hit::PcRetry) && hits_page.contains(&Hit::PcHome) && !hits_there.contains(&Hit::PcRetry));
        // (The page as tall as it was given.)
        let page_scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: Some(&page) };
        assert_eq!(heights(&page_scene), [(PC_LANE.to_string(), [240.0 + theme.pad_top + theme.pad_bottom; 3])]);
        // (As wide: its one column as wide as the readings' lanes spread, not a strip one column wide.)
        let page_layout = Layout::with_columns(vec![240.0], 1, &theme).widened(wide(&page_scene));
        assert_eq!(page_layout.lanes()[0].w, 700.0);
        // (LAB not reached: passed by, round the end; none other reached, none.)
        assert_eq!((here.turned(true), here.turned(false), there.turned(true), there.turned(false)), (Some(2), Some(2), Some(0), Some(0)));
        let alone = Pcs { dots: vec![dot("HERE", true), dot("LAB", false)], ..here.clone() };
        assert_eq!(alone.turned(true), None);
        // (The dots where they were whichever PC is shown, in a panel too narrow to have them in the bar's middle
        // beside this PC's four buttons: another PC's two leave them be.)
        let narrow = Layout::with_columns(vec![600.0], 1, &theme);
        let dots_at = |pcs: &Pcs| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: Some(pcs) };
            let lanes = lanes(&scene);
            paint(&Nothing, &scene, &lanes, &narrow, Pass::Content).into_iter().find(|hit| hit.4 == Hit::Pc(0)).map(|hit| hit.0).unwrap()
        };
        assert_eq!(dots_at(&here), dots_at(&there));
    }

    /// The panel's rail: a point at each of its places finds that place (what the panel takes one held to go to),
    /// whatever else lies there, held or not (the places are there before the first frame drawn with one held).
    #[test]
    #[cfg(feature = "studio")]
    fn a_rail_s_places_are_found_while_one_is_dragged() {
        let _pretending = crate::pretending();
        let theme = Theme::new(Skin::Fluent, false);
        let app = |target: &str| crate::station::apps::App { target: target.into(), name: target.into(), alias: None };
        crate::station::apps::pretend((0..5).map(|at| app(&format!("C:/{at}.exe"))).collect());
        let order: Vec<String> = (0..5).map(|at| format!("C:/{at}.exe")).collect();
        let mut moving = super::super::thumb::Dots::new();
        moving.apps(std::time::Instant::now(), &order, Some((2, 2, Some((30.0, 30.0)))));
        let moving: &'static super::super::thumb::Dots<Hit> = Box::leak(Box::new(moving));
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string(), "apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: moving, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let lanes: Vec<Lane> = ["time", "apps"].iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Full)?, ink: theme.ink(id) })).collect();
        let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
        let layout = Layout::with_columns(vec![heights[0].max(600.0)], 1, &theme).with_rail(1, RailSide::Start, RAIL_LEAST);
        let hits = paint(&Nothing, &scene, &lanes, &layout, Pass::Content);
        for at in 0..5u16 {
            let Some(&(x, y, w, h, _)) = hits.iter().find(|hit| hit.4 == Hit::AppSlot(at)) else { panic!("no place {at}: {hits:?}") };
            let (px, py) = (x + w / 2.0, y + h.min(RAIL_CELL) / 2.0 + if at == 0 { h - RAIL_CELL } else { 0.0 });
            // (As the panel finds it: the first place among all that lies there, whatever else is drawn there.)
            let place = hits.iter().filter(|(hx, hy, hw, hh, _)| px >= *hx && px < hx + hw && py >= *hy && py < hy + hh).find_map(|hit| if let Hit::AppSlot(slot) = hit.4 { Some(slot) } else { None });
            assert_eq!(place, Some(at), "at {at}");
        }
    }

    /// Quick launch always named (its switch on, see `apps::always_named`): each thing's name under its picture, no
    /// tag on it, on a rail down a side and on one under the columns, and in a widget. Off, tagged as before, and named
    /// on neither. (The owner asked for names they need not hover to read.)
    #[test]
    fn quick_launch_always_named_names_each_and_tags_none() {
        let theme = Theme::new(Skin::Glass, false);
        let app = |target: &str, name: &str| crate::station::apps::App { target: target.into(), name: name.into(), alias: None };
        crate::station::apps::pretend(vec![app(r"Q:\工作\Docs", "Docs"), app(r"Q:\个人\Notes", "Notes")]);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string(), "apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        for named in [false, true] {
            crate::station::apps::pretend_named(named);
            let lanes: Vec<Lane> = ["time", "apps"].iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Full)?, ink: theme.ink(id) })).collect();
            let heights: Vec<f32> = lanes.iter().map(|lane| lane.height(&theme)).collect();
            let mut drawn = Vec::new();
            for side in [RailSide::Start, RailSide::Bottom] {
                let layout = Layout::with_columns(vec![heights[0]], 1, &theme).with_rail(1, side, rail_length(2, named));
                let said = Said::default();
                let hits = paint(&said, &scene, &lanes, &layout, Pass::Content);
                drawn.push((format!("{side:?}"), said.0.into_inner()));
                // (Each found where it is drawn.)
                assert_eq!(hits.iter().filter(|hit| matches!(hit.4, Hit::App(_))).count(), 2, "{side:?}");
            }
            let said = Said::default();
            let mut hits = Vec::new();
            paint_bench(&said, &scene, theme.ink("apps"), (0.0, 0.0, 300.0, 160.0), Rect { x: 0.0, y: 0.0, w: 300.0, h: 160.0 }, &Bench::Apps(crate::station::apps::named()), Shape::of((300.0, 160.0)), &mut hits);
            drawn.push(("widget".into(), said.0.into_inner()));
            for (on, texts) in drawn {
                for name in ["Docs", "Notes"] {
                    assert_eq!(texts.iter().any(|text| text == name), named, "{on} named {named}: {texts:?}");
                    assert_eq!(texts.contains(&tag_of(name)), !named, "{on} tagged, named {named}: {texts:?}");
                }
            }
        }
        // A rail down a side named is as long as its longer cells take.
        assert!(rail_length(2, true) > rail_length(2, false));
    }

    /// A thing in a workbench grid has its name written in where it shows: under its picture where the grid names its
    /// things, at the grid's foot where only that says the name of the one the pointer is over (no more said there
    /// meanwhile), a press there its own; where neither shows it, it is drawn by its picture alone (see
    /// `named_on_screen`), and no name is written in.
    #[test]
    fn a_name_in_a_workbench_grid_is_written_where_it_shows() {
        use crate::station::shelf::{Item, What};
        use naming::{NameWritten, Named};
        let theme = Theme::new(Skin::Glass, true);
        let (info, prefs, history) = (info(), Prefs::resolve(&serde_json::Value::Null, &[]), [Arc::new(sample(None, None, None))]);
        let seen = Seen::of(&history);
        let folder = crate::station::folder::Folder::own();
        let items: Vec<Item> = (1..=3).map(|id: u64| Item { id, what: What::Text { text: format!("文字{id}") }, added_ms: id, pinned: false, copied: false, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false }).collect();
        let tiles: Vec<(Tile, Hit)> = items.iter().map(|item| (Tile::of(item, &[], &folder, Lang::Zh, 0), Hit::Shelf(item.id))).collect();
        let written = NameWritten { of: Named::Item(1), text: "新名字".encode_utf16().collect(), caret: 3, anchor: 0, caret_on: true, said: None };
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: Some(Hit::Shelf(3)), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: Some(&written), pcs: None };
        let bench = Bench::Station { tiles, tab: Tab::default() };
        // (Named under them; named at the foot alone; named nowhere.)
        for (room, shows) in [((300.0, 260.0), "under"), ((120.0, 200.0), "foot"), ((300.0, 70.0), "nowhere")] {
            let (said, mut hits) = (Said::default(), Vec::new());
            paint_bench(&said, &scene, theme.ink("station"), (0.0, 0.0, room.0, room.1), Rect { x: 0.0, y: 0.0, w: room.0, h: room.1 }, &bench, Shape::of(room), &mut hits);
            let texts: Vec<String> = said.3.borrow().iter().map(|(text, ..)| text.clone()).collect();
            let on_screen: Vec<((f32, f32, f32, f32), Hit)> = hits.iter().map(|one| ((one.0, one.1, one.2, one.3), one.4)).collect();
            let field = hits.iter().find(|one| one.4 == Hit::Naming);
            let thing = hits.iter().find(|one| one.4 == Hit::Shelf(1)).unwrap_or_else(|| panic!("{shows}: {hits:?}"));
            let alone = named_on_screen(&on_screen, Named::Item(1)).map(|(_, alone)| alone);
            match shows {
                "under" => {
                    let field = field.expect("written under it");
                    assert!(field.1 >= thing.1 + thing.3 - GRID_NAME - 3.0 && field.1 + field.3 <= thing.1 + thing.3 + 3.0 && field.0 >= thing.0 - GRID_GAP / 2.0 && field.0 + field.2 <= thing.0 + thing.2 + GRID_GAP / 2.0, "{field:?} not under {thing:?}");
                    assert_eq!(alone, Some(false));
                }
                "foot" => {
                    let field = field.expect("written at the foot");
                    assert!(field.1 >= thing.1 + thing.3, "{field:?} not below {thing:?}");
                    assert!(!texts.iter().any(|text| text == "文字3"), "the name of the one the pointer is over said too: {texts:?}");
                    assert_eq!(alone, Some(false));
                }
                _ => {
                    assert!(field.is_none());
                    assert_eq!(alone, Some(true));
                }
            }
            assert_eq!(texts.iter().filter(|text| *text == "新名字").count(), usize::from(shows != "nowhere"), "{shows}: {texts:?}");
            // Refused, why said on its picture, under it or at the foot alike. (Said nowhere: Enter seemed to do nothing.)
            let refused = NameWritten { of: Named::Item(1), text: "新名字".encode_utf16().collect(), caret: 3, anchor: 0, caret_on: true, said: Some("此位置已有同名的项目".into()) };
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: Some(Hit::Shelf(3)), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: Some(&refused), pcs: None };
            let said = Said::default();
            paint_bench(&said, &scene, theme.ink("station"), (0.0, 0.0, room.0, room.1), Rect { x: 0.0, y: 0.0, w: room.0, h: room.1 }, &bench, Shape::of(room), &mut Vec::new());
            let texts: Vec<String> = said.3.borrow().iter().map(|(text, ..)| text.clone()).collect();
            assert_eq!(texts.iter().any(|text| text.starts_with("此位置")), shows != "nowhere", "{shows}: why it was refused, {texts:?}");
        }
    }

    /// A thing kept at hand whose name is not shown whole (by its picture alone, or its name shortened to its cell) has
    /// its whole name said as the pointer comes over it, on the rail and in the station's lane alike; one whose name is
    /// shown whole, none. (The rail and the lane said nothing: a folder was told only by its tag.)
    #[test]
    fn a_thing_kept_at_hand_not_named_whole_is_named_on_hover() {
        let theme = Theme::new(Skin::Glass, false);
        let long = "项目资料与二〇二六年归档文件夹";
        let app = |target: &str, name: &str| crate::station::apps::App { target: target.into(), name: name.into(), alias: None };
        crate::station::apps::pretend(vec![app(r"Q:\工作\Docs", "Docs"), app(r"Q:\归档", long)]);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string(), "apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let apps = crate::station::apps::named();
        let said_on = |hits: &[HitBox]| apps.iter().map(|(_, target)| named(hits, Hit::App(crate::station::apps::number_of(target)), Lang::En)).collect::<Vec<_>>();
        for named_under in [false, true] {
            crate::station::apps::pretend_named(named_under);
            // (Not named, each by its name. Named, the long one alone: the short one shows whole.)
            let want = if named_under { vec![None, Some(long.to_string())] } else { vec![Some("Docs".to_string()), Some(long.to_string())] };
            let lanes: Vec<Lane> = ["time", "apps"].iter().filter_map(|id| Some(Lane { id: id.to_string(), blocks: lane(&scene, id, Detail::Full)?, ink: theme.ink(id) })).collect();
            let layout = Layout::with_columns(vec![lanes[0].height(&theme)], 1, &theme).with_rail(1, RailSide::Start, rail_length(2, named_under));
            let hits = paint(&Nothing, &scene, &lanes, &layout, Pass::Content);
            assert_eq!(said_on(&hits), want, "rail, named {named_under}");
            let mut hits = Vec::new();
            paint_apps(&Nothing, &scene, (0.0, 0.0, 300.0), &apps, apps_tall(APP_ROWS, named_under), named_under, false, &mut hits);
            assert_eq!(said_on(&hits), want, "lane, named {named_under}");
        }
    }

    /// One kept at hand held and dragged: the places it may go to stand still where the things were, whatever the
    /// others do to make room (what the pointer is over is not moved from under it: dragged to the top, it went no
    /// further than the next, which moved away under it), and the one held finds none of its own.
    #[test]
    fn places_stand_still_while_one_is_dragged() {
        let theme = Theme::new(Skin::Glass, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let apps: Vec<(String, String)> = (0..4).map(|at| (format!("{at}"), format!("C:/{at}.exe"))).collect();
        let order: Vec<String> = apps.iter().map(|(_, target)| target.clone()).collect();
        let still: &'static super::super::thumb::Dots<Hit> = Box::leak(Box::new(super::super::thumb::Dots::new()));
        let scene = |thumbs: &'static super::super::thumb::Dots<Hit>| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let mut hits = Vec::new();
        paint_apps(&Nothing, &scene(still), (0.0, 0.0, 300.0), &apps, apps_tall(APP_ROWS, true), true, false, &mut hits);
        let at_rest: Vec<(f32, f32)> = (0..4).map(|at| hits.iter().find(|hit| hit.4 == Hit::App(crate::station::apps::number_of(&format!("C:/{at}.exe")))).map(|hit| (hit.0, hit.1)).unwrap()).collect();
        // The last held over the first's place, the others on their way down.
        let mut moving = super::super::thumb::Dots::new();
        let start = std::time::Instant::now();
        moving.apps(start, &order, Some((3, 0, Some((10.0, 10.0)))));
        moving.apps(start + std::time::Duration::from_millis(60), &order, Some((3, 0, Some((10.0, 10.0)))));
        let moving: &'static super::super::thumb::Dots<Hit> = Box::leak(Box::new(moving));
        let mut hits = Vec::new();
        paint_apps(&Nothing, &scene(moving), (0.0, 0.0, 300.0), &apps, apps_tall(APP_ROWS, true), true, false, &mut hits);
        for (at, place) in at_rest.iter().enumerate() {
            let slot = hits.iter().find(|hit| hit.4 == Hit::AppSlot(at as u16)).map(|hit| (hit.0, hit.1));
            assert_eq!(slot, Some(*place), "place {at}");
        }
        assert!(!hits.iter().any(|hit| matches!(hit.4, Hit::App(_))));
    }

    /// Quick launch as a grid on pages (a lane too small for its list, and every widget's): one held and dragged finds
    /// the places of the page shown where the things were, the others moving to make room, and is drawn where the
    /// pointer has it, not in a cell of its own. (A grid had no places: nothing dragged there could be put elsewhere.)
    #[test]
    fn a_grid_of_things_kept_at_hand_has_places_while_one_is_dragged() {
        let theme = Theme::new(Skin::Glass, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let apps: Vec<(String, String)> = (0..4).map(|at| (format!("{at}"), format!("C:/{at}.exe"))).collect();
        let order: Vec<String> = apps.iter().map(|(_, target)| target.clone()).collect();
        let still: &'static super::super::thumb::Dots<Hit> = Box::leak(Box::new(super::super::thumb::Dots::new()));
        let scene = |thumbs: &'static super::super::thumb::Dots<Hit>| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let room = (0.0, 0.0, 300.0, 90.0);
        let paint = |thumbs| {
            let mut hits = Vec::new();
            paint_bench(&Nothing, &scene(thumbs), theme.ink("apps"), room, Rect { x: 0.0, y: 0.0, w: room.2, h: room.3 }, &Bench::Apps(apps.clone()), Shape::of((room.2, room.3)), &mut hits);
            hits
        };
        let number = |at: usize| crate::station::apps::number_of(&format!("C:/{at}.exe"));
        let hits = paint(still);
        let at_rest: Vec<(f32, f32)> = (0..4).map(|at| hits.iter().find(|hit| hit.4 == Hit::App(number(at))).map(|hit| (hit.0, hit.1)).unwrap()).collect();
        for (at, place) in at_rest.iter().enumerate() {
            let slot = hits.iter().find(|hit| hit.4 == Hit::AppSlot(at as u16)).map(|hit| (hit.0, hit.1));
            assert_eq!(slot, Some(*place), "place {at} at rest");
        }
        // The last held over the first's place, the others on their way to make room.
        let mut moving = super::super::thumb::Dots::new();
        let start = std::time::Instant::now();
        moving.apps(start, &order, Some((3, 0, Some((20.0, 20.0)))));
        moving.apps(start + std::time::Duration::from_millis(60), &order, Some((3, 0, Some((20.0, 20.0)))));
        let moving: &'static super::super::thumb::Dots<Hit> = Box::leak(Box::new(moving));
        let hits = paint(moving);
        for (at, place) in at_rest.iter().enumerate() {
            let slot = hits.iter().find(|hit| hit.4 == Hit::AppSlot(at as u16)).map(|hit| (hit.0, hit.1));
            assert_eq!(slot, Some(*place), "place {at} held");
        }
        assert!(!hits.iter().any(|hit| hit.4 == Hit::App(number(3))), "the one held has no cell of its own");
        let first = hits.iter().find(|hit| hit.4 == Hit::App(number(0))).map(|hit| (hit.0, hit.1)).unwrap();
        assert!(first.0 > at_rest[0].0, "the first on its way to make room: {first:?} from {:?}", at_rest[0]);
    }

    /// The deck's strips scroll to every note there is (thirteen: more than fit over the last written's card); the
    /// first not among them.
    #[test]
    fn the_deck_reaches_every_note() {
        let theme = Theme::new(Skin::Fluent, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["notes".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let notes: Vec<NoteCard> = (0..13).map(|at| NoteCard { number: at, title: format!("{at}"), lines: vec!["a".into()], when: String::new(), colour: Default::default(), held: super::Held::Not }).collect();
        let pressed = |scrolls: Scrolls| {
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls, tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let mut hits = Vec::new();
            paint_notes(&Nothing, &scene, (0.0, 0.0, 320.0), &notes, crate::settings::NotesView::Deck, NOTES_TALL, &mut hits);
            hits.iter().filter_map(|hit| if let Hit::Note(at) = hit.4 { Some(at) } else { None }).collect::<Vec<_>>()
        };
        let at_top = pressed(Scrolls::default());
        assert!(at_top.contains(&0) && at_top.contains(&1) && !at_top.contains(&12), "{at_top:?}");
        let mut scrolls = Scrolls::default();
        scrolls.turn(List::Notes, 10_000.0, 10_000.0);
        for _ in 0..200 {
            scrolls.ease(1.0, 0.1);
        }
        let at_end = pressed(scrolls);
        assert!(at_end.contains(&0) && at_end.contains(&12), "{at_end:?}");
    }

    /// A note stuck on the desktop is drawn as its page is as it is written in, in every skin, at any size it is made:
    /// its words, all of them, written in Markdown as the page's box writes them, just where that box is and as large;
    /// its colour's dot and when it was written where the page has them, pressed on its words, written in there. (It
    /// was drawn as its card on the panel, its title bold and small over a few of its lines cut short: opened to be
    /// written in, its page looked another thing altogether.)
    #[test]
    fn a_note_stuck_on_the_desktop_is_drawn_as_its_page() {
        use crate::ui::morph::{Op, Recorder};
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["notes".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let text = "# A note\nIts first line, long enough to be written on two of the page's lines\n- [ ] something to do\n";
        let note = crate::notes::Note { name: "a.md".into(), text: text.into(), colour: crate::notes::Colour::Green, stamp: crate::notes::store::Stamp { bytes: 0, written_ms: 0, digest: 0 } };
        for skin in [Skin::Paper, Skin::Glass, Skin::Fluent] {
            // (Dressed as a widget dresses it: no room round its lane, its page all of it.)
            let mut theme = Theme::new(skin, false);
            (theme.pad_x, theme.pad_top, theme.pad_bottom, theme.outer) = (0.0, 0.0, 0.0, (0.0, 0.0, 0.0));
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            for (w, h) in [STUCK_NOTE, (300.0, 520.0), STUCK_NOTE_LEAST] {
                let lane = Lane { id: format!("{STUCK_NOTE_LANE}a.md"), blocks: vec![stuck_note(&note, Lang::Zh, 60_000)], ink: theme.ink("notes") };
                let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
                let mut hits = Vec::new();
                paint_lane(&recorder, &scene, &lane, Rect { x: 0.0, y: 0.0, w, h }, (0.0, 0.0), Pass::Content, &mut hits);
                let ops: Vec<Op> = recorder.parts().into_iter().flat_map(|part| part.ops).collect();
                // Its words where the page's box writes them (at twice the pixels, its box's edges on whole ones).
                let scale = 2.0;
                let page = super::super::note::words_box(0, 0, (w * scale) as i32, (h * scale) as i32, scale);
                let words = ops.iter().find_map(|op| match op {
                    Op::Markdown { text, font, x, y, w, h, .. } => Some((text.clone(), font.size, (*x, *y, *w, *h))),
                    _ => None,
                });
                let boxed = (page.left as f32 / scale, page.top as f32 / scale, (page.right - page.left) as f32 / scale, (page.bottom - page.top) as f32 / scale);
                assert_eq!(words, Some((text.to_string(), super::super::note::WORDS, boxed)), "{skin:?} {w}x{h}");
                // Its dot, and when it was written after it.
                assert!(ops.iter().any(|op| matches!(op, Op::Circle { centre, radius, .. } if (centre.x, centre.y, *radius) == (25.0, 26.0, 5.0))), "{skin:?} {w}x{h}: its dot");
                assert!(ops.iter().any(|op| matches!(op, Op::Text { text, x, y, .. } if text.ends_with("修改") && (*x, *y) == (38.0, 18.0))), "{skin:?} {w}x{h}: when it was written");
                // Its words pressed, written in there, elsewhere, it is the note's.
                let number = crate::notes::number_of("a.md");
                assert_eq!(hits.iter().map(|hit| (hit.0, hit.1, hit.2, hit.3, hit.4)).collect::<Vec<_>>(), vec![(boxed.0, boxed.1, boxed.2, boxed.3, Hit::Words(number)), (0.0, 0.0, w, h, Hit::Note(number))], "{skin:?} {w}x{h}");
            }
            // Written in where it is: nothing of it drawn here (what writes it draws it all), what is pressed on it as
            // ever, no longer, drawn here again.
            for written in [true, false] {
                written_in_place("a.md", written);
                let lane = Lane { id: format!("{STUCK_NOTE_LANE}a.md"), blocks: vec![stuck_note(&note, Lang::Zh, 60_000)], ink: theme.ink("notes") };
                let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
                let mut hits = Vec::new();
                paint_lane(&recorder, &scene, &lane, Rect { x: 0.0, y: 0.0, w: STUCK_NOTE.0, h: STUCK_NOTE.1 }, (0.0, 0.0), Pass::Content, &mut hits);
                let drew = recorder.parts().into_iter().flat_map(|part| part.ops).any(|op| matches!(op, Op::Markdown { .. }));
                assert_eq!((drew, hits.len()), (!written, 2), "{skin:?} written {written}");
            }
        }
    }

    /// A note's card carried off the panel leaves the room it took outlined, none of its words written; pressed, all of
    /// it is drawn within its box drawn in a little; as a row, alike.
    #[test]
    fn a_card_held_from_the_panel_is_drawn_as_it_is_held() {
        let theme = Theme::new(Skin::Paper, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["notes".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let card = |held| NoteCard { number: 1, title: "Title".into(), lines: vec!["line".into()], when: "now".into(), colour: Default::default(), held };
        let room = (10.0, 20.0, 170.0, 104.0);
        type Paint = fn(&dyn Canvas, &Scene, &NoteCard, (f32, f32, f32, f32), bool);
        for (paint, what) in [(paint_note_card as Paint, "card"), (paint_note_row as Paint, "row")] {
            let drawn = |held| {
                let reach = Reach::default();
                paint(&reach, &scene, &card(held), room, false);
                (reach.reach.get().unwrap(), reach.said.take())
            };
            let (away, said) = drawn(Held::Away);
            assert!(said.is_empty(), "{what}: {said:?}");
            assert!((away.0 - 10.0).abs() < 1.0 && (away.1 - 20.0).abs() < 1.0 && (away.2 - 180.0).abs() < 1.0 && (away.3 - 124.0).abs() < 1.0, "{what}: {away:?}");
            let ((pressed, said), (whole, _)) = (drawn(Held::Pressed), drawn(Held::Not));
            assert!(said.contains(&"Title".to_string()), "{what}: {said:?}");
            let (dx, dy) = (170.0 * (1.0 - PRESSED_IN) / 2.0, 104.0 * (1.0 - PRESSED_IN) / 2.0);
            // (Within the box drawn in, but for as far as it reaches past its box unpressed: its rim.)
            let past = (10.0 - whole.0).max(20.0 - whole.1).max(whole.2 - 180.0).max(whole.3 - 124.0).max(0.0) + 0.01;
            assert!(pressed.0 >= 10.0 + dx - past && pressed.1 >= 20.0 + dy - past && pressed.2 <= 180.0 - dx + past && pressed.3 <= 124.0 - dy + past, "{what}: {pressed:?} in {whole:?}");
        }
    }

    /// A thing on the station held to be dragged off it: carried off, its room is outlined, nothing of it written, still
    /// there to press; pressed, its picture is drawn in a little; put back, it springs back from smaller to its size. A
    /// file come lately alike, carried off its row.
    #[test]
    fn a_thing_on_the_station_is_drawn_as_it_is_held() {
        let _holding = HOLDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let theme = Theme::new(Skin::Paper, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let ink = theme.ink("station");
        // (Its own number: none other drawn meanwhile is held so.)
        let id = 0x5EED_0001;
        let hit = Hit::Shelf(id);
        let tiles = [Tile { id, label: "Held".into(), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone }];
        let drawn = || {
            let (reach, mut hits) = (Reach::default(), Vec::new());
            paint_shelf(&reach, &scene, ink, (0.0, 0.0, 324.0), &tiles, &LanePage::default(), Shows::View(ShelfView::Cards), STATION_TALL, None, false, &mut hits);
            (reach.reach.get().unwrap(), reach.said.take(), hits.iter().any(|one| one.4 == hit))
        };
        let (whole, said, pressed_there) = drawn();
        assert!(said.contains(&"Held".to_string()) && pressed_there, "{said:?}");
        carry_tiles(vec![hit]);
        let (away, said, pressed_there) = drawn();
        carry_tiles(Vec::new());
        assert!(!said.contains(&"Held".to_string()) && pressed_there, "{said:?}");
        assert!((away.0 - whole.0).abs() < 1.0 && (away.1 - whole.1).abs() < 1.0, "{away:?} of {whole:?}");
        press_tile(Some(hit));
        let (pressed, ..) = drawn();
        press_tile(None);
        let plate = (324.0 - SHELF_GAP * 2.0) / 3.0 * PLATE;
        assert!(pressed.1 > whole.1 + plate * (1.0 - PRESSED_IN) / 2.0 * 0.5 && pressed.0 > whole.0, "{pressed:?} of {whole:?}");
        land_tiles(vec![hit], std::time::Instant::now());
        let (landed, ..) = drawn();
        assert!(landed.1 > whole.1 + plate * (1.0 - LANDED_FROM) / 2.0 * 0.5, "{landed:?} of {whole:?}");
        land_tiles(vec![hit], std::time::Instant::now() - LANDED_FOR);
        let (rested, ..) = drawn();
        assert_eq!(rested, whole);
        // A file come lately, carried off its row.
        let entry = crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'Q', file: id as u128 });
        let rows = [Lately { entry, day: "Today", label: "Lately".into(), about: String::new(), when: String::new(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }];
        let lately = || {
            let (reach, mut hits) = (Reach::default(), Vec::new());
            paint_recent(&reach, &scene, ink, (0.0, 0.0, 324.0), &rows, &recent_page(ShelfView::List), STATION_TALL, false, &mut hits);
            (reach.said.take(), hits.iter().any(|one| one.4 == Hit::Recent(entry)))
        };
        assert!(lately().0.contains(&"Lately".to_string()));
        carry_tiles(vec![Hit::Recent(entry)]);
        let (said, pressed_there) = lately();
        carry_tiles(Vec::new());
        assert!(!said.contains(&"Lately".to_string()) && pressed_there, "{said:?}");
    }

    /// A thing on a station's lane chosen with others is marked by a plate under it in every skin and view: glass's
    /// blue washed in, chart paper's ink washed in faintly, Windows 11's accent washed in, on the station, copied lately and
    /// files come lately alike. Not chosen, no such plate.
    #[test]
    fn what_is_chosen_is_marked_by_its_plate_in_every_skin() {
        use crate::ui::morph::{Op, Recorder};
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let (one, two) = (0x5EED_0021, 0x5EED_0022);
        let tiles = [Tile { id: one, label: "One".into(), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone }, Tile { id: two, label: "Two".into(), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone }];
        let entry = crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'Q', file: one as u128 });
        let rows = [Lately { entry, day: "Today", label: "Lately".into(), about: String::new(), when: String::new(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }];
        let dots = |hits: Vec<Hit>| -> &'static super::super::thumb::Dots<Hit> {
            let mut dots = super::super::thumb::Dots::new();
            dots.mark_chosen(hits);
            Box::leak(Box::new(dots))
        };
        let (tiles, rows) = (&tiles, &rows);
        let (none, on_shelf, in_lists) = (dots(Vec::new()), dots(vec![Hit::Shelf(one), Hit::Shelf(two)]), dots(vec![Hit::Copied(two), Hit::Recent(entry)]));
        for skin in [Skin::Paper, Skin::Glass, Skin::Fluent] {
            for dark in [true, false] {
                let theme = Theme::new(skin, dark);
                let scene = |thumbs: &'static super::super::thumb::Dots<Hit>| Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let scene = &scene;
                let ink = theme.ink("station");
                let mark = match skin {
                    Skin::Glass => ink.trace.alpha(if dark { 0.22 } else { 0.14 }),
                    Skin::Paper => theme.text.alpha(0.09),
                    Skin::Fluent => super::super::theme::accent(dark).alpha(0.13),
                };
                let marked = |paint: &dyn Fn(&dyn Canvas)| {
                    let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
                    paint(&recorder);
                    recorder.parts().into_iter().flat_map(|part| part.ops).filter(|op| matches!(op, Op::Rounded { color, .. } if *color == mark)).count()
                };
                for shows in [Shows::View(ShelfView::Cards), Shows::View(ShelfView::List), Shows::View(ShelfView::Large), Shows::Row] {
                    let shelf = |thumbs| move |frame: &dyn Canvas| paint_shelf(frame, &scene(thumbs), ink, (0.0, 0.0, 324.0), tiles, &LanePage::default(), shows, STATION_TALL, None, false, &mut Vec::new());
                    let unmarked = marked(&shelf(none));
                    assert_eq!(marked(&shelf(on_shelf)), unmarked + 2, "{skin:?} {dark} {shows:?}");
                    // Drawn at rest (as what is carried off is lifted, see `render::record_tile`), not marked.
                    assert_eq!(marked(&shelf(&RESTING)), unmarked, "{skin:?} {dark} {shows:?}");
                }
                let copies = |thumbs| move |frame: &dyn Canvas| paint_copies(frame, &scene(thumbs), ink, (0.0, 0.0, 324.0), tiles, &copies_page(ShelfView::List), STATION_TALL, &mut Vec::new());
                let recent = |thumbs| move |frame: &dyn Canvas| paint_recent(frame, &scene(thumbs), ink, (0.0, 0.0, 324.0), rows, &recent_page(ShelfView::List), STATION_TALL, false, &mut Vec::new());
                let unmarked = (marked(&copies(none)), marked(&recent(none)));
                assert_eq!((marked(&copies(in_lists)), marked(&recent(in_lists))), (unmarked.0 + 1, unmarked.1 + 1), "{skin:?} {dark}");
            }
        }
    }

    /// Cards chosen side by side and one under another, as the station, Recently copied and Recent files lay them out,
    /// each large and small, in every skin: each card's mark holds its picture and its words CARD_PAD in from its
    /// edges all round, and the marks of two cards lie apart, where they touched and the words ran to their edges.
    #[test]
    fn a_chosen_cards_mark_holds_it_with_room_round_it() {
        use crate::ui::morph::{Op, Recorder};
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let ids: Vec<u64> = (0..4).map(|at| 0x5EED_0031 + at).collect();
        let tiles: Vec<Tile> = ids.iter().map(|&id| Tile { id, label: "a-rather-long-file-name.md".into(), about: "58 minutes ago, long".into(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone }).collect();
        let mut dots = super::super::thumb::Dots::new();
        dots.mark_chosen(ids.iter().map(|&id| Hit::Shelf(id)).collect());
        let width = COLUMN_WIDTH - 32.0;
        for skin in [Skin::Paper, Skin::Glass, Skin::Fluent] {
            let theme = Theme::new(skin, false);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &dots, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            for view in [ShelfView::Cards, ShelfView::Large] {
                let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
                paint_shelf(&recorder, &scene, theme.ink("station"), (0.0, 0.0, width), &tiles, &LanePage::default(), Shows::View(view), STATION_TALL, None, false, &mut Vec::new());
                let parts = recorder.parts();
                let marks: Vec<(f32, f32, f32, f32)> = ids
                    .iter()
                    .map(|id| {
                        let key = format!("tile.{:?}", Hit::Shelf(*id));
                        let ops: Vec<&Op> = parts.iter().filter(|part| part.key.as_deref() == Some(key.as_str())).flat_map(|part| &part.ops).collect();
                        let mark = ops.iter().find_map(|op| if let Op::Rounded { x, y, w, h, .. } = op { Some((*x, *y, *w, *h)) } else { None }).expect("its mark");
                        for op in &ops {
                            let held = match op {
                                Op::Text { x, y, width, .. } => (*x, *y, *width, LINE),
                                Op::Icon { centre, size, .. } => (centre.x - size / 2.0, centre.y - size / 2.0, *size, *size),
                                _ => continue,
                            };
                            let room = (held.0 - mark.0, held.1 - mark.1, mark.0 + mark.2 - held.0 - held.2, mark.1 + mark.3 - held.1 - held.3);
                            assert!([room.0, room.1, room.2, room.3].iter().all(|&room| room >= CARD_PAD - 0.01), "{skin:?} {view:?}: {op:?} in {mark:?}");
                        }
                        mark
                    })
                    .collect();
                let across = if view == ShelfView::Large { LARGE_ACROSS } else { cards_across(width) };
                let (one, beside, under) = (marks[0], marks[1], marks[across]);
                assert!(beside.0 - (one.0 + one.2) >= CARD_APART - 0.01, "{skin:?} {view:?}: {one:?} {beside:?}");
                assert!(under.1 - (one.1 + one.3) >= CARD_APART - 0.01, "{skin:?} {view:?}: {one:?} {under:?}");
            }
        }
    }

    /// What a device nearby is sending is shown first on the station as it comes: named as it is sent, how much has
    /// come said under it and drawn as a ring that fills, the phone's mark on its corner; what came from one carries
    /// that mark, a computer's from a computer.
    #[test]
    fn what_comes_from_a_device_nearby_is_shown_first_as_it_comes() {
        use crate::ui::morph::{Op, Recorder};
        let from = |kind: &str| crate::nearby::Sender { alias: "Z Fold".into(), model: None, kind: Some(kind.into()), fingerprint: "AB".into(), verified: true, address: "10.0.0.5".parse().unwrap() };
        let offered = |name: &str| crate::nearby::Offered { name: name.into(), size: 100, kind: "image/jpeg".into(), words: None };
        let receiving = crate::nearby::Receiving { session: "s1".into(), from: from("mobile"), files: vec![offered("IMG_1.jpg")], done: 37, of: 100 };
        let item = crate::station::shelf::Item {
            id: 4,
            what: crate::station::shelf::What::Text { text: "words".into() },
            added_ms: 0,
            pinned: false,
            copied: false,
            stays_here: false,
            own_bytes: 0,
            from: None,
            used_ms: 0,
            tags: Vec::new(),
            held: false,
            freed_ms: 0,
            alone: false,
        };
        let shown = crate::station::run::Shown { items: vec![item.clone()], receiving: Some(receiving.clone()), ..Default::default() };
        let blocks = crate::station::run::as_was(Arc::new(shown), || station_lane(true, Tab::default(), Lang::Zh));
        let Some(Block::Shelf { tiles, .. }) = blocks.get(1) else { panic!("the station's page is not its second block") };
        assert_eq!(tiles.len(), 2);
        assert_eq!((tiles[0].label.as_str(), tiles[0].about.as_str()), ("IMG_1.jpg", "正在接收 · 37%"));
        assert_eq!((tiles[0].face.clone(), tiles[0].badge), (Face::Receiving { per_mille: 370 }, Some(Icon::Smartphone)));
        assert_eq!(tiles[1].badge, None);
        // Several: named by the first, and how many.
        let several = crate::nearby::Receiving { files: vec![offered("a.jpg"), offered("b.jpg"), offered("c.jpg")], ..receiving };
        assert_eq!(Tile::receiving(&several, Lang::Zh).label, "a.jpg 等 3 项");
        assert_eq!(Tile::receiving(&several, Lang::En).label, "a.jpg and 2 more");
        // Drawn: a ring, the part of it come over it, the mark on the corner.
        let theme = Theme::new(Skin::Glass, false);
        let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
        paint_face(&recorder, &theme, theme.ink("station"), &tiles[0], 0.0, 0.0, 80.0, 60.0, 1.0);
        let ops: Vec<Op> = recorder.parts().into_iter().flat_map(|part| part.ops).collect();
        let sweeps: Vec<f32> = ops.iter().filter_map(|op| if let Op::Arc { sweep, .. } = op { Some(*sweep) } else { None }).collect();
        assert_eq!(sweeps.len(), 2);
        assert!((sweeps[1] - std::f32::consts::TAU * 0.37).abs() < 1e-4, "{sweeps:?}");
        assert!(ops.iter().any(|op| matches!(op, Op::Icon { icon: Icon::Smartphone, .. })));
        // Come, from a computer: its mark.
        let came = crate::station::shelf::Item {
            what: crate::station::shelf::What::Came { files: vec![crate::station::shelf::Arrived { file: "n1-0.jpg".into(), name: "a.jpg".into() }] },
            from: Some(crate::station::shelf::Device { alias: "Office PC".into(), kind: Some("desktop".into()), fingerprint: "CD".into() }),
            ..item.clone()
        };
        let tile = Tile::of(&came, &[], &crate::station::folder::Folder::own(), Lang::Zh, 0);
        assert_eq!((tile.label.as_str(), tile.badge), ("a.jpg", Some(Icon::Monitor)));
        assert!(tile.about.starts_with("文件 · 来自 Office PC"), "{}", tile.about);
    }

    /// What came from a device nearby comes in: its face fading in first, wholly there by a third of the way, then a
    /// glow round it coming up and going; at rest, all of it there and no glow.
    #[test]
    fn what_came_fades_in_then_glows() {
        assert_eq!(arriving(None), (1.0, 0.0));
        let (shows, glow) = arriving(Some(0.0));
        assert_eq!((shows, glow), (0.0, 0.0));
        let (shows, glow) = arriving(Some(0.15));
        assert!(shows > 0.0 && shows < 1.0 && glow == 0.0, "{shows} {glow}");
        let glows: Vec<f32> = [0.35, 0.5, 0.8, 0.999].iter().map(|t| arriving(Some(*t)).1).collect();
        assert!(arriving(Some(0.35)).0 == 1.0);
        assert!(glows[0] < glows[1] && glows[1] > glows[2] && glows[2] > glows[3], "{glows:?}");
        assert!(glows.iter().all(|glow| *glow <= 0.9));
    }

    /// What is chosen is told at a glance from what is under the pointer, in every skin, light and dark: on glass and
    /// Windows 11 its plate is washed in the skin's own mark (glass's blue, as what was copied is marked, Windows 11's
    /// accent), where the plate under the pointer is the sheet's own grey or white, on chart paper it is edged in the
    /// ink, which the plate under the pointer never is. (On light glass a plate of glass's white was drawn, white on
    /// white as the plate under the pointer is: the owner's chosen things looked only pointed at.)
    #[test]
    fn what_is_chosen_is_told_from_what_is_under_the_pointer() {
        use crate::ui::morph::{Op, Recorder};
        let drawn = |paint: &dyn Fn(&dyn Canvas)| -> Vec<Op> {
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            paint(&recorder);
            recorder.parts().into_iter().flat_map(|part| part.ops).collect()
        };
        let room = (0.0, 0.0, 120.0, 60.0);
        for skin in [Skin::Paper, Skin::Glass, Skin::Fluent] {
            for dark in [true, false] {
                let theme = Theme::new(skin, dark);
                let mark = match skin {
                    Skin::Glass => Some(theme.ink("station").trace),
                    Skin::Fluent => Some(super::super::theme::accent(dark)),
                    Skin::Paper => None,
                };
                let hovered = drawn(&|frame| tile_plate(frame, &theme, room, 8.0, true, false));
                for lit in [false, true] {
                    let chosen = drawn(&|frame| tile_plate(frame, &theme, room, 8.0, lit, true));
                    assert!(chosen.iter().all(|op| !hovered.contains(op)), "{skin:?} {dark} {lit}: drawn as under the pointer");
                    match mark {
                        Some(mark) => {
                            let hue = |color: &Color| (color.r, color.g, color.b) == (mark.r, mark.g, mark.b);
                            assert!(chosen.iter().any(|op| matches!(op, Op::Rounded { color, .. } if hue(color))), "{skin:?} {dark} {lit}: not washed in its mark");
                        }
                        None => assert!(chosen.iter().any(|op| matches!(op, Op::Outline { .. })) && !hovered.iter().any(|op| matches!(op, Op::Outline { .. })), "{skin:?} {dark} {lit}: not edged"),
                    }
                }
            }
        }
    }

    /// What a row copied lately draws is named after it, as what is drawn of the others on the lane is (see
    /// `render::record_tile`): dragged off, it is lifted off its row as it was drawn there, and carried off, its room
    /// is left outlined, nothing of it written.
    #[test]
    fn a_row_copied_lately_is_lifted_off_as_it_was_drawn() {
        use crate::ui::morph::Recorder;
        let _holding = HOLDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let theme = Theme::new(Skin::Paper, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let id = 0x5EED_0031;
        let rows = [Tile { id, label: "Copied".into(), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone }];
        let drawn = || {
            let recorder = Recorder::new(&Nothing, 1.0, (0.0, 0.0));
            paint_copies(&recorder, &scene, theme.ink("station"), (0.0, 0.0, 324.0), &rows, &copies_page(ShelfView::List), STATION_TALL, &mut Vec::new());
            recorder.parts().into_iter().find(|part| part.key.as_deref() == Some(format!("tile.{:?}", Hit::Copied(id)).as_str()))
        };
        let said = |part: &crate::ui::morph::Part| part.ops.iter().any(|op| matches!(op, crate::ui::morph::Op::Text { text, .. } if text == "Copied"));
        assert!(drawn().is_some_and(|part| said(&part)));
        carry_tiles(vec![Hit::Copied(id)]);
        let away = drawn();
        carry_tiles(Vec::new());
        assert!(away.is_some_and(|part| !said(&part)));
    }

    /// Things carried off together are put back each as it comes: one put back, its room is drawn full again and
    /// springs back to its size, the others' outlined still, then the rest, and none is carried.
    #[test]
    fn things_carried_together_are_put_back_one_by_one() {
        let _holding = HOLDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (one, two, three) = (Hit::Shelf(0x5EED_0041), Hit::Shelf(0x5EED_0042), Hit::Copied(0x5EED_0043));
        carry_tiles(vec![one, two, three]);
        land_tiles(vec![two], std::time::Instant::now());
        assert!(matches!(tile_held(two), Held::Not) && tile_landed(two).is_some());
        assert!(matches!(tile_held(one), Held::Away) && matches!(tile_held(three), Held::Away) && tile_landed(one).is_none());
        assert_eq!(away_tiles(), [one, three]);
        land_tiles(vec![one, three], std::time::Instant::now());
        assert!(away_tiles().is_empty());
        assert!([one, two, three].iter().all(|hit| matches!(tile_held(*hit), Held::Not) && tile_landed(*hit).is_some()));
        // (Sprung back by now: none is put back any more.)
        land_tiles(vec![one, two, three], std::time::Instant::now() - LANDED_FOR);
        assert!([one, two, three].iter().all(|hit| tile_landed(*hit).is_none()));
    }

    /// A thing flown back into its room as its room draws it is put back as it came: drawn full at once, not
    /// springing back from smaller as one put back otherwise does, the others carried still outlined.
    #[test]
    fn a_thing_flown_back_is_put_back_as_it_came() {
        let _holding = HOLDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (one, two) = (Hit::Shelf(0x5EED_0051), Hit::Copied(0x5EED_0052));
        let face = (10.0, 20.0, 80.0, 60.0);
        carry_tiles(vec![one, two]);
        settle_tiles(&[one]);
        assert!(matches!(tile_held(one), Held::Not) && tile_landed(one).is_none());
        assert_eq!(tile_face(one, face), face);
        assert!(matches!(tile_held(two), Held::Away));
        // (Put back otherwise, it springs back from smaller.)
        land_tiles(vec![two], std::time::Instant::now());
        assert_ne!(tile_face(two, face), face);
        settle_tiles(&[two]);
        assert_eq!(tile_face(two, face), face);
    }

    /// A slider's knob, its filling all the way and the pointer on it, reaches past its track's end no further than
    /// `knob_reach` says, in each skin; and the volume's and what plays's tracks end that far and a meter's gap again
    /// before the figure beside them. (The frosted glass's knob, 24 wide, touched "100%" beside it.)
    #[test]
    fn a_sliders_knob_stands_off_the_figure_beside_it() {
        for skin in [Skin::Paper, Skin::Fluent, Skin::Glass] {
            let theme = Theme::new(skin, true);
            let reach = Reach { shadows_left_out: true, ..Default::default() };
            slider(&reach, &theme, theme.text, 100.0, 50.0, 120.0, 1.0, Some(1.4));
            let right = reach.reach.get().unwrap().2;
            assert!(right <= 220.0 + knob_reach(&theme) + 0.01 && right > 220.0 + knob_reach(&theme) - 1.0, "{skin:?}: the knob reaches {right}, said {}", knob_reach(&theme));
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["time".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let lane = Lane { id: "time".into(), blocks: vec![Block::Sound { level: 100, muted: false, output: None, open: false }, Block::Progress { at: 3725, length: 3725, seekable: true }], ink: theme.ink("time") };
            let (reach, mut hits) = (Reach::default(), Vec::new());
            paint_lane(&reach, &scene, &lane, Rect { x: 0.0, y: 0.0, w: COLUMN_WIDTH, h: 200.0 }, (0.0, 0.0), Pass::Content, &mut hits);
            let said_at = reach.said_at.take();
            let written = |text: &str| said_at.iter().filter(|(said, _)| said == text).map(|(_, at)| *at).fold(f32::MIN, f32::max);
            for (hit, figure) in [(Hit::Volume, "100%"), (Hit::Seek(crate::playing::Follow::Any), "1:02:05")] {
                let track = hits.iter().find(|one| one.4 == hit).unwrap();
                let gap = written(figure) - (track.0 + track.2 + knob_reach(&theme));
                assert!(gap >= LABEL_GAP - 0.01, "{skin:?}: {figure} {gap} past the knob");
            }
        }
    }

    /// A lane given more room than its blocks take (its column taller): the notes' list at its foot goes down to the
    /// lane's foot, not stopping part way.
    #[test]
    fn a_list_at_a_lanes_foot_fills_it() {
        let theme = Theme::new(Skin::Paper, false);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["notes".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let notes: Vec<NoteCard> = (0..30).map(|at| NoteCard { number: at, title: format!("{at}"), lines: vec!["a".into()], when: String::new(), colour: Default::default(), held: super::Held::Not }).collect();
        let lane = Lane { id: "notes".into(), blocks: vec![head("Notes", String::from("15"), "", false), Block::Notes { notes, view: crate::settings::NotesView::List, tall: NOTES_TALL }], ink: theme.ink("notes") };
        let area = Rect { x: 0.0, y: 0.0, w: COLUMN_WIDTH, h: 700.0 };
        let mut hits = Vec::new();
        paint_lane(&Nothing, &scene, &lane, area, (0.0, 0.0), Pass::Content, &mut hits);
        let lowest = hits.iter().filter(|hit| matches!(hit.4, Hit::Note(_))).map(|hit| hit.1 + hit.3).fold(0.0, f32::max);
        assert!(lowest > area.h - theme.pad_bottom - NOTE_ROW, "the notes end at {lowest} in a lane {} tall", area.h);
    }

    /// A list shown another way, or under another filter, starts at its top; shown as before, it stays where it was.
    #[test]
    fn a_list_shown_another_way_starts_at_its_top() {
        let notes = |shown: u32| {
            let mut shows = [0; LISTS];
            shows[List::Notes as usize] = shown;
            shows
        };
        let mut scrolls = Scrolls::default();
        scrolls.follow(notes(1));
        scrolls.turn(List::Notes, 80.0, 500.0);
        scrolls.turn(List::Recent, 40.0, 500.0);
        for _ in 0..200 {
            scrolls.ease(1.0, 0.1);
        }
        scrolls.follow(notes(1));
        assert!(scrolls.at(List::Notes) > 79.0 && scrolls.at(List::Recent) > 39.0);
        scrolls.follow(notes(2));
        assert_eq!(scrolls.at(List::Notes), 0.0);
        assert!(scrolls.at(List::Recent) > 39.0);
        scrolls.ease(1.0, 0.1);
        assert_eq!(scrolls.at(List::Notes), 0.0);
    }

    /// All an AI card shows is on its sheet, in every skin: what is written begins where the sheet has it begin, and
    /// nothing is drawn beyond the sheet (chart paper's card had the panel's bar under it, how long the PC has been up,
    /// and its rule out past its sides).
    #[test]
    fn all_an_ai_card_shows_is_on_its_sheet() {
        use super::super::{gfx, hover_card, menu};
        let _device = gfx::held().unwrap();
        let gfx = gfx::Gfx::new().expect("graphics");
        for skin in [Skin::Fluent, Skin::Glass, Skin::Paper] {
            for sized in [false, true] {
                let _sizing = gfx::sizing(sized);
                let theme = Theme::new(skin, false);
                let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
                let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
                let seen = Seen::of(history);
                let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: false, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
                let lane = Lane { id: "ai:today".into(), blocks: ai::today_card(Lang::Zh, None), ink: theme.ink("ai:today") };
                let layout = Layout::with_columns(vec![lane.height(&theme)], 1, &theme);
                let area = layout.lanes()[0];
                let (plate, shift) = hover_card::sheet_of(&theme, area);
                let look = menu::Look::of(skin, false);
                let room = 30.0;
                let size = ((plate.0 + 2.0 * room).ceil() as u32, (plate.1 + 2.0 * room).ceil() as u32);
                // (Written on it: straight, as chart paper's is, or kept in a layer, as the others' are.)
                let drawn = |written: bool| {
                    let mut layer = gfx::Layer::default();
                    gfx.draw_offscreen(size, 1.0, |frame| {
                        menu::plain(frame, look, room, plate, hover_card::round(&theme, plate), |frame| {
                            if !written {
                                return;
                            }
                            if skin == Skin::Paper {
                                return hover_card::write(frame, &scene, &lane, area, shift);
                            }
                            let halo = (skin == Skin::Glass).then_some(theme.legibility);
                            let laid = layer.draw(frame, 1, windows_numerics::Matrix3x2::identity(), (0.0, 0.0, plate.0, plate.1), 1.0, halo, |frame| {
                                hover_card::write(frame, &scene, &lane, area, shift);
                                Ok(())
                            });
                            laid.expect("written");
                        });
                    })
                    .expect("drawn")
                };
                let (bare, written) = (drawn(false), drawn(true));
                let across = size.0 as usize;
                let lit: Vec<(usize, usize)> = (0..bare.len() / 4).filter(|at| bare[at * 4..at * 4 + 4] != written[at * 4..at * 4 + 4]).map(|at| (at % across, at / across)).collect();
                // As far in from the sheet's left and top as its corners are round (a letter's own side let be).
                let inset = hover_card::round(&theme, plate).max(super::super::look::INSET_LEAST) + room;
                let (left, top) = (lit.iter().map(|at| at.0).min().unwrap() as f32, lit.iter().map(|at| at.1).min().unwrap() as f32);
                let (right, bottom) = (lit.iter().map(|at| at.0).max().unwrap() as f32, lit.iter().map(|at| at.1).max().unwrap() as f32);
                assert!((left - inset).abs() < 3.0 && top >= inset - 3.0, "{skin:?} sized {sized}: begins at {left}, {top}, inset {inset}");
                assert!(right <= room + plate.0 && bottom <= room + plate.1 - 1.0, "{skin:?} sized {sized}: ends at {right}, {bottom} of {plate:?}");
            }
        }
    }

    /// The station's tabs, in English with counts, all three: none reaches its buttons (the view's, the menu's), in
    /// each skin; and each of Recent files' five choices is there to press.
    #[test]
    fn the_station_head_leaves_its_buttons_their_room() {
        for skin in [Skin::Fluent, Skin::Glass, Skin::Paper] {
            let theme = Theme::new(skin, false);
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["station".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let width = COLUMN_WIDTH - 2.0 * theme.pad_x;
            let mut hits = Vec::new();
            paint_tabs(&Nothing, &scene, (0.0, 0.0, width), Tab::default(), 128, true, true, ShelfView::Cards, &mut hits);
            let buttons: Vec<HitBox> = hits.iter().filter(|hit| matches!(hit.4, Hit::StationView)).copied().collect();
            assert_eq!(buttons.len(), 1, "{skin:?}");
            for tab in hits.iter().filter(|hit| matches!(hit.4, Hit::Tab(_))) {
                for button in &buttons {
                    assert!(tab.0 + tab.2 <= button.0, "{skin:?}: {tab:?} over {button:?}");
                }
            }
            let mut hits = Vec::new();
            paint_recent(&Nothing, &scene, theme.ink("station"), (0.0, 0.0, width), &[], &recent_page(ShelfView::List), STATION_TALL, false, &mut hits);
            let chips: Vec<HitBox> = hits.iter().filter(|hit| matches!(hit.4, Hit::Tab(Tab::Recent(_)))).copied().collect();
            assert_eq!(chips.len(), 5, "{skin:?}");
            assert!(chips.iter().all(|chip| chip.0 + chip.2 <= width + 0.01), "{skin:?}: {chips:?}");
            // And Recently copied's five, in Chinese too, in a lane as narrow as a workbench's gets.
            for (lang, wide) in [(Lang::En, width), (Lang::Zh, width), (Lang::Zh, LANE_LEAST)] {
                let scene = Scene { lang, ..scene };
                let mut hits = Vec::new();
                paint_copies(&Nothing, &scene, theme.ink("station"), (0.0, 0.0, wide), &[], &copies_page(ShelfView::List), STATION_TALL, &mut hits);
                let chips: Vec<Tab> = hits.iter().filter_map(|hit| if let Hit::Tab(tab) = hit.4 { Some(tab) } else { None }).collect();
                assert_eq!(chips, { use crate::station::shelf::Filter; [Filter::All, Filter::Pinned].into_iter().chain(Filter::KINDS).map(Tab::Copies).collect::<Vec<_>>() }, "{skin:?} {}", lang.pick("zh", "en"));
                assert!(hits.iter().all(|chip| chip.0 + chip.2 <= wide + 0.01), "{skin:?} {}: {hits:?}", lang.pick("zh", "en"));
            }
        }
    }

    /// Files copied that are gone from where they were, with no copy of them kept, are said to be gone; one still
    /// there, or one whose copy is kept, is a file as before.
    #[test]
    fn a_file_copied_and_gone_is_said_to_be() {
        use crate::station::shelf::{Item, What};
        crate::station::thumbs::start(|| {});
        let here = std::env::current_exe().unwrap();
        let gone = std::env::temp_dir().join("glance-no-such-file.png");
        let item = |paths: Vec<std::path::PathBuf>, kept: Vec<String>| Item { id: 1, what: What::Files { paths, kept }, added_ms: 0, pinned: false, copied: true, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let folder = crate::station::folder::Folder::own();
        let about = |item: &Item| {
            // (Looked at on a thread of its own: asked till it answers.)
            for _ in 0..200 {
                let both = [&here, &gone].iter().all(|path| crate::station::thumbs::looked(path).is_some());
                if both {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Tile::of(item, &[], &folder, Lang::Zh, 0).about
        };
        assert!(about(&item(vec![gone.clone()], Vec::new())).starts_with("文件已不存在 · "));
        assert!(about(&item(vec![gone.clone(), gone.clone()], Vec::new())).starts_with("2 个文件已不存在 · "));
        assert!(about(&item(vec![gone.clone(), here.clone()], Vec::new())).starts_with("2 个文件 · "));
        assert!(about(&item(vec![here.clone()], Vec::new())).starts_with("文件 · "));
        assert!(about(&item(vec![gone.clone()], vec!["kept.png".into()])).starts_with("文件 · "));
    }

    /// Recently copied with a filter chosen shows only what it takes, the newest first, and its page is chosen again
    /// with it (a tab or the pages' menu), while another page shown chooses it from the start.
    #[test]
    fn recently_copied_shows_what_its_filter_takes() {
        use crate::station::shelf::{Filter, Item, What};
        let item = |id: u64, what: What, copied: bool| Item { id, what, added_ms: id, pinned: false, copied, stays_here: false, own_bytes: 0, from: None, used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let items = vec![
            item(1, What::Text { text: "a".into() }, true),
            item(2, What::Picture { file: "2.png".into(), name: String::new() }, true),
            item(3, What::Link { url: "https://glancepc.com".into() }, true),
            item(4, What::Text { text: "put by hand".into() }, false),
            item(5, What::Files { paths: vec![std::path::PathBuf::from(r"C:\a.txt")], kept: Vec::new() }, true),
        ];
        let held = crate::station::run::Shown { items: items.clone(), ..Default::default() };
        crate::station::run::pretend(items, ShelfView::List);
        let ids = |filter: Filter| crate::station::shelf::listed(&held.items, true, filter, false).rest.into_iter().map(|item| item.id).collect::<Vec<_>>();
        assert_eq!(ids(Filter::All), [5, 3, 2, 1]);
        assert_eq!(ids(Filter::Words), [3, 1]);
        assert_eq!(ids(Filter::Pictures), [2]);
        assert_eq!(ids(Filter::Files), [5]);
        let words = Tab::Copies(Filter::Words);
        assert_eq!(Tab::Copies(Filter::All).again(words), words);
        assert_eq!(Tab::Copies(Filter::All).again(Tab::Recent(Default::default())), Tab::Copies(Filter::All));
        assert_eq!(Tab::Recent(Default::default()).again(words), Tab::Recent(Default::default()));
        assert_eq!(words.page(), Tab::Copies(Filter::All));
        // (A filter chosen starts its list from the top: it scrolls for each alone.)
        assert_ne!(lists_show(words)[List::Copies as usize], lists_show(Tab::Copies(Filter::All))[List::Copies as usize]);
    }

    /// Quick launch whole in a column: its rows as many as its things take across the room its skin leaves (the place
    /// to add more within them, never under them).
    #[test]
    fn quick_launch_takes_the_rows_it_is_laid_out_in() {
        for skin in [Skin::Fluent, Skin::Glass, Skin::Paper] {
            let theme = Theme::new(skin, false);
            let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["apps".to_string()]));
            let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
            let seen = Seen::of(history);
            let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
            let width = COLUMN_WIDTH - 2.0 * theme.pad_x;
            let across = ((width / APP_CELL_W) as usize).max(1);
            // As many as fill the first row but the place to add more: it on the same row; one more: on a second.
            for count in [across - 1, across] {
                let apps: Vec<(String, String)> = (0..count).map(|at| (format!("{at}"), format!("C:/{at}.exe"))).collect();
                let rows = apps_rows(count, &theme);
                let block = Block::Apps { apps: apps.clone(), rows, named: true, over: false };
                let mut hits = Vec::new();
                paint_apps(&Nothing, &scene, (0.0, 0.0, width), &apps, apps_tall(rows, true), true, false, &mut hits);
                let adder = hits.iter().find(|hit| hit.4 == Hit::AddApp).copied().expect("the place to add more");
                assert!(adder.1 + adder.3 <= block.height() - SHELF_GAP + 0.01, "{skin:?} {count}: {adder:?}");
            }
        }
    }

    /// Quick launch whole, given more room than it is laid out in (a column longer beside it, a widget made taller), shows
    /// more of its things in it, row under row to the lane's foot; given less, it shows a couple of rows and scrolls.
    /// (It showed three rows at most, the rest of the room left empty under them.)
    #[test]
    fn quick_launch_shows_more_of_its_things_given_more_room() {
        let theme = Theme::new(Skin::Glass, true);
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["apps".to_string()]));
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let apps: Vec<(String, String)> = (0..40).map(|at| (format!("{at}"), format!("C:/{at}.exe"))).collect();
        let lane = Lane { id: "apps".into(), blocks: vec![head("Quick launch", "", "", false), Block::Apps { apps: apps.clone(), rows: apps_rows(apps.len(), &theme), named: true, over: false }], ink: theme.ink("apps") };
        let natural = theme.pad_top + theme.pad_bottom + lane.blocks.iter().map(Block::height).sum::<f32>();
        let shown = |tall: f32| {
            let mut hits = Vec::new();
            paint_lane(&Nothing, &scene, &lane, Rect { x: 0.0, y: 0.0, w: COLUMN_WIDTH, h: tall }, (0.0, 0.0), Pass::Content, &mut hits);
            hits.iter().filter(|hit| matches!(hit.4, Hit::App(_))).count()
        };
        let across = (((COLUMN_WIDTH - 2.0 * theme.pad_x) / APP_CELL_W) as usize).max(1);
        assert_eq!(shown(natural), APP_ROWS * across);
        assert_eq!(shown(natural + 2.0 * (APP_CELL_H + APP_GAP)), (APP_ROWS + 2) * across);
        assert!(shown(natural - APP_CELL_H - APP_GAP) < APP_ROWS * across);
    }

    /// The station's places as each view lays them out: cards three across a column, filling it, each a plate as wide
    /// and its words under it; a list a row each; large cards two across; a small lane's one row, as many as fit.
    #[test]
    fn lays_the_station_out_as_its_view_says() {
        let width = COLUMN_WIDTH - 32.0;
        let (cards, tall) = shelf_places(Shows::View(ShelfView::Cards), 9, width, STATION_TALL);
        let across = cards_across(width);
        assert_eq!(across, 3);
        let card = cards[0];
        // Their boxes from CARD_REACH before the room to as far past it, CARD_APART apart, the first's at its top.
        let boxed = |card: Rect| (card.x - CARD_PAD, card.y - CARD_PAD, card.x + card.w + CARD_PAD, card.y + card.h + CARD_PAD);
        assert!((boxed(card).0 + CARD_REACH).abs() < 0.01 && boxed(card).1.abs() < 0.01, "{card:?}");
        assert!((boxed(cards[across - 1]).2 - width - CARD_REACH).abs() < 0.01);
        assert!((boxed(cards[1]).0 - boxed(card).2 - CARD_APART).abs() < 0.01);
        assert!((boxed(cards[across]).1 - boxed(card).3 - CARD_APART).abs() < 0.01 && cards[across].x == card.x);
        assert!((card.h - (card.w * PLATE + CARD_WORDS)).abs() < 0.01);
        assert!((tall - boxed(cards[8]).3).abs() < 0.01);
        let (list, tall) = shelf_places(Shows::View(ShelfView::List), 3, width, STATION_TALL);
        assert_eq!((list[2].y, list[2].w, tall), (2.0 * LIST_ROW, width, 3.0 * LIST_ROW));
        // Large cards: two across, filling it, each a plate and its words under it, two rows of them whole in the room,
        // on the station's page and on Recent files' (under its filters).
        for room in [STATION_TALL, STATION_TALL - CHIP_H - 6.0] {
            let (large, _) = shelf_places(Shows::View(ShelfView::Large), 4, width, room);
            assert!((large[1].x + large[1].w + CARD_PAD - width - CARD_REACH).abs() < 0.01);
            assert_eq!((large[2].x, large[3].x), (large[0].x, large[1].x));
            assert!(large[3].y + large[3].h + CARD_PAD <= room + 0.01, "{room}: {:?}", large[3]);
        }
        let (row, tall) = shelf_places(Shows::Row, 9, width, STATION_TALL);
        assert_eq!((row.len(), tall), (tiles_across(width), TILE_H));
    }

    #[test]
    fn keeps_the_order_of_what_it_has_seen() {
        let fans = |names: &[&str]| {
            let mut s = sample(None, None, None);
            s.board = Some(crate::reading::BoardSensors { temps: Vec::new(), fans: names.iter().map(|n| (n.to_string(), 900.0)).collect() });
            s
        };
        let order = |history: Vec<Sample>| Seen::of(&history.into_iter().map(Arc::new).collect::<Vec<_>>()).board.unwrap().fans;
        // Fan 2 alone at first, then both: 1 goes before 2, as read.
        assert_eq!(order(vec![fans(&["2"]), fans(&["1", "2"])]), ["1", "2"]);
        // One missing later keeps its place, beside what came before it.
        assert_eq!(order(vec![fans(&["1", "2", "3"]), fans(&["1", "3"])]), ["1", "2", "3"]);
        assert_eq!(order(vec![fans(&["1", "2", "3"]), fans(&["2", "3"])]), ["1", "2", "3"]);
    }

    /// Every list with a bar beside it (the processes', the station's three pages in each of their views, quick
    /// launch's), each scrolled `scroll` down (DIPs, as far as it goes), as it is drawn: what it is, and where a press
    /// finds what (the panel's and a widget's alike: they find it in what was drawn, see `under`).
    pub(crate) fn lists_with_bars(scroll: f32) -> Vec<(String, List, Vec<HitBox>)> {
        let theme = Theme::new(Skin::Fluent, false);
        let mut busy = sample(None, None, None);
        busy.processes = (0..40).map(|at| ProcessSample { name: format!("p{at}"), cpu: at as f32, mem: 1 << 20, io: 0.0, gpu: None }).collect();
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(busy)]));
        let (info, prefs) = (info(), Prefs::resolve(&serde_json::Value::Null, &["processes".to_string(), "station".to_string()]));
        let seen = Seen::of(history);
        let mut scrolls = Scrolls::default();
        for list in [List::Processes, List::Shelf, List::Copies, List::Recent, List::Apps, List::Events] {
            scrolls.set(list, scroll);
        }
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::En, history, seen: &seen, pen_ms: 0.0, scrolls, tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        let mut lists = Vec::new();
        let processes = vec![Lane { id: "processes".into(), blocks: lane(&scene, "processes", Detail::Full).unwrap(), ink: theme.ink("processes") }];
        let layout = Layout::with_columns(vec![processes[0].height(&theme)], 1, &theme);
        lists.push(("processes".to_string(), List::Processes, paint(&Nothing, &scene, &processes, &layout, Pass::Content)));
        let ink = theme.ink("station");
        let tiles: Vec<Tile> = (1..=40).map(|id| Tile { id, label: format!("{id}"), about: String::new(), face: Face::Link, pinned: false, when: None, tags: Vec::new(), badge: None, part: None, group: Grouped::Alone }).collect();
        let rows: Vec<Lately> = (1..=40).map(|file| Lately { entry: crate::station::recent::Entry::File(crate::station::recent::Key { drive: 'C', file }), day: "Today", label: String::new(), about: String::new(), when: String::new(), path: std::path::PathBuf::new(), more: 0, dated: String::new(), pinned: false, tags: Vec::new(), group: Grouped::Alone }).collect();
        let room = (0.0, 100.0, 320.0);
        for view in [ShelfView::List, ShelfView::Cards, ShelfView::Large] {
            let mut hits = Vec::new();
            paint_shelf(&Nothing, &scene, ink, room, &tiles, &LanePage::default(), Shows::View(view), STATION_TALL, None, false, &mut hits);
            lists.push((format!("station {view:?}"), List::Shelf, hits));
            let mut hits = Vec::new();
            paint_copies(&Nothing, &scene, ink, room, &tiles, &copies_page(view), STATION_TALL, &mut hits);
            lists.push((format!("copied {view:?}"), List::Copies, hits));
            let mut hits = Vec::new();
            paint_recent(&Nothing, &scene, ink, room, &rows, &recent_page(view), STATION_TALL, false, &mut hits);
            lists.push((format!("recent {view:?}"), List::Recent, hits));
        }
        let apps: Vec<(String, String)> = (0..40).map(|at| (format!("{at}"), format!("C:/{at}.exe"))).collect();
        let mut hits = Vec::new();
        paint_apps(&Nothing, &scene, room, &apps, apps_tall(APP_ROWS, true), true, false, &mut hits);
        lists.push(("quick launch".to_string(), List::Apps, hits));
        // The calendar's day chosen, with more events than its list has room for.
        let lane = calendar::lane_of_rows(12);
        let mut hits = Vec::new();
        calendar::paint(&Nothing, &scene, room, &lane, calendar::height(&lane), &mut hits);
        lists.push(("the calendar's day".to_string(), List::Events, hits));
        lists
    }

    /// A list's room (where the wheel scrolls it) as it is drawn, and how far it scrolls.
    fn room_of(hits: &[HitBox], list: List) -> ((f32, f32, f32, f32), f32) {
        let (x, y, w, h, hit) = *hits.iter().find(|hit| matches!(hit.4, Hit::List(of, _) if of == list)).expect("a list scrolled");
        ((x, y, w, h), hit.list().unwrap().1)
    }

    /// The wheel turned over a long list scrolls it, over its things, over the room between them and over its bar
    /// beside it, each list with a bar in each of its views (the bar was drawn past the room the wheel turned it in: a
    /// wheel turned over the bar did nothing). Turned up at its top, it stays.
    /// The wheel over the sound's slider or its key turns the sound, wherever they are drawn (the time and media lane
    /// of a panel or a widget, as what plays' own): a part of a notch kept toward the next, nothing scrolled. (Turned a
    /// quarter of a notch at a time here: the sound itself not set by a test.)
    #[test]
    fn the_wheel_over_the_sound_turns_it_wherever_it_is() {
        for hit in [Hit::Volume, Hit::VolumeUp, Hit::Media(crate::playing::Key::Mute, crate::playing::Follow::Any)] {
            let mut scrolls = Scrolls::default();
            assert!(wheel(&mut scrolls, &[hit], 30, false), "{hit:?}");
            assert_eq!(scrolls.sound_wheeled, 60);
            assert_eq!(scrolls, Scrolls { sound_wheeled: 60, ..Scrolls::default() });
            // Turned across, not.
            assert!(!wheel(&mut Scrolls::default(), &[hit], 30, true));
        }
    }

    #[test]
    fn the_wheel_scrolls_a_list_over_it_and_over_its_bar() {
        for (what, list, hits) in lists_with_bars(0.0) {
            let ((x, y, w, h), _) = room_of(&hits, list);
            let thing = hits.iter().find(|hit| matches!(hit.4, Hit::Shelf(_) | Hit::Copied(_) | Hit::Recent(_) | Hit::App(_) | Hit::Calendar(calendar::CalendarHit::Todo(..)))).map(|hit| (hit.0 + 2.0, hit.1 + 2.0));
            for (at, point) in [("its room", Some((x + w / 2.0, y + h / 2.0))), ("a thing on it", thing), ("its bar", Some((x + w + 7.0, y + h / 2.0))), ("its bar's edge", Some((x + w + 1.0, y + 1.0)))] {
                let Some(point) = point else { continue };
                let under: Vec<Hit> = under(&hits, point).map(|hit| hit.4).collect();
                let mut scrolls = Scrolls::default();
                wheel(&mut scrolls, &under, 120, false);
                assert_eq!(scrolls.to(list), 0.0, "{what}, up over {at}");
                assert!(wheel(&mut scrolls, &under, -120, false), "{what}: the wheel over {at} found no list ({under:?})");
                assert_eq!(scrolls.to(list), crate::panel::WHEEL_ROWS * TABLE_ROW, "{what}, over {at}");
            }
        }
    }

    /// A long list's bar is dragged by its thumb, each list with a bar in each of its views, found first where it is
    /// pressed (as the panel and a widget find it): held where it is pressed on it, nothing moves. As far down the bar
    /// as the hand takes it, as far down the list. Past either end, the list's end. Pressed on the bar above or below
    /// it, it is held by its middle, there at once. (The bar was only drawn: a press there moved what it was on.)
    #[test]
    fn a_list_s_bar_is_dragged_by_its_thumb() {
        for (what, list, hits) in lists_with_bars(0.0) {
            let ((x, y, w, h), most) = room_of(&hits, list);
            let at_rest = Scrolls::default();
            let press = |py: f32| under(&hits, (x + w + 7.0, py)).next().and_then(|bar| Thumb::pressed(*bar, py, &at_rest));
            let (_, long) = thumb_on(h, 0.0, most);
            let on_thumb = y + long / 2.0;
            let Some(thumb) = press(on_thumb) else { panic!("{what}: no bar found where its thumb is drawn") };
            assert_eq!(thumb.list(), list, "{what}");
            assert_eq!(thumb.scroll_at(on_thumb), 0.0, "{what}: held where pressed");
            assert!((thumb.scroll_at(on_thumb + (h - long) / 2.0) - most / 2.0).abs() < 0.01, "{what}: half way down");
            assert!((thumb.scroll_at(on_thumb + h - long) - most).abs() < 0.01, "{what}: at the foot");
            assert_eq!((thumb.scroll_at(on_thumb + 5.0 * h), thumb.scroll_at(on_thumb - 5.0 * h)), (most, 0.0), "{what}: past its ends");
            // Pressed on the bar under it: its middle where the bar was pressed, at once.
            let below = y + h * 0.75;
            let thumb = press(below).unwrap();
            let (down, long) = thumb_on(h, thumb.scroll_at(below), most);
            assert!((y + down + long / 2.0 - below).abs() < 0.01, "{what}: its thumb's middle at {} for {below}", y + down + long / 2.0);
        }
        // Drawn smaller than laid out (readings merged with what plays, at their zoom): pressed where it is drawn.
        let (_, list, hits) = lists_with_bars(0.0).remove(0);
        let (x, y, w, h, hit) = *hits.iter().find(|hit| matches!(hit.4, Hit::Bar(..))).unwrap();
        let shown = (x * 0.5, y * 0.5, w * 0.5, h * 0.5, hit);
        let thumb = Thumb::pressed(shown, shown.1 + 1.0, &Scrolls::default()).unwrap();
        assert_eq!((thumb.list(), thumb.scroll_at(shown.1 + shown.3 + 1.0)), (list, hit.list().unwrap().1));
        assert!(Thumb::pressed((x, y, w, h, Hit::List(list, 0)), y, &Scrolls::default()).is_none());
    }

    #[test]
    fn rounds_rates_up_to_a_clean_scale() {
        assert_eq!(round_up_rate(1500.0 * 1024.0), 2.0 * 1024.0 * 1024.0);
        assert_eq!(round_up_rate(30.0 * 1024.0), 50.0 * 1024.0);
        assert_eq!(round_up_rate(10.0 * 1024.0), 10.0 * 1024.0);
    }

    /// The calendar alone in a widget is laid out as the most of it fits, never less as it is made larger, and shows no
    /// fewer of its rows made larger, but where the month comes in, over its days or beside them (its grid then takes
    /// the room of the rows it shows fewer of, as mockup v7 has it). What comes next on its
    /// strip is the first of the days listed from today.
    #[test]
    fn the_calendar_alone_shows_more_the_larger_it_is() {
        let _pretending = crate::pretending();
        let theme = Theme::new(Skin::Glass, false);
        let (info, prefs) = (info(), Prefs::default());
        let history: &'static [Arc<Sample>] = Box::leak(Box::new([Arc::new(sample(None, None, None))]));
        let seen = Seen::of(history);
        let scene = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: Lang::Zh, history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: None, thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // Two events a day from tomorrow on for a fortnight, and one of a whole day.
        let today = crate::todo::Day::today();
        let date = |n: i64| {
            let day = today.plus(n);
            format!("{:04}{:02}{:02}", day.year, day.month, day.day)
        };
        let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n");
        for n in 1..15 {
            for (hour, title) in [(9, "早会"), (15, "评审")] {
                text += &format!("BEGIN:VEVENT\r\nUID:{n}-{hour}\r\nSUMMARY:{title}\r\nDTSTART:{}T{hour:02}0000\r\nDTEND:{}T{:02}0000\r\nEND:VEVENT\r\n", date(n), date(n), hour + 1);
            }
        }
        text += &format!("BEGIN:VEVENT\r\nUID:trip\r\nSUMMARY:出差\r\nDTSTART;VALUE=DATE:{}\r\nDTEND;VALUE=DATE:{}\r\nEND:VEVENT\r\n", date(3), date(4));
        text += "END:VCALENDAR\r\n";
        let component = crate::calendar::ics::read(text.as_bytes()).unwrap().remove(0);
        crate::calendar::store::pretend(vec![crate::calendar::store::Calendar::of("local", "本机日历", 0x4ea1ff, crate::calendar::store::Kind::Local, true, &component, crate::calendar::store::State::Ready)]);
        calendar::choose(today);
        let shaped = calendar::shaped(&prefs, Lang::Zh);
        let shows = |w: f32, h: f32| {
            let mut hits = Vec::new();
            calendar::paint_shaped(&Nothing, &scene, (0.0, 0.0, w, h), &shaped, &mut hits);
            let rows: Vec<Hit> = hits.iter().map(|hit| hit.4).filter(|hit| matches!(hit, Hit::Calendar(calendar::CalendarHit::Event(_) | calendar::CalendarHit::Todo(..)))).collect();
            (calendar::look_at(w, h, &shaped), rows)
        };
        let sizes = |from: f32, to: f32, step: f32| (0..).map(move |n| from + n as f32 * step).take_while(move |at| *at <= to);
        for w in sizes(120.0, 900.0, 20.0) {
            for h in sizes(40.0, 760.0, 20.0) {
                let (look, rows) = shows(w, h);
                for (larger, (more, more_rows)) in [((w + 20.0, h), shows(w + 20.0, h)), ((w, h + 20.0), shows(w, h + 20.0))] {
                    assert!(more >= look, "{w} x {h}: {look:?}, {larger:?}: {more:?}");
                    let month_comes = look < calendar::Look::Month && more >= calendar::Look::Month;
                    assert!(month_comes || more_rows.len() >= rows.len(), "{w} x {h}: {look:?} {} rows, {larger:?}: {more:?} {} rows", rows.len(), more_rows.len());
                }
            }
        }
        // (Each layout taken somewhere, its strip's first what the days from today list first.)
        let (strip, first) = shows(400.0, 56.0);
        let (listed, rows) = shows(300.0, 300.0);
        assert_eq!((strip, listed), (calendar::Look::Strip, calendar::Look::Today));
        assert_eq!(first.first(), rows.first());
        assert_eq!(shows(320.0, 600.0).0, calendar::Look::Month);
        assert_eq!(shows(640.0, 420.0).0, calendar::Look::Beside);
        crate::calendar::store::pretend(Vec::new());
    }
}
