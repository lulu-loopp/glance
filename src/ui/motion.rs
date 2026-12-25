//! Transitions as CSS times them: a value moving from where it is to a
//! target over a duration, along a cubic Bézier easing curve. And springs: a
//! value pulled toward its target, as fast as it is going kept as the target
//! changes (a thing in hand, followed as the hand changes its mind).
//!
//! Glance's motion is one system (agreed with the owner 2026-12-05): three durations, three curves and one that goes a
//! little past, each motion turned from where it is when asked anew, paced by the screen's frames, and with Windows'
//! animation effects off, a short fade where things would have moved.

use std::time::{Duration, Instant};

/// Hover, press and colour changes.
pub const QUICK: Duration = Duration::from_millis(120);
/// A mark chosen, a small move, a list reordered, a switch.
pub const STANDARD: Duration = Duration::from_millis(160);
/// Pages turned, layouts changed, panels and windows opened.
pub const LARGE: Duration = Duration::from_millis(300);
/// What fades in place of a move, with Windows' animation effects off.
pub const REDUCED: Duration = QUICK;

/// How long a thing says it was copied (a station's, an address's row, a button's): its mark coming on as a small
/// thing appears (`STANDARD`), and going in two thirds of that at its end (see `shown`).
pub const COPIED_FOR: Duration = Duration::from_millis(1500);

/// How long a thing reached from a notification (a to-do, the settings' notice, an AI key) is lit where it shows: up
/// as a small thing appears, then held, and going slowly, quicker as it goes (`LEAVE`), over the whole time.
pub const LIT_FOR: Duration = Duration::from_millis(2000);

/// How lit a thing lit for `LIT_FOR` is `since` it was (see there): 0 not at all, 1 most.
pub fn lit(since: Duration) -> f32 {
    ENTER.at(since.as_secs_f32() / STANDARD.as_secs_f32()) * (1.0 - LEAVE.at(since.as_secs_f32() / LIT_FOR.as_secs_f32()))
}

/// How long a thing takes to leave that took `came` to come: two thirds of it (leaving, it is on its way out, and
/// waited on less).
pub const fn leaving(came: Duration) -> Duration {
    Duration::from_nanos(came.as_nanos() as u64 * 2 / 3)
}

/// How a hover's ground comes up under the pointer (as a small thing appears), and how it goes as the pointer leaves
/// (two thirds of that, quicker as it goes): the same with Windows' animation effects off, being a fade in place.
/// (The owner's, 2026-12-05: 120 ms felt quick, 160 a little slow.)
pub const HOVER: Duration = Duration::from_millis(140);
pub const HOVER_IN: (Duration, Easing) = (HOVER, ENTER);
pub const HOVER_OUT: (Duration, Easing) = (leaving(HOVER), LEAVE);
/// The way something goes on and the way it goes off (each how long, on what curve).
pub type Ways = ((Duration, Easing), (Duration, Easing));
/// As a hover's ground comes and goes.
pub const HOVERING: Ways = (HOVER_IN, HOVER_OUT);

/// As room is made for something and taken back (a form opening in a list, those after it moving down and back): a
/// move, both ways (with motion reduced, a fade).
pub fn opening() -> Ways {
    if reduced() { ((REDUCED, LINEAR), (REDUCED, LINEAR)) } else { ((STANDARD, MOVE), (leaving(STANDARD), MOVE)) }
}

/// Content giving way to content of its kind beside it (a page, a filter or a view chosen in place of another): what
/// was shown goes first, over `SWAP_OUT`, quicker as it goes, then what is chosen comes over `SWAP_IN`, `SWAP_SHIFT`
/// toward where it lies of the other, the two never shown over each other (see `Swap`).
pub const SWAP_OUT: Duration = Duration::from_millis(90);
pub const SWAP_IN: Duration = STANDARD;
pub const SWAP_SHIFT: f32 = 16.0;

/// How content chosen in place of other content of its kind shows as one gives way to the other (see `SWAP_OUT`):
/// what was shown (`from`) going, as clear as `opacity`; or what is chosen coming in after it, as clear as `opacity`,
/// still `shift` of `SWAP_SHIFT` from its place (none with Windows' animation effects off: it fades in where it is).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Swapping<K> {
    Out { from: K, opacity: f32 },
    In { from: K, opacity: f32, shift: f32 },
}

/// Content `to` chosen in place of `from` at `start`, `from` as clear as `out_from` then (less than whole where it was
/// already on its way: chosen again before it was there).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Swap<K> {
    from: K,
    to: K,
    start: Instant,
    out_from: f32,
}

impl<K: Copy + PartialEq> Swap<K> {
    /// `to` chosen at `now` in place of `shown`, where `was` (the swap before, if any) had it: what shows of the two
    /// that were swapping goes from as clear as it is, never shown again from whole.
    pub fn after(was: Option<&Swap<K>>, shown: K, to: K, now: Instant) -> Swap<K> {
        match was.and_then(|was| was.at(now)) {
            Some(Swapping::Out { from, opacity }) => Swap { from, to, start: now, out_from: opacity },
            Some(Swapping::In { opacity, .. }) => Swap { from: shown, to, start: now, out_from: opacity },
            None => Swap { from: shown, to, start: now, out_from: 1.0 },
        }
    }

    /// What is chosen.
    pub fn to(&self) -> K {
        self.to
    }

    /// How the two show at `now`: none once what is chosen is in its place, whole.
    pub fn at(&self, now: Instant) -> Option<Swapping<K>> {
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        // (What was shown goes as far as it has left to go, at the pace it would whole.)
        let out = SWAP_OUT.as_secs_f32() * self.out_from;
        if t < out {
            return Some(Swapping::Out { from: self.from, opacity: self.out_from * (1.0 - LEAVE.at(t / out)) });
        }
        let reduced = reduced();
        let came = (t - out) / if reduced { REDUCED } else { SWAP_IN }.as_secs_f32();
        if came >= 1.0 {
            return None;
        }
        let opacity = ENTER.at(came);
        Some(Swapping::In { from: self.from, opacity, shift: if reduced { 0.0 } else { 1.0 - opacity } })
    }
}

/// Pages of a kind one after another, side by side as cards in a row (the months, the days chosen): turned to another,
/// the row slides till it is in place, the page it leaves going out at its other side, joined to it. One turned to as
/// they slide is put in the row beyond those in view on its side, and the row slides on from where it is to it, never
/// jumping. With Windows' animation effects off the pages do not move: the one turned to comes in over the one it
/// leaves where it is, over `REDUCED`.
#[derive(Clone, Debug)]
pub struct Pages<K> {
    /// The pages in the row, in order, where the row was when it began to slide (in pages from the first's place), the
    /// page it slides to, since when, how long it takes, and whether it fades in place of sliding.
    row: Vec<K>,
    from: f32,
    to: usize,
    start: Instant,
    long: Duration,
    faded: bool,
}

/// A page of `Pages` in view: how far it is from its place (in pages, later to the right) and how clear it is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Page<K> {
    pub key: K,
    pub off: f32,
    pub opacity: f32,
}

impl<K: Copy> Pages<K> {
    /// `to` turned to at `now`, over `long`, from `shown`, where `was` (the row before, if any) had the pages: `later`,
    /// whether it lies after the page turned to before, and `same`, whether two pages are the one page (as one month is,
    /// whatever day it has chosen: the one in the row then takes `to`'s place).
    pub fn after(was: Option<&Pages<K>>, shown: K, to: K, later: bool, now: Instant, long: Duration, same: impl Fn(&K, &K) -> bool) -> Pages<K> {
        let (mut row, mut from) = match was.filter(|was| !was.settled(now)) {
            Some(was) => {
                let at = was.at(now);
                let first = at.floor().max(0.0);
                let row = was.row.iter().enumerate().filter(|(n, _)| (*n as f32 - at).abs() < 1.0).map(|(_, key)| *key).collect();
                (row, at - first)
            }
            None => (vec![shown], 0.0),
        };
        let to_at = match row.iter().position(|key| same(key, &to)) {
            Some(n) => {
                row[n] = to;
                n
            }
            None if later => {
                row.push(to);
                row.len() - 1
            }
            None => {
                row.insert(0, to);
                from += 1.0;
                0
            }
        };
        let faded = reduced();
        Pages { row, from, to: to_at, start: now, long: if faded { REDUCED } else { long }, faded }
    }

    /// The pages in the row, in order.
    #[cfg(test)]
    pub fn row(&self) -> &[K] {
        &self.row
    }

    /// Where the row is at `now`, in pages from the first's place.
    fn at(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.start).as_secs_f32() / self.long.as_secs_f32();
        self.from + (self.to as f32 - self.from) * MOVE.at(t.min(1.0))
    }

    /// Whether the row is in place at `now`.
    pub fn settled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.long
    }

    /// The pages in view at `now`: the one turned to alone, in place, once the row is.
    pub fn shown(&self, now: Instant) -> Vec<Page<K>> {
        let at = self.at(now);
        self.row
            .iter()
            .enumerate()
            .filter_map(|(n, key)| {
                let off = n as f32 - at;
                (off.abs() < 1.0).then_some(if self.faded { Page { key: *key, off: 0.0, opacity: 1.0 - off.abs() } } else { Page { key: *key, off, opacity: 1.0 } })
            })
            .collect()
    }
}

/// How a row of a list comes and goes (see `Roster`): its room made, those after it moving down as a list reordered
/// does (`ROOM_MADE`), as the row fades in as a small thing appears (`ROW_IN`). Taken away, it fades out where it is,
/// going as a thing leaves (`ROW_OUT`), as its room is taken back, those after it moving up (`ROOM_TAKEN`). Both at
/// once, as a to-do, an event, a program on the sound's page and a device come and go.
pub const ROOM_MADE: (Duration, Easing) = (STANDARD, MOVE);
pub const ROOM_TAKEN: (Duration, Easing) = (leaving(STANDARD), MOVE);
pub const ROW_IN: (Duration, Easing) = (STANDARD, ENTER);
pub const ROW_OUT: (Duration, Easing) = (leaving(STANDARD), LEAVE);

/// The rows of a list, each by its key, as they come and go: a row added makes its room as it fades in. A row taken
/// away fades out where it was as it gives its room back, kept in the list after the row it came after till it has
/// (shown as it was last drawn: it is no longer there to be drawn). Each turned from where it is, asked anew (a row
/// listed again as it goes comes back from as far as it went). With Windows' animation effects off a row's room is
/// made and taken back at once, the row fading in place over `REDUCED`. A row `quiet` comes and goes at once (one in
/// a card opening or closing, which the card's fold shows), as do all the rows of a list first listed.
#[derive(Clone, Debug)]
pub struct Roster<K> {
    rows: Vec<Listed<K>>,
    known: bool,
}

/// A row of a `Roster`: whether it is listed still (not going), whether it comes and goes at once, its room's way and
/// its own, and how far along each was as the list was last listed.
#[derive(Clone, Debug)]
struct Listed<K> {
    key: K,
    there: bool,
    quiet: bool,
    room: Transition,
    shows: Transition,
    room_at: f32,
    shows_at: f32,
}

impl<K: Clone + PartialEq> Roster<K> {
    pub const fn new() -> Self {
        Roster { rows: Vec::new(), known: false }
    }

    /// The list taken as listed anew (its next listing all at once: another page of rows, another view of it).
    pub fn forget(&mut self) {
        self.rows.clear();
        self.known = false;
    }

    /// The rows listed now (in order, each with whether it is quiet), at `now`: those new coming, those no longer listed
    /// going, each after the row it came after. Whether any is on its way still (more frames wanted).
    pub fn list(&mut self, now: Instant, listed: impl IntoIterator<Item = (K, bool)>) -> bool {
        let first = !self.known;
        self.known = true;
        let old = std::mem::take(&mut self.rows);
        let mut rows: Vec<Listed<K>> = listed
            .into_iter()
            .map(|(key, quiet)| match old.iter().find(|row| row.key == key) {
                Some(row) => Listed { there: true, quiet, ..row.clone() },
                None => {
                    let at = if quiet || first { 1.0 } else { 0.0 };
                    Listed { key, there: true, quiet, room: Transition::settled(at), shows: Transition::settled(at), room_at: at, shows_at: at }
                }
            })
            .collect();
        // (Each row going put back after the row before it as they were listed, those before it going too.)
        for (n, row) in old.iter().enumerate() {
            if row.quiet || rows.iter().any(|listed| listed.key == row.key) {
                continue;
            }
            let at = old[..n].iter().rev().find_map(|before| rows.iter().position(|listed| listed.key == before.key)).map_or(0, |at| at + 1);
            rows.insert(at, Listed { there: false, ..row.clone() });
        }
        let reduced = reduced();
        let faded = (REDUCED, LINEAR);
        let mut moving = false;
        for row in &mut rows {
            if row.quiet {
                row.room.jump(1.0);
                row.shows.jump(1.0);
            } else if row.there {
                if reduced {
                    row.room.jump(1.0);
                    moving |= row.shows.toward(1.0, now, faded, faded);
                } else {
                    moving |= row.room.toward(1.0, now, ROOM_MADE, ROOM_TAKEN);
                    moving |= row.shows.toward(1.0, now, ROW_IN, ROW_OUT);
                }
            } else {
                moving = true;
                let out = if reduced { faded } else { ROW_OUT };
                row.shows.toward(0.0, now, out, out);
                if reduced {
                    if row.shows.done(now) {
                        row.room.jump(0.0);
                    }
                } else {
                    row.room.toward(0.0, now, ROOM_MADE, ROOM_TAKEN);
                }
            }
            (row.room_at, row.shows_at) = (row.room.value(now).clamp(0.0, 1.0), row.shows.value(now).clamp(0.0, 1.0));
        }
        rows.retain(|row| row.there || !(row.room.target() == 0.0 && row.room.done(now)));
        self.rows = rows;
        moving
    }

    /// How much of its room `key`'s row takes (0 to 1), as the list was last listed: all where it is not in it.
    pub fn room(&self, key: &K) -> f32 {
        self.rows.iter().find(|row| row.key == *key).map_or(1.0, |row| row.room_at)
    }

    /// How clear `key`'s row is (0 to 1), as the list was last listed: whole where it is not in it.
    pub fn shows(&self, key: &K) -> f32 {
        self.rows.iter().find(|row| row.key == *key).map_or(1.0, |row| row.shows_at)
    }

    /// The rows in the list, in order, each with whether it is listed still (not going).
    pub fn rows(&self) -> impl Iterator<Item = (&K, bool)> {
        self.rows.iter().map(|row| (&row.key, row.there))
    }

    /// Whether a row is going (see `rows`).
    pub fn going(&self) -> bool {
        self.rows.iter().any(|row| !row.there)
    }

    /// Whether every row is listed and takes all its room (none coming or going), as the list was last listed.
    pub fn whole(&self) -> bool {
        self.rows.iter().all(|row| row.there && row.room_at >= 1.0)
    }
}

impl<K: Clone + PartialEq> Default for Roster<K> {
    fn default() -> Self {
        Self::new()
    }
}

/// How large a button pressed is drawn, of its size: it goes down so as it is pressed, over `PRESS_IN`, and springs
/// back over `PRESS_OUT` as it is let go (or the pointer leaves it held), going past its size by under a fiftieth.
pub const PRESSED: f32 = 0.94;
pub const PRESS_IN: (Duration, Easing) = (Duration::from_millis(80), MOVE);
pub const PRESS_OUT: (Duration, Easing) = (STANDARD, POP);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Easing(pub f32, pub f32, pub f32, pub f32);

pub const LINEAR: Easing = Easing(0.0, 0.0, 1.0, 1.0);
/// What comes on the screen or opens: off at once, coming to rest gently.
pub const ENTER: Easing = Easing(0.1, 0.9, 0.2, 1.0);
/// What changes or moves where it is: a cubic ease-out (the owner's choice for the calendar's chosen day).
pub const MOVE: Easing = Easing(0.33, 1.0, 0.68, 1.0);
/// What leaves, folds away or closes: slow off, quicker as it goes.
pub const LEAVE: Easing = Easing(0.7, 0.0, 0.84, 0.0);
/// What a click brings up (a picker, a quick look) and a button let go: a move that goes past by a fiftieth before it
/// rests. Never a menu, a page opened on rest, content changing or a thing leaving.
pub const POP: Easing = Easing(0.33, 1.25, 0.68, 1.0);

/// How clear a thing shown for `lasts` is, `since` it was asked for: coming on over `came` (`ENTER`), held, and gone
/// over its last `goes` (`LEAVE`), the two shortened alike where it is shown for less than both take.
pub fn shown(since: Duration, lasts: Duration, came: Duration, goes: Duration) -> f32 {
    let both = came + goes;
    let (came, goes) = if both > lasts { (came.mul_f32(lasts.as_secs_f32() / both.as_secs_f32()), goes.mul_f32(lasts.as_secs_f32() / both.as_secs_f32())) } else { (came, goes) };
    let coming = if came.is_zero() { 1.0 } else { ENTER.at(since.as_secs_f32() / came.as_secs_f32()) };
    let left = lasts.saturating_sub(since);
    let going = if goes.is_zero() { 1.0 } else { 1.0 - LEAVE.at(1.0 - left.as_secs_f32() / goes.as_secs_f32()) };
    if since >= lasts { 0.0 } else { coming.min(going).clamp(0.0, 1.0) }
}

/// How long a thing shakes as what was asked of it is not done (a PIN turned down, the only weekday left pressed off),
/// and how far it goes (DIPs).
pub const SHAKE: Duration = LARGE;
const SHAKEN: f32 = 6.0;

/// How far a thing shaken `since` ago is aside (DIPs): to the left first, there and back twice, less each time. Not at
/// all with Windows' animation effects off.
pub fn shaken(since: Duration) -> f32 {
    let t = (since.as_secs_f32() / SHAKE.as_secs_f32()).clamp(0.0, 1.0);
    if reduced() { 0.0 } else { -SHAKEN * (std::f32::consts::TAU * 2.0 * t).sin() * (1.0 - t) }
}

/// Whether Windows has its animation effects turned off ("Animation effects" in its accessibility settings): things
/// that move then fade in place over `REDUCED`, and nothing loops. Over a remote desktop, which turns them off whatever
/// is chosen there, as the user has them set for themselves. Never in a test, which is of what moves however this PC
/// is set (a remote desktop turns them off).
#[cfg(all(windows, not(test)))]
pub fn reduced() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SystemParametersInfoW, SM_REMOTESESSION, SPI_GETCLIENTAREAANIMATION};
    let mut animate = windows::core::BOOL(1);
    let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut animate as *mut _ as *mut _), Default::default()) };
    if read.is_err() || animate.as_bool() {
        return false;
    }
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    !(remote && chosen_animated(&preferences()))
}

/// The user's own choices of Windows' effects, as they are kept (`UserPreferencesMask`): a bit for each setting of
/// `SystemParametersInfo` from 0x1000 on, by twos. Empty where they cannot be read.
#[cfg(all(windows, not(test)))]
fn preferences() -> Vec<u8> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};
    let mut kept = [0u8; 16];
    let mut size = kept.len() as u32;
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Control Panel\\Desktop"), w!("UserPreferencesMask"), RRF_RT_REG_BINARY, None, Some(kept.as_mut_ptr() as *mut _), Some(&mut size)) };
    if read.is_ok() { kept[..size as usize].to_vec() } else { Vec::new() }
}

/// Whether the user has animation effects on, by their choices `kept` (see `preferences`): the bit of
/// SPI_GETCLIENTAREAANIMATION, 0x1042.
#[cfg(windows)]
fn chosen_animated(kept: &[u8]) -> bool {
    const BIT: usize = (0x1042 - 0x1000) / 2;
    kept.get(BIT / 8).is_some_and(|byte| byte & (1 << (BIT % 8)) != 0)
}

#[cfg(any(not(windows), test))]
pub fn reduced() -> bool {
    false
}

/// How long a frame of the screen lasts (the compositor's refresh period).
#[cfg(windows)]
pub fn frame() -> Duration {
    use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    use windows::Win32::System::Performance::QueryPerformanceFrequency;
    let mut info = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let mut frequency = 0i64;
    let read = unsafe { DwmGetCompositionTimingInfo(windows::Win32::Foundation::HWND::default(), &mut info).is_ok() && QueryPerformanceFrequency(&mut frequency).is_ok() };
    if read && info.qpcRefreshPeriod > 0 && frequency > 0 {
        Duration::from_secs_f64(info.qpcRefreshPeriod as f64 / frequency as f64)
    } else {
        Duration::from_secs_f64(1.0 / 60.0)
    }
}

/// The time from now to the screen's next refresh, as DWM times them (a sixtieth of a second, where it does not).
#[cfg(windows)]
pub fn until_refresh() -> Duration {
    use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let mut timing = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let (mut now, mut frequency) = (0i64, 0i64);
    let known = unsafe { DwmGetCompositionTimingInfo(windows::Win32::Foundation::HWND::default(), &mut timing).is_ok() && QueryPerformanceCounter(&mut now).is_ok() && QueryPerformanceFrequency(&mut frequency).is_ok() };
    let (period, last) = (timing.qpcRefreshPeriod as i64, timing.qpcVBlank as i64);
    if !known || period <= 0 || frequency <= 0 {
        return Duration::from_secs_f64(1.0 / 60.0);
    }
    // The first refresh after now.
    let next = last + ((now - last).div_euclid(period) + 1) * period;
    Duration::from_nanos(((next - now) as i128 * 1_000_000_000 / frequency as i128) as u64)
}

#[cfg(not(windows))]
pub fn frame() -> Duration {
    Duration::from_secs_f64(1.0 / 60.0)
}

/// How far on a motion stepped at `now` is to be taken, last stepped at `last` and `moving` since: the time since
/// then, or, coming from rest, one frame (the time since it was last stepped is time it rested, not time it moved:
/// taken whole, a motion began after a long rest went most of the way in its first frame).
pub fn step(last: Option<Instant>, moving: bool, now: Instant) -> f32 {
    match last {
        Some(last) if moving => now.saturating_duration_since(last).as_secs_f32(),
        _ => frame().as_secs_f32(),
    }
}

impl Easing {
    /// The curve's progress at time fraction `x`: the y of the point whose x is `x`.
    pub fn at(self, x: f32) -> f32 {
        let Easing(x1, y1, x2, y2) = self;
        let x = x.clamp(0.0, 1.0);
        let bezier = |t: f32, p1: f32, p2: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
        };
        let slope = |t: f32, p1: f32, p2: f32| {
            let u = 1.0 - t;
            3.0 * u * u * p1 + 6.0 * u * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
        };
        // x(t) is monotonic for control points inside [0, 1]: Newton's method
        // from t = x, falling back to bisection where the slope is flat.
        let mut t = x;
        for _ in 0..8 {
            let error = bezier(t, x1, x2) - x;
            if error.abs() < 1e-5 {
                return bezier(t, y1, y2);
            }
            let d = slope(t, x1, x2);
            if d.abs() < 1e-6 {
                break;
            }
            t = (t - error / d).clamp(0.0, 1.0);
        }
        let (mut low, mut high) = (0.0f32, 1.0f32);
        t = x;
        for _ in 0..32 {
            let value = bezier(t, x1, x2);
            if (value - x).abs() < 1e-5 {
                break;
            }
            if value < x { low = t } else { high = t }
            t = (low + high) / 2.0;
        }
        bezier(t, y1, y2)
    }
}

/// The time each frame of a window's motions is stepped by (see `step`): what it last stepped at and whether it was
/// moving then.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Paced {
    last: Option<Instant>,
    moving: bool,
}

impl Paced {
    /// The seconds to step its motions by at `now`. Its motions are taken to rest after it till told they move (see
    /// `moved`).
    pub fn step(&mut self, now: Instant) -> f32 {
        let step = step(self.last, self.moving, now);
        (self.last, self.moving) = (Some(now), false);
        step
    }

    /// Whether its motions, stepped, are moving still (the next frame's step the time since this one).
    pub fn moved(&mut self, moving: bool) {
        self.moving = moving;
    }
}

/// Frames for windows that move things as they are drawn: each window asked for them is sent a WM_TIMER with its id as
/// the screen's compositor shows a frame (where Windows tells it: else each refresh period from DWM's last), never a
/// second before it has taken the first (see `took`), till it asks for no more. (On timers of their own, 10 or 15 ms,
/// Windows' timers' 15.6 ms steps made them judder, and on a 120 or 144 Hz screen step at half its rate.)
#[cfg(windows)]
pub mod frames {
    use std::sync::{Condvar, Mutex};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_TIMER};

    struct Asked {
        /// Each window (as a number: windows go between threads only so) and its timer's id.
        windows: Vec<(isize, usize)>,
        /// Windows sent a frame they have not taken yet, each with the timer's id it was sent as.
        sent: Vec<(isize, usize)>,
        /// Whether the thread sending them is there.
        running: bool,
    }

    static ASKED: Mutex<Asked> = Mutex::new(Asked { windows: Vec::new(), sent: Vec::new(), running: false });
    static WOKEN: Condvar = Condvar::new();

    /// `window` sent WM_TIMER `id` each frame from now on.
    pub fn every(window: HWND, id: usize) {
        let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !asked.windows.contains(&(window.0 as isize, id)) {
            asked.windows.push((window.0 as isize, id));
        }
        if !asked.running {
            asked.running = true;
            let started = std::thread::Builder::new().name("glance frames".into()).spawn(send);
            if let Err(error) = started {
                asked.running = false;
                crate::journal::note(format!("the frames' thread was not started ({error})"));
            }
        }
        WOKEN.notify_one();
    }

    /// `window` sent no more WM_TIMER `id`.
    pub fn none(window: HWND, id: usize) {
        let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        asked.windows.retain(|&asked| asked != (window.0 as isize, id));
    }

    /// `window` sent no more frames of any id (as it goes).
    pub fn forget(window: HWND) {
        let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        asked.windows.retain(|&(asked, _)| asked != window.0 as isize);
        asked.sent.retain(|&(sent, _)| sent != window.0 as isize);
    }

    /// What is shown can be seen again (see `unseen`): frames sent again, at once.
    pub fn seen_again() {
        // (Under its lock: between the sender finding it unseen and its waiting, this cannot come and go unheard.)
        let _asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        WOKEN.notify_one();
    }

    /// `window` took the frame sent it (called as it handles WM_TIMER): it may be sent the next.
    pub fn took(window: HWND) {
        let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        asked.sent.retain(|&(sent, _)| sent != window.0 as isize);
    }

    /// `window` handling WM_TIMER `id`, whatever it is: a frame sent it as `id` taken (see `took`). Called for every
    /// timer a window handles, so that none of the frames it asked for is left untaken, its next ones never sent (a
    /// page's frames of one kind not taken, its frames as it closed never came, and it stayed on the screen).
    pub fn taken(window: HWND, id: usize) {
        let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        asked.sent.retain(|&sent| sent != (window.0 as isize, id));
    }

    fn send() {
        let clock = Clock::new();
        loop {
            {
                let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                // (None sent while nothing shown can be seen: see `seen_again`.)
                while asked.windows.is_empty() || crate::unseen::unseen() {
                    asked = WOKEN.wait(asked).unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
            clock.wait();
            let mut asked = ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let Asked { windows, sent, .. } = &mut *asked;
            let mut gone = Vec::new();
            let mut now_sent = Vec::new();
            for &(window, id) in windows.iter() {
                if sent.iter().any(|&(sent, _)| sent == window) {
                    continue;
                }
                // (A window gone, its frames go with it.)
                if unsafe { PostMessageW(Some(HWND(window as _)), WM_TIMER, WPARAM(id), LPARAM(0)) }.is_err() {
                    gone.push(window);
                } else {
                    now_sent.push((window, id));
                }
            }
            windows.retain(|(window, _)| !gone.contains(window));
            sent.extend(now_sent);
        }
    }

    /// The compositor's frames: waited for where Windows has its clock (DCompositionWaitForCompositorClock, Windows 11),
    /// else timed from DWM's last vertical blank and its refresh period.
    struct Clock {
        compositor: Option<unsafe extern "system" fn(u32, *const windows::Win32::Foundation::HANDLE, u32) -> u32>,
    }

    impl Clock {
        fn new() -> Clock {
            use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
            let compositor = unsafe {
                LoadLibraryExW(windows::core::w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                    .ok()
                    .and_then(|library| GetProcAddress(library, windows::core::s!("DCompositionWaitForCompositorClock")))
                    .map(|address| std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(u32, *const windows::Win32::Foundation::HANDLE, u32) -> u32>(address))
            };
            Clock { compositor }
        }

        fn wait(&self) {
            const WAIT_TIMEOUT: u32 = 0x102;
            if let Some(wait) = self.compositor {
                // (It ticks with no handles to wait on but the clock; a second at most, then looked at again.)
                if unsafe { wait(0, std::ptr::null(), 1000) } != WAIT_TIMEOUT {
                    return;
                }
            }
            std::thread::sleep(super::until_refresh());
        }
    }
}

/// A value under transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
    easing: Easing,
}

impl Transition {
    pub fn settled(value: f32) -> Self {
        Transition { from: value, to: value, start: Instant::now(), duration: Duration::ZERO, easing: LINEAR }
    }

    pub fn value(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return self.to;
        }
        let x = now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.to - self.from) * self.easing.at(x)
    }

    /// Where the value is heading.
    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }

    /// Starts towards `to` from wherever the value is now.
    pub fn retarget(&mut self, to: f32, duration: Duration, easing: Easing, now: Instant) {
        self.from = self.value(now);
        self.to = to;
        self.start = now;
        self.duration = duration;
        self.easing = easing;
    }

    /// Heading for `to` from where it is at `now`, should it be heading elsewhere: over `rising` where `to` is above
    /// where it is, else over `falling`. Whether it is on its way still.
    pub fn toward(&mut self, to: f32, now: Instant, rising: (Duration, Easing), falling: (Duration, Easing)) -> bool {
        if self.to != to {
            let (duration, easing) = if to > self.value(now) { rising } else { falling };
            self.retarget(to, duration, easing, now);
        }
        !self.done(now)
    }

    pub fn jump(&mut self, value: f32) {
        *self = Transition::settled(value);
    }
}

/// How lit what the pointer is over, or just left, is in a window (0 to 1), as its hover's ground comes and goes, and
/// how large what it holds down is drawn: by what each is (`K`, as the window's hits are told apart).
#[derive(Clone, Debug)]
pub struct Lights<K> {
    /// Each lit, or going out: its way, and how far along it was as they were last lit (see `light`).
    lit: Vec<(K, Transition, f32)>,
    /// The one held down, or just let go: its way, and how large it is drawn (of its size).
    press: Option<(K, Transition, f32)>,
}

impl<K: Clone + PartialEq> Lights<K> {
    pub const fn new() -> Self {
        Lights { lit: Vec::new(), press: None }
    }

    /// Lit on to `now`: the hover's ground of `over` (what the pointer is over) coming up, the others' going (see
    /// `HOVER_IN`); `pressed` (held down by the pointer, the pointer on it) going down to its size pressed, one let go
    /// springing back to its size (see `PRESSED`; not with Windows' animation effects off: a button moving, drawn as
    /// it is). Whether any is on its way still (more frames wanted).
    pub fn light(&mut self, now: Instant, over: Option<&K>, pressed: Option<&K>) -> bool {
        self.light_all(now, over.as_slice(), pressed)
    }

    /// As `light`, the pointer over each of `over` at once (a thing and what is on it: a row and its button).
    pub fn light_all(&mut self, now: Instant, over: &[&K], pressed: Option<&K>) -> bool {
        for one in over {
            if !self.lit.iter().any(|(key, ..)| key == *one) {
                self.lit.push(((*one).clone(), Transition::settled(0.0), 0.0));
            }
        }
        let mut moving = false;
        for (key, way, lit) in &mut self.lit {
            moving |= way.toward(if over.contains(&&*key) { 1.0 } else { 0.0 }, now, HOVER_IN, HOVER_OUT);
            *lit = way.value(now);
        }
        self.lit.retain(|(key, way, lit)| over.contains(&key) || way.target() != 0.0 || *lit > 0.0);
        let pressed = pressed.filter(|_| !reduced());
        match (pressed, &mut self.press) {
            (Some(key), Some((held, way, _))) if held == key => moving |= way.toward(PRESSED, now, PRESS_OUT, PRESS_IN),
            (Some(key), press) => {
                let mut way = Transition::settled(1.0);
                way.retarget(PRESSED, PRESS_IN.0, PRESS_IN.1, now);
                *press = Some((key.clone(), way, 1.0));
                moving = true;
            }
            (None, Some((_, way, _))) => moving |= way.toward(1.0, now, PRESS_OUT, PRESS_IN),
            (None, None) => {}
        }
        if let Some((_, way, size)) = &mut self.press {
            *size = way.value(now);
        }
        if self.press.as_ref().is_some_and(|(_, way, _)| way.target() == 1.0 && way.done(now)) {
            self.press = None;
        }
        moving
    }

    /// How lit `key`'s hover's ground is (0 to 1), as they were last lit: none where they have not lit it (where
    /// nothing is lit as the pointer moves: a picture of it, its hover as it says).
    pub fn of(&self, key: &K) -> Option<f32> {
        self.lit.iter().find(|(k, ..)| k == key).map(|(.., lit)| *lit)
    }

    /// How lit `key` is (0 to 1), as they were last lit, else lit as `over` (the pointer on it or not) says.
    pub fn lit(&self, key: &K, over: bool) -> f32 {
        self.of(key).unwrap_or(if over { 1.0 } else { 0.0 })
    }

    /// How large `key` is drawn as it is pressed, of its size (1, not pressed).
    pub fn pressed(&self, key: &K) -> f32 {
        self.press.as_ref().filter(|(k, ..)| k == key).map_or(1.0, |(.., size)| *size)
    }
}

impl<K: Clone + PartialEq> Default for Lights<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: std::hash::Hash> std::hash::Hash for Lights<K> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for (key, _, lit) in &self.lit {
            (key, lit.to_bits()).hash(state);
        }
        if let Some((key, _, size)) = &self.press {
            (key, size.to_bits()).hash(state);
        }
    }
}

/// How damped every spring is, of how damped it would be to never go past its target: things in hand (lifted, leaning,
/// flying back, put down) all settle alike, going past by under a fiftieth (about 1.5 %) before they rest.
pub const DAMPING: f32 = 0.8;

/// A value on a spring: pulled toward its target as hard as `stiff` times how far off it is, held back as hard as
/// `damp` times how fast it goes (per second). Damped less than critically (`damp` under 2√`stiff`), it goes a little
/// past before it rests. Glance's are made by `of`, all damped alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub speed: f32,
    pub target: f32,
    stiff: f32,
    damp: f32,
}

impl Spring {
    /// At rest at `value`, as stiff as `stiff` (the stiffer, the sooner it is where it goes), damped as all are
    /// (see `DAMPING`).
    pub fn of(value: f32, stiff: f32) -> Spring {
        Spring { value, speed: 0.0, target: value, stiff, damp: 2.0 * DAMPING * stiff.sqrt() }
    }

    /// `seconds` on: in steps short enough to hold it steady, however long since the last.
    pub fn step(&mut self, seconds: f32) {
        const STEP: f32 = 0.004;
        let steps = (seconds / STEP).ceil().max(1.0) as usize;
        let dt = seconds / steps as f32;
        for _ in 0..steps {
            self.speed += (self.stiff * (self.target - self.value) - self.damp * self.speed) * dt;
            self.value += self.speed * dt;
        }
    }

    /// Whether it is at rest: within `near` of its target, going slower than `near` a tenth of a second.
    pub fn rests(&self, near: f32) -> bool {
        (self.target - self.value).abs() <= near && self.speed.abs() * 0.1 <= near
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's own choice of animations is the bit Windows keeps it by: on as Windows comes, off with "Animation
    /// effects" turned off, and off where nothing can be read.
    #[cfg(windows)]
    #[test]
    fn the_animations_chosen_are_read_from_what_windows_keeps() {
        assert!(chosen_animated(&[0x9e, 0x1e, 0x07, 0x80, 0x12, 0, 0, 0]));
        assert!(!chosen_animated(&[0x90, 0x12, 0x03, 0x80, 0x10, 0, 0, 0]));
        assert!(!chosen_animated(&[]));
    }

    /// Pages turned slide joined, one page apart, the one turned to in place at the end alone. One turned to as they
    /// slide is put beyond those in view on its side, and the row goes on from where it was, not jumping; one turned
    /// back to is the page in view, not another. With the animation effects off they do not move: the one turned to
    /// comes in over the other in place.
    #[test]
    fn pages_slide_joined_and_turn_on_from_where_they_are() {
        let same = |a: &u32, b: &u32| a == b;
        let slide = |mut pages: Pages<u32>| {
            pages.faded = false;
            pages.long = LARGE;
            pages
        };
        let start = Instant::now();
        let pages = slide(Pages::after(None, 1, 2, true, start, LARGE, same));
        let at = |pages: &Pages<u32>, t: f32| pages.shown(start + LARGE.mul_f32(t)).iter().map(|page| (page.key, page.off)).collect::<Vec<_>>();
        // (The one turned to just off its side at first.)
        assert_eq!(at(&pages, 0.0), [(1, 0.0)]);
        let half = at(&pages, 0.5);
        assert_eq!(half.len(), 2);
        assert!((half[1].1 - half[0].1 - 1.0).abs() < 1e-5 && half[0].1 < 0.0);
        assert_eq!(at(&pages, 1.0), [(2, 0.0)]);
        // (Turned on to 3 half way: 3 beyond 2, from where the row is.)
        let now = start + LARGE / 2;
        let on = slide(Pages::after(Some(&pages), 2, 3, true, now, LARGE, same));
        let before = pages.shown(now);
        let after = on.shown(now);
        assert_eq!(after.iter().map(|page| page.key).collect::<Vec<_>>(), [1, 2]);
        for (a, b) in before.iter().zip(&after) {
            assert!((a.off - b.off).abs() < 1e-5, "{before:?} {after:?}");
        }
        assert_eq!(on.shown(now + LARGE).iter().map(|page| (page.key, page.off)).collect::<Vec<_>>(), [(3, 0.0)]);
        // (Turned back to 1 half way: the 1 in view slides back.)
        let back = slide(Pages::after(Some(&pages), 2, 1, false, now, LARGE, same));
        assert_eq!(back.row, [1, 2]);
        assert_eq!(back.to, 0);
        // (Turned to 0 half way: before both.)
        let before_both = slide(Pages::after(Some(&pages), 2, 0, false, now, LARGE, same));
        assert_eq!(before_both.row, [0, 1, 2]);
        assert!((before_both.shown(now)[0].off - before[0].off).abs() < 1e-5);
        // Faded: in place, the one turned to coming in over the other.
        let mut faded = Pages::after(None, 1, 2, true, start, LARGE, same);
        faded.faded = true;
        faded.long = REDUCED;
        let mid = faded.shown(start + REDUCED / 2);
        assert!(mid.iter().all(|page| page.off == 0.0) && mid.len() == 2);
        assert!((mid[0].opacity + mid[1].opacity - 1.0).abs() < 1e-5);
    }

    /// A row added to a list makes its room as it fades in. One taken away fades out where it was, kept after the row
    /// it came after, as it gives its room back, and is gone. Listed again as it goes, it comes back from as far
    /// as it went. The rows first listed, and those quiet, come and go at once.
    #[test]
    fn rows_come_and_go_in_their_places() {
        let reduced = reduced();
        let start = Instant::now();
        let mut roster = Roster::new();
        let keys = |keys: &[&str]| keys.iter().map(|key| (key.to_string(), false)).collect::<Vec<_>>();
        assert!(!roster.list(start, keys(&["a", "b", "c"])));
        assert_eq!((roster.room(&"b".into()), roster.shows(&"b".into())), (1.0, 1.0));
        // Added: its room made as it comes.
        roster.list(start, keys(&["a", "b", "x", "c"]));
        assert_eq!((roster.room(&"x".into()), roster.shows(&"x".into())), (if reduced { 1.0 } else { 0.0 }, 0.0));
        let mut t = start + STANDARD / 2;
        roster.list(t, keys(&["a", "b", "x", "c"]));
        let (room, shows) = (roster.room(&"x".into()), roster.shows(&"x".into()));
        assert!(shows > 0.0 && shows < 1.0 && (reduced || (room > 0.0 && room < 1.0)), "both on their way: {room} {shows}");
        while roster.list(t, keys(&["a", "b", "x", "c"])) {
            t += Duration::from_millis(8);
        }
        assert_eq!((roster.room(&"x".into()), roster.shows(&"x".into())), (1.0, 1.0));
        // Taken away: kept in its place, going, then gone.
        roster.list(t, keys(&["a", "x", "c"]));
        assert_eq!(roster.rows().map(|(key, there)| (key.as_str(), there)).collect::<Vec<_>>(), [("a", true), ("b", false), ("x", true), ("c", true)]);
        t += ROW_OUT.0 / 2;
        roster.list(t, keys(&["a", "x", "c"]));
        let half = roster.shows(&"b".into());
        assert!(half > 0.0 && half < 1.0 && (reduced || roster.room(&"b".into()) < 1.0), "{half}");
        // Listed again half way: back from as far as it went.
        roster.list(t, keys(&["a", "b", "x", "c"]));
        assert_eq!(roster.shows(&"b".into()), half);
        while roster.list(t, keys(&["a", "x", "c"])) {
            t += Duration::from_millis(8);
        }
        assert_eq!(roster.rows().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["a", "x", "c"]);
        // Quiet: at once.
        roster.list(t, vec![("a".to_string(), false), ("q".to_string(), true)]);
        assert_eq!(roster.shows(&"q".into()), 1.0);
        roster.list(t, keys(&["a"]));
        assert!(!roster.rows().any(|(key, _)| key == "q"));
    }

    /// A spring let go reaches its target and rests there, going past it first by under a fiftieth of the way (as the
    /// owner agreed), however stiff, and however finely or coarsely it is stepped.
    #[test]
    fn a_spring_rests_at_its_target() {
        for frame in [0.004, 1.0 / 60.0, 0.05] {
            for stiff in [220.0, 300.0, 500.0] {
                let mut spring = Spring::of(0.0, stiff);
                spring.target = 1.0;
                let mut most = 0.0f32;
                for _ in 0..(1.5 / frame) as usize {
                    spring.step(frame);
                    most = most.max(spring.value);
                }
                assert!(spring.rests(0.001), "{frame} {stiff}: {spring:?}");
                assert!(most > 1.0 && most <= 1.02, "{frame} {stiff}: {most}");
            }
        }
    }

    /// The curves agreed: moving is a cubic ease-out, what a click brings up goes past by a fiftieth at most and
    /// rests where it was going, entering and leaving never go past, and a thing leaves in two thirds of its time.
    #[test]
    fn the_curves_are_the_agreed_ones() {
        for step in 0..=100 {
            let x = step as f32 / 100.0;
            assert!((MOVE.at(x) - (1.0 - (1.0 - x).powi(3))).abs() < 0.01, "{x}");
            assert!(ENTER.at(x) <= 1.0 + 1e-4 && LEAVE.at(x) <= 1.0 + 1e-4 && LEAVE.at(x) >= -1e-4);
        }
        let most = (0..=1000).map(|step| POP.at(step as f32 / 1000.0)).fold(0.0f32, f32::max);
        assert!(most > 1.01 && most <= 1.021, "{most}");
        assert!((POP.at(1.0) - 1.0).abs() < 1e-4);
        assert_eq!(leaving(LARGE), Duration::from_millis(200));
    }

    /// A motion begun after a rest is stepped one frame in its first frame, however long it rested (stepped by the
    /// time since the last frame, a scroll after a quarter second's rest went most of the way at once); moving, by the
    /// time the frame took, however long (capped, it went in slow motion on a busy PC). Not told it moves, it rests.
    #[test]
    fn a_motion_from_rest_steps_one_frame() {
        let start = Instant::now();
        let mut paced = Paced::default();
        let frame = frame().as_secs_f32();
        assert_eq!(paced.step(start), frame);
        assert_eq!(paced.step(start + Duration::from_millis(250)), frame, "rested");
        paced.moved(true);
        assert!((paced.step(start + Duration::from_millis(330)) - 0.08).abs() < 1e-4, "moving, a slow frame");
        assert_eq!(paced.step(start + Duration::from_millis(900)), frame, "not told it moved, it rested");
    }

    /// A window asked for the screen's frames is sent one, and no second till it has taken the first; told none, it
    /// is sent no more.
    #[test]
    fn a_window_is_sent_frames_one_at_a_time() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, PeekMessageW, HWND_MESSAGE, MSG, PM_REMOVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_TIMER};
        let window = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }.expect("a window");
        let sent = |wait: u64| {
            std::thread::sleep(Duration::from_millis(wait));
            let mut message = MSG::default();
            let mut count = 0;
            while unsafe { PeekMessageW(&mut message, Some(window), WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool() {
                count += (message.wParam.0 == 7) as usize;
            }
            count
        };
        frames::every(window, 7);
        let first = sent(120);
        let unanswered = sent(120);
        frames::took(window);
        let next = sent(120);
        frames::took(window);
        frames::none(window, 7);
        let _ = sent(40);
        let after = sent(120);
        frames::forget(window);
        let _ = unsafe { DestroyWindow(window) };
        assert_eq!((first, unanswered, next, after), (1, 0, 1, 0));
    }

    /// A frame taken as the timer it came as (see `frames::taken`), whichever of a window's it is, lets the next come:
    /// a page's frames of one kind went untaken, and its frames as it closed were never sent. One sent as another kind
    /// is not taken so. A window that goes on to other frames (forgot, then asked anew) is sent them at once.
    #[test]
    fn a_frame_taken_as_its_timer_lets_the_next_come() {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, PeekMessageW, HWND_MESSAGE, MSG, PM_REMOVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_TIMER};
        let window = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }.expect("a window");
        let sent = |id: usize, wait: u64| {
            std::thread::sleep(Duration::from_millis(wait));
            let mut message = MSG::default();
            let mut count = 0;
            while unsafe { PeekMessageW(&mut message, Some(window), WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool() {
                count += (message.wParam.0 == id) as usize;
            }
            count
        };
        frames::every(window, 11);
        let first = sent(11, 120);
        frames::taken(window, 9);
        let taken_as_another = sent(11, 120);
        frames::taken(window, 11);
        let next = sent(11, 120);
        // (Its frames of that kind stopped, one of them sent and untaken: its frames as it goes come at once.)
        frames::forget(window);
        frames::every(window, 9);
        let going = sent(9, 120);
        frames::forget(window);
        let _ = unsafe { DestroyWindow(window) };
        assert_eq!((first, taken_as_another, next, going), (1, 0, 1, 1));
    }

    #[test]
    fn eases() {
        let ease_out = Easing(0.16, 1.0, 0.3, 1.0);
        assert_eq!(ease_out.at(0.0), 0.0);
        assert!((ease_out.at(1.0) - 1.0).abs() < 1e-4);
        assert!(ease_out.at(0.25) > 0.7);
        assert!((LINEAR.at(0.3) - 0.3).abs() < 1e-4);
        let ease_in = Easing(0.4, 0.0, 1.0, 1.0);
        assert!(ease_in.at(0.5) < 0.5);
    }
}
