//! The notice at the screen's edge for nearby transfer (see `docs/nearby.md`): a device asking to send is asked about
//! there (its name, what it sends, Accept and Decline, and, for a device that showed its certificate, whether its
//! files are taken from now on without asking); a device sent to that asks for a PIN is given it there (written in a
//! box that takes the keys at once: Enter sends it, Escape cancels the sending, one turned down shakes the box); and
//! while no panel is up, what comes is told as it comes, and what came by its picture. Pressed then, the panel opens
//! where the station is, and the picture is carried onto its face there.
//!
//! A plate drawn as the panel's skin draws its plates (see `menu::sheet`: on glass and Windows 11, over the screen
//! frosted as a menu is), slid out of the edge of the pointer's screen that opens the workbench, in a window of the
//! panel's thread. What came goes back in after a while, held while the
//! pointer is on it. Nothing of it is shown while a game is in front: a device asking meanwhile is asked once the game
//! is left (it waits a minute for its answer).

use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_LAYER_PARAMETERS1;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_ESCAPE, VK_RETURN};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::WindowsAndMessaging::{MSG, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};
use windows_numerics::Matrix3x2;

use super::canvas::{Align, Canvas, Font, Point};
use super::gfx::{self, Frame, Gfx};
use super::glass::{Pane, Sheet};
use super::icons::Icon;
use super::life::{Lives, Showing};
use super::text::Lang;
use super::theme::{Skin, Theme};
use super::typing::{Edit, Held, Lines, Typing};
use super::window::Window;
use crate::mouse::Contact;
use crate::nearby::{Asking, Offered, Receiving};
use crate::settings::{Edge, Part, Places};

/// Its plate's measures (DIPs): how wide, the room inside its edge, how far from the screen's edge, and the room round
/// it for its shadow (a menu's).
const WIDE: f32 = 288.0;
const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const ROOM: f32 = super::menu::SHADOW;
/// How far over the middle of a side edge its top stands (DIPs).
const ABOVE_MIDDLE: f32 = 60.0;
/// Its rows (DIPs): the device's, the picture's beside what is told, a file offered, the line saying how many more,
/// the box to trust the device, the buttons, the bar of what has come, and the space between them.
const HEAD: f32 = 34.0;
const THUMB: f32 = 48.0;
const FILE_ROW: f32 = 30.0;
const MORE_ROW: f32 = 20.0;
const TRUST_ROW: f32 = 20.0;
const BUTTON: f32 = 32.0;
const BAR: f32 = 4.0;
const SPACE: f32 = 10.0;
/// Words sent, as what came: the most lines of them shown beside their mark (the rest on the station), the room
/// between them and the row under them (where they came from, and the button that copies them), how tall that row is,
/// and the room round what is on the button.
const WORDS_LINES: u32 = 2;
const WORDS_GAP: f32 = 6.0;
const COPY_ROW: f32 = 26.0;
const COPY_PAD: f32 = 10.0;
/// How long words copied from it are told still, as "Copied" (held while the pointer is on it).
const COPIED_STAYS: Duration = Duration::from_millis(1200);
/// A PIN's box, the line under it (what is sent, or that the PIN was not right), the room before its words, the size of
/// its words and the room between them (spelled out, as a PIN is read); the most a PIN may hold (UTF-16 units).
const FIELD: f32 = 34.0;
const FIELD_LINE: f32 = 18.0;
const FIELD_PAD: f32 = 10.0;
const PIN_SIZE: f32 = 15.0;
const PIN_SPACING: f32 = 3.0;
const PIN_MOST: usize = 32;
/// The most files an asking lists, each on its row (the rest counted under them).
const LISTED: usize = 3;

/// How long it takes to slide out (as a page opens: `ENTER`) and back (as it leaves: `LEAVE`), and to carry the
/// picture onto the station (as a large thing moves, the panel coming out meanwhile). With Windows' animation effects
/// off, each fades where it is (see `lasting`).
const SLIDE_OUT: Duration = super::motion::LARGE;
const SLIDE_IN: Duration = super::motion::leaving(SLIDE_OUT);
const FLIGHT: Duration = super::motion::LARGE;

/// How long `lasts` takes (sliding out, back, or the picture carried off), faded where it is with Windows' animation
/// effects off (as a thing comes, or as it leaves: `going`).
fn lasting(lasts: Duration, going: bool) -> Duration {
    match (super::motion::reduced(), going) {
        (false, _) => lasts,
        (true, false) => super::motion::REDUCED,
        (true, true) => super::motion::leaving(super::motion::REDUCED),
    }
}
/// How long what came is told before it goes back (held while the pointer is on it), and how long after it came it may
/// still be told (it came while a panel was up, or a game was in front: no longer news after that).
const STAYS: Duration = Duration::from_secs(4);
const FRESH: Duration = Duration::from_secs(10);
/// How long what came is told still after its picture was dragged off it into a program that took it.
const GIVEN_STAYS: Duration = Duration::from_millis(1200);
/// How often it looks whether the pointer is still on it, while that holds it.
const LOOK_EVERY: Duration = Duration::from_millis(120);

/// What it says.
#[derive(Clone, Debug, PartialEq)]
enum Says {
    /// A device asks whether it may send.
    Ask(Asking),
    /// What a device sends, as it comes.
    Coming(Receiving),
    /// What came (the thing `id` on the station), from whom, and what it is.
    Came { id: u64, from: String, kind: Option<String>, got: Got },
    /// The device of sending `job` asks for a PIN: what it calls itself, what is sent (said), and how many PINs given it
    /// turned down.
    Pin { job: u64, to: String, what: String, tried: u32 },
    /// A Glance PC asks to pair (see `pcs`): what pairing lets the two do, as many lines of it as are shown and how tall
    /// they are (DIPs), and the digits to compare.
    Pair { asked: crate::pcs::PairAsked, told: String, tall: f32 },
}

/// What came from a device: files (how many, and whether all are pictures), or words sent as a message.
#[derive(Clone, Debug, PartialEq)]
enum Got {
    Files { count: usize, pictures: bool },
    /// Folders sent (each with what is in it).
    Folders { count: usize },
    /// Folders and files sent together.
    Items { count: usize },
    /// Words: whether they are a web address alone, as much of them as is shown (`WORDS_LINES` lines at most, see
    /// `shown_words`), and how tall that is (DIPs).
    Words { link: bool, shown: String, tall: f32 },
}

/// A part of it a press does something on.
/// What of it the pointer is on, and how lit each part is as it comes and goes, how large as it is pressed.
#[derive(Clone, Copy)]
struct Under<'a> {
    over: Option<Spot>,
    lights: &'a super::motion::Lights<Spot>,
}

impl Under<'_> {
    fn lit(&self, spot: Spot) -> f32 {
        self.lights.lit(&spot, self.over == Some(spot))
    }

    fn pressed(&self, spot: Spot) -> f32 {
        self.lights.pressed(&spot)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    /// The whole of it (what comes, what came): the panel opened there.
    Body,
    Trust,
    Decline,
    Accept,
    /// The box a PIN is written in.
    Field,
    /// The button that copies words that came.
    Copy,
}

/// What it asks of the panel's thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// The panel opened at `edge` of the screen `at` is on, along it at `at`.
    Open { edge: Edge, at: POINT },
}

/// Where it stands: its screen, the edge it slides out of, its plate at rest (physical px) and its window (its plate,
/// with room for its shadow, and on to the screen's edge, which it slides out of).
#[derive(Clone, Copy, PartialEq)]
struct Place {
    contact: Contact,
    edge: Edge,
    plate: RECT,
    window: RECT,
    /// The line it slides out of, where that is not its screen's edge: the side of a panel up there.
    line: Option<i32>,
}

/// The picture of what came carried onto its face on the station: from where its picture was in the notice (physical
/// px), the thing it is, since when, and where it lands (as the panel draws it: found once it is drawn).
struct Flight {
    from: RECT,
    id: u64,
    got: Got,
    began: Instant,
    to: Option<RECT>,
}

/// Its window, what it draws with there (over the screen frosted where the look it was made for frosts what is
/// behind: see `menu::Drawn`), and its being shown on that device (see `life`).
struct Drawn {
    window: Window,
    gfx: Rc<Gfx>,
    surface: Option<(super::menu::Drawn, super::menu::Look)>,
    showing: Option<Showing>,
    /// Where its window is put: moved only once it is drawn for where it goes (see `Notice::draw`).
    placed: Option<RECT>,
}

impl Drawn {
    /// What it draws with, made for `look` (anew where it was made for another, its skin since changed): taken out
    /// of it while it is drawn.
    fn take_surface(&mut self, look: super::menu::Look) -> windows::core::Result<(super::menu::Drawn, super::menu::Look)> {
        match self.surface.take().filter(|(_, made)| *made == look) {
            Some(made) => Ok(made),
            None => super::menu::Drawn::new(&self.gfx, self.window.hwnd, look).map(|made| (made, look)),
        }
    }
}

/// Draws one frame on `surface`, `size` (physical px) at `scale`: what `paint` draws (told whether it is over the
/// screen frosted), over the screen frosted where `pane` is.
fn draw_on(surface: &mut super::menu::Drawn, gfx: &Rc<Gfx>, size: (u32, u32), scale: f32, pane: Option<Pane>, paint: impl FnOnce(&Frame, bool)) -> windows::core::Result<()> {
    match surface {
        super::menu::Drawn::Plain(surface) => surface.draw(gfx, size, scale, |frame| paint(frame, false)),
        super::menu::Drawn::Frosted(frosted) => {
            let mut paint = Some(paint);
            frosted.draw_sheets(gfx, size, scale, &[Sheet { pane, reach: (0, 0, size.0, size.1) }], |_, frame| {
                if let Some(paint) = paint.take() {
                    paint(frame, true);
                }
            })
        }
    }
}

impl Lives for Drawn {
    fn device(&self) -> &Rc<Gfx> {
        &self.gfx
    }

    fn showing(&mut self) -> &mut Option<Showing> {
        &mut self.showing
    }

    fn let_go_of_shown(&mut self) {
        match &mut self.surface {
            Some((super::menu::Drawn::Plain(surface), _)) => surface.release(&self.gfx),
            Some((super::menu::Drawn::Frosted(frosted), _)) => frosted.release(),
            None => {}
        }
    }

    fn let_go_of_kept(&mut self) {
        self.surface = None;
    }
}

/// A PIN being written for sending `job` (whose device asks for it): what is written, how many PINs the device turned
/// down as last told (one more turned down shakes the box), whether the one given is being tried, since when the caret
/// shows (it blinks from then), since when the box shakes, and whether the notice has taken the keys for it.
struct Written {
    job: u64,
    typing: Typing,
    tried: u32,
    trying: bool,
    blink: Instant,
    shaken: Option<Instant>,
    keys: bool,
}

/// A PIN's box as it is drawn: what is written, whether it has the keys and the caret shows, how far the box is shaken
/// aside (DIPs), and whether the PIN given is being tried.
struct Field<'a> {
    typing: &'a Typing,
    keys: bool,
    caret: bool,
    shaken: f32,
    trying: bool,
}

/// What the panel's thread knows as the notice looks again (see `Peek::tick`).
pub struct Seen<'a> {
    /// Whether a panel is up.
    pub panel_up: bool,
    /// Whether a game is in front (asked only while something would be told).
    pub game: &'a dyn Fn() -> bool,
    /// Where the face of the thing on the station `id` is drawn on a panel up, on the screen (physical px).
    pub face: &'a dyn Fn(u64) -> Option<RECT>,
    /// The panels up at an edge: each one's screen, its edge, and where it is (physical px).
    pub panels: &'a [(RECT, Edge, RECT)],
}

/// The notice: made once something is first told, kept while Glance runs.
#[derive(Default)]
pub struct Peek {
    drawn: Option<Drawn>,
    /// What it tells now, and what its plate shows (what it told, while it slides back in).
    says: Option<Says>,
    plate: Option<Says>,
    place: Option<Place>,
    /// How far out it is (0: in the edge, 1: out), and where it is going: out, from where it was, since when.
    out: f32,
    sliding: Option<(f32, bool, Instant)>,
    /// What came last that was looked at (its moment, as the station has it): each is told once.
    told: Option<Instant>,
    /// When what came goes back in (none: it stays, as an asking does).
    until: Option<Instant>,
    /// The asking it shows and whether its device is to be trusted (the box ticked).
    trust: (u64, bool),
    pressed: Option<Spot>,
    over: Option<Spot>,
    /// How lit what the pointer is over, or just left, is, and how large what it holds down is drawn (see
    /// `motion::Lights`): whether any was on its way still as it was last drawn.
    lights: super::motion::Lights<Spot>,
    lighting: bool,
    /// The presses in the PIN's box, to tell a double one.
    clicks: super::keys::Clicks,
    /// Where what came was pressed (physical px), while it is: moved far enough, its picture is dragged off it into
    /// another program as the station's things are (see `lift`).
    held: Option<POINT>,
    /// The picture dragged off it, while it is carried: the drag's number and the thing it is (see `station::drag`).
    lifting: Option<(u64, u64)>,
    /// Its picture's room drawn empty (the picture carried), as last drawn.
    away: bool,
    /// The words that came were copied from it (it says so till it goes).
    copied: bool,
    /// What its picture draws, as last drawn (DIPs from the picture's corner): what is carried as it is dragged off.
    face: Vec<super::morph::Part>,
    /// Its parts a press does something on, as last drawn (DIPs, from its plate's corner).
    spots: Vec<(f32, f32, f32, f32, Spot)>,
    flight: Option<Flight>,
    /// The PIN being written, while one is asked for, and where in its box each place between its characters is, as
    /// last drawn (UTF-16 units into it, DIPs from its plate's corner).
    written: Option<Written>,
    places: Vec<(usize, f32)>,
    /// Drawn again on the next look: what it shows changed, or its picture was not yet made.
    stale: bool,
    /// What it said giving way to what it says now, out, where it says another thing (see `motion::Swap`): told apart
    /// by the number each was given as it was told, the last told's `told_as`. What it said before is in `said`, while
    /// it shows.
    swap: Option<super::motion::Swap<u64>>,
    told_as: u64,
    said: Vec<(u64, Says)>,
    /// How tall its plate is drawn (DIPs), on its way to its height for what it says now, while it is.
    tall: Option<super::motion::Transition>,
}

impl Peek {
    /// Whether `hwnd` is its window.
    pub fn owns(&self, hwnd: windows::Win32::Foundation::HWND) -> bool {
        self.drawn.as_ref().is_some_and(|drawn| drawn.window.hwnd == hwnd)
    }

    /// Looks again at what is to be told and draws it as it goes: what is asked, what comes, what came. When it wants
    /// to look again (none: only as it is woken).
    pub fn tick(&mut self, now: Instant, seen: &Seen) -> Option<Duration> {
        if self.flight.is_some() {
            return self.fly(now, seen);
        }
        let wanted = self.wanted(now, seen);
        if wanted != self.says {
            self.change(wanted, now, seen.panels);
        }
        // Sliding out or back in.
        let mut due = None;
        if let Some((from, out, since)) = self.sliding {
            let lasts = lasting(if out { SLIDE_OUT } else { SLIDE_IN }, !out);
            let t = (now.saturating_duration_since(since).as_secs_f32() / lasts.as_secs_f32()).min(1.0);
            let eased = if out { super::motion::ENTER.at(t) } else { super::motion::LEAVE.at(t) };
            self.out = from + (if out { 1.0 } else { 0.0 } - from) * eased;
            self.stale = true;
            if t >= 1.0 {
                self.sliding = None;
                if !out {
                    self.hide();
                }
            } else {
                due = Some(Duration::ZERO);
            }
        }
        // Its picture carried off it: its room empty meanwhile. Put back, what came is told a while yet (a little, where
        // a program took it).
        if let Some((drag, id)) = self.lifting {
            let away = crate::ui::view::away_tiles().contains(&crate::ui::view::Hit::Shelf(id));
            let shown = matches!(self.plate, Some(Says::Came { id: shown, .. }) if shown == id);
            if (away && shown) != self.away {
                self.away = away && shown;
                self.stale = true;
            }
            if !away {
                let going = crate::station::drag::going();
                let taken = going.drag == drag && going.ended == Some(crate::station::drag::Dragged::Taken);
                self.lifting = None;
                if self.until.is_some() {
                    self.until = Some(now + if taken { GIVEN_STAYS } else { STAYS });
                }
            }
        }
        // What came going back in its time, but while the pointer is on it, or it is pressed, or its picture carried.
        if let (Some(until), None) = (self.until, self.sliding) {
            if self.pointer_on() || self.held.is_some() || self.lifting.is_some() {
                self.until = Some(until.max(now + LOOK_EVERY));
            }
            match self.until {
                Some(until) if until <= now => {
                    self.until = None;
                    self.says = None;
                    self.slide(false, now);
                    due = Some(Duration::ZERO);
                }
                Some(until) => due = Some(until - now),
                None => {}
            }
        }
        // A PIN's box: its caret blinking while the keys are its, and shaking as one in it was turned down.
        if let Some(written) = self.written.as_mut().filter(|_| self.sliding.is_none()) {
            if written.shaken.is_some_and(|shaken| now.saturating_duration_since(shaken) >= super::motion::SHAKE) {
                written.shaken = None;
            }
            let every = caret_blink();
            let soon = if written.shaken.is_some() {
                Duration::ZERO
            } else {
                let shown = now.saturating_duration_since(written.blink).as_millis() % every.as_millis().max(1);
                every - Duration::from_millis(shown as u64)
            };
            self.stale = true;
            due = Some(due.map_or(soon, |due: Duration| due.min(soon)));
        }
        // Lit as the pointer is on a part of it: looked at again till it leaves (no message says it has).
        if self.over.is_some() {
            if !self.pointer_on() {
                self.over = None;
                self.stale = true;
            } else {
                due = Some(due.map_or(LOOK_EVERY, |due: Duration| due.min(LOOK_EVERY)));
            }
        }
        // What it said giving way to what it says, its plate moving to its height: drawn each frame till both are done.
        if self.swap.is_some() || self.tall.is_some() {
            let swapping = self.swap.as_ref().is_some_and(|swap| swap.at(now).is_some());
            let moving = self.tall.as_ref().is_some_and(|tall| !tall.done(now));
            if swapping || moving {
                due = Some(Duration::ZERO);
            } else {
                self.rest();
            }
            self.stale = true;
        }
        if self.lighting {
            self.stale = true;
        }
        if self.stale && self.plate.is_some() {
            self.stale = false;
            let whole = self.draw();
            if self.lighting {
                due = Some(Duration::ZERO);
            }
            if !whole {
                // (Its picture still being made: told as it is, and looked at again meanwhile.)
                self.stale = true;
                due = Some(due.map_or(LOOK_EVERY, |due: Duration| due.min(LOOK_EVERY)));
            }
        }
        due
    }

    /// What is to be told now: the first asking (but over a game); else, no panel up, what comes, or what came lately
    /// and was not told; nothing while a game is in front.
    fn wanted(&mut self, now: Instant, seen: &Seen) -> Option<Says> {
        let nearby = crate::nearby::shown();
        let station = crate::station::run::shown();
        let came = station.arrived.as_ref().filter(|(_, at)| self.told.is_none_or(|told| *at > told)).cloned();
        let notice = crate::app().settings.lock().unwrap().nearby_notice;
        // (A device sent to asking for a PIN: the earliest sending's first.)
        let pin = nearby.sendings.iter().filter_map(|(job, sending)| if let crate::nearby::Sending::Pin { tried } = sending { Some((*job, *tried)) } else { None }).min_by_key(|(job, _)| *job);
        let lang = look().2;
        // (A PC asking to pair first: it is asked for a minute only.)
        let wanted = if let Some(asked) = nearby.pair_asks.first() {
            pair_said(asked, lang)
        } else if let Some(asking) = nearby.asks.first() {
            Some(Says::Ask(asking.clone()))
        } else if let Some((job, tried)) = pin {
            let outgoing = nearby.outgoing.get(&job);
            let to = outgoing.map(|outgoing| outgoing.to.clone()).filter(|to| !to.is_empty()).unwrap_or_else(|| lang.pick("对方", "The device").to_string());
            let what = outgoing.map(|outgoing| sent_said(outgoing, lang)).unwrap_or_default();
            Some(Says::Pin { job, to, what, tried })
        } else if !notice || seen.panel_up {
            None
        } else if let Some(receiving) = nearby.receiving {
            Some(Says::Coming(receiving))
        } else if let Some((ids, _)) = came.as_ref().filter(|(_, at)| now.saturating_duration_since(*at) < FRESH) {
            ids.last().and_then(|id| came_of(&station.items, *id))
        } else {
            // What it told, while it is told still (it goes in its time).
            self.says.clone().filter(|says| matches!(says, Says::Came { .. }) && self.until.is_some())
        };
        // (What came, looked at: told now, or not at all, a panel up or a game in front.)
        if let Some((_, at)) = came {
            self.told = Some(at);
        }
        wanted.filter(|_| !(seen.game)())
    }

    /// It says `wanted` from now: out of the edge where it was not out (beside the panel up there, if one is: of
    /// `panels`), sized and placed again for it, or back in.
    fn change(&mut self, wanted: Option<Says>, now: Instant, panels: &[(RECT, Edge, RECT)]) {
        let was = std::mem::replace(&mut self.says, wanted.clone());
        // (What was pressed to be dragged off, let go of as another thing is told: dragged on, it would carry that.)
        if !self.plate.as_ref().zip(wanted.as_ref()).is_some_and(|(shown, wanted)| same_telling(shown, wanted)) {
            self.let_go_of_press();
        }
        self.unpress();
        self.copied = false;
        self.stale = true;
        // A PIN asked for: written in a box of its own (kept as more of them are turned down, which shakes it); none
        // asked for now, the keys given back.
        match &wanted {
            Some(Says::Pin { job, tried, .. }) => match self.written.as_mut().filter(|written| written.job == *job) {
                Some(written) => {
                    if *tried > written.tried {
                        written.tried = *tried;
                        written.trying = false;
                        written.shaken = Some(now);
                        written.typing.go(0, false);
                        written.typing.go(written.typing.text.len(), true);
                        written.blink = now;
                    }
                }
                None => {
                    self.let_go_of_keys();
                    self.written = Some(Written { job: *job, typing: Typing::secret(PIN_MOST), tried: *tried, trying: false, blink: now, shaken: None, keys: false });
                }
            },
            _ => self.let_go_of_keys(),
        }
        let Some(says) = wanted else {
            self.until = None;
            if was.is_some() {
                self.slide(false, now);
            }
            return;
        };
        if let Says::Ask(asking) = &says {
            if self.trust.0 != asking.id {
                self.trust = (asking.id, false);
            }
        }
        self.until = matches!(says, Says::Came { .. }).then(|| now + SLIDE_OUT + STAYS);
        let size = (WIDE, tall(&says));
        // (Out already: where it is, resized; else where the pointer is, sliding out.)
        let out = was.is_some() && self.sliding.is_none_or(|(_, out, _)| out);
        let place = match self.place.filter(|_| out) {
            Some(place) => Some(placed(place.contact, place.edge, size, place.line)),
            None => where_now().map(|(contact, edge)| placed(contact, edge, size, beside(panels, contact.monitor, edge))),
        };
        let Some(place) = place else { return };
        self.place = Some(place);
        if !self.make(place) {
            self.says = None;
            return;
        }
        // Out already, saying another thing: what it said goes and what it says now comes in, as content gives way to
        // content (see `motion::Swap`), its plate moving to its height meanwhile (at once with Windows' animation
        // effects off: a move). Coming out, it is what it says from the first.
        match self.plate.take().filter(|_| out) {
            Some(said) => {
                if !same_telling(&said, &says) {
                    let before = self.told_as;
                    self.told_as += 1;
                    let swap = super::motion::Swap::after(self.swap.as_ref(), before, self.told_as, now);
                    self.said.push((before, said.clone()));
                    let going = match swap.at(now) {
                        Some(super::motion::Swapping::Out { from, .. } | super::motion::Swapping::In { from, .. }) => Some(from),
                        None => None,
                    };
                    self.said.retain(|(told, _)| Some(*told) == going);
                    self.swap = Some(swap);
                }
                let mut height = self.tall.take().unwrap_or_else(|| super::motion::Transition::settled(tall(&said)));
                if super::motion::reduced() {
                    height.jump(size.1);
                } else {
                    let (rise, fall) = super::motion::opening();
                    height.toward(size.1, now, rise, fall);
                }
                self.tall = Some(height);
            }
            None => self.rest(),
        }
        self.plate = Some(says);
        if !out {
            self.slide(true, now);
        }
    }

    /// What it shows at rest: what it says alone, its plate as tall as that.
    fn rest(&mut self) {
        self.swap = None;
        self.said.clear();
        self.tall = None;
    }

    /// Its window made (once), on the device for its screen, to be placed at `place` as it is drawn there (see `draw`):
    /// whether it is there to draw on.
    fn make(&mut self, place: Place) -> bool {
        let Ok(gfx) = gfx::for_area(place.window) else { return false };
        if self.drawn.is_none() {
            // (One the compositor draws what is behind into, for the skins that frost it: a layered one it does not.)
            let Ok(window) = Window::see_through() else { return false };
            self.drawn = Some(Drawn { window, gfx: gfx.clone(), surface: None, showing: None, placed: None });
        }
        let drawn = self.drawn.as_mut().unwrap();
        // (What it drew with on another device goes with it: see `life`.)
        if !Rc::ptr_eq(&drawn.gfx, &gfx) {
            drawn.gone();
            drawn.gfx = gfx;
        }
        true
    }

    /// The PIN's box gone, the keys it took given back.
    fn let_go_of_keys(&mut self) {
        if let Some(written) = self.written.take() {
            if written.keys {
                if let Some(drawn) = self.drawn.as_ref() {
                    drawn.window.take_keys(false);
                }
            }
        }
        self.places.clear();
    }

    /// Slides out (`out`) or back in, from where it is now.
    fn slide(&mut self, out: bool, now: Instant) {
        self.sliding = Some((self.out, out, now));
        self.stale = true;
    }

    /// Hidden, in the edge, saying nothing.
    fn hide(&mut self) {
        self.says = None;
        self.plate = None;
        self.rest();
        self.out = 0.0;
        self.over = None;
        self.let_go_of_press();
        self.unpress();
        self.away = false;
        self.copied = false;
        if let Some(drawn) = self.drawn.as_mut() {
            drawn.window.hide();
            drawn.hidden();
        }
    }

    /// Whether the pointer is on its plate.
    fn pointer_on(&self) -> bool {
        let (Some(place), Some(at)) = (self.place, crate::mouse::cursor_position()) else { return false };
        (place.plate.left..place.plate.right).contains(&at.x) && (place.plate.top..place.plate.bottom).contains(&at.y)
    }

    /// A message of its window: the pointer moved over it, a press on it and let go. What the panel's thread is to do.
    pub fn handle(&mut self, msg: &MSG, now: Instant) -> Option<Act> {
        match msg.message {
            WM_KEYDOWN => {
                self.key(VIRTUAL_KEY(msg.wParam.0 as u16), now);
                return None;
            }
            WM_CHAR => {
                let unit = msg.wParam.0 as u16;
                // (What keys with Ctrl and the like give is no character to write.)
                if unit >= 0x20 && unit != 0x7F {
                    self.write(&[unit], now);
                }
                return None;
            }
            _ => {}
        }
        let at = self.on_plate(msg.lParam);
        match msg.message {
            WM_MOUSEMOVE => {
                if let (Some(Spot::Field), Some((x, _)), true) = (self.pressed, at, msg.wParam.0 & MK_LBUTTON.0 as usize != 0) {
                    let place = self.pin_place(x);
                    if let Some(written) = self.written.as_mut() {
                        written.typing.drag(place);
                        written.blink = now;
                    }
                    self.stale = true;
                    return None;
                }
                let over = at.and_then(|at| self.spot_at(at));
                if over != self.over {
                    self.over = over;
                    self.stale = true;
                }
                // What came pressed and moved far enough: its picture dragged off it (the button still down: a press
                // whose letting go it did not hear is over).
                if let Some(from) = self.held {
                    if msg.wParam.0 & MK_LBUTTON.0 as usize == 0 {
                        self.let_go_of_press();
                    } else if crate::mouse::cursor_position().is_some_and(|now| crate::station::run::drag_begins(from, now)) {
                        self.lift(from);
                    }
                }
                None
            }
            WM_LBUTTONDOWN => {
                self.pressed = at.and_then(|at| self.spot_at(at));
                self.stale = true;
                // What came, pressed: drawn in a little, the pointer kept as it moves off it (its picture may be
                // dragged off).
                if self.pressed == Some(Spot::Body) && matches!(self.plate, Some(Says::Came { .. })) && self.lifting.is_none() {
                    self.held = crate::mouse::cursor_position();
                    if let Some(drawn) = self.drawn.as_ref() {
                        unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(drawn.window.hwnd) };
                    }
                    self.stale = true;
                }
                // In the PIN's box: the caret where it was pressed, the keys taken again where they were given away.
                if let (Some(Spot::Field), Some((x, _))) = (self.pressed, at) {
                    let place = self.pin_place(x);
                    let twice = self.clicks.press(windows::Win32::Foundation::POINT { x: msg.lParam.0 as i16 as i32, y: (msg.lParam.0 >> 16) as i16 as i32 }) == WM_LBUTTONDBLCLK;
                    if let Some(written) = self.written.as_mut() {
                        written.typing.press(place, Held::now().shift, twice);
                        written.blink = now;
                    }
                    self.take_keys();
                    // (Held, chosen from there as it moves, wherever it goes.)
                    if let Some(drawn) = self.drawn.as_ref() {
                        unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(drawn.window.hwnd) };
                    }
                    self.stale = true;
                }
                None
            }
            WM_LBUTTONUP => {
                self.let_go_of_press();
                let pressed = self.unpress();
                self.stale |= pressed.is_some();
                let spot = at.and_then(|at| self.spot_at(at)).filter(|spot| Some(*spot) == pressed)?;
                self.pressed_on(spot, now)
            }
            _ => None,
        }
    }

    /// Where in the PIN being written a point `x` DIPs across its plate is, by where its characters were drawn.
    fn pin_place(&self, x: f32) -> super::typing::Place {
        let Some(written) = self.written.as_ref() else { return Default::default() };
        let last = self.places.last().map_or(0.0, |place| place.1);
        written.typing.place_across(x, |n| self.places.iter().find(|place| place.0 == n).map_or(last, |place| place.1))
    }

    /// A press on `spot` let go on it.
    fn pressed_on(&mut self, spot: Spot, now: Instant) -> Option<Act> {
        let says = self.says.clone()?;
        let place = self.place?;
        self.stale = true;
        match (spot, says) {
            (Spot::Trust, Says::Ask(_)) => {
                self.trust.1 = !self.trust.1;
                None
            }
            (Spot::Accept | Spot::Decline, Says::Ask(asking)) => {
                crate::nearby::answer(asking.id, spot == Spot::Accept, spot == Spot::Accept && asking.from.verified && self.trust.1);
                None
            }
            (Spot::Accept | Spot::Decline, Says::Pair { asked, .. }) => {
                crate::pcs::answer(&asked.id, spot == Spot::Accept);
                None
            }
            (Spot::Accept, Says::Pin { .. }) => {
                self.give_pin();
                None
            }
            (Spot::Decline, Says::Pin { job, .. }) => {
                crate::nearby::cancel(job);
                None
            }
            (Spot::Body, Says::Coming(_)) => {
                self.slide(false, now);
                self.says = None;
                Some(open_at(place))
            }
            (Spot::Body, Says::Came { id, got, .. }) => {
                // The picture carried off it onto the station's face, the panel opened under it.
                let thumb = self.thumb_on_screen(place);
                self.says = None;
                self.until = None;
                self.sliding = None;
                self.flight = Some(Flight { from: thumb, id, got, began: now, to: None });
                Some(open_at(place))
            }
            // Words that came copied, all of them, as the station copies them; said, and gone a little after.
            (Spot::Copy, Says::Came { id, got: Got::Words { .. }, .. }) => {
                crate::station::run::ask(crate::station::run::Ask::Copy(id));
                self.copied = true;
                if self.until.is_some() {
                    self.until = Some(now + COPIED_STAYS);
                }
                None
            }
            _ => None,
        }
    }

    /// What was pressed, pressed no more: the pointer let go of, where the PIN's box held it to choose in it.
    fn unpress(&mut self) -> Option<Spot> {
        let pressed = self.pressed.take();
        if let (Some(Spot::Field), Some(drawn)) = (pressed, self.drawn.as_ref()) {
            super::window::let_go_of_capture(drawn.window.hwnd);
        }
        pressed
    }

    /// What came no longer pressed: drawn as it was, the pointer let go of.
    fn let_go_of_press(&mut self) {
        if self.held.take().is_some() {
            if let Some(drawn) = self.drawn.as_ref() {
                super::window::let_go_of_capture(drawn.window.hwnd);
            }
            self.stale = true;
        }
    }

    /// What came, pressed at `from` (physical px) and moved far enough: its picture dragged off it into another
    /// program, as a thing on the station is (the station gives it, see `station::drag_off`), carried as it is drawn
    /// there (see `carry`), its room left empty; let go where nothing takes it, back into its room.
    fn lift(&mut self, from: POINT) {
        self.let_go_of_press();
        self.unpress();
        let (Some(Says::Came { id, .. }), Some(place), Some(drawn)) = (self.plate.clone(), self.place, self.drawn.as_ref()) else { return };
        if self.face.is_empty() {
            return;
        }
        let carried = vec![crate::ui::view::Hit::Shelf(id)];
        let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let Some(drag) = crate::station::drag_off(&carried, thread) else { return };
        let thumb = self.thumb_on_screen(place);
        let (skin, dark, _) = look();
        let tile = crate::carry::Tile { hit: crate::carry::Off::Tile(carried[0]), parts: self.face.clone(), home: None, size: (THUMB, THUMB), at: POINT { x: thumb.left, y: thumb.top } };
        let count = crate::station::select::landing(&carried);
        let carried = carried.into_iter().map(crate::carry::Off::Tile).collect();
        let lifted = crate::carry::Lifted { carried, count, drag, tiles: vec![tile], from, px: place.contact.scale, over: place.plate, window: drawn.window.hwnd, look: super::menu::Look::of(skin, dark) };
        crate::carry::begin(&drawn.gfx, lifted);
        self.lifting = Some((drag, id));
        self.away = true;
        self.stale = true;
    }

    /// The keys taken for the PIN's box (its window brought to the front with them), where they are not yet.
    fn take_keys(&mut self) {
        let (Some(written), Some(drawn)) = (self.written.as_mut(), self.drawn.as_ref()) else { return };
        if !written.keys {
            written.keys = true;
            drawn.window.take_keys(true);
            // (A PIN is no words to compose: no input method for it.)
            unsafe {
                let _ = windows::Win32::UI::Input::Ime::ImmAssociateContextEx(drawn.window.hwnd, windows::Win32::UI::Input::Ime::HIMC::default(), 0);
            }
        } else {
            drawn.window.focus();
        }
    }

    /// The PIN written given to the device that asked for it, where something is written and none is being tried.
    fn give_pin(&mut self) {
        let Some(written) = self.written.as_mut() else { return };
        let pin = written.typing.string();
        let pin = pin.trim();
        if written.trying || pin.is_empty() {
            return;
        }
        written.trying = crate::nearby::pin(written.job, pin);
        self.stale = true;
    }

    /// A key pressed while the PIN's box has the keys: the caret moved, a character taken away, all of it chosen, what
    /// is on the clipboard written; Enter gives the PIN, Escape cancels the sending.
    fn key(&mut self, key: VIRTUAL_KEY, now: Instant) {
        let Some(job) = self.written.as_ref().map(|written| written.job) else { return };
        let hwnd = self.drawn.as_ref().map(|drawn| drawn.window.hwnd).unwrap_or_default();
        match key {
            VK_RETURN => return self.give_pin(),
            VK_ESCAPE => {
                crate::nearby::cancel(job);
                return;
            }
            _ => {}
        }
        let held = Held::now();
        let Some(edit) = Edit::of(key, held) else { return };
        // (A PIN pasted is written without the spaces and breaks copied round it.)
        if edit == Edit::Paste {
            let text = crate::clipboard::text(hwnd).unwrap_or_default();
            let plain: Vec<u16> = text.trim().chars().filter(|c| !c.is_control()).collect::<String>().encode_utf16().collect();
            return self.write(&plain, now);
        }
        // (Tried, it stays as it was given.)
        let Some(written) = self.written.as_mut().filter(|written| !(written.trying && edit.writes())) else { return };
        super::typing::edit(hwnd, edit, held, Lines::One, &mut |change| change(&mut written.typing));
        written.blink = now;
        self.stale = true;
    }

    /// `units` written at the caret in the PIN's box (in place of what is chosen there).
    fn write(&mut self, units: &[u16], now: Instant) {
        let Some(written) = self.written.as_mut().filter(|written| !written.trying) else { return };
        written.typing.put(units);
        written.blink = now;
        self.stale = true;
    }

    /// Where a point of its window (`lparam`, physical px) is on its plate (DIPs from its corner, as it stands out).
    fn on_plate(&self, lparam: windows::Win32::Foundation::LPARAM) -> Option<(f32, f32)> {
        let place = self.place?;
        let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
        let scale = place.contact.scale;
        let (cx, cy) = (place.plate.left - place.window.left, place.plate.top - place.window.top);
        Some(((x - cx) as f32 / scale, (y - cy) as f32 / scale))
    }

    fn spot_at(&self, (x, y): (f32, f32)) -> Option<Spot> {
        self.spots.iter().rev().find(|(sx, sy, w, h, _)| x >= *sx && x < sx + w && y >= *sy && y < sy + h).map(|spot| spot.4)
    }

    /// Where its picture is on the screen (physical px), at rest.
    fn thumb_on_screen(&self, place: Place) -> RECT {
        let px = |dips: f32| (dips * place.contact.scale).round() as i32;
        let (left, top) = (place.plate.left + px(PAD), place.plate.top + px(PAD));
        RECT { left, top, right: left + px(THUMB), bottom: top + px(THUMB) }
    }

    /// Draws what it says, as far out as it is: whether it drew all of it (its picture made).
    fn draw(&mut self) -> bool {
        let (Some(says), Some(place)) = (self.plate.clone(), self.place) else { return true };
        let Some(drawn) = self.drawn.as_mut() else { return true };
        // (What is carried off it drawn back in its place as it draws: see `view::drawing_rooms`.)
        let _rooms = super::view::drawing_rooms(drawn.window.hwnd.0 as isize);
        let (skin, dark, lang) = look();
        let theme = Theme::new(skin, dark);
        let scale = place.contact.scale;
        let now = Instant::now();
        // (Its plate as tall as it is on its way to its height, in a window as large as the larger of the two: put
        // where it is drawn as it is, see below.)
        let target = tall(&says);
        let high = self.tall.as_ref().map_or(target, |tall| tall.value(now));
        let window = placed(place.contact, place.edge, (WIDE, high.max(target)), place.line).window;
        let shown = placed(place.contact, place.edge, (WIDE, high), place.line).plate;
        let size = ((window.right - window.left) as u32, (window.bottom - window.top) as u32);
        let corner = ((shown.left - window.left) as f32 / scale, (shown.top - window.top) as f32 / scale);
        // (Slid back by as much as it is not out, toward its edge, past which it is cut off; with Windows' animation
        // effects off, as clear as it is out, where it is.)
        let still = super::motion::reduced();
        let seen = if still { self.out.clamp(0.0, 1.0) } else { 1.0 };
        let back = if still { 0.0 } else { 1.0 - self.out } * match place.edge {
            Edge::Left => -((shown.right - window.left) as f32 / scale + ROOM),
            Edge::Right => (window.right - shown.left) as f32 / scale + ROOM,
            Edge::Top => -((shown.bottom - window.top) as f32 / scale + ROOM),
        };
        let (dx, dy) = if place.edge == Edge::Top { (0.0, back) } else { (back, 0.0) };
        let look = super::menu::Look::of(skin, dark);
        let Ok(mut surface) = drawn.take_surface(look) else { return true };
        drawn.shown();
        let mut whole = true;
        let mut spots = Vec::new();
        let mut places = Vec::new();
        let pressed = self.pressed.filter(|pressed| self.over == Some(*pressed));
        self.lighting = self.lights.light(now, self.over.as_ref(), pressed.as_ref());
        let (over, trust, away, copied) = (Under { over: self.over, lights: &self.lights }, self.trust.1, self.away, self.copied);
        // (Pressed to be dragged off: drawn in a little round its middle.)
        let held = if self.held.is_some() { super::view::PRESSED_IN } else { 1.0 };
        let plate = (WIDE, high);
        let mut face = Vec::new();
        // What it shows: what it said going, or what it says coming in after it, or that alone.
        let showing: Vec<Shown> = match self.swap.as_ref().and_then(|swap| swap.at(now)) {
            Some(super::motion::Swapping::Out { from, opacity }) => {
                self.said.iter().filter(|(told, _)| *told == from).map(|(_, said)| Shown { says: said, opacity, shift: 0.0, now: false }).collect()
            }
            Some(super::motion::Swapping::In { opacity, shift, .. }) => vec![Shown { says: &says, opacity, shift: shift * super::motion::SWAP_SHIFT, now: true }],
            None => vec![Shown { says: &says, opacity: 1.0, shift: 0.0, now: true }],
        };
        let field = self.written.as_ref().map(|written| Field {
            typing: &written.typing,
            keys: written.keys,
            caret: written.keys && (now.saturating_duration_since(written.blink).as_millis() / caret_blink().as_millis().max(1)).is_multiple_of(2),
            shaken: written.shaken.map_or(0.0, |shaken| super::motion::shaken(now.saturating_duration_since(shaken))),
            trying: written.trying,
        });
        let middle = (plate.0 / 2.0, plate.1 / 2.0);
        let placed = Matrix3x2::translation(-middle.0, -middle.1) * Matrix3x2::scale(held, held) * Matrix3x2::translation(corner.0 + dx + middle.0, corner.1 + dy + middle.1);
        let pane = Pane::placed(placed, (0.0, 0.0, plate.0, plate.1), super::menu::sheet_radius(look, true, plate.1), scale, seen);
        let done = draw_on(&mut surface.0, &drawn.gfx, size, scale, Some(pane), |frame, frosted| {
            let faded = seen < 1.0;
            if faded {
                let everything = D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX };
                unsafe { frame.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: everything, opacity: seen, ..Default::default() }, None) };
            }
            frame.place(placed);
            whole = paint_shown(frame, &theme, lang, high, &showing, (over, trust, away, copied), frosted, field.as_ref(), &mut spots, &mut places);
            frame.origin(0.0, 0.0);
            if faded {
                unsafe { frame.dc.PopLayer() };
            }
            // What its picture draws, kept to be carried as it is dragged off.
            if let (Says::Came { id, got, .. }, false) = (&says, away) {
                let recorder = super::morph::Recorder::new(frame, 1.0, (0.0, 0.0));
                paint_thumb(&recorder, &theme, *id, got, (0.0, 0.0, THUMB, THUMB), lang);
                face = recorder.parts();
            }
        });
        if let Err(error) = &done {
            if !gfx::failed("nearby notice", &drawn.gfx, Some(error)) {
                drawn.surface = Some(surface);
            }
            return true;
        }
        drawn.surface = Some(surface);
        self.spots = spots;
        self.places = places;
        if !face.is_empty() {
            self.face = face;
        }
        // (Moved there once drawn for there: moved as what it says changed and drawn on the next frame, it showed what
        // it said before, in a window as large as what it says now, for a frame.)
        if drawn.placed != Some(window) {
            drawn.window.place(window);
            drawn.placed = Some(window);
        }
        drawn.window.show();
        // (A PIN asked for: written at once, out, without a press first.)
        if self.written.as_ref().is_some_and(|written| !written.keys) && self.sliding.is_none_or(|(_, out, _)| out) {
            self.take_keys();
        }
        whole
    }

    /// The picture carried onto the station's face: from where it was in the notice to where the panel drew the face,
    /// followed as the panel comes out (it moves); landed, gone, the face coming in as it lands. Where no panel draws
    /// it, it fades where it is.
    fn fly(&mut self, now: Instant, seen: &Seen) -> Option<Duration> {
        let flight = self.flight.as_mut()?;
        let still = super::motion::reduced();
        let lasts = lasting(FLIGHT, true);
        let t = (now.saturating_duration_since(flight.began).as_secs_f32() / lasts.as_secs_f32()).min(1.0);
        if let Some(to) = (seen.face)(flight.id) {
            // (Found: its face kept from showing till the picture is nearly there, then coming in under it.)
            if flight.to.is_none() {
                let lands = flight.began + lasts;
                let comes = Duration::from_secs_f32(crate::station::run::ARRIVED_FOR.as_secs_f32() * 0.3);
                crate::station::run::ask(crate::station::run::Ask::Landing(vec![flight.id], lands.checked_sub(comes).unwrap_or(now).max(now)));
            }
            flight.to = Some(to);
        }
        let (id, got, from, to) = (flight.id, flight.got.clone(), flight.from, flight.to);
        if t >= 1.0 {
            self.flight = None;
            self.hide();
            return None;
        }
        let eased = super::motion::MOVE.at(t);
        let rect = match to.filter(|_| !still) {
            Some(to) => {
                let mix = |a: i32, b: i32| a + ((b - a) as f32 * eased).round() as i32;
                RECT { left: mix(from.left, to.left), top: mix(from.top, to.top), right: mix(from.right, to.right), bottom: mix(from.bottom, to.bottom) }
            }
            None => from,
        };
        // (Nowhere to land, or not moving with Windows' animation effects off: fading where it was, as a thing leaves.)
        let opacity = if to.is_some() && !still { 1.0 } else { 1.0 - super::motion::LEAVE.at(t) };
        let drawn = self.drawn.as_mut()?;
        let scale = self.place.map_or(1.0, |place| place.contact.scale);
        let size = ((rect.right - rect.left).max(1) as u32, (rect.bottom - rect.top).max(1) as u32);
        let (skin, dark, lang) = look();
        let Ok(mut surface) = drawn.take_surface(super::menu::Look::of(skin, dark)) else { return Some(Duration::ZERO) };
        let theme = Theme::new(skin, dark);
        let (w, h) = (size.0 as f32 / scale, size.1 as f32 / scale);
        // (Its picture alone, nothing of it frosted.)
        let done = draw_on(&mut surface.0, &drawn.gfx, size, scale, None, |frame, _| {
            let everything = D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX };
            let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: everything, opacity, ..Default::default() };
            unsafe { frame.dc.PushLayer(&layer, None) };
            paint_thumb(frame, &theme, id, &got, (0.0, 0.0, w, h), lang);
            unsafe { frame.dc.PopLayer() };
        });
        if done.is_ok() {
            drawn.surface = Some(surface);
            drawn.window.place(rect);
            drawn.placed = Some(rect);
            drawn.window.show();
        } else if !gfx::failed("nearby notice", &drawn.gfx, done.as_ref().err()) {
            drawn.surface = Some(surface);
        }
        Some(Duration::ZERO)
    }

    /// The screens changed: where it stands found again for what it says (its screen may be gone).
    pub fn screens_changed(&mut self) {
        if let (Some(says), Some(place)) = (self.plate.clone(), self.place) {
            let size = (WIDE, tall(&says));
            match crate::mouse::monitor_at(POINT { x: place.plate.left, y: place.plate.top }) {
                Some(contact) => {
                    let place = placed(contact, place.edge, size, None);
                    self.place = Some(place);
                    if self.make(place) {
                        self.stale = true;
                    }
                }
                None => self.hide(),
            }
        }
    }
}

/// What came, as the thing `id` on the station is, told (none: not on it, or not from a device).
fn came_of(items: &[crate::station::shelf::Item], id: u64) -> Option<Says> {
    use crate::station::shelf::What;
    let item = items.iter().find(|item| item.id == id)?;
    let from = item.from.as_ref()?;
    let got = match &item.what {
        What::Came { files } => {
            use crate::station::shelf::Entry;
            let entries = crate::station::shelf::entries(files);
            if entries.iter().all(|entry| matches!(entry, Entry::Folder { .. })) {
                Got::Folders { count: entries.len() }
            } else if entries.iter().all(|entry| matches!(entry, Entry::File(_))) {
                Got::Files { count: entries.len(), pictures: files.iter().all(|file| is_picture(&file.name)) }
            } else {
                Got::Items { count: entries.len() }
            }
        }
        // (Gone to the folder chosen for them: each file, and each folder sent, where it is.)
        What::Files { paths, .. } => {
            let folders = paths.iter().filter(|path| path.is_dir()).count();
            if folders == paths.len() {
                Got::Folders { count: folders }
            } else if folders == 0 {
                Got::Files { count: paths.len(), pictures: paths.iter().all(|path| is_picture(&path.to_string_lossy())) }
            } else {
                Got::Items { count: paths.len() }
            }
        }
        What::Link { .. } | What::Text { .. } | What::Saved { words: true, .. } => {
            // (Laid out as they are drawn: in the skin's words, as many lines as fit beside the mark.)
            let (link, words) = shown_words(&item.what)?;
            let (skin, dark, _) = look();
            let (shown, tall) = gfx::at_pointer().ok()?.wrapped_within(&words, Theme::new(skin, dark).body, WORDS_WIDE, WORDS_LINES);
            Got::Words { link, shown, tall }
        }
        _ => return None,
    };
    Some(Says::Came { id, from: from.alias.clone(), kind: from.kind.clone(), got })
}

/// A PC asking to pair, as the notice says it: what pairing lets the two do, in the skin's small words, as many lines as
/// it takes (`PAIR_LINES` at most).
fn pair_said(asked: &crate::pcs::PairAsked, lang: Lang) -> Option<Says> {
    let (skin, dark, _) = look();
    let (told, tall) = gfx::at_pointer().ok()?.wrapped_within(pair_told(lang), Theme::new(skin, dark).small, WIDE - 2.0 * PAD, PAIR_LINES);
    Some(Says::Pair { asked: asked.clone(), told, tall })
}

/// What pairing lets the two PCs do, as the notice of a PC asking says.
fn pair_told(lang: Lang) -> &'static str {
    lang.pick(
        "配对后，两台电脑可以互相查看读数和历史记录、搜索和取回文件、查看磁盘，互相发来的文件直接接收。确认下面的数字与那台电脑上显示的相同。",
        "Once paired, the two PCs can view each other's readings, history, files and drives, and accept each other's files automatically. Make sure that PC shows the same digits.",
    )
}

/// The most lines what pairing does is told in, and how tall the digits are written and their row.
const PAIR_LINES: u32 = 5;
const DIGITS: f32 = 26.0;
const DIGITS_ROW: f32 = 40.0;

/// How wide words that came are written beside their mark (DIPs).
const WORDS_WIDE: f32 = WIDE - 2.0 * PAD - THUMB - 12.0;
/// The most characters of words that came looked at to show (more never fit in `WORDS_LINES` lines).
const WORDS_LOOKED_AT: usize = 400;

/// Words that came, as the notice shows them: whether they are a web address alone, and they themselves, on one line
/// (the station's tile's way: a web address without its scheme or a last "/", text with each run of spaces and line
/// breaks one space), their start only (see `WORDS_LOOKED_AT`). Text too long to be kept on the shelf is read from its
/// file, as much of it as is shown. None for anything else (or such a file no longer there).
fn shown_words(what: &crate::station::shelf::What) -> Option<(bool, String)> {
    use crate::station::shelf::What;
    use std::io::Read;
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(WORDS_LOOKED_AT).collect::<String>();
    match what {
        What::Link { url } => Some((true, url.split("://").nth(1).unwrap_or(url).trim_end_matches('/').to_string())),
        What::Text { text } => Some((false, one_line(text))),
        What::Saved { file, words: true, .. } => {
            // (At most four bytes a character: its start cut where a character ends.)
            let mut start = Vec::new();
            std::fs::File::open(crate::station::folder::Folder::own().path(file)).ok()?.take(4 * WORDS_LOOKED_AT as u64).read_to_end(&mut start).ok()?;
            let whole = std::str::from_utf8(&start).map_or_else(|cut| cut.valid_up_to(), |_| start.len());
            Some((false, one_line(std::str::from_utf8(&start[..whole]).ok()?)))
        }
        _ => None,
    }
}

/// Whether a file named `name` is a picture, by its extension.
fn is_picture(name: &str) -> bool {
    let extension = std::path::Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "tif", "tiff", "avif", "jfif", "dng"].contains(&extension.as_str())
}

/// Whether what is offered is all pictures (by its type, else its name).
fn all_pictures(files: &[Offered]) -> bool {
    !files.is_empty() && files.iter().all(|file| file.kind.starts_with("image/") || is_picture(&file.name))
}

/// The skin, light or dark, and the language Glance is drawn in now.
fn look() -> (Skin, bool, Lang) {
    let settings = crate::app().settings.lock().unwrap();
    let pref = serde_json::from_value(settings.view["theme"].clone()).unwrap_or_default();
    (Skin::named(&settings.skin), super::theme::is_dark(pref, None), crate::update::language_in(&settings.view))
}

/// The screen the notice stands on (the pointer's) and the edge it slides out of there: the one that opens the
/// workbench (where the station is), else what a panel opened by hand opens at.
fn where_now() -> Option<(Contact, Edge)> {
    let at = crate::mouse::cursor_position()?;
    let contact = crate::mouse::monitor_at(at)?;
    let places = crate::app().controller.edges().places;
    Some((contact, edge_on(&places, crate::screens::id_of(contact.monitor).as_deref())))
}

/// Where the workbench opens now, from a notice or a notification: at the edge of the pointer's screen that holds it,
/// else at that of the first other screen that does; none where no edge does.
pub(crate) fn workbench_now() -> Option<(Contact, Edge)> {
    let places = crate::app().controller.edges().places;
    let here = crate::mouse::cursor_position().and_then(crate::mouse::monitor_at);
    let (monitor, edge) = workbench_on(&places, here.map(|contact| contact.monitor), &crate::screens::monitors(), crate::screens::id_of)?;
    let contact = match here {
        Some(contact) if contact.monitor == monitor => contact,
        _ => crate::mouse::monitor_at(POINT { x: (monitor.left + monitor.right) / 2, y: (monitor.top + monitor.bottom) / 2 })?,
    };
    Some((contact, edge))
}

/// Of the screens `monitors` (each named by `id_of`), `here` first (the pointer's), the first whose edge holds the
/// workbench as `places` have it, and that edge.
fn workbench_on(places: &Places, here: Option<RECT>, monitors: &[RECT], id_of: impl Fn(RECT) -> Option<String>) -> Option<(RECT, Edge)> {
    here.into_iter().chain(monitors.iter().copied().filter(|monitor| Some(*monitor) != here)).find_map(|monitor| {
        let id = id_of(monitor)?;
        places.holds(&id).iter().find(|hold| hold.part == Part::Workbench).map(|hold| (monitor, hold.edge))
    })
}

/// The edge of the screen named `screen` that opens the workbench, else the one a panel opened by hand opens at.
fn edge_on(places: &Places, screen: Option<&str>) -> Edge {
    screen
        .and_then(|screen| places.holds(screen).iter().find(|hold| hold.part == Part::Workbench).map(|hold| hold.edge))
        .unwrap_or_else(|| places.by_hand().0)
}

/// The line a notice at `edge` of the screen `monitor` slides out of where a panel is up there (of `panels`): the
/// panel's inner side.
fn beside(panels: &[(RECT, Edge, RECT)], monitor: RECT, edge: Edge) -> Option<i32> {
    let (.., panel) = panels.iter().find(|(on, at, _)| *on == monitor && *at == edge)?;
    Some(match edge {
        Edge::Left => panel.right,
        Edge::Right => panel.left,
        Edge::Top => panel.bottom,
    })
}

/// Where a plate `size` large (DIPs) stands on `contact`'s screen at `edge`: its plate away from the edge by `GAP` (from
/// `line`, where it is not the edge it slides out of: a panel's side), along it from `ABOVE_MIDDLE` over its middle,
/// whatever its height (it grows down as it says more: the top edge's, under it, in its middle); its window round it,
/// on to that line.
fn placed(contact: Contact, edge: Edge, (wide, tall): (f32, f32), line: Option<i32>) -> Place {
    let (work, scale) = (contact.work, contact.scale);
    let px = |dips: f32| (dips * scale).round() as i32;
    let (w, h, gap, room) = (px(wide), px(tall), px(GAP), px(ROOM));
    let from = line.unwrap_or(match edge {
        Edge::Left => work.left,
        Edge::Right => work.right,
        Edge::Top => work.top,
    });
    let (left, top) = match edge {
        Edge::Left => (from + gap, (work.top + work.bottom) / 2 - px(ABOVE_MIDDLE)),
        Edge::Right => (from - gap - w, (work.top + work.bottom) / 2 - px(ABOVE_MIDDLE)),
        Edge::Top => ((work.left + work.right - w) / 2, from + gap),
    };
    let plate = RECT { left, top, right: left + w, bottom: top + h };
    let mut window = RECT { left: left - room, top: top - room, right: left + w + room, bottom: top + h + room };
    match edge {
        Edge::Left => window.left = from,
        Edge::Right => window.right = from,
        Edge::Top => window.top = from,
    }
    Place { contact, edge, plate, window, line }
}

/// Whether `now` tells what `was` told, on: the same asking, what comes still coming, the same thing come, the same
/// sending's PIN, the same PC asking to pair (drawn again as it is, not given way to).
fn same_telling(was: &Says, now: &Says) -> bool {
    match (was, now) {
        (Says::Ask(was), Says::Ask(now)) => was.id == now.id,
        (Says::Coming(_), Says::Coming(_)) => true,
        (Says::Came { id: was, .. }, Says::Came { id: now, .. }) => was == now,
        (Says::Pin { job: was, .. }, Says::Pin { job: now, .. }) => was == now,
        (Says::Pair { asked: was, .. }, Says::Pair { asked: now, .. }) => was.id == now.id,
        _ => false,
    }
}

/// The panel opened where the notice stands: at its edge, along it at its middle.
fn open_at(place: Place) -> Act {
    let at = POINT { x: (place.plate.left + place.plate.right) / 2, y: (place.plate.top + place.plate.bottom) / 2 };
    let at = match place.edge {
        Edge::Left => POINT { x: place.contact.monitor.left, y: at.y },
        Edge::Right => POINT { x: place.contact.monitor.right - 1, y: at.y },
        Edge::Top => POINT { x: at.x, y: place.contact.monitor.top },
    };
    Act::Open { edge: place.edge, at }
}

/// How tall its plate is for `says` (DIPs).
fn tall(says: &Says) -> f32 {
    match says {
        Says::Ask(asking) => {
            let listed = asking.files.len().min(LISTED);
            let more = if asking.files.len() > LISTED { MORE_ROW } else { 0.0 };
            let trust = if asking.from.verified { TRUST_ROW + SPACE } else { 0.0 };
            PAD + HEAD + SPACE + listed as f32 * FILE_ROW + more + SPACE + trust + BUTTON + PAD
        }
        Says::Coming(_) => PAD + THUMB + SPACE + BAR + PAD,
        Says::Came { got: Got::Words { tall, .. }, .. } => PAD + (tall + WORDS_GAP + COPY_ROW).max(THUMB) + PAD,
        Says::Came { .. } => PAD + THUMB + PAD,
        Says::Pin { .. } => PAD + HEAD + SPACE + FIELD + FIELD_LINE + SPACE + BUTTON + PAD,
        Says::Pair { tall, .. } => PAD + HEAD + SPACE + tall + SPACE + DIGITS_ROW + SPACE + BUTTON + PAD,
    }
}

/// How long the caret shows, and is hidden, as it blinks (as Windows is set).
fn caret_blink() -> Duration {
    let blink = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() };
    // (Set not to blink: shown on, looked at now and then.)
    Duration::from_millis(if blink == 0 || blink == u32::MAX { 1000 } else { u64::from(blink) })
}

/// What a sending sends, said under a PIN's box: its file and how large it is, or how many files and how large all.
fn sent_said(outgoing: &crate::nearby::Outgoing, lang: Lang) -> String {
    let size = size_of_bytes(outgoing.bytes);
    if outgoing.files == 1 { format!("{} · {size}", outgoing.first) } else { format!("{} · {size}", counted(outgoing.files, false, lang)) }
}

/// How large `bytes` is, said.
fn size_of_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else if size < 10.0 { format!("{size:.1} {}", UNITS[unit]) } else { format!("{size:.0} {}", UNITS[unit]) }
}

/// How many files (all pictures: photos) there are, said.
fn counted(count: usize, pictures: bool, lang: Lang) -> String {
    match (lang, pictures) {
        (Lang::Zh, true) => format!("{count} 张照片"),
        (Lang::Zh, false) => format!("{count} 个文件"),
        (Lang::En, true) if count == 1 => "1 photo".to_string(),
        (Lang::En, true) => format!("{count} photos"),
        (Lang::En, false) if count == 1 => "1 file".to_string(),
        (Lang::En, false) => format!("{count} files"),
    }
}

/// What it says as words: its title and the line under it (an asking's are its device's name and what it would send).
fn words(says: &Says, lang: Lang) -> (String, String) {
    match says {
        Says::Ask(asking) => {
            let said = match (Offered::words_of(&asking.files), lang) {
                (Some(words), Lang::Zh) if crate::station::keep::is_link(words.trim()) => "想发送一个链接".to_string(),
                (Some(_), Lang::Zh) => "想发送一段文字".to_string(),
                (Some(words), Lang::En) if crate::station::keep::is_link(words.trim()) => "Wants to send a link".to_string(),
                (Some(_), Lang::En) => "Wants to send text".to_string(),
                (None, Lang::Zh) => format!("想发送 {}", counted(asking.files.len(), all_pictures(&asking.files), lang)),
                (None, Lang::En) => format!("Wants to send {}", counted(asking.files.len(), all_pictures(&asking.files), lang)),
            };
            (asking.from.alias.clone(), said)
        }
        Says::Coming(receiving) => {
            let what = counted(receiving.files.len(), all_pictures(&receiving.files), lang);
            let of = size_of_bytes(receiving.of);
            match lang {
                Lang::Zh => (format!("正在接收 {what}"), format!("来自 {} · {of}", receiving.from.alias)),
                Lang::En => (format!("Receiving {what}"), format!("From {} · {of}", receiving.from.alias)),
            }
        }
        Says::Came { from, got, .. } => {
            let title = match (got, lang) {
                (Got::Files { count, pictures }, Lang::Zh) => format!("收到 {}", counted(*count, *pictures, lang)),
                (Got::Files { count, pictures }, Lang::En) => format!("Received {}", counted(*count, *pictures, lang)),
                (Got::Folders { count }, Lang::Zh) => format!("收到 {count} 个文件夹"),
                (Got::Folders { count: 1 }, Lang::En) => "Received 1 folder".to_string(),
                (Got::Folders { count }, Lang::En) => format!("Received {count} folders"),
                (Got::Items { count }, Lang::Zh) => format!("收到 {count} 项"),
                (Got::Items { count }, Lang::En) => format!("Received {count} items"),
                // (Words: they themselves, what they are said under them.)
                (Got::Words { shown, .. }, _) => shown.clone(),
            };
            match (got, lang) {
                (Got::Words { link, .. }, Lang::Zh) => (title, format!("{} · 来自 {from}", if *link { "链接" } else { "文字" })),
                (Got::Words { link, .. }, Lang::En) => (title, format!("{} · From {from}", if *link { "Link" } else { "Text" })),
                (_, Lang::Zh) => (title, format!("来自 {from} · 已放入中转站")),
                (_, Lang::En) => (title, format!("From {from} · In Station")),
            }
        }
        Says::Pin { to, .. } => match lang {
            Lang::Zh => (format!("{to} 需要 PIN 码"), "请输入对方设置的 PIN 码".to_string()),
            Lang::En => (format!("{to} requires a PIN"), "Enter the PIN set on that device".to_string()),
        },
        Says::Pair { asked, .. } => match lang {
            Lang::Zh => (format!("{} 请求配对", asked.from.alias), format!("Glance 电脑 · {}", asked.from.address)),
            Lang::En => (format!("{} wants to pair", asked.from.alias), format!("Glance PC · {}", asked.from.address)),
        },
    }
}

/// Draws `says` on its plate from the frame's origin (over the screen `frosted` or not: see `menu::sheet`), `over` the part the pointer is on and the asking's device to be
/// trusted or not (`trust`), what came's picture carried off it or not (`away`) and its words copied or not (`copied`),
/// a PIN's box as `field` is; its parts a press does something on put in `spots`, and where in the PIN's box each place
/// between its characters is in `places`. Whether all of it was drawn (its picture made).
#[allow(clippy::too_many_arguments)]
fn paint(frame: &Frame, theme: &Theme, lang: Lang, says: &Says, state: (Option<Spot>, bool, bool, bool), frosted: bool, field: Option<&Field>, spots: &mut Vec<(f32, f32, f32, f32, Spot)>, places: &mut Vec<(usize, f32)>) -> bool {
    let (over, trust, away, copied) = state;
    let lights = super::motion::Lights::new();
    paint_shown(frame, theme, lang, tall(says), &[Shown { says, opacity: 1.0, shift: 0.0, now: true }], (Under { over, lights: &lights }, trust, away, copied), frosted, field, spots, places)
}

/// What a plate shows as what it says gives way to what it says now (see `motion::Swap`): one of them, as clear as
/// it is, still `shift` (DIPs) under its place, and whether it is what it says now.
struct Shown<'a> {
    says: &'a Says,
    opacity: f32,
    shift: f32,
    now: bool,
}

/// The same, its plate `height` tall (on its way to its height for what it says now: see `Notice::draw`), each of
/// `shown` drawn on it as it shows, cut at its plate. What it says now alone takes the pointer, the press and the keys:
/// its parts put in `spots` and `places` where they are drawn (none while what it said goes).
#[allow(clippy::too_many_arguments)]
fn paint_shown(frame: &Frame, theme: &Theme, lang: Lang, height: f32, shown: &[Shown], state: (Under, bool, bool, bool), frosted: bool, field: Option<&Field>, spots: &mut Vec<(f32, f32, f32, f32, Spot)>, places: &mut Vec<(usize, f32)>) -> bool {
    let canvas: &dyn Canvas = frame;
    let plate = match super::menu::sheet(frame, super::menu::Look::of(theme.skin, theme.dark), (0.0, 0.0, WIDE, height), frosted) {
        Ok(plate) => plate,
        Err(error) => {
            frame.fail(error);
            return true;
        }
    };
    // (What came, as it comes or once it came, is pressed anywhere on it: under its own parts.)
    if shown.iter().any(|shown| shown.now && matches!(shown.says, Says::Coming(_) | Says::Came { .. })) {
        spots.push((0.0, 0.0, WIDE, height, Spot::Body));
    }
    let mut whole = true;
    canvas.clip(0.0, 0.0, WIDE, height);
    for shown in shown {
        let faded = shown.opacity < 1.0;
        if faded {
            canvas.fade(shown.opacity);
        }
        let moved = frame.moved(Matrix3x2::translation(0.0, shown.shift));
        let (mut own, mut at) = (Vec::new(), Vec::new());
        whole &= paint_says(frame, theme, lang, shown.says, &plate, state, field.filter(|_| shown.now), &mut own, &mut at);
        drop(moved);
        if faded {
            canvas.unfade();
        }
        if shown.now {
            spots.extend(own.into_iter().map(|(x, y, w, h, spot)| (x, y + shown.shift, w, h, spot)));
            places.extend(at);
        }
    }
    canvas.unclip();
    // (Lit as the pointer is on it, where all of it is pressed.)
    let lit = state.0.lit(Spot::Body);
    if lit > 0.0 {
        canvas.fill_rounded(plate.highlight.alpha(lit), 0.0, 0.0, WIDE, height, plate.radius);
    }
    whole
}

/// What `says` says, drawn on its plate (`plate`) from the frame's origin: as `paint` draws it.
#[allow(clippy::too_many_arguments)]
fn paint_says(frame: &Frame, theme: &Theme, lang: Lang, says: &Says, plate: &super::menu::Plate, (over, trust, away, copied): (Under, bool, bool, bool), field: Option<&Field>, spots: &mut Vec<(f32, f32, f32, f32, Spot)>, places: &mut Vec<(usize, f32)>) -> bool {
    let canvas: &dyn Canvas = frame;
    let accent = match theme.skin {
        Skin::Paper => theme.text,
        _ => super::theme::accent(theme.dark),
    };
    let ink = theme.ink("station");
    let (title, under) = words(says, lang);
    let inner = WIDE - 2.0 * PAD;
    let title_font = super::canvas::Font { weight: 600.0, ..theme.body };
    let mut whole = true;
    match says {
        Says::Ask(asking) => {
            // The device: its mark, its name, what it would send.
            let centre = Point { x: PAD + HEAD / 2.0, y: PAD + HEAD / 2.0 };
            canvas.fill_circle(theme.track, centre, HEAD / 2.0);
            canvas.icon(super::view::device_mark(asking.from.kind.as_deref()), centre, 17.0, plate.icon);
            let left = PAD + HEAD + 10.0;
            canvas.text(&title, title_font, theme.text, left, PAD + 1.0, inner - HEAD - 10.0, Align::Start);
            canvas.text(&under, theme.small, theme.text2, left, PAD + 19.0, inner - HEAD - 10.0, Align::Start);
            // What it would send: each file on a row of its own (its mark, its name, its size), the rest counted.
            let mut y = PAD + HEAD + SPACE;
            // (Words: their first line, by the mark of a link or of text, with no size.)
            for file in asking.files.iter().take(LISTED) {
                canvas.fill_rounded(theme.track, PAD, y + 2.0, inner, FILE_ROW - 4.0, 8.0);
                let words = file.words.as_deref().map(|words| words.trim().lines().next().unwrap_or_default());
                let mark = match words {
                    Some(words) if crate::station::keep::is_link(words) => Icon::Link,
                    Some(_) => Icon::Pilcrow,
                    None if file.kind.starts_with("image/") || is_picture(&file.name) => Icon::Image,
                    None => Icon::File,
                };
                canvas.icon(mark, Point { x: PAD + 15.0, y: y + FILE_ROW / 2.0 }, 14.0, theme.text2);
                let middle = canvas.line_in(theme.small, y, FILE_ROW);
                match words {
                    Some(words) => canvas.text(words, theme.small, theme.text, PAD + 30.0, middle, inner - 30.0 - 8.0, Align::Start),
                    None => {
                        let size = size_of_bytes(file.size);
                        let size_w = canvas.measure(&size, theme.small) + 1.0;
                        let room = inner - 30.0 - size_w - 16.0;
                        canvas.text(&super::canvas::fitted_middle(canvas, &file.name, theme.small, room), theme.small, theme.text, PAD + 30.0, middle, room, Align::Start);
                        canvas.text(&size, theme.small, theme.text3, PAD + inner - 8.0 - size_w, middle, size_w, Align::Start);
                    }
                }
                y += FILE_ROW;
            }
            if asking.files.len() > LISTED {
                let more = asking.files.len() - LISTED;
                let said = match lang {
                    Lang::Zh => format!("以及另外 {more} 个文件"),
                    Lang::En => format!("and {more} more"),
                };
                canvas.text(&said, theme.small, theme.text3, PAD + 2.0, canvas.line_in(theme.small, y, MORE_ROW), inner, Align::Start);
                y += MORE_ROW;
            }
            y += SPACE;
            // Whether to take its files from now on without asking: only for a device that showed its certificate
            // (one that did not is not known to be itself the next time).
            if asking.from.verified {
                let (bx, by, side) = (PAD + 1.0, y + (TRUST_ROW - 15.0) / 2.0, 15.0);
                let lit = over.lit(Spot::Trust);
                canvas.zoomed(bx + side / 2.0, by + side / 2.0, over.pressed(Spot::Trust), &mut || {
                    if trust {
                        canvas.fill_rounded(accent, bx, by, side, side, 4.0);
                        canvas.icon(Icon::Check, Point { x: bx + side / 2.0, y: by + side / 2.0 }, 11.0, super::view::ink_on(accent));
                    } else {
                        canvas.stroke_rounded(super::canvas::Fill::Solid(theme.text3.mix(theme.text, lit)), bx, by, side, side, 4.0, 1.5);
                    }
                });
                let said = lang.pick("以后直接接收这台设备的文件", "Always accept files from this device");
                canvas.text(said, theme.small, theme.text2.mix(theme.text, lit), bx + side + 8.0, canvas.line_in(theme.small, y, TRUST_ROW), inner - side - 9.0, Align::Start);
                spots.push((PAD, y, inner, TRUST_ROW, Spot::Trust));
                y += TRUST_ROW + SPACE;
            }
            buttons(canvas, theme, (accent, plate.highlight), title_font, y, [lang.pick("拒绝", "Decline"), lang.pick("接收", "Accept")], over, spots);
        }
        Says::Pair { asked, told, tall } => {
            // The PC: its mark, who asks and from where; what pairing does; the digits, large, three and three; the
            // answers.
            let centre = Point { x: PAD + HEAD / 2.0, y: PAD + HEAD / 2.0 };
            canvas.fill_circle(theme.track, centre, HEAD / 2.0);
            canvas.icon(super::view::device_mark(Some("desktop")), centre, 17.0, plate.icon);
            let left = PAD + HEAD + 10.0;
            canvas.text(&title, title_font, theme.text, left, PAD + 1.0, inner - HEAD - 10.0, Align::Start);
            canvas.text(&under, theme.small, theme.text2, left, PAD + 19.0, inner - HEAD - 10.0, Align::Start);
            let mut y = PAD + HEAD + SPACE;
            frame.text_wrapped(told, theme.small, theme.text2, PAD, y, inner);
            y += tall + SPACE;
            let (first, last) = asked.code.split_at(asked.code.len() / 2);
            let digits = format!("{first} {last}");
            let font = Font { size: DIGITS, weight: 600.0, ..theme.body };
            let digits_w = canvas.measure(&digits, font);
            canvas.text(&digits, font, theme.text, PAD + (inner - digits_w) / 2.0, canvas.line_in(font, y, DIGITS_ROW), digits_w + 1.0, Align::Start);
            y += DIGITS_ROW + SPACE;
            buttons(canvas, theme, (accent, plate.highlight), title_font, y, [lang.pick("拒绝", "Decline"), lang.pick("允许", "Allow")], over, spots);
        }
        Says::Pin { what, tried, .. } => {
            // The device's asking: a padlock, its name, what to write.
            let centre = Point { x: PAD + HEAD / 2.0, y: PAD + HEAD / 2.0 };
            canvas.fill_circle(accent, centre, HEAD / 2.0);
            canvas.icon(Icon::Lock, centre, 17.0, super::view::ink_on(accent));
            let left = PAD + HEAD + 10.0;
            canvas.text(&title, title_font, theme.text, left, PAD + 1.0, inner - HEAD - 10.0, Align::Start);
            canvas.text(&under, theme.small, theme.text2, left, PAD + 19.0, inner - HEAD - 10.0, Align::Start);
            // Its box, ringed in the accent while it has the keys, shaken aside as a PIN was turned down.
            let y = PAD + HEAD + SPACE;
            let typing = field.map(|field| field.typing);
            let (keys, caret, shaken, trying) = field.map_or((false, false, 0.0, false), |field| (field.keys, field.caret, field.shaken, field.trying));
            let x = PAD + shaken;
            let radius = theme.plate_round(FIELD);
            canvas.fill_rounded(theme.track, x, y, inner, FIELD, radius);
            let (ring, width) = if keys { (accent, 1.5) } else { (theme.text3.alpha(0.6), 1.0) };
            canvas.stroke_rounded(super::canvas::Fill::Solid(ring), x, y, inner, FIELD, radius, width);
            let font = Font { size: PIN_SIZE, ..theme.body };
            let words = if trying { theme.text3 } else { theme.text };
            // Each character on its own, spaced as a PIN is read; where each place between them is, kept.
            let mut at = x + FIELD_PAD;
            let top = canvas.line_in(font, y, FIELD);
            let mut unit = 0;
            places.push((0, at - shaken));
            let mut lefts = vec![(0usize, at)];
            if let Some(typing) = typing {
                for character in typing.string().chars() {
                    let said = character.to_string();
                    let w = canvas.measure(&said, font);
                    canvas.text(&said, font, words, at, top, w + 1.0, Align::Start);
                    unit += character.len_utf16();
                    at += w + PIN_SPACING;
                    places.push((unit, at - shaken - PIN_SPACING / 2.0));
                    lefts.push((unit, at - PIN_SPACING / 2.0));
                }
                // What is chosen, washed in the accent; the caret.
                let x_of = |unit: usize| lefts.iter().find(|(at, _)| *at == unit).map_or(x + FIELD_PAD, |(_, x)| *x);
                let selection = typing.selection();
                if !selection.is_empty() {
                    let (from, to) = (x_of(selection.start), x_of(selection.end));
                    canvas.fill_rounded(accent.alpha(0.28), from - 1.0, y + 7.0, to - from + 2.0, FIELD - 14.0, 3.0);
                } else if caret {
                    canvas.fill(words, x_of(typing.caret).round(), y + 8.0, 1.0, FIELD - 16.0);
                }
            }
            spots.push((PAD, y, inner, FIELD, Spot::Field));
            // Under it, what is sent, or that the PIN given was not right.
            let refused = *tried > 0 && !trying;
            let (said, colour) = if refused { (lang.pick("PIN 码不正确", "Incorrect PIN").to_string(), theme.signal) } else { (what.clone(), theme.text3) };
            canvas.text(&said, theme.small, colour, PAD + 2.0, canvas.line_in(theme.small, y + FIELD, FIELD_LINE) + 1.0, inner - 4.0, Align::Start);
            let y = y + FIELD + FIELD_LINE + SPACE;
            buttons(canvas, theme, (accent, plate.highlight), title_font, y, [lang.pick("取消", "Cancel"), lang.pick("发送", "Send")], over, spots);
        }
        Says::Coming(receiving) => {
            // A picture's mark where the picture will be, and a bar of how much has come.
            canvas.fill_rounded(theme.track, PAD, PAD, THUMB, THUMB, 10.0);
            canvas.icon(Icon::Image, Point { x: PAD + THUMB / 2.0, y: PAD + THUMB / 2.0 }, 20.0, theme.text3);
            text_beside(canvas, theme, title_font, &title, &under, &receiving.from.alias);
            let done = if receiving.of == 0 { 0.0 } else { (receiving.done as f64 / receiving.of as f64).clamp(0.0, 1.0) as f32 };
            let y = PAD + THUMB + SPACE;
            canvas.fill_rounded(theme.track, PAD, y, inner, BAR, BAR / 2.0);
            if done > 0.0 {
                canvas.fill_rounded(ink.trace, PAD, y, (inner * done).max(BAR), BAR, BAR / 2.0);
            }
        }
        // Words: their mark, they themselves beside it (as many lines as fit), and under them what they are, from whom,
        // and the button that copies them (it says when it has).
        Says::Came { id, from, got: got @ Got::Words { tall, .. }, .. } => {
            if away {
                super::view::paint_kept_room(canvas, theme, (PAD, PAD, THUMB, THUMB));
            } else {
                paint_thumb(canvas, theme, *id, got, (PAD, PAD, THUMB, THUMB), lang);
            }
            let left = PAD + THUMB + 12.0;
            frame.text_wrapped(&title, theme.body, theme.text, left, PAD, WORDS_WIDE);
            let y = PAD + tall + WORDS_GAP;
            let (said, mark, ink) = if copied { (lang.pick("已复制", "Copied"), Icon::Check, accent) } else { (lang.pick("复制", "Copy"), Icon::Copy, theme.text) };
            let said_w = canvas.measure(said, theme.small);
            let wide = (COPY_PAD + 14.0 + 5.0 + said_w + COPY_PAD).ceil();
            let x = WIDE - PAD - wide;
            canvas.zoomed(x + wide / 2.0, y + COPY_ROW / 2.0, over.pressed(Spot::Copy), &mut || {
                canvas.fill_rounded(theme.track, x, y, wide, COPY_ROW, COPY_ROW / 2.0);
                let lit = over.lit(Spot::Copy);
                if lit > 0.0 {
                    canvas.fill_rounded(plate.highlight.alpha(lit), x, y, wide, COPY_ROW, COPY_ROW / 2.0);
                }
                canvas.icon(mark, Point { x: x + COPY_PAD + 7.0, y: y + COPY_ROW / 2.0 }, 14.0, ink);
                canvas.text(said, theme.small, ink, x + COPY_PAD + 14.0 + 5.0, canvas.line_in(theme.small, y, COPY_ROW), said_w + 1.0, Align::Start);
            });
            spots.push((x, y, wide, COPY_ROW, Spot::Copy));
            let room = x - 8.0 - left;
            canvas.text(&fitted(canvas, theme.small, room, &under, from), theme.small, theme.text2, left, canvas.line_in(theme.small, y, COPY_ROW), room, Align::Start);
        }
        // (Its picture carried off it: the room it left.)
        Says::Came { from, .. } if away => {
            super::view::paint_kept_room(canvas, theme, (PAD, PAD, THUMB, THUMB));
            text_beside(canvas, theme, title_font, &title, &under, from);
        }
        Says::Came { id, from, .. } => {
            whole = super::view::paint_kept_face(canvas, theme, *id, (PAD, PAD, THUMB, THUMB), 1.0, lang).unwrap_or(true);
            text_beside(canvas, theme, title_font, &title, &under, from);
        }
    }
    whole
}

/// The picture of what came, the thing `id` on the station, in `rect`: words by their mark (a web address's, or
/// text's) on the track, as big for the picture as it is in the notice; anything else as its face on the station is.
/// Whether all of it was drawn (its picture made).
fn paint_thumb(canvas: &dyn Canvas, theme: &Theme, id: u64, got: &Got, (x, y, w, h): (f32, f32, f32, f32), lang: Lang) -> bool {
    match got {
        Got::Words { link, .. } => {
            let scale = w / THUMB;
            canvas.fill_rounded(theme.track, x, y, w, h, 10.0 * scale);
            canvas.icon(if *link { Icon::Link } else { Icon::Text }, Point { x: x + w / 2.0, y: y + h / 2.0 }, 20.0 * scale, theme.text2);
            true
        }
        _ => super::view::paint_kept_face(canvas, theme, id, (x, y, w, h), 1.0, lang).unwrap_or(true),
    }
}

/// Its two buttons at `y`, side by side, named `said`: the one that turns it down (`Spot::Decline`, on the track) and the
/// one that goes on (`Spot::Accept`, in the accent), lit as the pointer is on one (`over`); put in `spots`.
#[allow(clippy::too_many_arguments)]
fn buttons(canvas: &dyn Canvas, theme: &Theme, (accent, highlight): (super::canvas::Color, super::canvas::Color), font: Font, y: f32, said: [&str; 2], over: Under, spots: &mut Vec<(f32, f32, f32, f32, Spot)>) {
    let inner = WIDE - 2.0 * PAD;
    let wide = (inner - 8.0) / 2.0;
    for (at, spot, said) in [(PAD, Spot::Decline, said[0]), (PAD + wide + 8.0, Spot::Accept, said[1])] {
        let lit = over.lit(spot);
        let (ground, words) = if spot == Spot::Accept { (accent, super::view::ink_on(accent)) } else { (theme.track, theme.text) };
        let (ground, round) = (ground.alpha(1.0 - 0.18 * lit), theme.plate_round(BUTTON));
        canvas.zoomed(at + wide / 2.0, y + BUTTON / 2.0, over.pressed(spot), &mut || {
            canvas.fill_rounded(ground, at, y, wide, BUTTON, round);
            if lit > 0.0 && spot == Spot::Decline {
                canvas.fill_rounded(highlight.alpha(lit), at, y, wide, BUTTON, round);
            }
            let said_w = canvas.measure(said, font);
            canvas.text(said, font, words, at + (wide - said_w) / 2.0, canvas.line_in(font, y, BUTTON), said_w + 1.0, Align::Start);
        });
        spots.push((at, y, wide, BUTTON, spot));
    }
}

/// A title and the line under it beside the picture, the device's `name` in that line cut short where it must be (see
/// `fitted`).
fn text_beside(canvas: &dyn Canvas, theme: &Theme, title_font: super::canvas::Font, title: &str, under: &str, name: &str) {
    let left = PAD + THUMB + 12.0;
    let room = WIDE - left - PAD;
    let top = PAD + (THUMB - 36.0) / 2.0;
    canvas.text(title, title_font, theme.text, left, top, room, Align::Start);
    canvas.text(&fitted(canvas, theme.small, room, under, name), theme.small, theme.text2, left, top + 19.0, room, Align::Start);
}

/// `line` as it is written in `font` within `room` (DIPs): where it is wider, the device's `name` in it cut short, ended
/// by "…", as far as it must be, so that what is said after the name (where it went, how much) is still read.
fn fitted(canvas: &dyn Canvas, font: super::canvas::Font, room: f32, line: &str, name: &str) -> String {
    let Some(at) = line.find(name).filter(|_| !name.is_empty() && canvas.measure(line, font) > room) else { return line.to_string() };
    let (before, after) = (&line[..at], &line[at + name.len()..]);
    let chars: Vec<char> = name.chars().collect();
    (1..chars.len())
        .rev()
        .map(|keep| format!("{before}{}…{after}", chars[..keep].iter().collect::<String>().trim_end()))
        .find(|short| canvas.measure(short, font) <= room)
        .unwrap_or_else(|| format!("{before}…{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sender(verified: bool) -> crate::nearby::Sender {
        crate::nearby::Sender { alias: "Z Fold".into(), model: None, kind: Some("mobile".into()), fingerprint: "AB".into(), verified, address: "10.0.0.5".parse().unwrap() }
    }

    fn offered(name: &str, kind: &str, size: u64) -> Offered {
        Offered { name: name.into(), size, kind: kind.into(), words: None }
    }

    /// What it says, in Chinese and in English: a device's asking by its name and what it would send (photos where
    /// all are pictures), what comes and what came, from whom.
    #[test]
    fn it_says_what_comes_from_whom() {
        let photo = offered("IMG_1.jpg", "image/jpeg", 3_400_000);
        let asking = Asking { id: 1, from: sender(true), files: vec![photo.clone()] };
        assert_eq!(words(&Says::Ask(asking), Lang::Zh), ("Z Fold".to_string(), "想发送 1 张照片".to_string()));
        let mixed = Asking { id: 2, from: sender(false), files: vec![photo.clone(), offered("纪要.docx", "", 86_000)] };
        assert_eq!(words(&Says::Ask(mixed), Lang::En).1, "Wants to send 2 files");
        let coming = Receiving { session: "s".into(), from: sender(true), files: vec![photo], done: 0, of: 3_400_000 };
        assert_eq!(words(&Says::Coming(coming), Lang::Zh), ("正在接收 1 张照片".to_string(), "来自 Z Fold · 3.2 MB".to_string()));
        let came = Says::Came { id: 4, from: "Z Fold".into(), kind: None, got: Got::Files { count: 3, pictures: true } };
        assert_eq!(words(&came, Lang::Zh), ("收到 3 张照片".to_string(), "来自 Z Fold · 已放入中转站".to_string()));
        assert_eq!(words(&came, Lang::En).0, "Received 3 photos");
        // Words sent: a link, or text, asked about and come.
        let link = Offered { words: Some("https://example.com/a".into()), ..offered("m.txt", "text/plain", 21) };
        assert_eq!(words(&Says::Ask(Asking { id: 5, from: sender(true), files: vec![link] }), Lang::Zh).1, "想发送一个链接");
        let text = Offered { words: Some("会议改到周四".into()), ..offered("m.txt", "text/plain", 18) };
        assert_eq!(words(&Says::Ask(Asking { id: 6, from: sender(true), files: vec![text] }), Lang::En).1, "Wants to send text");
        // Words come: they themselves, and under them what they are and from whom.
        let came = |link: bool, shown: &str| Says::Came { id: 7, from: "Z Fold".into(), kind: None, got: Got::Words { link, shown: shown.into(), tall: 19.0 } };
        assert_eq!(words(&came(true, "glancepc.com/app"), Lang::Zh), ("glancepc.com/app".to_string(), "链接 · 来自 Z Fold".to_string()));
        assert_eq!(words(&came(false, "会议改到周四"), Lang::Zh), ("会议改到周四".to_string(), "文字 · 来自 Z Fold".to_string()));
        assert_eq!(words(&came(false, "Moved to room 3"), Lang::En).1, "Text · From Z Fold");
    }

    /// Words that came are shown on one line as the station's tile names them: a web address without its scheme or its
    /// last "/", text with its runs of spaces and its line breaks one space each, no more of it than is looked at.
    /// Anything else is not words.
    #[test]
    fn another_thing_told_gives_way_and_the_same_one_told_on_does_not() {
        let photo = offered("IMG_1.jpg", "image/jpeg", 3_400_000);
        let ask = |id: u64| Says::Ask(Asking { id, from: sender(true), files: vec![photo.clone()] });
        let came = |id: u64| Says::Came { id, from: "Z Fold".into(), kind: None, got: Got::Files { count: 1, pictures: true } };
        let pin = |job: u64, tried: u32| Says::Pin { job, to: "Z Fold".into(), what: "IMG_1.jpg".into(), tried };
        assert!(same_telling(&ask(1), &ask(1)));
        assert!(!same_telling(&ask(1), &ask(2)));
        assert!(!same_telling(&ask(1), &came(1)));
        assert!(same_telling(&came(3), &came(3)));
        assert!(!same_telling(&came(3), &came(4)));
        // (A PIN turned down is the same asking told on: its box shakes, it does not give way.)
        assert!(same_telling(&pin(5, 0), &pin(5, 1)));
        assert!(!same_telling(&pin(5, 0), &pin(6, 0)));
    }

    #[test]
    fn words_that_came_are_shown_on_one_line() {
        use crate::station::shelf::What;
        assert_eq!(shown_words(&What::Link { url: "https://glancepc.com/download/".into() }), Some((true, "glancepc.com/download".to_string())));
        let text = What::Text { text: "  会议改到\n\n3 号会议室，\t记得带报价单 \r\n".into() };
        assert_eq!(shown_words(&text), Some((false, "会议改到 3 号会议室， 记得带报价单".to_string())));
        let long = What::Text { text: "字".repeat(WORDS_LOOKED_AT + 50) };
        assert_eq!(shown_words(&long).unwrap().1.chars().count(), WORDS_LOOKED_AT);
        assert_eq!(shown_words(&What::Picture { file: "a.png".into(), name: String::new() }), None);
    }

    /// Words that came make it as tall as their lines and the row under them, never less than the picture beside them.
    #[test]
    fn words_that_came_make_it_as_tall_as_their_lines() {
        let came = |tall: f32| Says::Came { id: 7, from: "Z Fold".into(), kind: None, got: Got::Words { link: false, shown: "x".into(), tall } };
        assert_eq!(tall(&came(38.0)), PAD + 38.0 + WORDS_GAP + COPY_ROW + PAD);
        assert_eq!(tall(&came(38.0)) - tall(&came(19.0)), 19.0);
        assert_eq!(tall(&came(0.0)), PAD + THUMB + PAD);
    }

    /// Sizes said as Explorer says them, a decimal under ten.
    #[test]
    fn sizes_are_said_shortly() {
        assert_eq!(size_of_bytes(512), "512 B");
        assert_eq!(size_of_bytes(86_000), "84 KB");
        assert_eq!(size_of_bytes(3_400_000), "3.2 MB");
        assert_eq!(size_of_bytes(5 << 30), "5.0 GB");
    }

    /// An asking is as tall as what it lists: three files at most, a line for the rest, the box to trust the device
    /// only for one that showed its certificate.
    #[test]
    fn an_asking_is_as_tall_as_what_it_lists() {
        let files = |count: usize| (0..count).map(|at| offered(&format!("{at}.jpg"), "image/jpeg", 1)).collect::<Vec<_>>();
        let ask = |count: usize, verified: bool| tall(&Says::Ask(Asking { id: 1, from: sender(verified), files: files(count) }));
        assert_eq!(ask(2, true) - ask(1, true), FILE_ROW);
        assert_eq!(ask(4, true) - ask(3, true), MORE_ROW);
        assert_eq!(ask(9, true), ask(4, true));
        assert_eq!(ask(1, true) - ask(1, false), TRUST_ROW + SPACE);
    }

    /// What opens the workbench from a notice or a notification opens it where it is: at the pointer's screen's edge
    /// that holds it, else at another screen's, never at an edge that holds something else.
    #[test]
    fn the_workbench_is_opened_where_an_edge_holds_it() {
        let (a, b) = (RECT { left: 0, top: 0, right: 2560, bottom: 1440 }, RECT { left: 2560, top: 0, right: 4480, bottom: 1080 });
        let id = |monitor: RECT| Some(if monitor == a { "a".to_string() } else { "b".to_string() });
        let hold = |edge, part| crate::settings::Hold { edge, part };
        let places = Places {
            same: false,
            every: Vec::new(),
            screens: vec![
                crate::settings::ScreenHolds { screen: "a".into(), holds: vec![hold(Edge::Right, Part::Monitor), hold(Edge::Top, Part::Workbench)] },
                crate::settings::ScreenHolds { screen: "b".into(), holds: vec![hold(Edge::Right, Part::Monitor)] },
            ],
        };
        assert_eq!(workbench_on(&places, Some(a), &[a, b], id), Some((a, Edge::Top)));
        assert_eq!(workbench_on(&places, Some(b), &[a, b], id), Some((a, Edge::Top)));
        assert_eq!(workbench_on(&places, None, &[a, b], id), Some((a, Edge::Top)));
        let mut both = places.clone();
        both.screens[1].holds.push(hold(Edge::Left, Part::Workbench));
        assert_eq!(workbench_on(&both, Some(b), &[a, b], id), Some((b, Edge::Left)));
        let mut none = places;
        none.screens[0].holds.retain(|hold| hold.part != Part::Workbench);
        assert_eq!(workbench_on(&none, Some(a), &[a, b], id), None);
    }

    /// It stands at the edge that opens the workbench on its screen, its plate off the edge by its gap, in the middle
    /// along it (under the top edge), its window on to the edge it slides out of, room round the rest for its shadow.
    #[test]
    fn it_stands_at_the_workbench_s_edge() {
        let contact = Contact { monitor: RECT { left: 0, top: 0, right: 2560, bottom: 1440 }, work: RECT { left: 0, top: 0, right: 2560, bottom: 1392 }, scale: 1.5 };
        let place = placed(contact, Edge::Right, (WIDE, 100.0), None);
        assert_eq!(place.plate, RECT { left: 2560 - 18 - 432, top: 1392 / 2 - 90, right: 2560 - 18, bottom: 1392 / 2 - 90 + 150 });
        assert_eq!((place.window.right, place.window.left, place.window.top), (2560, place.plate.left - 45, place.plate.top - 45));
        let place = placed(contact, Edge::Left, (WIDE, 100.0), None);
        assert_eq!((place.plate.left, place.window.left, place.window.right), (18, 0, 18 + 432 + 45));
        let place = placed(contact, Edge::Top, (WIDE, 100.0), None);
        assert_eq!((place.plate.top, place.window.top, place.plate.left), (18, 0, (2560 - 432) / 2));
        let mut places = Places::default();
        assert_eq!(edge_on(&places, Some("screen")), Edge::Left);
        places.every.retain(|hold| hold.part != Part::Workbench);
        assert_eq!(edge_on(&places, Some("screen")), places.by_hand().0);
        // Pressed, it opens the panel at its edge, along it where it stands.
        let place = placed(contact, Edge::Right, (WIDE, 100.0), None);
        assert_eq!(open_at(place), Act::Open { edge: Edge::Right, at: POINT { x: 2559, y: (place.plate.top + place.plate.bottom) / 2 } });
        // A panel up at that edge (asked meanwhile): out of the panel's side, beside it, not over it; a panel at
        // another edge, or on another screen, changes nothing.
        let panel = RECT { left: 2560 - 500, top: 100, right: 2560, bottom: 1300 };
        let other = RECT { left: 2560, top: 0, right: 5120, bottom: 1440 };
        let panels = [(contact.monitor, Edge::Right, panel), (contact.monitor, Edge::Left, RECT { left: 0, top: 0, right: 400, bottom: 900 }), (other, Edge::Right, panel)];
        assert_eq!(beside(&panels, contact.monitor, Edge::Right), Some(2060));
        assert_eq!(beside(&panels, contact.monitor, Edge::Top), None);
        let place = placed(contact, Edge::Right, (WIDE, 100.0), beside(&panels, contact.monitor, Edge::Right));
        assert_eq!((place.plate.right, place.window.right), (2060 - 18, 2060));
    }
}

#[cfg(all(test, feature = "studio"))]
mod pictures {
    use super::*;

    /// The notice as it asks (a device that showed its certificate, with the box ticked and Accept under the pointer;
    /// one that did not, sending many files), as what comes comes, and as what came, in each skin, light and dark, over
    /// a desktop's blue (`cargo test --features studio --lib -- --ignored peek_states` writes
    /// `target/peek/<skin>-<dark>-<state>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    fn peek_states() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        crate::station::thumbs::start(|| {});
        use crate::station::shelf::{Device, Item, What};
        let photo = std::path::PathBuf::from(r"C:\Windows\Web\Screen\img100.jpg");
        let from = Device { alias: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), fingerprint: "AB".into() };
        let item = Item { id: 7, what: What::Files { paths: vec![photo], kept: Vec::new() }, added_ms: crate::station::now_ms(), pinned: false, copied: false, stays_here: false, own_bytes: 0, from: Some(from.clone()), used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        let link = Item { id: 8, what: What::Link { url: "https://glancepc.com/app".into() }, from: Some(from), ..item.clone() };
        crate::station::run::pretend(vec![item, link], crate::settings::ShelfView::Cards);
        let sender = |verified: bool| crate::nearby::Sender { alias: "Galaxy Z Fold6".into(), model: None, kind: Some("mobile".into()), fingerprint: "AB".into(), verified, address: "10.0.0.5".parse().unwrap() };
        let offered = |name: &str, kind: &str, size: u64| Offered { name: name.into(), size, kind: kind.into(), words: None };
        let photo = offered("IMG_20261112_143012.jpg", "image/jpeg", 3_500_000);
        let many = vec![photo.clone(), offered("会议纪要.docx", "", 86_000), offered("第三季度报表.xlsx", "", 1_200_000), offered("IMG_2.jpg", "image/jpeg", 2_900_000), offered("录音.m4a", "audio/mp4", 8_400_000)];
        let gfx = gfx::for_main_screen().unwrap();
        let theme = Theme::new(Skin::Glass, false);
        let said = |link: bool, words: &str| {
            let (shown, tall) = gfx.wrapped_within(words, theme.body, WORDS_WIDE, WORDS_LINES);
            Got::Words { link, shown, tall }
        };
        // (A PC asking to pair, its words laid out as `pair_said` lays them out, in the glass skin's small words.)
        let pair_asked = |lang: Lang| {
            let asked = crate::pcs::PairAsked { id: "p".into(), from: crate::pcs::Asker { fingerprint: "CD".into(), alias: "DESKTOP-7K2QM".into(), address: "10.0.0.19".parse().unwrap() }, code: "482913".into() };
            let (told, tall) = gfx.wrapped_within(pair_told(lang), theme.small, WIDE - 2.0 * PAD, PAIR_LINES);
            Says::Pair { asked, told, tall }
        };
        let states = [
            ("ask", Says::Ask(Asking { id: 1, from: sender(true), files: vec![photo.clone()] }), (Some(Spot::Accept), true, false, false)),
            ("ask-many", Says::Ask(Asking { id: 2, from: sender(false), files: many }), (None, false, false, false)),
            ("ask-words", Says::Ask(Asking { id: 3, from: sender(true), files: vec![Offered { words: Some("会议改到周四下午三点，在三楼的大会议室".into()), ..offered("m.txt", "text/plain", 54) }] }), (None, true, false, false)),
            ("coming", Says::Coming(Receiving { session: "s".into(), from: sender(true), files: vec![photo.clone()], done: 1_300_000, of: 3_500_000 }), (None, false, false, false)),
            ("came", Says::Came { id: 7, from: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), got: Got::Files { count: 1, pictures: true } }, (Some(Spot::Body), false, false, false)),
            ("came-carried", Says::Came { id: 7, from: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), got: Got::Files { count: 1, pictures: true } }, (Some(Spot::Body), false, true, false)),
            ("came-long", Says::Came { id: 7, from: "Lin 的 Galaxy Z Fold8".into(), kind: Some("mobile".into()), got: Got::Files { count: 2, pictures: true } }, (None, false, false, false)),
            ("came-link", Says::Came { id: 8, from: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), got: said(true, "glancepc.com/app") }, (None, false, false, false)),
            ("came-text", Says::Came { id: 9, from: "Lin 的 Galaxy Z Fold8".into(), kind: Some("mobile".into()), got: said(false, "明天上午十点的会议改到 3 号会议室，记得带上打印好的报价单和两份样品，以及上次会议的纪要。") }, (Some(Spot::Copy), false, false, false)),
            ("came-text-copied", Says::Came { id: 9, from: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), got: said(false, "Moved to room 3") }, (None, false, false, true)),
            ("pin", Says::Pin { job: 1, to: "iPhone 15".into(), what: "IMG_2041.jpg · 3.4 MB".into(), tried: 0 }, (Some(Spot::Accept), false, false, false)),
            ("pin-wrong", Says::Pin { job: 1, to: "iPhone 15".into(), what: "IMG_2041.jpg · 3.4 MB".into(), tried: 1 }, (None, false, false, false)),
            ("pair", pair_asked(Lang::Zh), (Some(Spot::Accept), false, false, false)),
            ("pair-en", pair_asked(Lang::En), (None, false, false, false)),
        ];
        let mut written = Typing::most(PIN_MOST);
        written.put(&"1234".encode_utf16().collect::<Vec<u16>>());
        let mut wrong = Typing::most(PIN_MOST);
        wrong.put(&"0000".encode_utf16().collect::<Vec<u16>>());
        wrong.go(0, false);
        wrong.go(4, true);
        let out = std::path::PathBuf::from(format!("{}/target/peek", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = 1.5;
        for pass in 0..2 {
            for (skin, name) in [(Skin::Glass, "glass"), (Skin::Fluent, "fluent"), (Skin::Paper, "paper")] {
                for dark in [false, true] {
                    let theme = Theme::new(skin, dark);
                    for (label, says, state) in &states {
                        let (w, h) = (WIDE + 2.0 * ROOM, tall(says) + 2.0 * ROOM);
                        let size = ((w * scale) as u32, (h * scale) as u32);
                        let pixels = gfx
                            .draw_offscreen(size, scale, |frame| {
                                frame.fill(super::super::canvas::Color::hex(0x1E5AA8, 1.0), 0.0, 0.0, w, h);
                                frame.origin(ROOM, ROOM);
                                let field = match label {
                                    &"pin" => Some(Field { typing: &written, keys: true, caret: true, shaken: 0.0, trying: false }),
                                    &"pin-wrong" => Some(Field { typing: &wrong, keys: true, caret: false, shaken: -4.0, trying: false }),
                                    _ => None,
                                };
                                paint(frame, &theme, if *label == "pair-en" { Lang::En } else { Lang::Zh }, says, *state, false, field.as_ref(), &mut Vec::new(), &mut Vec::new());
                            })
                            .unwrap();
                        if pass == 1 {
                            crate::studio::save_png(&out.join(format!("{name}-{}-{label}.png", if dark { "dark" } else { "light" })), size.0, size.1, &pixels).unwrap();
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        // (Its device let go of before the thread ends: else it hung there.)
        drop(gfx);
        gfx::let_go();
    }

    /// The notice for a post's pages, on glass, dark, four pixels a DIP over nothing (the page put under it later):
    /// a phone asking to send a photo, the box ticked and Accept under the pointer; the photo come; words come; and
    /// a PIN asked by an iPhone sent to (`cargo test --features studio --lib -- --ignored peek_post` writes
    /// `target/studio/xhs-peek/<state>.png`).
    #[test]
    #[ignore = "writes pictures to look at"]
    fn peek_post() {
        let _pretending = crate::pretending();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        crate::station::thumbs::start(|| {});
        use crate::station::shelf::{Device, Item, What};
        let photo = std::path::PathBuf::from(r"C:\Windows\Web\Screen\img100.jpg");
        let from = Device { alias: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), fingerprint: "AB".into() };
        let item = Item { id: 7, what: What::Files { paths: vec![photo], kept: Vec::new() }, added_ms: crate::station::now_ms(), pinned: false, copied: false, stays_here: false, own_bytes: 0, from: Some(from), used_ms: 0, tags: Vec::new(), held: false, freed_ms: 0, alone: false };
        crate::station::run::pretend(vec![item], crate::settings::ShelfView::Cards);
        let sender = crate::nearby::Sender { alias: "Galaxy Z Fold6".into(), model: None, kind: Some("mobile".into()), fingerprint: "AB".into(), verified: true, address: "10.0.0.5".parse().unwrap() };
        let photo = Offered { name: "IMG_20261120_193012.jpg".into(), size: 3_500_000, kind: "image/jpeg".into(), words: None };
        let gfx = gfx::for_main_screen().unwrap();
        let theme = Theme::new(Skin::Glass, true);
        let (shown, tall_words) = gfx.wrapped_within("晚上七点半在体育馆门口见，记得带上球拍和两瓶水", theme.body, WORDS_WIDE, WORDS_LINES);
        let states = [
            ("ask", Says::Ask(Asking { id: 1, from: sender.clone(), files: vec![photo.clone()] }), (Some(Spot::Accept), true, false, false)),
            ("coming", Says::Coming(Receiving { session: "s".into(), from: sender, files: vec![photo], done: 2_300_000, of: 3_500_000 }), (None, false, false, false)),
            ("came", Says::Came { id: 7, from: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), got: Got::Files { count: 1, pictures: true } }, (None, false, false, false)),
            ("came-text", Says::Came { id: 9, from: "Galaxy Z Fold6".into(), kind: Some("mobile".into()), got: Got::Words { link: false, shown, tall: tall_words } }, (Some(Spot::Copy), false, false, false)),
            ("pin", Says::Pin { job: 1, to: "iPhone 16".into(), what: "第三季度报表.xlsx · 1.2 MB".into(), tried: 0 }, (Some(Spot::Accept), false, false, false)),
        ];
        let mut written = Typing::most(PIN_MOST);
        written.put(&"4827".encode_utf16().collect::<Vec<u16>>());
        let out = std::path::PathBuf::from(format!("{}/target/studio/xhs-peek", env!("CARGO_MANIFEST_DIR")));
        std::fs::create_dir_all(&out).unwrap();
        let scale = 4.0;
        for (label, says, state) in &states {
            let (w, h) = (WIDE + 2.0 * ROOM, tall(says) + 2.0 * ROOM);
            let size = ((w * scale) as u32, (h * scale) as u32);
            // Drawn again till its picture has come (made on a thread of its own), for at most ten seconds.
            for tries in 0.. {
                let mut whole = false;
                let pixels = gfx
                    .draw_offscreen(size, scale, |frame| {
                        frame.origin(ROOM, ROOM);
                        let field = (*label == "pin").then(|| Field { typing: &written, keys: true, caret: true, shaken: 0.0, trying: false });
                        // (Drawn as over the screen frosted, as glass's is: the post puts what is behind it under it, frosted.)
                        whole = paint(frame, &theme, Lang::Zh, says, *state, true, field.as_ref(), &mut Vec::new(), &mut Vec::new());
                    })
                    .unwrap();
                if whole || tries == 50 {
                    println!("{label}: whole {whole} after {tries} tries");
                    crate::studio::save_png(&out.join(format!("{label}.png")), size.0, size.1, &pixels).unwrap();
                    // Where its plate is in the picture (px), and how frosted what is behind it is: blurred by so many px, its colour lifted so much.
                    let look = super::super::menu::Look::of(theme.skin, theme.dark);
                    let radius = super::super::menu::sheet_radius(look, true, tall(says));
                    let ((blur, saturation), frost) = super::super::menu::frosting(look).unwrap();
                    let plate = serde_json::json!({ "plate": [ROOM * scale, ROOM * scale, WIDE * scale, tall(says) * scale], "radius": radius * scale, "blur": blur * frost * scale, "saturation": saturation });
                    std::fs::write(out.join(format!("{label}.json")), plate.to_string()).unwrap();
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        // The devices' marks, as the strip draws them, for the post's pictures of which devices send to which.
        for (name, icon) in [("smartphone", Icon::Smartphone), ("monitor", Icon::Monitor), ("laptop", Icon::Laptop)] {
            let pixels = gfx.draw_offscreen((96 * 4, 96 * 4), 4.0, |frame| frame.icon(icon, Point { x: 48.0, y: 48.0 }, 88.0, super::super::canvas::Color::hex(0xFFFFFF, 1.0))).unwrap();
            crate::studio::save_png(&out.join(format!("icon-{name}.png")), 96 * 4, 96 * 4, &pixels).unwrap();
        }
        drop(gfx);
        gfx::let_go();
    }
}
