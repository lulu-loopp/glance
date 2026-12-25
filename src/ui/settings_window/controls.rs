//! What every page of the settings window draws alike, those that draw themselves (the disk organizer, the history) and
//! the setup guide among them: its buttons, its switch, its rows of choices, the ring round what has the keyboard's
//! focus; and that focus going round a page's stops (see `Focus`).

use super::*;

impl From<crate::disk::map::Rect> for Rect {
    fn from(r: crate::disk::map::Rect) -> Rect {
        Rect { x: r.x, y: r.y, w: r.w, h: r.h }
    }
}

/// The red a button that cannot be undone is filled in, its words white on either ground.
const WARNS: u32 = 0xC42B1C;
/// The corners of a button and of a row of choices, and of the choice chosen within it.
pub(crate) const ROUND: f32 = 6.0;
const THUMB_ROUND: f32 = 4.0;
/// How tall a row of choices is.
pub(crate) const SEGMENTS_H: f32 = 32.0;

/// What a button is for: anything, the one thing its page asks for, or what cannot be undone.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Weight {
    Plain,
    Main,
    Warns,
}

/// A button in `r`, as lit as `lit` says and drawn `size` times its size (as it is held down), its words or icon drawn
/// by `draw` in the ink it is given.
pub(crate) fn button(frame: &Frame, p: &Palette, r: impl Into<Rect>, weight: Weight, (lit, size): (f32, f32), draw: impl FnOnce(&Frame, Color)) {
    let r = r.into();
    frame.scaled(r.x + r.w / 2.0, r.y + r.h / 2.0, size, |frame| {
        let ink = match weight {
            Weight::Main | Weight::Warns => {
                let ground = if weight == Weight::Warns { Color::hex(WARNS, 1.0) } else { p.switch_on };
                fill(frame, ground.alpha(1.0 - 0.1 * lit), r.x, r.y, r.w, r.h, ROUND);
                Color::hex(0xFFFFFF, 1.0)
            }
            Weight::Plain => {
                if lit > 0.0 {
                    fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, ROUND);
                }
                stroke_inside(frame, r, ROUND, p.rule);
                p.text
            }
        };
        draw(frame, ink);
    });
}

/// A button that is on or off (a filter, a kind lit) in `r`, on as far as `on` says: a light ground of the accent's and
/// its outline, so that the full accent is left to the one thing a page asks for.
pub(crate) fn chosen(frame: &Frame, p: &Palette, r: impl Into<Rect>, on: f32, (lit, size): (f32, f32), draw: impl FnOnce(&Frame, Color)) {
    let r = r.into();
    frame.scaled(r.x + r.w / 2.0, r.y + r.h / 2.0, size, |frame| {
        if on > 0.0 {
            fill(frame, p.selection.alpha(0.14 * on), r.x, r.y, r.w, r.h, ROUND);
        }
        if lit > 0.0 {
            fill(frame, p.hover.alpha(lit), r.x, r.y, r.w, r.h, ROUND);
        }
        stroke_inside(frame, r, ROUND, p.rule.mix(p.selection, on));
        draw(frame, p.text);
    });
}

/// How a switch is drawn: how far it is on, how far it cannot be used, how lit it is, how far its knob is stretched
/// (held down), and whether it is on (its knob then stretched to the left).
pub(crate) struct Switched {
    pub at: f32,
    pub dim: f32,
    pub lit: f32,
    pub held: f32,
    pub on: bool,
}

/// A switch, 40 by 22, its left edge at `x` and centred on `cy`.
pub(crate) fn switch(frame: &Frame, p: &Palette, x: f32, cy: f32, Switched { at: t, dim, lit, held, on }: Switched) {
    let track = Rect { x, y: cy - 11.0, w: 40.0, h: 22.0 };
    // Off: an outlined track, on: a filled one. Between, the two cross-fade. Disabled, the off track is outline alone,
    // and both take the disabled grey.
    if t < 1.0 {
        fill(frame, p.switch_off.alpha((1.0 - t) * (1.0 - dim)), track.x, track.y, track.w, track.h, 11.0);
        stroke_inside(frame, track, 11.0, p.switch_stroke.mix(p.disabled, dim).alpha(1.0 - t));
    }
    if t < 1.0 && lit > 0.0 {
        fill(frame, p.hover.alpha(lit * (1.0 - t)), track.x, track.y, track.w, track.h, 11.0);
    }
    if t > 0.0 {
        fill(frame, p.switch_on.mix(p.disabled, dim).alpha(t * (1.0 - 0.1 * lit)), track.x, track.y, track.w, track.h, 11.0);
    }
    // The knob grows as it crosses and under the pointer, and stretches while pressed.
    let size = 12.0 + 2.0 * t.max(lit) + t * lit;
    let stretch = (16.0 - size) * held;
    let left = x + 4.0 + 17.0 * t - if on { stretch } else { 0.0 };
    let knob_off = p.switch_knob.mix(p.disabled, dim);
    let knob_on = Color::hex(0xFFFFFF, 1.0).mix(p.disabled_knob, dim);
    fill(frame, knob_off.mix(knob_on, t), left, cy - size / 2.0, size + stretch, size, size / 2.0);
}

/// The ground of a row of choices `w` wide from `x`, centred on `cy`.
pub(crate) fn segments(frame: &Frame, p: &Palette, x: f32, cy: f32, w: f32) {
    fill(frame, p.control, x, cy - SEGMENTS_H / 2.0, w, SEGMENTS_H, ROUND);
}

/// The plate under the choice chosen in such a row, from `x`, `w` wide.
pub(crate) fn segment_chosen(frame: &Frame, p: &Palette, x: f32, cy: f32, w: f32) {
    let thumb = Rect { x, y: cy - 14.0, w, h: 28.0 };
    if let Some(drop) = p.control_drop {
        fill(frame, drop, thumb.x, thumb.y + 1.0, thumb.w, thumb.h, THUMB_ROUND);
    }
    stroke_outside(frame, thumb, THUMB_ROUND, p.control_ring, 1.0);
    fill(frame, p.control_on, thumb.x, thumb.y, thumb.w, thumb.h, THUMB_ROUND);
}

/// The ground of a choice under the pointer in such a row, as lit as `lit` says.
pub(crate) fn segment_lit(frame: &Frame, p: &Palette, x: f32, cy: f32, w: f32, lit: f32) {
    if lit > 0.0 {
        fill(frame, p.hover.alpha(lit), x, cy - 14.0, w, 28.0, THUMB_ROUND);
    }
}

/// The ring round what has the keyboard's focus, `room` DIPs out from it.
pub(crate) fn ring(frame: &Frame, p: &Palette, r: impl Into<Rect>, room: f32) {
    let r = r.into();
    let ring = Rect { x: r.x - room, y: r.y - room, w: r.w + 2.0 * room, h: r.h + 2.0 * room };
    stroke_outside(frame, ring, 5.0 + room.max(0.0), p.text, 2.0);
}

/// What a page that draws itself made of a key while it has the focus.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Keyed {
    Used,
    /// None of its own: the window's.
    Not,
    /// Tab went past its last stop (or, back, its first): the window's list of pages has the focus next.
    Past { back: bool },
}

/// The keyboard's focus on a page that draws itself: the stop it is on, and its place among the stops as they last were
/// (one gone meanwhile, as an undone thing's button, leaves the focus where it was, not at the page's start).
#[derive(Clone, Debug)]
pub(crate) struct Focus<T> {
    on: Option<T>,
    at: usize,
    /// Whether what it was on is gone: the page has the focus still, on nothing, and the next stop is the one now there.
    lost: bool,
}

impl<T> Default for Focus<T> {
    fn default() -> Self {
        Focus { on: None, at: 0, lost: false }
    }
}

impl<T: Clone + PartialEq> Focus<T> {
    pub fn on(&self) -> Option<&T> {
        self.on.as_ref()
    }

    pub fn clear(&mut self) {
        (self.on, self.lost) = (None, false);
    }

    /// What it was on is gone: no key acts till it is moved to another stop.
    pub fn lose(&mut self) {
        self.lost |= self.on.take().is_some();
    }

    /// Whether the page has the focus, on a stop or where one was.
    pub fn is_here(&self) -> bool {
        self.on.is_some() || self.lost
    }

    pub fn set(&mut self, on: T, stops: &[T]) {
        self.at = stops.iter().position(|stop| *stop == on).unwrap_or(self.at);
        self.lost = false;
        self.on = Some(on);
    }

    /// Onto the page from the list of pages: its first stop, or (`back`) its last. Whether it has any.
    pub fn enter(&mut self, stops: &[T], back: bool) -> bool {
        self.lost = false;
        self.at = if back { stops.len().saturating_sub(1) } else { 0 };
        self.on = stops.get(self.at).cloned();
        self.on.is_some()
    }

    /// To the next stop (`back`: the one before): round to the other end where it `wraps`, else whether there was one.
    pub fn step(&mut self, stops: &[T], back: bool, wraps: bool) -> bool {
        let gone = std::mem::take(&mut self.lost) || self.on.is_some();
        if stops.is_empty() {
            self.on = None;
            return false;
        }
        let here = self.on.as_ref().and_then(|on| stops.iter().position(|stop| stop == on));
        let next = match (here, back) {
            (Some(at), false) => at + 1,
            (Some(at), true) => match at.checked_sub(1) {
                Some(before) => before,
                None if wraps => stops.len() - 1,
                None => {
                    self.on = None;
                    return false;
                }
            },
            // (The stop it was on gone: the one now in its place, or the one before that.)
            (None, false) if gone => self.at.min(stops.len() - 1),
            (None, true) if gone => self.at.saturating_sub(1).min(stops.len() - 1),
            (None, false) => 0,
            (None, true) => stops.len() - 1,
        };
        if next >= stops.len() && !wraps {
            self.on = None;
            return false;
        }
        self.at = next % stops.len();
        self.on = Some(stops[self.at].clone());
        true
    }
}

/// A menu a page that draws itself asks the window for: its items, and what it opens from (the window's DIPs), under it
/// as a button's or at its corner as a right-click's.
pub(crate) struct MenuAsked {
    pub items: Vec<crate::ui::menu::Item<'static>>,
    pub from: Rect,
    pub button: bool,
}

#[cfg(test)]
mod focus_tests {
    use super::Focus;

    #[test]
    fn it_goes_round_the_stops_or_past_them() {
        let stops = [1, 2, 3];
        let mut focus = Focus::default();
        assert!(focus.enter(&stops, false));
        assert_eq!(focus.on(), Some(&1));
        assert!(focus.step(&stops, false, false) && focus.step(&stops, false, false));
        assert_eq!(focus.on(), Some(&3));
        assert!(!focus.step(&stops, false, false), "past the last");
        assert_eq!(focus.on(), None);
        assert!(focus.enter(&stops, true));
        assert_eq!(focus.on(), Some(&3));
        assert!(focus.step(&stops, false, true), "round, where it wraps");
        assert_eq!(focus.on(), Some(&1));
        assert!(focus.step(&stops, true, true));
        assert_eq!(focus.on(), Some(&3));
        assert!(!Focus::<i32>::default().enter(&[], false));
    }

    #[test]
    fn a_stop_gone_leaves_it_where_it_was() {
        let mut focus = Focus::default();
        focus.set(2, &[1, 2, 3]);
        assert!(focus.step(&[1, 3], false, false));
        assert_eq!(focus.on(), Some(&3));
        focus.set(2, &[1, 2, 3]);
        assert!(focus.step(&[1, 3], true, false));
        assert_eq!(focus.on(), Some(&1));
        focus.set(3, &[1, 2, 3]);
        assert!(focus.step(&[1], false, false));
        assert_eq!(focus.on(), Some(&1));
        // Let go of as it went: on nothing, still the page's.
        focus.set(2, &[1, 2, 3]);
        focus.lose();
        assert!(focus.on().is_none() && focus.is_here());
        assert!(focus.step(&[1, 3], false, false));
        assert_eq!(focus.on(), Some(&3));
        focus.clear();
        assert!(!focus.is_here());
    }
}
