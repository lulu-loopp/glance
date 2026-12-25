//! The history page from the keyboard: Tab round its stops (the PC, the switch, each stop's button, the list of readings,
//! the charts, the busiest programs), the arrows along the list and moving or stretching the range on the charts, Enter
//! doing what a click does.

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP};

use super::controls::Keyed;
use super::*;

impl Viewer {
    /// Where a spot comes as Tab goes round, or none where it is no stop of its own.
    fn part(target: &Target) -> Option<u8> {
        Some(match target {
            Target::Pcs => 0,
            Target::Switch => 1,
            Target::Retry | Target::ViewLocal => 2,
            Target::Stop(_) => 3,
            Target::Now => 4,
            Target::Row(_) => 5,
            Target::Chart => 6,
            Target::Programs(_) => 7,
            Target::ProgramsBy(_) => 8,
            Target::Thumb => return None,
        })
    }

    /// The stops of the page as it was last drawn, in the order they are read. The list is one, at the row the focus is
    /// on (else the first in view), and the switch between the moment and the range one, at the one chosen.
    pub(super) fn stops(&self) -> Vec<Target> {
        let mut spots: Vec<(u8, Rect, Target)> = self.targets.iter().filter_map(|(at, target)| Self::part(target).map(|part| (part, *at, *target))).collect();
        if self.plot.w > 0.0 {
            spots.push((6, self.plot, Target::Chart));
        }
        spots.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.y.total_cmp(&b.1.y)).then(a.1.x.total_cmp(&b.1.x)));
        let row = self.focus.on().filter(|on| matches!(on, Target::Row(field) if self.row_tops.iter().any(|(of, _)| of == field))).copied();
        let mut stops: Vec<Target> = Vec::new();
        for (part, _, target) in spots {
            match part {
                5 if stops.iter().any(|stop| matches!(stop, Target::Row(_))) => {}
                5 => stops.push(row.unwrap_or(target)),
                7 if target != Target::Programs(self.over_range) => {}
                _ => stops.push(target),
            }
        }
        stops
    }

    /// The page has the focus from the window's list of pages: at its first stop, or (`back`) its last. Whether it has
    /// any.
    pub fn focus_in(&mut self, back: bool) -> bool {
        let stops = self.stops();
        self.keyboard = true;
        let any = self.focus.enter(&stops, back);
        self.focused();
        any
    }

    /// The keyboard on the recording switch, as if it were drawn (for tests).
    #[cfg(test)]
    pub fn pretend_focus(&mut self) {
        self.targets = vec![(Rect { x: 0.0, y: 0.0, w: 40.0, h: 20.0 }, Target::Switch)];
        self.focus.set(Target::Switch, &[Target::Switch]);
    }

    /// The focus gone to the window's list of pages, by a press there.
    pub fn focus_out(&mut self) {
        self.focus.clear();
        self.keyboard = false;
    }

    /// Where what the focus is on was last drawn.
    fn focus_rect(&self) -> Option<Rect> {
        let on = self.focus.on()?;
        if *on == Target::Chart {
            return Some(self.plot).filter(|plot| plot.w > 0.0);
        }
        self.targets.iter().find(|(_, target)| target == on).map(|(r, _)| *r)
    }

    /// The focus gone elsewhere: what the pointer is over says nothing till it moves, and what the focus is on is
    /// scrolled into view.
    fn focused(&mut self) {
        self.next_frame = Instant::now();
        if let Some(at) = self.pointer.take() {
            self.pointer_was = Some(at);
        }
        if let Some(Target::Row(field)) = self.focus.on() {
            if let Some((_, top)) = self.row_tops.iter().find(|(of, _)| of == field) {
                if *top < self.scroll_to {
                    self.scroll_to = *top;
                } else if top + ROW_H > self.scroll_to + self.list.h {
                    self.scroll_to = top + ROW_H - self.list.h;
                }
            }
        }
        // (The list whole, a row of it: it scrolls its own rows into view.)
        let r = if matches!(self.focus.on(), Some(Target::Row(_))) { Some(self.list) } else { self.focus_rect() };
        if let Some(r) = r {
            let (_, height) = self.client();
            let (top, room) = (r.y + self.page_scroll, 24.0);
            if top - room < self.page_to {
                self.page_to = (top - room).max(0.0);
            } else if top + r.h + room > self.page_to + height {
                self.page_to = (top + r.h + room - height).min(top - room).max(0.0);
            }
            self.page_to = self.page_to.min(self.page_most);
        }
    }

    /// A key pressed on the page (`repeat`: held down).
    pub fn key(&mut self, key: VIRTUAL_KEY, shift: bool, repeat: bool) -> Keyed {
        if key == VK_ESCAPE {
            return if self.escape() { Keyed::Used } else { Keyed::Not };
        }
        let page = self.client().1 * 0.8;
        // (On nothing, what it was on gone: Tab goes on from there.)
        if key == VK_TAB && self.focus.on().is_none() && self.focus.is_here() {
            self.keyboard = true;
            let inside = self.focus.step(&self.stops(), shift, false);
            self.focused();
            return if inside { Keyed::Used } else { Keyed::Past { back: shift } };
        }
        let Some(on) = self.focus.on().copied() else {
            // (The page scrolled, the focus in the list of pages.)
            match key {
                VK_UP => self.scroll_page(-NOTCH),
                VK_DOWN => self.scroll_page(NOTCH),
                VK_PRIOR => self.scroll_page(-page),
                VK_NEXT => self.scroll_page(page),
                _ => return Keyed::Not,
            }
            return Keyed::Used;
        };
        self.keyboard = true;
        let stops = self.stops();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
        match (key, on) {
            (VK_TAB, _) => {
                let inside = self.focus.step(&stops, shift, false);
                self.focused();
                return if inside { Keyed::Used } else { Keyed::Past { back: shift } };
            }
            (VK_SPACE | VK_RETURN, _) if repeat => {}
            (VK_SPACE | VK_RETURN, on) if stops.contains(&on) => self.act(on, now),
            // The charts: the range moved by a tenth of it, made shorter or longer, to the day's start or the present.
            (VK_LEFT | VK_RIGHT, Target::Chart) => {
                let (from, till) = self.range_chosen().bounds(now);
                let by = ((till - from) / 10).max(1) as i64;
                let held = Held { grip: Grip::Whole, x: 0.0, from, till };
                self.look(View::of(dragged(held, if key == VK_RIGHT { by } else { -by }, now), now));
                self.next_frame = Instant::now();
            }
            (VK_UP | VK_DOWN, Target::Chart) => self.zoom(0.5, if key == VK_UP { 1.0 } else { -1.0 }),
            (VK_HOME, Target::Chart) => {
                let (from, till) = self.range_chosen().bounds(now);
                let day = now + 1 - SECONDS;
                self.turn(View::of((day, day + (till - from)), now));
            }
            (VK_END, Target::Chart) => self.act(Target::Now, now),
            (VK_UP | VK_DOWN | VK_HOME | VK_END, Target::Row(field)) => {
                let at = self.row_tops.iter().position(|(of, _)| *of == field).unwrap_or(0);
                let last = self.row_tops.len().saturating_sub(1);
                let to = match key {
                    VK_UP => at.saturating_sub(1),
                    VK_DOWN => (at + 1).min(last),
                    VK_HOME => 0,
                    _ => last,
                };
                if let Some((field, _)) = self.row_tops.get(to).copied() {
                    self.focus.set(Target::Row(field), &stops);
                    self.focused();
                }
            }
            (VK_LEFT | VK_RIGHT, Target::Programs(_)) => {
                self.over_range = key == VK_RIGHT;
                self.focus.set(Target::Programs(self.over_range), &stops);
                self.next_frame = Instant::now();
            }
            (VK_UP, _) => self.scroll_page(-NOTCH),
            (VK_DOWN, _) => self.scroll_page(NOTCH),
            (VK_PRIOR, _) => self.scroll_page(-page),
            (VK_NEXT, _) => self.scroll_page(page),
            _ => return Keyed::Not,
        }
        // (The switch pressed is the other choice's now.)
        if let (Some(Target::Programs(_)), false) = (self.focus.on(), self.focus.on() == Some(&Target::Programs(self.over_range))) {
            self.focus.set(Target::Programs(self.over_range), &stops);
        }
        Keyed::Used
    }

    /// The ring round what has the focus.
    pub(super) fn paint_focus(&mut self, frame: &Frame, p: &Palette) {
        // (What it was on gone, or not to be pressed now: on nothing, till it is moved.)
        if self.focus.on().is_some_and(|on| !self.stops().contains(on)) {
            self.focus.lose();
        }
        if let Some(r) = self.focus_rect().filter(|r| self.keyboard && r.h > 0.0) {
            controls::ring(frame, &p.window, r, -1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page as if drawn: the list and the charts, the switches over them.
    fn drawn() -> Viewer {
        let mut viewer = Viewer::new(HWND::default(), false, Lang::Zh, &[]);
        let at = |x: f32, y: f32| Rect { x, y, w: 40.0, h: 20.0 };
        viewer.targets = vec![
            (at(700.0, 100.0), Target::Switch),
            (at(700.0, 300.0), Target::Now),
            (at(300.0, 350.0), Target::Row(Field::CpuTemp)),
            (at(300.0, 376.0), Target::Row(Field::CpuPower)),
            (at(600.0, 700.0), Target::Programs(false)),
            (at(640.0, 700.0), Target::Programs(true)),
            (at(300.0, 740.0), Target::ProgramsBy(By::Name)),
            (at(500.0, 740.0), Target::ProgramsBy(By::Cpu)),
        ];
        viewer.plot = Rect { x: 500.0, y: 340.0, w: 300.0, h: 200.0 };
        viewer.list = Rect { x: 300.0, y: 340.0, w: 180.0, h: 60.0 };
        viewer.list_most = 200.0;
        viewer.row_tops = vec![(Field::CpuTemp, 24.0), (Field::CpuPower, 50.0), (Field::CpuGhz, 76.0), (Field::CpuLoad, 102.0)];
        viewer
    }

    #[test]
    fn tab_goes_round_the_page_and_past_it() {
        let mut viewer = drawn();
        assert!(viewer.focus_in(false));
        let mut seen = vec![*viewer.focus.on().unwrap()];
        while viewer.key(VK_TAB, false, false) == Keyed::Used {
            seen.push(*viewer.focus.on().unwrap());
        }
        assert_eq!(seen, [Target::Switch, Target::Now, Target::Row(Field::CpuTemp), Target::Chart, Target::Programs(false), Target::ProgramsBy(By::Name), Target::ProgramsBy(By::Cpu)]);
        assert!(viewer.focus.on().is_none());
        assert!(viewer.focus_in(true));
        assert_eq!(viewer.focus.on(), Some(&Target::ProgramsBy(By::Cpu)));
    }

    #[test]
    fn the_arrows_go_along_the_list_and_move_the_range() {
        let mut viewer = drawn();
        viewer.focus_in(false);
        viewer.focus.set(Target::Row(Field::CpuTemp), &[]);
        for _ in 0..9 {
            assert_eq!(viewer.key(VK_DOWN, false, true), Keyed::Used);
        }
        assert_eq!(viewer.focus.on(), Some(&Target::Row(Field::CpuLoad)));
        assert_eq!(viewer.scroll_to, 102.0 + ROW_H - 60.0, "scrolled into view");
        viewer.key(VK_SPACE, false, false);
        assert_eq!(viewer.lines, [Field::CpuLoad]);
        viewer.key(VK_SPACE, false, true);
        assert_eq!(viewer.lines, [Field::CpuLoad], "held down: once");
        viewer.focus.set(Target::Chart, &[]);
        viewer.key(VK_LEFT, false, false);
        assert!(!viewer.view.live);
        assert_eq!(viewer.view.till - viewer.view.from, BEFORE);
        viewer.key(VK_DOWN, false, false);
        assert!(viewer.view.till - viewer.view.from > BEFORE);
        viewer.focus.set(Target::Programs(false), &[]);
        viewer.key(VK_RIGHT, false, false);
        assert!(viewer.over_range && viewer.focus.on() == Some(&Target::Programs(true)));
    }

    /// Keys pressed one after another each go on from the range chosen, shown yet or not: Home then Right is a little
    /// after the day's start, not back at the present.
    #[test]
    fn keys_go_on_from_the_range_chosen() {
        let mut viewer = drawn();
        viewer.focus_in(false);
        viewer.focus.set(Target::Chart, &[]);
        viewer.key(VK_HOME, false, false);
        assert_eq!(viewer.view, View::LAST, "still going");
        let start = viewer.range_chosen();
        viewer.key(VK_RIGHT, false, false);
        assert_eq!((viewer.view.from, viewer.view.till), (start.from + BEFORE / 10, start.till + BEFORE / 10));
        viewer.key(VK_HOME, false, false);
        viewer.key(VK_UP, false, false);
        assert!(!viewer.view.live && viewer.view.from < start.from + BEFORE, "{:?}", viewer.view);
    }

    /// With nothing drawn of a chart or a list there is no stop for them, and a focus on what is gone waits where it was.
    #[test]
    fn nothing_is_come_to_that_is_not_drawn() {
        let mut viewer = drawn();
        viewer.focus_in(false);
        viewer.focus.set(Target::Now, &viewer.stops());
        viewer.targets.retain(|(_, target)| !matches!(target, Target::Now | Target::Row(_)));
        (viewer.plot, viewer.list) = (Rect::default(), Rect::default());
        assert!(!viewer.stops().iter().any(|stop| matches!(stop, Target::Chart | Target::Row(_))));
        viewer.focus.lose();
        assert_eq!(viewer.key(VK_TAB, false, false), Keyed::Used);
        assert_eq!(viewer.focus.on(), Some(&Target::Programs(false)));
    }

    /// The wheel turns what is where it turned, whatever the keyboard did since the pointer moved.
    #[test]
    fn the_wheel_is_where_it_turns() {
        let mut viewer = drawn();
        viewer.focus_in(false);
        assert!(viewer.pointer.is_none());
        viewer.wheel(-120, (320.0, 350.0));
        assert_eq!(viewer.scroll_to, ROW_H * 2.0);
        viewer.wheel(120, (600.0, 400.0));
        assert_eq!(viewer.view.till - viewer.view.from, BEFORE * 4 / 5);
    }

    /// A range chosen by a button or a key: the box on the day's strip goes to it, the chart shown gives way to it, and
    /// one dragged to is there at once.
    #[test]
    fn a_range_chosen_is_gone_to() {
        let mut viewer = drawn();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
        let to = View::before(now - 7200);
        viewer.turn(to);
        assert_eq!(viewer.view, View::LAST, "shown till it has gone");
        assert_eq!(viewer.range_chosen(), to);
        let began = viewer.glide.unwrap().1;
        assert_eq!(viewer.boxed(now, began), View::LAST.bounds(now));
        let half = viewer.boxed(now, began + motion::LARGE / 4);
        assert!(half.0 < now - 600 && half.0 > to.from, "{half:?}");
        assert_eq!(viewer.boxed(now, began + motion::LARGE), (to.from, to.till));
        viewer.look(View::of((now - 900, now - 300), now));
        assert!(viewer.turning.is_none() && viewer.glide.is_none());
    }
}
