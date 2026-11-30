//! The pill beside a widget that may show another PC than this one (see `widget::Widget::shows_pcs`), where another is
//! paired: a dot for each PC, the one it shows long (red where that PC's readings stopped coming, hollow one not
//! reached), pressed to show its PC; on a widget too small to name the PC it shows (a micro), that PC's name over them,
//! pressed to open the list of the PCs. Outside the widget, on the side away from its buttons, in their plate, while the
//! pointer is over it and a little after it turned to another PC (see `widget::PILL_STAYS`). (As the mockup the owner
//! approved on 2026-11-30 showed it.)

use super::buttons;
use super::canvas::{fitted_middle_by, Align, Canvas, Color, Fill, Font, Point};
use super::icons::Icon;
use super::view::{PcDot, Rect};

/// How far from the widget it is, how tall it is with its dots alone, and how far in from its ends they are (DIPs).
pub const GAP: f32 = 10.0;
const ROW: f32 = 30.0;
const PAD: f32 = 12.0;
/// A dot, the one shown, the room between them; how far over and under a dot a press finds it.
const DOT: f32 = 6.0;
const DOT_SHOWN: f32 = 16.0;
const DOT_GAP: f32 = 5.0;
const DOT_REACH: f32 = 7.0;
/// With the name over the dots: how far in from its edges the name's plate is (its corners concentric with the pill's),
/// how tall the plate is, the room between it and the dots, and under them.
const INSET: f32 = 4.0;
const NAME: f32 = 28.0;
const BETWEEN: f32 = 3.0;
const UNDER: f32 = 9.0;
/// In the name's plate: how far in its monitor is, the monitor, the room between what is in it, the red dot after the
/// name where the PC's readings stopped coming, the chevron, and the room after it.
const NAME_START: f32 = 10.0;
const ICON: f32 = 14.0;
const NAME_GAP: f32 = 6.0;
const LOST_DOT: f32 = 7.0;
const CHEVRON: f32 = 12.0;
const NAME_END: f32 = 8.0;
/// The widest its name is written (a longer one shortened in its middle: see `canvas::fitted_middle`).
const NAME_MOST: f32 = 120.0;

/// What of it a press is on: a PC's dot (by its place), or the name of the one shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Dot(usize),
    Name,
}

/// The pill as laid out: its PCs' dots, the one shown and whether its readings stopped coming, the name written over
/// them (shortened as it must be) and how wide that is, where the widget does not name the PC itself, its words' font,
/// and how large it is (DIPs).
#[derive(Clone, Debug, PartialEq)]
pub struct Pill {
    pub dots: Vec<PcDot>,
    pub shown: usize,
    pub lost: bool,
    name: Option<(String, f32)>,
    font: Font,
    pub size: (f32, f32),
}

impl Pill {
    /// Laid out for `dots`, the one `shown`, `lost` (its readings stopped coming), with `name` written over them where
    /// the widget does not name the PC itself, in `font` as `measure` measures it (DIPs across).
    pub fn new(dots: Vec<PcDot>, shown: usize, lost: bool, name: Option<&str>, font: Font, measure: impl Fn(&str) -> f32) -> Pill {
        let name = name.map(|name| {
            let fitted = fitted_middle_by(name, NAME_MOST, &measure).into_owned();
            let width = measure(&fitted);
            (fitted, width)
        });
        let dots_w = dots_width(dots.len());
        let size = match &name {
            None => (dots_w + 2.0 * PAD, ROW),
            Some((_, width)) => (plate_width(*width, lost).max(dots_w + 2.0 * (PAD - INSET)) + 2.0 * INSET, INSET + NAME + BETWEEN + DOT + UNDER),
        };
        Pill { dots, shown, lost, name, font, size }
    }

    /// How round its corners are: as round as it is tall with its dots alone; with the name, concentric with its plate's.
    fn radius(&self) -> f32 {
        match self.name {
            None => ROW / 2.0,
            Some(_) => INSET + NAME / 2.0,
        }
    }

    /// The name's plate, from its corner: in the middle across, `INSET` in.
    fn name_plate(&self) -> Option<Rect> {
        let (_, width) = self.name.as_ref()?;
        let w = plate_width(*width, self.lost);
        Some(Rect { x: (self.size.0 - w) / 2.0, y: INSET, w, h: NAME })
    }

    /// Where each dot is, from its corner: in a row in the middle across, as long as the one shown is.
    fn dot_boxes(&self) -> Vec<Rect> {
        let middle = match self.name {
            None => ROW / 2.0,
            Some(_) => INSET + NAME + BETWEEN + DOT / 2.0,
        };
        let mut x = (self.size.0 - dots_width(self.dots.len())) / 2.0;
        (0..self.dots.len())
            .map(|at| {
                let w = if at == self.shown { DOT_SHOWN } else { DOT };
                let dot = Rect { x, y: middle - DOT / 2.0, w, h: DOT };
                x += w + DOT_GAP;
                dot
            })
            .collect()
    }

    /// What a press at (`x`, `y`) from its corner is on: a dot (a little round it: a dot alone is too small to find),
    /// or the name.
    pub fn hit(&self, (x, y): (f32, f32)) -> Option<Hit> {
        if self.name_plate().is_some_and(|plate| x >= plate.x && x < plate.x + plate.w && y >= plate.y && y < plate.y + plate.h) {
            return Some(Hit::Name);
        }
        self.dot_boxes().iter().position(|dot| x >= dot.x - DOT_GAP / 2.0 && x < dot.x + dot.w + DOT_GAP / 2.0 && (y - (dot.y + dot.h / 2.0)).abs() <= DOT_REACH).map(Hit::Dot)
    }

    /// Where `hit` is, from its corner (a tip about it said under it: see `widget::Widgets::hover`).
    pub fn box_of(&self, hit: Hit) -> Option<Rect> {
        match hit {
            Hit::Name => self.name_plate(),
            Hit::Dot(at) => self.dot_boxes().get(at).copied(),
        }
    }

    /// Draws it with its corner at `corner`, in its plate on a `dark` ground or a light one (see `buttons::plate`), its
    /// edge `rim`, a red dot in `signal`; what of it the pointer is over (`hover`) lit.
    pub fn paint(&self, frame: &dyn Canvas, (x, y): (f32, f32), dark: bool, rim: Color, signal: Color, hover: Option<Hit>) {
        let (plate, mark) = buttons::plate(dark);
        let (w, h) = self.size;
        let radius = self.radius();
        frame.key("pill");
        frame.fill_rounded(plate, x, y, w, h, radius);
        frame.stroke_rounded(Fill::Solid(rim), x, y, w, h, radius, 1.0);
        if let (Some((name, name_w)), Some(at)) = (&self.name, self.name_plate()) {
            frame.key("pill/name");
            if hover == Some(Hit::Name) {
                frame.fill_rounded(buttons::toward(plate, mark, true), x + at.x, y + at.y, at.w, at.h, NAME / 2.0);
            }
            let middle = y + at.y + at.h / 2.0;
            let mut left = x + at.x + NAME_START;
            frame.icon(Icon::Monitor, Point { x: left + ICON / 2.0, y: middle }, ICON, mark.alpha(0.75));
            left += ICON + NAME_GAP;
            frame.text(name, self.font, mark, left, frame.line_in(self.font, middle - NAME / 2.0, NAME), name_w + 1.0, Align::Start);
            left += name_w + NAME_GAP;
            if self.lost {
                frame.key("pill/lost");
                frame.fill_circle(signal, Point { x: left + LOST_DOT / 2.0, y: middle }, LOST_DOT / 2.0);
                left += LOST_DOT + NAME_GAP;
            }
            frame.icon(Icon::ChevronDown, Point { x: left + CHEVRON / 2.0, y: middle }, CHEVRON, mark.alpha(0.6));
        }
        for (at, (dot, place)) in self.dots.iter().zip(self.dot_boxes()).enumerate() {
            let shown = at == self.shown;
            frame.key(&format!("pill/dot{at}"));
            let ink = match (shown, hover == Some(Hit::Dot(at))) {
                (true, _) if self.lost => signal,
                (true, _) => mark,
                (false, true) => mark.alpha(0.6),
                (false, false) => mark.alpha(0.3),
            };
            if dot.reached || shown {
                frame.fill_rounded(ink, x + place.x, y + place.y, place.w, place.h, DOT / 2.0);
            } else {
                frame.stroke_rounded(Fill::Solid(ink), x + place.x + 0.5, y + place.y + 0.5, place.w - 1.0, place.h - 1.0, DOT / 2.0, 1.0);
            }
        }
        frame.key("");
    }
}

/// How wide `count` dots are in a row, the one shown long.
fn dots_width(count: usize) -> f32 {
    DOT_SHOWN + count.saturating_sub(1) as f32 * (DOT + DOT_GAP)
}

/// How wide the name's plate is with a name `name_w` wide, and a red dot after it where the PC's readings stopped
/// coming (`lost`).
fn plate_width(name_w: f32, lost: bool) -> f32 {
    NAME_START + ICON + NAME_GAP + name_w + NAME_GAP + if lost { LOST_DOT + NAME_GAP } else { 0.0 } + CHEVRON + NAME_END
}

/// Where a pill `pill` large goes beside a widget `widget` large (DIPs, from the widget's corner): under it (`under`),
/// else over it, `GAP` from it, in the middle across, kept within the room `margin` round it.
pub fn place(widget: (f32, f32), pill: (f32, f32), under: bool, margin: f32) -> (f32, f32) {
    let x = ((widget.0 - pill.0) / 2.0).max(-margin).min((widget.0 + margin - pill.0).max(-margin));
    let y = if under { widget.1 + GAP } else { -GAP - pill.1 };
    (x, y)
}

/// How much room round a widget `widget` wide its pill `pill` large takes (DIPs): from it to the pill's far edge, and
/// past its sides where the pill is wider.
pub fn room(widget: f32, pill: (f32, f32)) -> f32 {
    (GAP + pill.1).max((pill.0 - widget) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONT: Font = Font::new(super::super::canvas::Family::Segoe, 12.0, 400.0);

    /// Measured as seven DIPs across for each character.
    fn measure(text: &str) -> f32 {
        text.chars().count() as f32 * 7.0
    }

    fn dots(reached: &[bool]) -> Vec<PcDot> {
        reached.iter().enumerate().map(|(at, &reached)| PcDot { pc: (at > 0).then(|| format!("PC{at}")), name: format!("PC{at}"), reached }).collect()
    }

    /// Its dots in a row in its middle, the one shown long; with no name, one row, as round as it is tall; a press on a
    /// dot (a little round it too) its PC, between dots and past them nothing.
    #[test]
    fn its_dots_are_pressed_to_show_their_pc() {
        let pill = Pill::new(dots(&[true, true, false]), 1, false, None, FONT, measure);
        assert_eq!(pill.size, (DOT_SHOWN + 2.0 * (DOT + DOT_GAP) + 2.0 * PAD, ROW));
        assert_eq!(pill.radius(), ROW / 2.0);
        let boxes = pill.dot_boxes();
        assert_eq!(boxes.iter().map(|dot| dot.w).collect::<Vec<_>>(), vec![DOT, DOT_SHOWN, DOT]);
        assert_eq!(boxes[0].x, PAD);
        assert!(boxes.iter().all(|dot| dot.y + dot.h / 2.0 == ROW / 2.0));
        for (at, dot) in boxes.iter().enumerate() {
            assert_eq!(pill.hit((dot.x + dot.w / 2.0, ROW / 2.0)), Some(Hit::Dot(at)));
            assert_eq!(pill.hit((dot.x + dot.w / 2.0, ROW / 2.0 + DOT_REACH - 0.5)), Some(Hit::Dot(at)));
            assert_eq!(pill.box_of(Hit::Dot(at)), Some(*dot));
        }
        assert_eq!(pill.hit((2.0, ROW / 2.0)), None);
        assert_eq!(pill.hit((boxes[1].x + 4.0, 1.0)), None);
        assert_eq!((pill.hit((PAD, 2.0)), pill.box_of(Hit::Name)), (None, None));
    }

    /// On a micro, the PC shown named over the dots (shortened in its middle where it is long), in a plate of its own
    /// whose corners are concentric with the pill's; a press on it the list of the PCs. A red dot after it where the PC's
    /// readings stopped coming, the plate wider for it.
    #[test]
    fn named_on_a_micro_its_name_opens_the_list() {
        let pill = Pill::new(dots(&[true, true]), 1, false, Some("LAB"), FONT, measure);
        let plate = pill.name_plate().unwrap();
        assert_eq!((plate.x, plate.y, plate.h), ((pill.size.0 - plate.w) / 2.0, INSET, NAME));
        assert_eq!(pill.radius() - INSET, NAME / 2.0);
        assert_eq!(pill.size, (plate.w + 2.0 * INSET, INSET + NAME + BETWEEN + DOT + UNDER));
        assert_eq!(pill.hit((plate.x + plate.w / 2.0, plate.y + plate.h / 2.0)), Some(Hit::Name));
        let dot = pill.dot_boxes()[0];
        assert_eq!(pill.hit((dot.x + dot.w / 2.0, dot.y + dot.h / 2.0)), Some(Hit::Dot(0)));
        assert!(dot.y > plate.y + plate.h);
        let lost = Pill::new(dots(&[true, true]), 1, true, Some("LAB"), FONT, measure);
        assert_eq!(lost.name_plate().unwrap().w, plate.w + LOST_DOT + NAME_GAP);
        // (A long name kept to the widest it is written: its start and its end, what tells one PC from another.)
        let long = Pill::new(dots(&[true, true]), 1, false, Some("WORKSTATION-UPSTAIRS-07"), FONT, measure);
        let (name, width) = long.name.clone().unwrap();
        assert!(width <= NAME_MOST && name.starts_with("WORK") && name.ends_with("-07") && name.contains('…'), "{name}");
    }

    /// Beside the widget, `GAP` from it, under it or over it, in the middle across, kept within the room round it; the
    /// room it takes from there to its far edge, or past the widget's sides where it is wider.
    #[test]
    fn it_goes_under_the_widget_or_over_it() {
        assert_eq!(place((200.0, 100.0), (60.0, 30.0), true, 50.0), (70.0, 100.0 + GAP));
        assert_eq!(place((200.0, 100.0), (60.0, 30.0), false, 50.0), (70.0, -GAP - 30.0));
        // (Wider than a small widget: past its sides alike, no further than the room round it.)
        assert_eq!(place((40.0, 40.0), (100.0, 50.0), true, 30.0), (-30.0, 40.0 + GAP));
        assert_eq!(room(200.0, (60.0, 30.0)), GAP + 30.0);
        assert_eq!(room(40.0, (200.0, 30.0)), 80.0);
    }
}
