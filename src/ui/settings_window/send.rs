//! Nearby sharing's page's sending pane (beside its rows, where the other pages show a preview): what is chosen to
//! send (files and folders from Windows' choosers or dropped there, words written in it, what is on the clipboard),
//! and the devices it can go to (the phones paired first, then the Glance PCs and other LocalSend devices found),
//! each pressed to send all that is chosen to it, and showing how that goes. What is chosen stays after a sending, to
//! go to another device too. See `docs/nearby.md` ("Sending from the PC").
//!
//! While it shows, this PC is found by the devices nearby, receiving or not (see `nearby::want_to_send`): one that
//! sends to it then while it does not receive is turned away.

use super::*;
use crate::ui::canvas::fitted_middle;
use crate::nearby::Sending;
use crate::station::clipboard::Content;
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

/// The most of what is chosen listed by itself (the rest counted under it).
const LISTED: usize = 4;
/// How long a sending over is shown (sent, or not) before its device is shown as it was.
const SHOWN_OVER: Duration = Duration::from_secs(4);
/// How long something said of a press stays (a phone not receiving, nothing on the clipboard).
const SAID_FOR: Duration = Duration::from_secs(5);
/// The most written to send (UTF-16 units).
pub(super) const WORDS_MOST: usize = 100_000;
/// Measures (DIPs): the choosers' tiles, an item chosen, what is said of the items not listed, the box words are
/// written in.
const TILE: f32 = 92.0;
const ITEM: f32 = 44.0;
const MORE: f32 = 40.0;
const WRITER: f32 = 96.0;
/// The words written to send are written in.
const WORDS_FONT: Font = Font::new(Family::Segoe, 13.0, 400.0);
/// The most an address to add is written in (UTF-16 units: an IPv6 address in brackets, with a port).
const ADDRESS_MOST: usize = 64;
/// How long a device's card rings once it is added (or asked for again, listed already), and how long the pointer
/// rests on an icon before what it does is said.
const RING_FOR: Duration = Duration::from_millis(700);
const TIP_AFTER: Duration = Duration::from_millis(500);

/// The box a device's address is written in to add it (see `Named::Address`): the address as last written (shown
/// greyed while it is tried, or while another box is written in), the adding under way, and what was said of the last.
#[derive(Default)]
pub(super) struct Adder {
    written: String,
    job: Option<u64>,
    said: Option<AdderSaid>,
}

/// An adder closed (left, the page turned, the window closed) while it tries an address gives that adding up.
impl Drop for Adder {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            crate::nearby::forget_adding(job);
        }
    }
}

/// What is said of an adding gone wrong, or of a device listed already.
#[derive(Clone, PartialEq, Debug)]
enum AdderSaid {
    NotAnAddress,
    Unreachable(String),
    Itself,
    Listed,
}
/// How often the window looks at what nearby transfer shows while the pane shows or a sending of its goes on (it is
/// drawn again only where that changed).
pub(super) const WATCH_EVERY: Duration = Duration::from_millis(250);

/// What a thing chosen is, as the pane shows it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    File,
    Folder,
    Words,
    Picture,
}

/// A thing chosen to send: what it is, its name as listed, and how large (none yet: a folder being measured).
#[derive(Clone, Debug)]
pub(super) struct Chosen {
    id: u64,
    pub content: Content,
    name: String,
    kind: Kind,
    size: Option<u64>,
}

/// A sending begun from the pane: to which device (its fingerprint), its number, and when it was over (as shown).
struct Job {
    to: String,
    job: u64,
    over_at: Option<Instant>,
}

/// The pane: what is chosen (in order), whether something dragged is over it, the sendings begun from it, what was
/// said of the last press and when, the choosers up (on threads of their own), the folders being measured (their sizes
/// come on `sized`), and where it was last drawn (the window's DIPs).
pub(super) struct Pane {
    pub chosen: Vec<Chosen>,
    pub over: bool,
    jobs: Vec<Job>,
    said: Option<(&'static str, Instant)>,
    pub choosing: Option<std::thread::JoinHandle<Vec<std::path::PathBuf>>>,
    /// The words being written as the pane was left (written on as it is opened again), and what nearby transfer showed
    /// as the pane was last looked at.
    pub draft: String,
    seen: Option<crate::nearby::Shown>,
    next: u64,
    sizes: Sizes,
    pub area: Option<Rect>,
    /// How far the pane's content is scrolled down, and the most it can be (DIPs: as last drawn).
    pub scroll: f32,
    /// How far it is to be scrolled (eased to, as the page's list is).
    pub scroll_to: f32,
    /// What may be pressed in it and where, as last drawn, down from its content's top (scrolled out of view or not):
    /// the keyboard's stops.
    places: Vec<(Target, Rect)>,
    /// The things chosen as they are listed, coming and going (see `motion::Roster`), and each as it was last drawn, by
    /// its number, and the box words were written in, as it closes.
    items: crate::ui::motion::Roster<u64>,
    item_pictures: HashMap<u64, (gfx::Kept, f32)>,
    writer_picture: Option<(gfx::Kept, f32)>,
    pub most: f32,
    /// The box a device's address is written in, while it is open; the device whose card rings (by fingerprint),
    /// and since when (a card added just now opens as it does: see `adding_heard`); and the icon the pointer rests
    /// on, since when.
    pub adder: Option<Adder>,
    ring: Option<(String, Instant)>,
    tip: Option<(Target, Instant)>,
    /// The tip shown, or last shown and going: by what, and its words.
    tip_said: Option<(Rect, &'static str)>,
    /// The box an address is written in as it was last drawn, where, and how tall: shown as it was as it closes.
    adder_picture: Option<(gfx::Kept, f32, f32)>,
    /// The devices listed, as they come and go (see `motion::Roster`), by their fingerprints, each as it was last drawn
    /// and where (shown so as it goes), and whether one was coming or going as they were last drawn.
    pub listed: crate::ui::motion::Roster<String>,
    pictures: HashMap<String, (gfx::Kept, f32)>,
    pub moving: bool,
}

impl Default for Pane {
    fn default() -> Self {
        Pane { chosen: Vec::new(), over: false, jobs: Vec::new(), said: None, choosing: None, draft: String::new(), seen: None, next: 1, sizes: std::sync::mpsc::channel(), area: None, scroll: 0.0, scroll_to: 0.0, places: Vec::new(), items: crate::ui::motion::Roster::new(), item_pictures: HashMap::new(), writer_picture: None, most: 0.0, adder: None, ring: None, tip: None, tip_said: None, adder_picture: None, listed: crate::ui::motion::Roster::new(), pictures: HashMap::new(), moving: false }
    }
}

impl Pane {
    /// What it kept as it was drawn (see `adder_picture`, `pictures`) let go of, with the device it was drawn on.
    /// As if `places` were drawn in it, `tall` and scrolling as far as `most`.
    #[cfg(test)]
    pub fn pretend_places(&mut self, places: Vec<(Target, Rect)>, tall: f32, most: f32) {
        self.places = places;
        self.area = Some(Rect { x: 0.0, y: 0.0, w: 300.0, h: tall });
        self.most = most;
    }

    /// The tip shown no more, at once: another page shown.
    pub fn forget_tip(&mut self) {
        (self.tip, self.tip_said) = (None, None);
    }

    pub fn let_go_of_pictures(&mut self) {
        self.item_pictures.clear();
        self.writer_picture = None;
        self.adder_picture = None;
        self.pictures.clear();
    }
}

/// Where the folders chosen are told measured (a folder's number, how large), and where that is heard.
type Sizes = (std::sync::mpsc::Sender<(u64, u64)>, std::sync::mpsc::Receiver<(u64, u64)>);

/// A device the pane can send to: its fingerprint, what it is called, its icon, what is said of it (whose it is and
/// what, and that it does not answer where it does not), and whether it may be sent to now (see
/// `nearby::Target::reachable`).
pub(super) struct SendDevice {
    fingerprint: String,
    name: String,
    icon: Icon,
    detail: String,
    reachable: bool,
}

/// What dragged into the pane was let go there (see `dragged_in`), till the window takes it.
static DROPPED: std::sync::Mutex<Vec<Content>> = std::sync::Mutex::new(Vec::new());

/// What a window catching drops over the pane of `window` saw (on the station's thread, see `station::catch`): told to
/// the window by message, what was let go kept for it.
pub fn dragged_in(window: HWND, dragged: crate::station::drop::Dragged) {
    use crate::station::drop::Dragged;
    let told = match dragged {
        Dragged::Over(_) => 1,
        Dragged::Gone => 0,
        Dragged::Dropped(given) => {
            DROPPED.lock().unwrap().extend(given);
            2
        }
    };
    let _ = unsafe { PostMessageW(Some(window), SEND_DRAGGED, WPARAM(told), LPARAM(0)) };
}

/// Posted to the settings window as something dragged comes over its sending pane (WPARAM 1), goes (0), or is let go
/// there (2: what it gave kept in `DROPPED`).
pub(super) const SEND_DRAGGED: u32 = WM_APP + 49;
/// Posted to the settings window open, to turn to nearby transfer's page with what was given to send (see
/// `open_to_send`).
pub(super) const TO_SEND_PAGE: u32 = WM_APP + 50;

impl Pane {
    /// `content` chosen, as what it is called `name`, of kind `kind`, `size` large (none: measured on a thread).
    fn add(&mut self, content: Content, name: String, kind: Kind, size: Option<u64>) {
        let id = self.next;
        self.next += 1;
        self.chosen.push(Chosen { id, content, name, kind, size });
    }

    /// The files and folders at `paths` chosen (a folder measured on a thread of its own: it may hold many files).
    pub fn add_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        for path in paths {
            if self.chosen.iter().any(|chosen| chosen.content == Content::Files(vec![path.clone()])) {
                continue;
            }
            let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if meta.is_dir() {
                let (id, sizes, folder) = (self.next, self.sizes.0.clone(), path.clone());
                std::thread::spawn(move || {
                    let _ = sizes.send((id, folder_size(&folder)));
                });
                self.add(Content::Files(vec![path]), name, Kind::Folder, None);
            } else {
                self.add(Content::Files(vec![path]), name, Kind::File, Some(meta.len()));
            }
        }
    }

    /// `given` chosen (dropped on the pane, or read off the clipboard): files and folders each by itself, words, a
    /// picture, a file with no path of its own.
    pub fn add_given(&mut self, given: Vec<Content>, lang: Lang) {
        for content in given {
            match content {
                Content::Files(paths) => self.add_paths(paths),
                Content::Text(words) => self.add_words(words),
                Content::Png(png) => {
                    let size = png.len() as u64;
                    self.add(Content::Png(png), pick(lang, "图片.png", "Picture.png").to_string(), Kind::Picture, Some(size));
                }
                Content::Saved { name, bytes } => {
                    let size = bytes.len() as u64;
                    self.add(Content::Saved { name: name.clone(), bytes }, name, Kind::File, Some(size));
                }
            }
        }
    }

    /// `words` chosen (named by their start), unless they are nothing.
    pub fn add_words(&mut self, words: String) {
        if words.trim().is_empty() {
            return;
        }
        let name = words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        let size = words.len() as u64;
        self.add(Content::Text(words), name, Kind::Words, Some(size));
    }

    /// The sizes of the folders measured since, taken.
    fn take_sizes(&mut self) -> bool {
        let mut took = false;
        while let Ok((id, size)) = self.sizes.1.try_recv() {
            if let Some(chosen) = self.chosen.iter_mut().find(|chosen| chosen.id == id) {
                chosen.size = Some(size);
                took = true;
            }
        }
        took
    }

    /// Something said of a press, for a while.
    fn say(&mut self, said: &'static str) {
        self.said = Some((said, Instant::now()));
    }

    /// The newest sending begun to `fingerprint`, and how it goes (none yet: being put together).
    fn job_to(&self, fingerprint: &str, shown: &crate::nearby::Shown) -> Option<(u64, Option<Sending>)> {
        self.jobs.iter().rev().find(|job| job.to.eq_ignore_ascii_case(fingerprint)).map(|job| (job.job, shown.sendings.get(&job.job).cloned()))
    }

    /// Whether a folder chosen is still being measured.
    fn measuring(&self) -> bool {
        self.chosen.iter().any(|chosen| chosen.size.is_none())
    }

    /// Whether a sending begun from it is not over yet.
    pub fn sending(&self) -> bool {
        let shown = crate::nearby::shown();
        self.jobs.iter().any(|job| shown.sendings.get(&job.job).is_none_or(|state| !state.over()))
    }
}

/// How large all the files in `folder` are, those within the folders in it too (what only points elsewhere left out,
/// as a sending leaves it out: see `station::send::outgoing`).
fn folder_size(folder: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => folder_size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |meta| meta.len()),
            _ => 0,
        })
        .sum()
}

impl Ui {
    /// The pane's devices: the phones paired (by the certificates they told), as found nearby or not; then the devices
    /// found that are no paired phone, Glance's first; then those added by their addresses not found (a device added
    /// says where it was reached).
    fn send_devices(&self, shown: &crate::nearby::Shown) -> Vec<SendDevice> {
        let lang = self.lang;
        let trusted = self.nearby.as_ref().map_or(&[][..], |nearby| &nearby.trusted[..]);
        crate::nearby::targets(&shown.devices, &self.phones, trusted, self.paired_pcs(), &shown.added)
            .into_iter()
            .map(|target| {
                let maker = if target.paired_pc() {
                    pick(lang, "已配对的电脑", "PC paired")
                } else if target.paired {
                    pick(lang, "已配对的手机", "Phone paired")
                } else if target.glance {
                    "Glance"
                } else {
                    "LocalSend"
                };
                let at = target.added.map(crate::nearby::said_at);
                let mut said: Vec<&str> = std::iter::once(maker).chain(target.model.as_deref().filter(|_| !target.paired)).chain(at.as_deref()).collect();
                if !target.reachable() {
                    said.push(pick(lang, "未连接", "Not connected"));
                }
                let name = if target.name.is_empty() { pick(lang, "未命名的设备", "Unnamed device").to_string() } else { target.name.clone() };
                SendDevice { icon: Icon::of_device(target.kind.as_deref()), detail: said.join(" · "), reachable: target.reachable(), fingerprint: target.fingerprint, name }
            })
            .collect()
    }

    /// The pane taken up as the window ticks: the folders measured, what was let go on it, the choosers closed, the
    /// sendings over a while forgotten, what was said gone after a while, and this PC kept found by the devices nearby
    /// while the pane shows (or a sending of its goes on). Whether it changed.
    pub(super) fn send_tick(&mut self, now: Instant) -> bool {
        let mut changed = self.send.take_sizes();
        // Nothing dragged any more: the pane no longer says it takes what is let go, told it went or not (its word
        // lost as the window was busy, see `with_ui`).
        if self.send.over && crate::station::catch::nothing_dragged() {
            self.send.over = false;
            changed = true;
        }
        let dropped = std::mem::take(&mut *DROPPED.lock().unwrap());
        if !dropped.is_empty() {
            self.send.add_given(dropped, self.lang);
            changed = true;
        }
        if self.send.choosing.as_ref().is_some_and(|choosing| choosing.is_finished()) {
            let chosen = self.send.choosing.take().unwrap().join().unwrap_or_default();
            self.send.add_paths(chosen);
            changed = true;
        }
        let shown = crate::nearby::shown();
        for job in &mut self.send.jobs {
            if job.over_at.is_none() && shown.sendings.get(&job.job).is_some_and(Sending::over) {
                job.over_at = Some(now);
                changed = true;
            }
        }
        let (gone, kept): (Vec<Job>, Vec<Job>) = std::mem::take(&mut self.send.jobs).into_iter().partition(|job| job.over_at.is_some_and(|at| now.duration_since(at) >= SHOWN_OVER));
        self.send.jobs = kept;
        for job in &gone {
            crate::nearby::forget(job.job);
        }
        changed |= !gone.is_empty();
        if self.send.said.is_some_and(|(_, at)| now.duration_since(at) >= SAID_FOR) {
            self.send.said = None;
            changed = true;
        }
        changed |= self.adding_heard(&shown, now);
        // (The devices nearby asked to say themselves while the page lists them, each forgotten where it is not heard for three
        // minutes, there or not. Where they reach this PC is told by it too.)
        if self.page == Page::Nearby && shown.there && self.announced_at.is_none_or(|at| now.duration_since(at) >= ANNOUNCE_EVERY) {
            crate::nearby::announce();
            self.announced_at = Some(now);
        }
        if self.page == Page::Nearby && self.send.seen.as_ref() != Some(&shown) {
            self.send.seen = Some(shown);
            changed = true;
        }
        if self.page == Page::Nearby || self.send.sending() {
            crate::nearby::want_to_send();
        }
        changed
    }

    /// Whether the window looks at the pane again soon (see `WATCH_EVERY`): it shows, a chooser of its is up, a folder
    /// chosen is measured, a sending of its goes on, or it says something dragged is over it.
    pub(super) fn send_watching(&self) -> bool {
        self.page == Page::Nearby || self.send.over || self.send.choosing.is_some() || self.send.measuring() || !self.send.jobs.is_empty()
    }

    /// How the adding under way went, once the helper told (see `nearby::add`): added, the box closed and the device's
    /// card opening and ringing; listed already, its card ringing, and that said; else what went wrong said, the
    /// address written on again. Whether that changed what shows.
    fn adding_heard(&mut self, shown: &crate::nearby::Shown, now: Instant) -> bool {
        let Some(job) = self.send.adder.as_ref().and_then(|adder| adder.job) else { return false };
        let Some(Some(outcome)) = shown.adding.get(&job).cloned() else { return false };
        crate::nearby::forget_adding(job);
        let Some(adder) = self.send.adder.as_mut() else { return false };
        adder.job = None;
        let written = adder.written.clone();
        adder.said = match outcome {
            crate::nearby::Adding::Added { fingerprint, known: false } => {
                self.send.adder = None;
                self.send.ring = Some((fingerprint, now));
                return true;
            }
            crate::nearby::Adding::Added { fingerprint, known: true } => {
                self.send.ring = Some((fingerprint, now));
                Some(AdderSaid::Listed)
            }
            crate::nearby::Adding::NotAnAddress => Some(AdderSaid::NotAnAddress),
            crate::nearby::Adding::Unreachable | crate::nearby::Adding::NotLocalSend => Some(AdderSaid::Unreachable(written.clone())),
            crate::nearby::Adding::Itself => Some(AdderSaid::Itself),
        };
        // (Written on again, all of it chosen, unless something else is being written meanwhile.)
        if self.renaming.is_none() {
            self.begin_naming(Named::Address, &written, ADDRESS_MOST);
        }
        true
    }

    /// Whether what is being written stays as the pointer presses elsewhere and the window goes behind another: words
    /// to send, an address to add (each kept till added or left).
    pub(super) fn naming_held(&self) -> bool {
        self.renaming.as_ref().is_some_and(|renaming| matches!(renaming.of, Named::Words | Named::Address))
    }

    /// The address being written put by (written on as its box is pressed), where it is.
    fn hold_address(&mut self) {
        if let Some(renaming) = self.renaming.as_ref().filter(|renaming| renaming.of == Named::Address) {
            let written = renaming.typing.string();
            if let Some(adder) = self.send.adder.as_mut() {
                adder.written = written;
            }
            self.end_rename(false);
        }
    }

    /// The box an address is written in written in: as it was left, the words being written put by.
    fn write_address(&mut self) {
        let Some(written) = self.send.adder.as_ref().filter(|adder| adder.job.is_none()).map(|adder| adder.written.clone()) else { return };
        self.put_words_by();
        self.begin_naming(Named::Address, &written, ADDRESS_MOST);
    }

    /// The box an address is written in closed, an adding under way no longer heard.
    pub(super) fn close_adder(&mut self) {
        if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Address) {
            self.end_rename(false);
        }
        // (What it was trying given up as it goes: see `Adder`'s drop.)
        self.send.adder = None;
        self.next_frame = Instant::now();
    }

    /// The device at the address `written` added (see `nearby::add`): tried, the box showing so, unless nothing is
    /// written (written on then).
    pub(super) fn send_add(&mut self, written: String) {
        let written = written.trim().to_string();
        let Some(adder) = self.send.adder.as_mut() else { return };
        adder.said = None;
        adder.written = written.clone();
        if written.is_empty() {
            self.begin_naming(Named::Address, "", ADDRESS_MOST);
            return;
        }
        let job = crate::nearby::job();
        adder.job = Some(job);
        crate::nearby::add(job, &written);
    }

    /// Whether words to send are being written (see `paint_writer`).
    pub(super) fn writing_words(&self) -> bool {
        self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Words)
    }

    /// The words being written put by as the pane is left (its page turned from), written on as it is opened again.
    pub(super) fn put_words_by(&mut self) {
        if let Some(renaming) = self.renaming.as_ref().filter(|renaming| renaming.of == Named::Words) {
            self.send.draft = renaming.typing.string();
            self.end_rename(false);
        }
    }

    /// The words being written laid out as they were last drawn: in lines as wide as their box, the box, and how far
    /// they are scrolled down in it (none: not drawn yet).
    fn words_layout(&self) -> Option<(IDWriteTextLayout, Rect, f32)> {
        let renaming = self.renaming.as_ref().filter(|renaming| renaming.of == Named::Words)?;
        let field = renaming.field?;
        Some((self.gfx.wrapped(&renaming.typing.string(), WORDS_FONT, field.w), field, renaming.along))
    }

    /// Where in the words being written a point at `(x, y)` (the window's DIPs) is.
    pub(super) fn words_place(&self, x: f32, y: f32) -> crate::ui::typing::Place {
        let Some((layout, field, along)) = self.words_layout() else { return Default::default() };
        crate::ui::typing::place_at(&layout, x - field.x, y - field.y + along)
    }

    /// A key down while words to send are written: Ctrl+Enter adds them, Escape leaves them; Enter begins a new line;
    /// the arrows, Home and End move the caret (up and down a line, to its start and end: with Shift, the selection);
    /// Backspace and Delete erase; Ctrl+A chooses all, Ctrl+C and Ctrl+X copy and cut, Ctrl+V pastes (all of it). Every
    /// key is taken (Tab too: it does nothing there), the characters coming as `WM_CHAR` (see `rename_char`).
    pub(super) fn words_key(&mut self, key: VIRTUAL_KEY, shift: bool) -> bool {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        match key {
            VK_RETURN if ctrl => {
                self.end_rename(true);
                return true;
            }
            VK_ESCAPE => {
                self.end_rename(false);
                return true;
            }
            _ => {}
        }
        let layout = if !ctrl && matches!(key, VK_UP | VK_DOWN | VK_HOME | VK_END) { self.words_layout() } else { None };
        let Some(renaming) = self.renaming.as_mut() else { return false };
        let typing = &mut renaming.typing;
        match key {
            VK_RETURN => typing.put(&[u16::from(b'\n')]),
            // (Up from the first line, to the start; down from the last, to the end.)
            VK_UP | VK_DOWN => {
                if let Some((layout, ..)) = &layout {
                    let (x, top, tall) = words_caret(layout, &typing.text, typing.caret);
                    let to = if key == VK_UP && top < tall / 2.0 {
                        0
                    } else if key == VK_DOWN && top + tall * 1.5 > crate::ui::typing::height_of(layout) {
                        typing.text.len()
                    } else {
                        crate::ui::typing::at_point(layout, x, if key == VK_UP { top - tall / 2.0 } else { top + tall * 1.5 })
                    };
                    typing.go(to, shift);
                }
            }
            VK_HOME | VK_END if !ctrl => {
                if let Some((layout, ..)) = &layout {
                    let (start, end) = crate::ui::typing::line_of(layout, typing.caret);
                    typing.go(if key == VK_HOME { start } else { end }, shift);
                }
            }
            _ => {
                let held = crate::ui::typing::Held { shift, ctrl };
                if let Some(edit) = crate::ui::typing::Edit::of(key, held) {
                    crate::ui::typing::edit(self.hwnd, edit, held, crate::ui::typing::Lines::Many, &mut |change| change(typing));
                }
            }
        }
        renaming.blink_from = Instant::now();
        self.next_frame = Instant::now();
        true
    }

    /// The pane in `area` (the window's DIPs), on the window's ground as the list's rows are: tiles to choose by, the
    /// words being written, a card of what is chosen, and a card for each device, scrolled as far as it is where they
    /// are taller than it. The drop's frame over it while something dragged is.
    pub(super) fn paint_send(&mut self, frame: &Frame, palette: &Palette, area: Rect, now: Instant) {
        let lang = self.lang;
        let hovered = self.hovered_now.clone();
        self.send.area = Some(area);
        frame.clip(area.x, area.y, area.w, area.h);
        let (left, right, width) = (area.x, area.x + area.w, area.w);
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        let targets_from = self.targets.len();
        let mut y = area.y - self.send.scroll;
        // What to choose by: a tile each, its icon in the accent over its name.
        let kinds = [
            (Icon::File, pick(lang, "文件", "Files"), 0u8),
            (Icon::Folder, pick(lang, "文件夹", "Folder"), 1),
            (Icon::Text, pick(lang, "文字", "Text"), 2),
            (Icon::Clipboard, pick(lang, "剪贴板", "Clipboard"), 3),
        ];
        let tile = (width - 3.0 * ROW_GAP) / 4.0;
        for (at, (icon, name, kind)) in kinds.into_iter().enumerate() {
            let rect = Rect { x: left + at as f32 * (tile + ROW_GAP), y, w: tile, h: TILE };
            let target = Target::SendKind(kind);
            let lit = self.lit(&target);
            frame.scaled(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, self.held_size(&target), |frame| {
                card(frame, palette, rect.x, rect.y, rect.w, rect.h, palette.card);
                if lit > 0.0 {
                    fill(frame, palette.hover.alpha(lit), rect.x, rect.y, rect.w, rect.h, CARD_RADIUS);
                }
                frame.icon(icon, Point { x: rect.x + rect.w / 2.0, y: rect.y + 31.0 }, 24.0, palette.selection);
                across(frame, name, label, palette.text, rect.x, rect.y + 63.0, rect.w);
            });
            self.targets.push((rect, target));
        }
        y += TILE + ROW_GAP;
        // The words being written, in their box, with what to do with them under it.
        // (It opens as the address's box does, and closes as it was last drawn.)
        let writing = self.writing_words();
        let open = self.animate("send-writer".into(), if writing { 1.0 } else { 0.0 }, folding(writing), now, false);
        let tall = WRITER + 44.0;
        if open < 1.0 {
            frame.clip(left, y, width, tall * open);
        }
        if writing {
            let recording = frame.record();
            self.paint_writer(frame, palette, left, y, width, now);
            self.send.writer_picture = recording.and_then(gfx::Recording::end).map(|kept| (kept, y));
        } else if let Some((kept, at)) = self.send.writer_picture.as_ref().filter(|_| open > 0.0) {
            frame.again(kept, Matrix3x2::translation(0.0, y - at), 1.0);
        } else {
            self.send.writer_picture = None;
        }
        if open < 1.0 {
            frame.unclip();
        }
        y += (tall + ROW_GAP) * open;
        // What is chosen: how many and how large (else that nothing is), what was said of a press or that files may be
        // dropped here too, and what clears it; then each (as many as are listed) under a hairline, with what takes it
        // away, and how many more there are.
        let listed = self.send.chosen.len().min(LISTED);
        let more = self.send.chosen.len() - listed;
        // (Each making its room as it comes and giving it back as it goes: see `motion::Roster`.)
        let shown_now: Vec<(u64, bool)> = self.send.chosen.iter().take(listed).map(|chosen| (chosen.id, false)).collect();
        self.send.moving = self.send.items.list(now, shown_now);
        let items: Vec<(u64, bool, f32, f32)> = self.send.items.rows().map(|(id, there)| (*id, there, self.send.items.room(id), self.send.items.shows(id))).collect();
        let more_open = self.animate("send-more".into(), if more > 0 { 1.0 } else { 0.0 }, folding(more > 0), now, false);
        let tall = ROW + items.iter().map(|(_, _, room, _)| ITEM * room).sum::<f32>() + MORE * more_open;
        card(frame, palette, left, y, width, tall, palette.card);
        let cy = y + ROW / 2.0;
        let mut words_right = right - ROW_SIDE;
        if !self.send.chosen.is_empty() {
            words_right = self.button(frame, palette, pick(lang, "清除", "Clear"), words_right, cy, Target::SendClear, Button::Plain) - 8.0;
        }
        let bytes: u64 = self.send.chosen.iter().filter_map(|chosen| chosen.size).sum();
        let count = self.send.chosen.len();
        let summed = match (count, lang) {
            (0, _) => pick(lang, "没有选择内容", "Nothing selected").to_string(),
            (_, Lang::Zh) => format!("已选择 {count} 项 · {}", crate::ui::text::bytes(bytes as f64)),
            (_, Lang::En) => format!("{count} chosen · {}", crate::ui::text::bytes(bytes as f64)),
        };
        // (How else to choose is said till something is chosen.)
        let said = self.send.said.map(|(said, _)| said).or((count == 0).then(|| pick(lang, "也可以把文件从文件资源管理器拖到这里", "You can also drag files here from File Explorer")));
        field_label(frame, palette, &summed, said, label, hint, left + ROW_SIDE, cy, words_right - 8.0 - left - ROW_SIDE);
        // (What is listed no further than the card has grown.)
        frame.clip(left, y, width, tall);
        let mut row = y + ROW;
        for (id, there, room, seen) in items {
            match self.send.chosen.iter().find(|chosen| chosen.id == id).filter(|_| there).cloned() {
                Some(chosen) => {
                    let recording = frame.record().map(|mut recording| {
                        recording.seen_through(seen);
                        recording
                    });
                    self.paint_chosen(frame, palette, &chosen, left, row, width);
                    if let Some(kept) = recording.and_then(gfx::Recording::end) {
                        self.send.item_pictures.insert(id, (kept, row));
                    }
                }
                None => {
                    if let Some((kept, at)) = self.send.item_pictures.get(&id) {
                        frame.again(kept, Matrix3x2::translation(0.0, row - at), seen);
                    }
                }
            }
            row += ITEM * room;
        }
        let kept: HashSet<u64> = self.send.items.rows().map(|(id, _)| *id).collect();
        self.send.item_pictures.retain(|id, _| kept.contains(id));
        if more > 0 {
            fill(frame, palette.rule, left + 1.0, row, width - 2.0, 1.0, 0.0);
            let said = match lang {
                Lang::Zh => format!("另有 {more} 项"),
                Lang::En => format!("{more} more"),
            };
            text_centred(frame, &said, hint, palette.text2, left + ITEM_INSET, row + MORE / 2.0, width - ITEM_INSET - ROW_SIDE, Align::Start);
        }
        frame.unclip();
        y += tall;
        // The devices, under their group's name (as the list's groups are), with what looks for them again.
        y += 20.0;
        let small = Font::new(Family::Segoe, 13.0, 600.0);
        text_centred(frame, pick(lang, "附近的设备", "Nearby devices"), small, palette.text2, left + 4.0, y + GROUP / 2.0, width - 40.0, Align::Start);
        let refresh = Rect { x: right - 28.0, y: y + GROUP / 2.0 - 14.0, w: 28.0, h: 28.0 };
        let plus = Rect { x: refresh.x - 4.0 - 28.0, ..refresh };
        let mut tip = None;
        for (rect, icon, size, target, said) in [
            (plus, Icon::Add, 15.0, Target::SendAddress, pick(lang, "按地址添加", "Add by address")),
            (refresh, Icon::Update, 14.0, Target::SendRefresh, pick(lang, "刷新", "Refresh")),
        ] {
            let open = target == Target::SendAddress && self.send.adder.is_some();
            if open {
                fill(frame, palette.hover, rect.x, rect.y, rect.w, rect.h, 6.0);
            }
            self.lit_icon(frame, palette, rect, &target, icon, size, palette.text2);
            if hovered.as_ref() == Some(&target) {
                tip = Some((rect, said, target.clone()));
            }
            self.targets.push((rect, target));
        }
        y += GROUP + 8.0;
        // The box an address is written in, opening under the group's name. Closed, closing as it was last drawn (what
        // it showed is no longer there to be drawn).
        let open = self.animate("send-adder".into(), if self.send.adder.is_some() { 1.0 } else { 0.0 }, folding(self.send.adder.is_some()), now, false);
        if open <= 0.0 {
            self.send.adder_picture = None;
        } else if self.send.adder.is_some() {
            // (Taller or shorter as what it says changes: there by and by.)
            let tall = self.adder_height(frame, width);
            let tall = self.animate("send-adder-tall".into(), tall, folding(true), now, open < 1.0);
            frame.clip(left, y, width, tall * open);
            let recording = frame.record();
            self.paint_adder(frame, palette, left, y, width, now);
            self.send.adder_picture = recording.and_then(gfx::Recording::end).map(|kept| (kept, y, tall));
            frame.unclip();
            y += (tall + ROW_GAP) * open;
        } else if let Some((kept, at, tall)) = &self.send.adder_picture {
            frame.clip(left, y, width, tall * open);
            frame.again(kept, Matrix3x2::translation(0.0, y - at), 1.0);
            frame.unclip();
            y += (tall + ROW_GAP) * open;
        }
        let shown = crate::nearby::shown();
        let devices = self.send_devices(&shown);
        if devices.is_empty() {
            text_centred(frame, pick(lang, "正在查找附近的设备", "Looking for nearby devices"), hint, palette.text2, left + 4.0, y + 10.0, width - 8.0, Align::Start);
            y += 20.0;
        }
        // Each device as the list has it: one found or added since making its room, then fading in, the rest moving
        // down as it does. One gone fading out as it was last drawn, then giving its room back (see `motion::Roster`).
        let key = |device: &SendDevice| device.fingerprint.to_ascii_lowercase();
        self.send.moving |= self.send.listed.list(now, devices.iter().map(|device| (key(device), false)));
        let rows: Vec<(String, bool)> = self.send.listed.rows().map(|(key, there)| (key.clone(), there)).collect();
        for (listed, there) in rows {
            let (room, seen) = (self.send.listed.room(&listed), self.send.listed.shows(&listed));
            match devices.iter().find(|device| key(device) == listed).filter(|_| there) {
                Some(device) => {
                    let recording = frame.record().map(|mut recording| {
                        recording.seen_through(seen);
                        recording
                    });
                    self.paint_send_device(frame, palette, device, &shown, left, y, width);
                    if let Some(kept) = recording.and_then(gfx::Recording::end) {
                        self.send.pictures.insert(listed, (kept, y));
                    }
                }
                None => {
                    if let Some((kept, at)) = self.send.pictures.get(&listed) {
                        frame.again(kept, Matrix3x2::translation(0.0, y - at), seen);
                    }
                }
            }
            y += (ROW + ROW_GAP) * room;
        }
        let listed: HashSet<String> = self.send.listed.rows().map(|(key, _)| key.clone()).collect();
        self.send.pictures.retain(|key, _| listed.contains(key));
        // What the icon the pointer rests on does, over it, once it has rested a while: fading in as a tip does. (In this
        // window's own frame: a window of its own cannot be drawn while this one is.)
        let rested = tip.and_then(|(rect, said, target)| {
            let since = match &self.send.tip {
                Some((was, at)) if *was == target => *at,
                _ => {
                    self.send.tip = Some((target, now));
                    now
                }
            };
            if now.duration_since(since) < TIP_AFTER {
                self.next_frame = self.next_frame.min(since + TIP_AFTER);
                return None;
            }
            Some((rect, said))
        });
        if hovered.as_ref().is_none_or(|hovered| self.send.tip.as_ref().is_some_and(|(target, _)| target != hovered)) {
            self.send.tip = None;
        }
        if rested.is_some() {
            self.send.tip_said = rested;
        }
        let (comes, goes) = crate::ui::motion::HOVERING;
        let shown = self.animate("send-tip".into(), if rested.is_some() { 1.0 } else { 0.0 }, if rested.is_some() { comes } else { goes }, now, false);
        if let Some((rect, said)) = self.send.tip_said.filter(|_| shown > 0.0) {
            let small = Font::new(Family::Segoe, 12.0, 400.0);
            let w = frame.gfx.measure(said, small) + 16.0;
            let plate = Rect { x: (rect.x + rect.w + 4.0 - w).max(left), y: rect.y - 6.0 - 28.0, w, h: 28.0 };
            frame.faded(shown, || {
                fill(frame, palette.window, plate.x, plate.y, plate.w, plate.h, 4.0);
                fill(frame, palette.card, plate.x, plate.y, plate.w, plate.h, 4.0);
                stroke_inside(frame, plate, 4.0, palette.rule);
                text_centred(frame, said, small, palette.text, plate.x + 8.0, plate.y + plate.h / 2.0, w - 16.0 + 1.0, Align::Start);
            });
        }
        frame.unclip();
        // As far as it scrolls (its content taller than where it shows), and what of it is pressed only where it shows.
        let content = y + self.send.scroll - area.y;
        self.send.most = (content - area.h).max(0.0);
        self.send.scroll_to = self.send.scroll_to.clamp(0.0, self.send.most);
        self.send.scroll = self.send.scroll.clamp(0.0, self.send.most);
        let off = self.send.scroll - area.y;
        self.send.places = self.targets[targets_from..].iter().map(|(r, target)| (target.clone(), Rect { y: r.y + off, ..*r })).collect();
        let shown_in = |rect: Rect| {
            let (top, bottom) = (rect.y.max(area.y), (rect.y + rect.h).min(area.y + area.h));
            (bottom > top).then_some(Rect { y: top, h: bottom - top, ..rect })
        };
        let scrolled: Vec<(Rect, Target)> = self.targets.drain(targets_from..).filter_map(|(rect, target)| Some((shown_in(rect)?, target))).collect();
        self.targets.extend(scrolled);
        if let Some(renaming) = self.renaming.as_mut().filter(|renaming| matches!(renaming.of, Named::Words | Named::Address)) {
            renaming.field = renaming.field.and_then(shown_in);
        }
        // (Its bar in the room right of it, where the list's is beside the list.)
        if self.send.most > 0.0 {
            let thumb = (area.h * area.h / content).max(24.0);
            let at = area.y + (area.h - thumb) * self.send.scroll / self.send.most;
            fill(frame, palette.text3.alpha(0.45), right + 12.0, at + 2.0, 3.0, thumb - 4.0, 1.5);
        }
        // The ring round what has the keyboard's focus in it.
        if let Some((r, _)) = self.targets[targets_from..].iter().find(|(_, target)| self.keyboard && self.focus.as_ref() == Some(target)) {
            controls::ring(frame, palette, *r, -1.0);
        }
        // Something dragged over it: where it is let go.
        let (comes, goes) = crate::ui::motion::HOVERING;
        let veil = self.animate("send-veil".into(), if self.send.over { 1.0 } else { 0.0 }, if self.send.over { comes } else { goes }, now, false);
        if veil > 0.0 {
            fill(frame, palette.window.alpha(0.88 * veil), area.x, area.y, area.w, area.h, CARD_RADIUS);
            frame.stroke_rounded_dashed(palette.selection.alpha(veil), area.x, area.y, area.w, area.h, CARD_RADIUS, 2.0);
            across(frame, pick(lang, "松开以添加到发送", "Release to add"), Font::new(Family::Segoe, 15.0, 600.0), palette.selection.alpha(veil), area.x, area.y + area.h / 2.0, area.w);
        }
    }

    /// The pane's stops for the keyboard, in the order it is read: each thing that may be pressed in it, down the pane and
    /// from its left.
    pub(super) fn send_stops(&self) -> Vec<Target> {
        if self.page != Page::Nearby {
            return Vec::new();
        }
        let mut places: Vec<&(Target, Rect)> = self.send.places.iter().collect();
        // (Those on one line are centred on it, whatever their heights.)
        places.sort_by(|(_, a), (_, b)| {
            let (a_middle, b_middle) = (a.y + a.h / 2.0, b.y + b.h / 2.0);
            if (a_middle - b_middle).abs() < 4.0 { a.x.total_cmp(&b.x) } else { a_middle.total_cmp(&b_middle) }
        });
        places.into_iter().map(|(target, _)| target.clone()).collect()
    }

    /// The pane scrolled so that `focus` is in view, where it is in it: whether it is.
    pub(super) fn reveal_send(&mut self, focus: &Target) -> bool {
        let Some((_, r)) = self.send.places.iter().find(|(target, _)| self.page == Page::Nearby && target == focus) else { return false };
        let tall = self.send.area.map_or(0.0, |area| area.h);
        let (top, foot) = (r.y - 16.0, r.y + r.h + 16.0);
        if top < self.send.scroll_to {
            self.send.scroll_to = top.max(0.0);
        } else if foot > self.send.scroll_to + tall {
            self.send.scroll_to = (foot - tall).clamp(0.0, self.send.most);
        }
        true
    }

    /// One of the things chosen, in the card of them at `row`: its icon, its name, its size, and what takes it away.
    fn paint_chosen(&mut self, frame: &Frame, palette: &Palette, chosen: &Chosen, left: f32, row: f32, width: f32) {
        let lang = self.lang;
        let right = left + width;
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        fill(frame, palette.rule, left + 1.0, row, width - 2.0, 1.0, 0.0);
        let cy = row + ITEM / 2.0;
        let icon = match chosen.kind {
            Kind::File => Icon::File,
            Kind::Folder => Icon::Folder,
            Kind::Words => Icon::Text,
            Kind::Picture => Icon::Image,
        };
        frame.icon(icon, Point { x: left + 22.0, y: cy }, 16.0, palette.text2);
        let remove = Rect { x: right - 14.0 - 28.0, y: cy - 14.0, w: 28.0, h: 28.0 };
        let target = Target::SendRemove(chosen.id);
        self.lit_icon(frame, palette, remove, &target, Icon::Close, 14.0, palette.text2);
        self.targets.push((remove, target));
        let size = chosen.size.map_or_else(|| pick(lang, "正在计算", "Calculating").to_string(), |size| crate::ui::text::bytes(size as f64));
        let size_w = frame.gfx.measure(&size, hint);
        let size_x = remove.x - 12.0 - size_w;
        text_centred(frame, &size, hint, palette.text2, size_x, cy, size_w + 1.0, Align::Start);
        let name_x = left + ITEM_INSET;
        let room = size_x - 16.0 - name_x;
        // (Words sent are told from their start.)
        let name = if matches!(chosen.content, Content::Files(_)) { fitted_middle(frame, &chosen.name, label, room) } else { chosen.name.as_str().into() };
        text_centred(frame, &name, label, palette.text, name_x, cy, room, Align::Start);
    }

    /// A device's card in the pane at `y`: its icon where a module's grip is, its name and what it is, and at its right
    /// what sends to it (pressed only with something chosen, and while it receives), or how a sending to it goes (what
    /// cancels it while it is waited on or goes, and a bar along the card's foot while it goes); dimmed where it is a
    /// phone paired not receiving. Where it ends.
    #[allow(clippy::too_many_arguments)]
    fn paint_send_device(&mut self, frame: &Frame, palette: &Palette, device: &SendDevice, shown: &crate::nearby::Shown, left: f32, y: f32, width: f32) -> f32 {
        let lang = self.lang;
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let hint = Font::new(Family::Segoe, HINT, 400.0);
        card(frame, palette, left, y, width, ROW, palette.card);
        let cy = y + ROW / 2.0;
        let job = self.send.job_to(&device.fingerprint, shown);
        let mut right = left + width - ROW_SIDE;
        let state = match &job {
            None => None,
            Some((_, None)) => Some((Cow::Borrowed(pick(lang, "正在准备", "Getting ready")), false, None, None)),
            Some((job, Some(state))) => Some(match state {
                Sending::Waiting => (Cow::Borrowed(pick(lang, "等待对方接受", "Waiting for them to accept")), false, Some(*job), None),
                Sending::Held => (Cow::Borrowed(pick(lang, "等待手机接收", "Waiting for the phone")), false, Some(*job), None),
                Sending::Going { of: 0, .. } => (Cow::Borrowed(pick(lang, "正在准备", "Getting ready")), false, Some(*job), None),
                Sending::Going { done, of } => {
                    let part = (*done as f32 / *of as f32).clamp(0.0, 1.0);
                    (Cow::Owned(format!("{}%", (part * 100.0).round() as u32)), false, Some(*job), Some(part))
                }
                Sending::Sent => (Cow::Borrowed(pick(lang, "已发送", "Sent")), true, None, None),
                Sending::SentPart { sent, of } => (Cow::Owned(crate::nearby::sent_part(lang, *sent, *of)), false, None, None),
                Sending::Refused => (Cow::Borrowed(pick(lang, "对方已拒绝", "Declined")), false, None, None),
                Sending::Busy => (Cow::Borrowed(pick(lang, "对方正在接收其他文件", "Busy receiving other files")), false, None, None),
                Sending::Pin { .. } => (Cow::Borrowed(pick(lang, "需要 PIN 码", "PIN required")), false, Some(*job), None),
                Sending::Cancelled => (Cow::Borrowed(pick(lang, "已取消", "Canceled")), false, None, None),
                Sending::Failed { .. } => (Cow::Borrowed(pick(lang, "发送失败", "Couldn't send")), false, None, None),
                Sending::Unread { name } => (Cow::Owned(if lang == Lang::Zh { format!("无法读取“{name}”，未发送") } else { format!("Couldn't read \"{name}\". Nothing was sent") }), false, None, None),
            }),
        };
        match state {
            // Nothing sent to it lately: what sends to it.
            None => {
                let kind = if device.reachable && !self.send.chosen.is_empty() { Button::Plain } else { Button::Quiet };
                right = self.button(frame, palette, pick(lang, "发送", "Send"), right, cy, Target::SendTo(device.fingerprint.clone()), kind) - 8.0;
            }
            Some((said, sent, cancel, part)) => {
                if let Some(job) = cancel {
                    let x = Rect { x: right + 6.0 - 28.0, y: cy - 14.0, w: 28.0, h: 28.0 };
                    let target = Target::SendCancel(job);
                    self.lit_icon(frame, palette, x, &target, Icon::Close, 14.0, palette.text2);
                    self.targets.push((x, target));
                    right = x.x - 6.0;
                }
                let ink = if sent { palette.selection } else { palette.text2 };
                let said_w = frame.gfx.measure(&said, hint);
                text_centred(frame, &said, hint, ink, right - said_w, cy, said_w + 1.0, Align::Start);
                right -= said_w;
                if sent {
                    frame.icon(Icon::Check, Point { x: right - 13.0, y: cy }, 14.0, ink);
                    right -= 20.0;
                }
                right -= 16.0;
                // (The card's own shape, its foot alone, as far as it has gone.)
                if let Some(part) = part {
                    let part = self.animate(format!("send-part:{}", device.fingerprint), part, (crate::ui::motion::STANDARD, crate::ui::motion::MOVE), Instant::now(), false);
                    frame.clip(left, y + ROW - 3.0, width * part, 3.0);
                    fill(frame, palette.selection, left, y, width, ROW, CARD_RADIUS);
                    frame.unclip();
                }
            }
        }
        // (Rung as it is added, or asked for again: fading over its last part, as a thing leaves.)
        if let Some((fingerprint, at)) = &self.send.ring {
            let since = Instant::now().duration_since(*at);
            if fingerprint.eq_ignore_ascii_case(&device.fingerprint) && since < RING_FOR {
                let fades = crate::ui::motion::shown(since, RING_FOR, Duration::ZERO, crate::ui::motion::leaving(crate::ui::motion::LARGE));
                Canvas::stroke_rounded(frame, crate::ui::canvas::Fill::Solid(palette.selection.alpha(0.35 * fades)), left - 2.0, y - 2.0, width + 4.0, ROW + 4.0, CARD_RADIUS + 2.0, 2.0);
                self.next_frame = Instant::now();
            }
        }
        let (ink, ink2) = if device.reachable { (palette.text, palette.text2) } else { (palette.text3, palette.text3) };
        frame.icon(device.icon, Point { x: left + 22.0, y: cy }, 16.0, ink2);
        field_label_in(frame, (ink, ink2), &device.name, Some(&device.detail), label, hint, left + ITEM_INSET, cy, right - left - ITEM_INSET);
        y + ROW
    }

    /// What the box an address is written in says under its field, and in which ink: where the other device's address
    /// is shown; that it is tried; or how the last try went.
    fn adder_said(&self, palette: &Palette) -> Vec<(String, Color, bool)> {
        let lang = self.lang;
        let Some(adder) = self.send.adder.as_ref() else { return Vec::new() };
        let caution = palette.caution;
        if adder.job.is_some() {
            return vec![(format!("{}{}", pick(lang, "正在连接 ", "Connecting to "), adder.written), palette.text2, false)];
        }
        match &adder.said {
            None => vec![(pick(lang, "对方的地址显示在其 Glance 设置的“附近传输”页面中", "The other device's address is shown on the Nearby sharing page of its Glance settings").into(), palette.text2, false)],
            Some(AdderSaid::NotAnAddress) => vec![(pick(lang, "IP 地址格式不正确", "This isn't a valid IP address").into(), caution, false)],
            Some(AdderSaid::Itself) => vec![(pick(lang, "该地址为本机地址", "This is this PC's address").into(), caution, false)],
            Some(AdderSaid::Listed) => vec![(pick(lang, "此设备已在列表中", "This device is already listed").into(), palette.text2, false)],
            Some(AdderSaid::Unreachable(at)) => vec![
                (match lang {
                    Lang::Zh => format!("无法连接到 {at}"),
                    Lang::En => format!("Can't connect to {at}"),
                }, caution, true),
                (pick(lang, "请确认对方已开启“接收附近设备的文件”，或改用对方的 IPv6 地址", "Make sure the other device has Receive files from nearby devices turned on, or use its IPv6 address").into(), caution, false),
            ],
        }
    }

    /// How tall the box an address is written in is, `width` wide: its field, what it says under it, and its buttons.
    fn adder_height(&self, frame: &Frame, width: f32) -> f32 {
        let said: f32 = self.adder_said(&Palette::new(false)).iter().map(|(words, _, bold)| frame.gfx.wrapped_height(words, adder_font(*bold), width - 32.0)).sum();
        14.0 + 28.0 + 8.0 + said + 8.0 + 28.0 + 14.0
    }

    /// The box an address is written in, at `y`: its field (written in, or as it was written: greyed while it is
    /// tried), what it says under it, and what adds the device and what leaves the box.
    #[allow(clippy::too_many_arguments)]
    fn paint_adder(&mut self, frame: &Frame, palette: &Palette, left: f32, y: f32, width: f32, now: Instant) {
        let lang = self.lang;
        let label = Font::new(Family::Segoe, 14.0, 400.0);
        let tall = self.adder_height(frame, width);
        card(frame, palette, left, y, width, tall, palette.card);
        let (inner, room) = (left + 16.0, width - 32.0);
        let cy = y + 14.0 + 14.0;
        let writing = self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Address);
        let (written, trying) = self.send.adder.as_ref().map_or((String::new(), false), |adder| (adder.written.clone(), adder.job.is_some()));
        if writing {
            self.paint_rename(frame, palette, label, inner + 8.0, cy, room - 8.0, now);
        } else {
            let field = Rect { x: inner, y: cy - 14.0, w: room, h: 28.0 };
            fill(frame, palette.control, field.x, field.y, field.w, field.h, 6.0);
            stroke_inside(frame, field, 6.0, palette.rule);
            frame.clip(field.x + 8.0, field.y, field.w - 16.0, field.h);
            text_centred(frame, &written, label, if trying { palette.text3 } else { palette.text }, field.x + 8.0, cy, field.w - 16.0, Align::Start);
            frame.unclip();
            if !trying {
                self.targets.push((field, Target::SendAddressField));
            }
        }
        let empty = if writing { self.renaming.as_ref().is_some_and(|renaming| renaming.typing.text.is_empty()) } else { written.is_empty() };
        if empty && !trying {
            text_centred(frame, pick(lang, "输入对方的 IP 地址", "Enter the other device's IP address"), label, palette.text3, inner + 8.0, cy, room - 16.0, Align::Start);
        }
        let mut at = cy + 14.0 + 8.0;
        for (words, ink, bold) in self.adder_said(palette) {
            let font = adder_font(bold);
            frame.text_wrapped(&words, font, ink, inner, at, room);
            at += frame.gfx.wrapped_height(&words, font, room);
        }
        let foot = at + 8.0 + 14.0;
        let add = if trying || empty { Button::Quiet } else { Button::Accent };
        let add_left = self.button(frame, palette, pick(lang, "添加", "Add"), left + width - 16.0, foot, Target::SendAddressAdd, add);
        self.button(frame, palette, pick(lang, "取消", "Cancel"), add_left - 8.0, foot, Target::SendAddressCancel, Button::Plain);
    }

    /// The box words are written in to send, at `y`: wrapped, the caret and what is chosen in them shown, how many
    /// characters under them, and what adds them or leaves them. Where it ends.
    fn paint_writer(&mut self, frame: &Frame, palette: &Palette, left: f32, y: f32, width: f32, now: Instant) -> f32 {
        let lang = self.lang;
        let font = WORDS_FONT;
        let boxed = Rect { x: left, y, w: width, h: WRITER + 44.0 };
        fill(frame, palette.card, boxed.x, boxed.y, boxed.w, boxed.h, 8.0);
        Canvas::stroke_rounded(frame, crate::ui::canvas::Fill::Solid(palette.selection), boxed.x, boxed.y, boxed.w, boxed.h, 8.0, 1.5);
        let field = Rect { x: left + 10.0, y: y + 10.0, w: width - 20.0, h: WRITER - 14.0 };
        let Some(renaming) = self.renaming.as_mut() else { return y };
        let text = renaming.typing.string();
        let layout = frame.gfx.wrapped(&text, font, field.w);
        let (caret_x, caret_top, caret_tall) = words_caret(&layout, &renaming.typing.text, renaming.typing.caret);
        // Scrolled to show the caret.
        let along = (caret_top + caret_tall - field.h).max(0.0).max(renaming.along.min(caret_top));
        renaming.along = along;
        frame.clip(field.x, field.y, field.w, field.h);
        if text.is_empty() {
            text_centred(frame, pick(lang, "输入要发送的文字", "Enter text to send"), font, palette.text3, field.x, field.y + 9.0, field.w, Align::Start);
        }
        let selection = renaming.typing.selection();
        if !selection.is_empty() {
            let mut count = 0;
            let _ = unsafe { layout.HitTestTextRange(selection.start as u32, selection.len() as u32, 0.0, 0.0, None, &mut count) };
            let mut pieces = vec![windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS::default(); count as usize];
            if unsafe { layout.HitTestTextRange(selection.start as u32, selection.len() as u32, 0.0, 0.0, Some(&mut pieces), &mut count) }.is_ok() {
                for piece in &pieces {
                    frame.fill(palette.selection.alpha(0.3), field.x + piece.left, field.y + piece.top - along, piece.width, piece.height);
                }
            }
        }
        frame.text_wrapped(&text, font, palette.text, field.x, field.y - along, field.w);
        let blinks = now.duration_since(renaming.blink_from).as_millis() / BLINK.as_millis();
        if blinks.is_multiple_of(2) && !renaming.composing {
            frame.fill(palette.text, field.x + caret_x, field.y + caret_top - along, 1.2, caret_tall);
        }
        frame.unclip();
        renaming.field = Some(field);
        renaming.caret = Some((field.x + caret_x, field.y + caret_top - along, caret_tall));
        let composing = renaming.composing;
        let count = text.chars().filter(|c| !c.is_whitespace()).count();
        if composing {
            self.place_ime();
        }
        // How many characters, and what adds them or leaves them.
        let foot = y + WRITER + 18.0;
        let said = match lang {
            Lang::Zh => format!("{count} 字"),
            Lang::En => format!("{count} characters"),
        };
        text_centred(frame, &said, Font::new(Family::Segoe, HINT, 400.0), palette.text2, left + 12.0, foot, width / 2.0, Align::Start);
        let add_left = self.button(frame, palette, pick(lang, "添加", "Add"), left + width - 10.0, foot, Target::SendWordsAdd, Button::Accent);
        self.button(frame, palette, pick(lang, "取消", "Cancel"), add_left - 8.0, foot, Target::SendWordsCancel, Button::Plain);
        y + boxed.h
    }

    /// What a press in the pane does (see `Target`'s `Send…`).
    pub(super) fn send_press(&mut self, target: Target) {
        match target {
            Target::SendKind(kind @ (0 | 1)) => {
                if self.send.choosing.is_some() {
                    return;
                }
                let (hwnd, lang) = (self.hwnd.0 as isize, self.lang);
                let kinds = if kind == 0 { crate::ui::beside::Kinds::Files } else { crate::ui::beside::Kinds::Folders };
                self.send.choosing = Some(std::thread::spawn(move || unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
                    crate::ui::beside::choose(HWND(hwnd as *mut _), kinds, lang)
                }));
            }
            Target::SendKind(2) => {
                self.hold_address();
                if self.writing_words() {
                    return;
                }
                let draft = std::mem::take(&mut self.send.draft);
                self.begin_naming(Named::Words, &draft, WORDS_MOST);
                if let Some(renaming) = self.renaming.as_mut() {
                    let end = renaming.typing.text.len();
                    renaming.typing.go(end, false);
                }
            }
            // Read once, as it is pressed: what may not leave this PC is not taken.
            Target::SendKind(_) => match crate::station::clipboard::read(self.hwnd, crate::station::clipboard::Why::Pasted) {
                Ok(Some(copied)) if copied.stays_here => self.send.say(pick(self.lang, "剪贴板中的内容不允许发送到其他设备", "Clipboard content can't be sent to other devices")),
                Ok(Some(copied)) => self.send.add_given(vec![copied.content], self.lang),
                Ok(None) => self.send.say(pick(self.lang, "剪贴板中没有内容", "The clipboard is empty")),
                Err(_) => self.send.say(pick(self.lang, "剪贴板正被其他程序使用，请稍后再试", "Another program is using the clipboard. Try again in a moment")),
            },
            Target::SendClear => self.send.chosen.clear(),
            Target::SendRemove(id) => self.send.chosen.retain(|chosen| chosen.id != id),
            Target::SendRefresh => {
                crate::nearby::announce();
                self.announced_at = Some(Instant::now());
            }
            Target::SendCancel(job) => {
                crate::nearby::cancel(job);
            }
            Target::SendWordsAdd => self.end_rename(true),
            Target::SendWordsCancel => self.end_rename(false),
            Target::SendAddress if self.send.adder.is_some() => self.close_adder(),
            Target::SendAddress => {
                self.send.adder = Some(Adder::default());
                self.write_address();
            }
            Target::SendAddressField => self.write_address(),
            // (Added as written; nothing while it is tried, or nothing is written.)
            Target::SendAddressAdd => {
                if self.renaming.as_ref().is_some_and(|renaming| renaming.of == Named::Address && !renaming.typing.text.is_empty()) {
                    self.end_rename(true);
                } else if self.send.adder.as_ref().is_some_and(|adder| adder.job.is_none() && !adder.written.trim().is_empty()) {
                    let written = self.send.adder.as_ref().map(|adder| adder.written.clone()).unwrap_or_default();
                    self.send_add(written);
                }
            }
            Target::SendAddressCancel => self.close_adder(),
            Target::SendTo(fingerprint) => self.send_to(fingerprint),
            _ => {}
        }
        self.next_frame = Instant::now();
    }

    /// All that is chosen sent to the device of `fingerprint` (put together on a thread of its own first: pictures
    /// written as files, folders walked, words as words: see `station::send::outgoing`): unless nothing is chosen, it is
    /// a device added by its address that does not answer, or a sending to it goes on.
    fn send_to(&mut self, fingerprint: String) {
        let shown = crate::nearby::shown();
        let Some(device) = self.send_devices(&shown).into_iter().find(|device| device.fingerprint == fingerprint) else { return };
        if !device.reachable || self.send.chosen.is_empty() || self.send.job_to(&fingerprint, &shown).is_some_and(|(_, state)| state.is_none_or(|state| !state.over())) {
            return;
        }
        let job = crate::nearby::job();
        let contents: Vec<Content> = self.send.chosen.iter().map(|chosen| chosen.content.clone()).collect();
        let to = fingerprint.clone();
        std::thread::spawn(move || crate::nearby::send_given(job, &to, &contents));
        self.send.jobs.push(Job { to: fingerprint, job, over_at: None });
    }

    /// Where the pane is, as it was just drawn (none: not drawn), told the station (screen px): what is dragged over it
    /// is caught there (see `station::catch`), and told the window (see `dragged_in`).
    pub(super) fn tell_send_area(&self) {
        let px = |dips: f32| (dips * self.scale).round() as i32;
        let areas = self.send.area.map(|area| {
            let mut corners = [POINT { x: px(area.x), y: px(area.y) }, POINT { x: px(area.x + area.w), y: px(area.y + area.h) }];
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut corners[0]);
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut corners[1]);
            }
            (RECT { left: corners[0].x, top: corners[0].y, right: corners[1].x, bottom: corners[1].y }, crate::station::run::Lands::Send)
        });
        crate::station::run::shows_at(self.hwnd, areas.into_iter().collect());
    }

    /// The wheel turned `delta` over the pane: scrolled, where it can be. Whether it was over it.
    pub(super) fn send_wheel(&mut self, delta: i16) -> bool {
        let over = self.page == Page::Nearby && matches!((self.send.area, self.pointer), (Some(area), Some((x, y))) if x >= area.x && x < area.x + area.w && y >= area.y && y < area.y + area.h);
        if over {
            self.send.scroll_to = (self.send.scroll_to - delta as f32 / 120.0 * WHEEL).clamp(0.0, self.send.most);
            self.next_frame = Instant::now();
        }
        over
    }

    /// Something dragged over the pane (`told`: 1 over it, 0 gone, 2 let go there: see `SEND_DRAGGED`).
    pub(super) fn send_dragged(&mut self, told: usize) {
        self.send.over = told == 1;
        self.next_frame = Instant::now();
    }
}

/// Where the caret at `at` in `text` laid out as `layout` is drawn: its left, its top, how tall. After a newline that
/// ends the words, at the start of the line under it (where DirectWrite puts it at the end of the newline's line).
fn words_caret(layout: &IDWriteTextLayout, text: &[u16], at: usize) -> (f32, f32, f32) {
    if at > 0 && at == text.len() && text[at - 1] == u16::from(b'\n') {
        let (_, top, tall) = crate::ui::typing::caret_at(layout, at - 1);
        return (0.0, top + tall, tall);
    }
    crate::ui::typing::caret_at(layout, at)
}

/// `text` in `font` and `color` centred across `width` from `x`, and on `cy` (cut short where it is wider).
#[allow(clippy::too_many_arguments)]
fn across(frame: &Frame, text: &str, font: Font, color: Color, x: f32, cy: f32, width: f32) {
    let w = frame.gfx.measure(text, font).min(width);
    text_centred(frame, text, font, color, x + (width - w) / 2.0, cy, w + 1.0, Align::Start);
}

/// For pictures: the pane with `paths` and `words` chosen (folders measured at once), and sendings to the devices of
/// these fingerprints going as said (see `nearby::pretend_sendings`).
#[cfg(all(test, feature = "studio"))]
pub(super) fn pretend(ui: &mut Ui, paths: Vec<std::path::PathBuf>, words: &str, sendings: Vec<(&str, Sending)>) {
    ui.send = Pane::default();
    ui.send.add_paths(paths);
    ui.send.add_words(words.to_string());
    for chosen in &mut ui.send.chosen {
        if let (None, Content::Files(paths)) = (chosen.size, &chosen.content) {
            chosen.size = Some(folder_size(&paths[0]));
        }
    }
    let mut told = std::collections::HashMap::new();
    for (to, state) in sendings {
        let job = crate::nearby::job();
        ui.send.jobs.push(Job { to: to.to_string(), job, over_at: None });
        told.insert(job, state);
    }
    crate::nearby::pretend_sendings(told);
}

/// The box an address is written in says its words in (what went wrong first, bold).
fn adder_font(bold: bool) -> Font {
    Font::new(Family::Segoe, 12.5, if bold { 600.0 } else { 400.0 })
}

/// For pictures: the box an address is written in, `written` in it, as `case` is: "writing" (written in), "trying"
/// (tried, not yet told), "unreachable" (nothing answered), "listed" (the device listed already, its card `ring`
/// ringing); or, "added", closed, the card of `ring` opening and ringing as it was just added.
#[cfg(all(test, feature = "studio"))]
pub(super) fn pretend_adding(ui: &mut Ui, written: &str, case: &str, ring: &str) {
    let now = Instant::now();
    ui.end_rename(false);
    ui.send.adder = Some(Adder { written: written.into(), job: None, said: None });
    match case {
        "writing" => {
            ui.begin_naming(Named::Address, written, ADDRESS_MOST);
            if let Some(renaming) = ui.renaming.as_mut() {
                renaming.typing.go(renaming.typing.text.len(), false);
            }
        }
        "trying" => ui.send.adder.as_mut().unwrap().job = Some(u64::MAX),
        "unreachable" => ui.send.adder.as_mut().unwrap().said = Some(AdderSaid::Unreachable(written.into())),
        "listed" => {
            ui.send.adder.as_mut().unwrap().said = Some(AdderSaid::Listed);
            ui.send.ring = Some((ring.into(), now));
        }
        _ => {
            ui.send.adder = None;
            ui.send.ring = Some((ring.into(), now));
            ui.animate(format!("send-card:{}", ring.to_ascii_lowercase()), 0.0, SLIDE, now, true);
        }
    }
}
