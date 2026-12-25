//! What the plates a press opens share (the picker of a time, the plate how an event repeats is set on, an event's
//! card): the values that move on them, the switch of a few choices on its track, how round what is on them is, and
//! how such a plate comes in from what it opened from and goes back to it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;

use super::appear::{Appear, Toward};
use super::canvas::{fitted, Align, Canvas, Color, Font};
use super::gfx;
use super::menu;
use super::motion::{Easing, Lights, Transition, Ways, MOVE, STANDARD};
use super::theme::{Skin, Theme};
use super::window::Window;

/// A box on a plate: across, down, wide, tall (DIPs from its corner).
pub type Area = (f32, f32, f32, f32);

/// What may be pressed on a plate, and where.
pub type Hits<H> = Vec<(f32, f32, f32, f32, H)>;

/// The values moving on a plate, each by its name.
#[derive(Default)]
pub struct Moves(RefCell<HashMap<String, Transition>>);

impl Moves {
    /// The value `key` as it moves to `to` on `way`, from where it is now, at `now`: there at once where it is new, or
    /// `jump`s.
    pub fn to(&self, key: &str, to: f32, way: (Duration, Easing), now: Instant, jump: bool) -> f32 {
        self.each_way(key, to, (way, way), now, jump)
    }

    /// The same, going up on the first of `ways` and down on the second.
    pub fn each_way(&self, key: &str, to: f32, (rise, fall): Ways, now: Instant, jump: bool) -> f32 {
        let mut moving = self.0.borrow_mut();
        match moving.get_mut(key) {
            None => {
                moving.insert(key.to_string(), Transition::settled(to));
                to
            }
            Some(value) if jump => {
                value.jump(to);
                to
            }
            Some(value) => {
                if (value.target() - to).abs() > 1e-3 {
                    value.toward(to, now, rise, fall);
                }
                value.value(now)
            }
        }
    }

    /// Where the value `key` is at `now` (none: not drawn yet).
    pub fn value(&self, key: &str, now: Instant) -> Option<f32> {
        self.0.borrow().get(key).map(|value| value.value(now))
    }

    /// The value `key` forgotten: drawn again, it is there at once.
    pub fn forget(&self, key: &str) {
        self.0.borrow_mut().remove(key);
    }

    /// Whether any is on its way at `now`.
    pub fn moving(&self, now: Instant) -> bool {
        self.0.borrow().values().any(|value| !value.done(now))
    }
}

/// How far in from its track a switch's choices are, and how far apart (DIPs).
pub const TRACK_PAD: f32 = 3.0;
pub const TRACK_GAP: f32 = 2.0;
/// How tall a choice's line is where they are one under another, and the track of one line of them.
pub const LINE: f32 = 34.0;

/// How round a switch's track is, its choices `line` tall and `pad` in from it: round about them, a pill at both ends
/// on glass.
pub fn track_round(theme: &Theme, line: f32, pad: f32) -> f32 {
    theme.plate_round(line) + pad
}

/// How round a row lit on a card is: within the card's corners on glass, else the skin's.
pub fn row_round(theme: &Theme) -> f32 {
    if theme.skin == Skin::Glass { 10.0 } else { theme.control_radius }
}

/// Where a switch's choices are on its track `area`, each as wide as its words want (`wide`), the room left shared out.
pub fn side_by_side((x, y, w, h): Area, wide: &[f32]) -> Vec<Area> {
    let n = wide.len().max(1) as f32;
    let over = (w - 2.0 * TRACK_PAD - TRACK_GAP * (n - 1.0) - wide.iter().sum::<f32>()) / n;
    let mut at = x + TRACK_PAD;
    wide.iter()
        .map(|wide| {
            let span = (at, y + TRACK_PAD, wide + over, h - 2.0 * TRACK_PAD);
            at += span.2 + TRACK_GAP;
            span
        })
        .collect()
}

/// The same, one under another, each `line` tall.
pub fn one_under_another((x, y, w, _): Area, n: usize, line: f32) -> Vec<Area> {
    (0..n).map(|n| (x + TRACK_PAD, y + TRACK_PAD + n as f32 * (line + TRACK_GAP), w - 2.0 * TRACK_PAD, line)).collect()
}

/// One of a switch's choices: what it does, its words, those after them in bold, how much of it shows (less than whole
/// as it comes or goes: then cut at its place, not shortened), and whether it may be pressed (not one going).
pub struct Choice<H> {
    pub hit: H,
    pub words: String,
    pub strong: String,
    pub shows: f32,
    pub live: bool,
    /// One that cannot be chosen now, dimmed (pressed, nothing comes of it).
    pub dimmed: bool,
}

impl<H> Choice<H> {
    pub fn new(hit: H, words: impl Into<String>) -> Choice<H> {
        Choice { hit, words: words.into(), strong: String::new(), shows: 1.0, live: true, dimmed: false }
    }
}

/// A switch: the name its motion is kept by, its track, its choices and where each is on it, the one chosen (none:
/// none is), and how far in from its place the words of one start (none: in its middle).
pub struct Switch<'a, H> {
    pub key: &'a str,
    pub track: Area,
    pub choices: &'a [Choice<H>],
    pub spans: &'a [Area],
    pub chosen: Option<usize>,
    pub inset: Option<f32>,
}

/// What a switch is drawn by on its plate.
pub struct Drawing<'a, H> {
    pub theme: &'a Theme,
    pub font: Font,
    pub highlight: Color,
    pub moves: &'a Moves,
    pub lights: &'a Lights<H>,
    pub hover: Option<H>,
    pub now: Instant,
}

/// A few choices on a track, the one chosen on a thumb that slides to it (fading in where none was chosen, out where
/// none is), the others lit under the pointer in its shape, each smaller as it is pressed.
pub fn switch<H: Copy + PartialEq>(frame: &dyn Canvas, by: &Drawing<H>, switch: &Switch<H>, hits: &mut Hits<H>) {
    let (theme, now) = (by.theme, by.now);
    let (x, y, w, h) = switch.track;
    let line = switch.spans.iter().map(|span| span.3).fold(0.0, f32::max);
    frame.fill_rounded(theme.track, x, y, w, h, track_round(theme, line, TRACK_PAD));
    let way = (STANDARD, MOVE);
    let names = ["o", "x", "y", "w"].map(|part| format!("{}-{part}", switch.key));
    let was = by.moves.value(&names[0], now).unwrap_or(0.0);
    let seen = by.moves.to(&names[0], if switch.chosen.is_some() { 1.0 } else { 0.0 }, way, now, false);
    // (Told from its track: what is over the switch moving moves both.)
    let at = match switch.chosen.map(|n| switch.spans[n]) {
        Some((tx, ty, tw, _)) => {
            let jump = was < 0.01 || super::motion::reduced();
            Some((by.moves.to(&names[1], tx - x, way, now, jump), by.moves.to(&names[2], ty - y, way, now, jump), by.moves.to(&names[3], tw, way, now, jump)))
        }
        None => by.moves.value(&names[1], now).zip(by.moves.value(&names[2], now)).zip(by.moves.value(&names[3], now)).map(|((x, y), w)| (x, y, w)),
    };
    if let Some((ax, ay, aw)) = at.filter(|_| seen > 0.0) {
        frame.fade(seen.clamp(0.0, 1.0));
        super::pick::thumb(frame, theme, (x + ax, y + ay, aw, line), theme.plate_round(line), 0.0);
        frame.unfade();
    }
    for (n, (choice, &(bx, top, bw, bh))) in switch.choices.iter().zip(switch.spans).enumerate() {
        if bw <= 0.0 || choice.shows <= 0.0 {
            continue;
        }
        let chosen = switch.chosen == Some(n);
        let lit = if choice.dimmed { 0.0 } else { by.lights.lit(&choice.hit, by.hover == Some(choice.hit)) };
        let whole = choice.shows >= 1.0;
        if !whole {
            frame.clip(bx, top, bw, bh);
            frame.fade(choice.shows);
        }
        if lit > 0.0 && !chosen {
            frame.fill_rounded(by.highlight.alpha(lit), bx, top, bw, bh, theme.plate_round(bh));
        }
        let bold = Font { weight: 600.0, ..by.font };
        let measured = |font: Font, bold: Font| (frame.measure(&choice.words, font), if choice.strong.is_empty() { 0.0 } else { frame.measure(&choice.strong, bold) + if choice.words.is_empty() { 0.0 } else { 4.0 } });
        // (Smaller where it is wider than its place, as an end on another day with its time is, down to 11 px.)
        let (plain, heavy) = measured(by.font, bold);
        let room = bw - 12.0;
        let small = if whole && plain + heavy > room { (room / (plain + heavy)).max(11.0 / by.font.size).min(1.0) } else { 1.0 };
        let (font, bold) = (Font { size: by.font.size * small, ..by.font }, Font { size: bold.size * small, ..bold });
        let (plain, heavy) = measured(font, bold);
        let left = match switch.inset {
            Some(inset) => bx + inset,
            None if whole => bx + ((bw - plain - heavy) / 2.0).max(0.0),
            None => bx + (bw - plain - heavy) / 2.0,
        };
        let ink = if choice.dimmed { theme.text3.alpha(0.6) } else if chosen { theme.text } else { theme.text2.mix(theme.text, lit) };
        frame.zoomed(bx + bw / 2.0, top + bh / 2.0, by.lights.pressed(&choice.hit), &mut || {
            if !choice.words.is_empty() {
                let words = if whole { fitted(frame, &choice.words, font, bx + bw - left) } else { choice.words.as_str().into() };
                frame.text(&words, font, ink, left, frame.line_in(font, top, bh), plain + 1.0, Align::Start);
            }
            if !choice.strong.is_empty() {
                let after = if choice.words.is_empty() { 0.0 } else { 4.0 };
                frame.text(&choice.strong, bold, ink, left + plain + after, frame.line_in(bold, top, bh), heavy + 1.0, Align::Start);
            }
        });
        if !whole {
            frame.unfade();
            frame.unclip();
        }
        if choice.live {
            hits.push((bx, top, bw, bh, choice.hit));
        }
    }
}

/// How a plate came from what it opened from: since when, which way that is, and how far along the edge facing it its
/// middle is (DIPs).
#[derive(Clone, Copy, Debug)]
pub struct Opened {
    pub since: Instant,
    pub toward: Toward,
    pub along: f32,
}

impl Opened {
    /// From `anchor`, a plate whose sheet is `sheet` (both on the screen, `scale` px to a DIP) opened now.
    pub fn from(anchor: RECT, sheet: RECT, scale: f32) -> Opened {
        let across = ((anchor.left + anchor.right) / 2 - sheet.left) as f32 / scale;
        let down = ((anchor.top + anchor.bottom) / 2 - sheet.top) as f32 / scale;
        let (toward, along) = if sheet.bottom <= anchor.top {
            (Toward::Down, across)
        } else if sheet.left >= anchor.right {
            (Toward::Left, down)
        } else if sheet.right <= anchor.left {
            (Toward::Right, down)
        } else {
            (Toward::Up, across)
        };
        Opened { since: Instant::now(), toward, along }
    }

    /// There already, at `now` (a picture of it).
    pub fn long_ago(now: Instant) -> Opened {
        Opened { since: now.checked_sub(Duration::from_secs(5)).unwrap_or(now), toward: Toward::Up, along: 0.0 }
    }

    /// How far in its sheet, `area` large, is at `now`.
    pub fn appear(&self, now: Instant, area: (f32, f32)) -> Appear {
        Appear::at(Some(now.saturating_duration_since(self.since)), self.toward, area, self.along)
    }
}

/// A plate put away, going back toward what it opened from as it was last drawn, taking nothing meanwhile.
pub struct Leaving {
    pub gfx: Rc<gfx::Gfx>,
    pub window: Window,
    pub surface: menu::Drawn,
    pub room: f32,
    pub words: gfx::Layer,
    pub drawn: u64,
    pub look: menu::Look,
    pub scale: f32,
    pub rect: RECT,
    /// Its sheet, and how far down its window that is (DIPs).
    pub area: (f32, f32),
    pub lifted: f32,
    pub opened: Opened,
    pub _showing: super::life::Showing,
}

thread_local! {
    /// Those going, each since when, from as far in as it had come.
    static GOING: RefCell<Vec<(Leaving, Instant, f32)>> = const { RefCell::new(Vec::new()) };
}

impl Leaving {
    pub fn go(mut self) {
        let now = Instant::now();
        let had = self.opened.appear(now, self.area).opacity;
        self.window.set_click_through(true);
        GOING.with_borrow_mut(|going| going.push((self, now, had)));
    }

    /// Drawn as it was, as far in as `shown` says: whether it was.
    fn draw(&mut self, shown: f32) -> bool {
        let mut appear = Appear::shown(shown, self.opened.toward, self.area, self.opened.along);
        appear.by.1 += self.lifted;
        let size = ((self.rect.right - self.rect.left).max(1) as u32, (self.rect.bottom - self.rect.top).max(1) as u32);
        let radius = menu::sheet_radius(self.look, true, self.area.1);
        self.surface.draw(&self.gfx, size, self.scale, self.look, self.room, self.area, radius, &mut self.words, self.drawn, appear, |_, _| {}, |_, _| {}).is_ok()
    }
}

/// The window of the plate going last, while one is: what it was opened over keeps under it till it is gone, as under a
/// menu going (see `menu::going_window`), the panel taking the keys again as the plate goes.
pub fn going_window() -> Option<windows::Win32::Foundation::HWND> {
    GOING.with_borrow(|going| going.last().map(|(plate, ..)| plate.window.hwnd))
}

/// Those going brought over what they were opened over again: it came to the front as they gave the front back to it, or
/// as it took the keys, and covered them.
pub fn keep_over() {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
    GOING.with_borrow(|going| {
        for (plate, ..) in going {
            let _ = unsafe { SetWindowPos(plate.window.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE) };
        }
    });
}

/// Those put away a frame on, at `now`: each gone once it has gone back. Whether any is going still.
pub fn going_on(now: Instant) -> bool {
    let going = GOING.with_borrow_mut(std::mem::take);
    let mut left = Vec::new();
    for (mut plate, since, had) in going {
        let went = now.saturating_duration_since(since);
        if went < super::appear::takes_out() && plate.draw(super::appear::going(had, went)) {
            left.push((plate, since, had));
        } else {
            plate.window.destroy();
            crate::widget::own_window_changed(plate.rect);
        }
    }
    let any = !left.is_empty();
    GOING.with_borrow_mut(|going| going.extend(left));
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plate comes from the side of what it opened from: over it, under it, beside it.
    #[test]
    fn a_plate_comes_from_what_it_opened_from() {
        let anchor = RECT { left: 100, top: 200, right: 200, bottom: 230 };
        let from = |left, top| Opened::from(anchor, RECT { left, top, right: left + 300, bottom: top + 400 }, 2.0);
        assert_eq!((from(100, 240).toward, from(100, 240).along), (Toward::Up, 25.0));
        assert_eq!(from(100, -210).toward, Toward::Down);
        assert_eq!((from(220, 100).toward, from(220, 100).along), (Toward::Left, 57.5));
        assert_eq!(from(-220, 100).toward, Toward::Right);
        assert_eq!(from(100, 210).toward, Toward::Up, "over it");
    }

    /// A switch's choices fill its track, as far in at one end as at the other, whatever their words.
    #[test]
    fn a_switch_s_choices_fill_its_track() {
        let track = (10.0, 20.0, 300.0, 34.0);
        let spans = side_by_side(track, &[40.0, 90.0, 60.0]);
        assert_eq!(spans[0].0, 10.0 + TRACK_PAD);
        assert!((spans[2].0 + spans[2].2 - (310.0 - TRACK_PAD)).abs() < 1e-3);
        assert!(spans.windows(2).all(|two| (two[0].0 + two[0].2 + TRACK_GAP - two[1].0).abs() < 1e-3));
        let down = one_under_another((0.0, 0.0, 200.0, 0.0), 3, 30.0);
        assert_eq!(down[2].1, TRACK_PAD + 2.0 * (30.0 + TRACK_GAP));
    }

    /// A value new is there at once, then goes from where it is.
    #[test]
    fn a_value_moves_from_where_it_is() {
        let (moves, start) = (Moves::default(), Instant::now());
        let way = (STANDARD, MOVE);
        assert_eq!(moves.to("x", 10.0, way, start, false), 10.0);
        assert_eq!(moves.to("x", 20.0, way, start, false), 10.0);
        let half = moves.value("x", start + STANDARD / 2).unwrap();
        assert!(half > 10.0 && half < 20.0 && moves.moving(start + STANDARD / 2));
        assert_eq!(moves.to("x", 0.0, way, start + STANDARD / 2, false), half);
        moves.forget("x");
        assert_eq!(moves.to("x", 5.0, way, start, false), 5.0);
    }
}
