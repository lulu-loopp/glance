//! The disk organizer from the keyboard: Tab round its stops (the drives, the way to the folder shown, the filters, the
//! map, its legend, the lists, the foot), the arrows from one block of the map to the next and from one row to the next,
//! Enter doing what a click does, Delete gathering what has the focus to go, and the menu key what a right-click does.
//! A card up has the keys to itself. The menus are the window's (see `take_menu`).

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_APPS, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP};

use super::controls::{Keyed, MenuAsked};
use super::paint::row_height;
use super::*;

impl Organizer {
    /// Where a spot comes as Tab goes round: its part of the page, or none where it is no stop of its own.
    fn part(target: &Target) -> Option<u8> {
        Some(match target {
            Target::Pcs => 0,
            Target::Drive(_) | Target::DriveMore(_) => 1,
            Target::Back | Target::Crumb(_) | Target::CrumbMore(_) => 2,
            Target::StopReading | Target::FilterOld | Target::FilterSize | Target::FilterPreset => 3,
            Target::IndexOn | Target::ReadDrive | Target::Retry | Target::ViewLocal => 4,
            Target::Map => 5,
            Target::AddTool(_) | Target::ReleaseTool(_) => 6,
            Target::Legend(_) => 7,
            Target::Tab(_) => 8,
            Target::AddAll => 9,
            Target::Row(_) | Target::TypeRow(_) | Target::AgeRow(_) => 10,
            Target::Ungather(_) | Target::GatheredMore(_) | Target::UngatherAll | Target::Commit | Target::Undo | Target::EmptyNow | Target::StopFetch => 11,
            _ => return None,
        })
    }

    /// The stops of the page as it was last drawn, in the order they are read: part by part, each from its top left. The
    /// list is one, at the row the focus is on, else the one chosen, else the first in view. A card up has them alone,
    /// its closing last.
    pub(super) fn stops(&self) -> Vec<Target> {
        if self.plate.is_some() {
            let mut acts: Vec<&(Rect, Target)> = self.targets.iter().filter(|(_, target)| matches!(target, Target::PlateAct(_))).collect();
            // (Its closing corner after what it asks. A button that closes it too is known as it, and is where that is.)
            acts.sort_by(|(a, _), (b, _)| (a.h < 28.0).cmp(&(b.h < 28.0)).then(a.y.total_cmp(&b.y)).then(a.x.total_cmp(&b.x)));
            let mut stops: Vec<Target> = Vec::new();
            for (_, target) in acts {
                if !stops.contains(target) {
                    stops.push(target.clone());
                }
            }
            return stops;
        }
        let mut spots: Vec<(u8, Rect, Target)> = self.targets.iter().filter_map(|(at, target)| Self::part(target).map(|part| (part, *at, target.clone()))).collect();
        spots.sort_by(|a, b| {
            // (Legend's chips go on over lines. Elsewhere a part is one line, its spots of different heights.)
            let line = |part: u8, at: &Rect| if part == 7 { at.y } else { 0.0 };
            a.0.cmp(&b.0).then(line(a.0, &a.1).total_cmp(&line(b.0, &b.1))).then(a.1.x.total_cmp(&b.1.x)).then(a.1.y.total_cmp(&b.1.y))
        });
        let row = self.focused_row().or_else(|| self.chosen_row()).filter(|at| *at < self.list_count()).and_then(|at| self.row_target(at));
        let mut stops: Vec<Target> = Vec::new();
        let mut listed = false;
        for (part, _, target) in spots {
            if part != 10 {
                stops.push(target);
            } else if !std::mem::replace(&mut listed, true) {
                // (A tool of the row the focus is on: the list's stop meanwhile.)
                let tool = self.focus_on.on().filter(|on| matches!(on, Target::RowAdd(_) | Target::RowRelease(_)) && self.drawn(on)).cloned();
                stops.push(tool.or(row.clone()).unwrap_or(target));
            }
        }
        stops
    }

    /// The row the focus is on (or on a tool of).
    pub(super) fn focused_row(&self) -> Option<usize> {
        match self.focus_on.on().filter(|_| self.keyboard)? {
            Target::Row(at) | Target::RowAdd(at) | Target::RowRelease(at) => Some(*at),
            Target::AgeRow(at) => Some(*at),
            Target::TypeRow(extension) => self.shown.as_ref()?.detail.extensions.iter().position(|listed| listed.extension == *extension),
            _ => None,
        }
    }

    /// The row of what is chosen, or lights the map.
    fn chosen_row(&self) -> Option<usize> {
        (0..self.list_count()).find(|&at| match self.row_target(at) {
            Some(Target::Row(at)) => self.shown.as_ref().and_then(|shown| shown.detail.rows.get(at)).is_some_and(|row| self.chosen.as_ref() == Some(&row.path)),
            Some(Target::TypeRow(extension)) => self.light == Some(Light::Extension(extension)),
            Some(Target::AgeRow(age)) => self.light == Some(Light::Age(age)),
            _ => false,
        })
    }

    /// What the row at `at` of the list shown is.
    fn row_target(&self, at: usize) -> Option<Target> {
        let shown = self.shown.as_ref()?;
        match self.tab {
            Tab::Largest => (at < shown.detail.rows.len()).then_some(Target::Row(at)),
            Tab::Types => shown.detail.extensions.get(at).map(|listed| Target::TypeRow(listed.extension.clone())),
            Tab::Ages => (at < crate::disk::AGES).then_some(Target::AgeRow(at)),
        }
    }

    /// Whether the keyboard is on the map.
    pub(super) fn on_map(&self) -> bool {
        self.keyboard && matches!(self.focus_on.on(), Some(Target::Map | Target::AddTool(_) | Target::ReleaseTool(_)))
    }

    /// Whether `target` was there to be pressed as the page was last drawn.
    fn drawn(&self, target: &Target) -> bool {
        self.targets.iter().any(|(_, spot)| spot == target)
    }

    /// How a block is known from one reading to the next.
    fn block_id(placed: &Placed) -> BlockId {
        let (node, many) = match &placed.block.item {
            Item::Node(node) => (*node, false),
            Item::Many { folder, .. } => (*folder, true),
        };
        BlockId { many, what: placed.shown.tree.nodes[node].what, path: placed.shown.paths[node].clone() }
    }

    /// The block the keyboard is on, where the map has it still: its place in the layout.
    pub(super) fn block_selected(&self) -> Option<usize> {
        let id = self.block_on.as_ref()?;
        self.laid.iter().position(|placed| Self::block_id(placed) == *id)
    }

    fn select_block(&mut self, at: Option<usize>) {
        self.block_on = at.and_then(|at| self.laid.get(at)).map(Self::block_id);
    }

    /// The block told of and with its tools up: the keyboard's while it is on the map, else the one under the pointer.
    pub(super) fn pointed(&self) -> Option<usize> {
        if self.on_map() { self.block_selected() } else { self.hover }
    }

    /// The focus kept on what it was on as the page shows another reading: a file's row wherever it is listed now, its
    /// tool only where it is still there. On nothing where what it was on is gone, so that no key acts on another.
    pub(super) fn refocus(&mut self) {
        let row = self.row_on.as_ref().and_then(|path| self.shown.as_ref()?.detail.rows.iter().position(|row| row.path == *path));
        let moved = |target: &Target| match target {
            Target::Row(_) => row.map(Target::Row),
            Target::RowAdd(_) => row.map(Target::RowAdd),
            Target::RowRelease(_) => row.map(Target::RowRelease),
            Target::AddTool(_) | Target::ReleaseTool(_) => Some(Target::Map),
            other => Some(other.clone()),
        };
        match self.focus_on.on().map(moved) {
            Some(Some(on)) if self.focus_on.on() != Some(&on) => self.focus_on.set(on, &[]),
            Some(None) => self.focus_on.lose(),
            _ => {}
        }
        self.focus_before = self.focus_before.take().and_then(|before| moved(&before));
    }

    /// Another drive or another PC shown: what the focus was on of the one before is not there, whatever is listed in its
    /// place (another PC's file may have the same path).
    pub(super) fn focus_elsewhere(&mut self) {
        (self.row_on, self.block_on, self.focus_before) = (None, None, None);
        if matches!(self.focus_on.on(), Some(Target::Row(_) | Target::RowAdd(_) | Target::RowRelease(_) | Target::AddTool(_) | Target::ReleaseTool(_) | Target::PlateAct(_))) {
            self.focus_on.lose();
        }
    }

    /// The block the keyboard is on, and where its tag is told from (the window's DIPs).
    pub(super) fn focused_block(&self) -> Option<(usize, (f32, f32))> {
        let at = self.block_selected().filter(|_| self.on_map() && self.plate.is_none())?;
        let block = self.laid.get(at)?.block.at;
        Some((at, (self.map_at.x + block.x + block.w.min(160.0) / 2.0, self.map_at.y + block.y + block.h.min(80.0) / 2.0)))
    }

    /// The first block the keyboard comes to: the largest that is no folder's ground, as the map draws the largest first.
    pub(super) fn first_block(&self) -> Option<usize> {
        self.laid.iter().position(|placed| !placed.block.group).or((!self.laid.is_empty()).then_some(0))
    }

    /// Where each block is told apart by the arrows: a ground by the line its name is on, over what it holds.
    fn block_boxes(&self) -> Vec<Rect> {
        self.laid
            .iter()
            .map(|placed| {
                let at = placed.block.at;
                if placed.block.group { Rect { h: at.h.min(crate::disk::map::LABEL), ..at } } else { at }
            })
            .collect()
    }

    /// The page has the focus from the window's list of pages: at its first stop, or (`back`) its last. Whether it has any.
    pub fn focus_in(&mut self, back: bool) -> bool {
        let stops = self.stops();
        let any = self.focus_on.enter(&stops, back);
        self.keyboard = true;
        self.focused();
        any
    }

    /// Whether the page has the keyboard's focus.
    pub fn has_focus(&self) -> bool {
        self.focus_on.is_here()
    }

    /// The focus gone to the window's list of pages, by a press there.
    pub fn focus_out(&mut self) {
        self.focus_on.clear();
        self.keyboard = false;
    }

    /// The focus gone elsewhere: what the pointer is over says nothing till it moves, and what the focus is on is seen.
    fn focused(&mut self) {
        self.next_frame = Instant::now();
        if let Some(at) = self.pointer.take() {
            self.pointer_was = Some(at);
        }
        self.hover = None;
        self.row_on = match self.focus_on.on() {
            Some(Target::Row(at) | Target::RowAdd(at) | Target::RowRelease(at)) => self.shown.as_ref().and_then(|shown| shown.detail.rows.get(*at)).map(|row| row.path.clone()),
            _ => None,
        };
        if let Some(at) = self.focused_row() {
            let (top, row_h, area) = (at as f32 * row_height(self.tab), row_height(self.tab), self.list_area());
            if top < self.scroll_to {
                self.scroll_to = top;
            } else if top + row_h > self.scroll_to + area.h {
                self.scroll_to = top + row_h - area.h;
            }
        }
    }

    /// A key pressed on the page (`repeat`: held down).
    pub fn key(&mut self, key: VIRTUAL_KEY, shift: bool, repeat: bool) -> Keyed {
        if self.plate.is_some() {
            return self.card_key(key, shift, repeat);
        }
        match key {
            VK_ESCAPE => return if self.escape() { Keyed::Not } else { Keyed::Used },
            VK_BACK => {
                self.up_a_folder();
                return Keyed::Used;
            }
            _ => {}
        }
        if !self.has_focus() {
            return Keyed::Not;
        }
        // (Used again after the pointer: where the focus is shown first, before a key does anything to it.)
        if !std::mem::replace(&mut self.keyboard, true) {
            self.focused();
            if matches!(key, VK_SPACE | VK_RETURN | VK_DELETE | VK_APPS) || key == VK_F10 && shift {
                return Keyed::Used;
            }
        }
        let stops = self.stops();
        let on = self.focus_on.on().cloned().filter(|on| stops.contains(on));
        match key {
            VK_TAB => {
                let inside = self.focus_on.step(&stops, shift, false);
                self.focused();
                // (Come to the map: on the block it was on, else the first.)
                if self.focus_on.on() == Some(&Target::Map) && self.block_selected().is_none() {
                    self.select_block(self.first_block());
                }
                return if inside { Keyed::Used } else { Keyed::Past { back: shift } };
            }
            VK_SPACE | VK_RETURN if repeat => {}
            VK_SPACE | VK_RETURN => match on {
                Some(Target::Map) => {
                    if let Some(at) = self.block_selected() {
                        self.click_block(at);
                    }
                }
                Some(Target::Row(at)) => self.turn_row(at),
                Some(target) => self.act(target),
                None => {}
            },
            VK_DELETE if repeat || self.viewing() || self.pending.is_some() => {}
            VK_DELETE => {
                if let Some(about) = self.focused_about() {
                    self.gather(&about);
                }
            }
            VK_APPS => self.menu_of_focused(),
            VK_F10 if shift => self.menu_of_focused(),
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if on == Some(Target::Map) => {
                // (The one it was on gone: the first, and on from there with the next.)
                let to = match self.block_selected() {
                    Some(from) => toward(&self.block_boxes(), from, key).unwrap_or(from),
                    None => self.first_block().unwrap_or(0),
                };
                self.select_block(Some(to));
                self.next_frame = Instant::now();
            }
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END if self.focused_row().is_some() => {
                let (at, last) = (self.focused_row().unwrap_or(0), self.list_count().saturating_sub(1));
                let page = ((self.list_area().h / row_height(self.tab)) as usize).max(1);
                let to = match key {
                    VK_UP => at.saturating_sub(1),
                    VK_DOWN => at + 1,
                    VK_PRIOR => at.saturating_sub(page),
                    VK_NEXT => at + page,
                    VK_HOME => 0,
                    _ => last,
                };
                if let Some(row) = self.row_target(to.min(last)) {
                    self.focus_on.set(row, &stops);
                    self.focused();
                }
            }
            // A row's tools, right of it.
            VK_LEFT | VK_RIGHT if self.focused_row().is_some() => {
                let at = self.focused_row().unwrap_or(0);
                let tools = [Target::Row(at), Target::RowRelease(at), Target::RowAdd(at)];
                let there: Vec<Target> = tools.into_iter().filter(|tool| matches!(tool, Target::Row(_)) || self.drawn(tool)).collect();
                let here = there.iter().position(|tool| Some(tool) == self.focus_on.on()).unwrap_or(0);
                let to = if key == VK_RIGHT { (here + 1).min(there.len() - 1) } else { here.saturating_sub(1) };
                if self.tab == Tab::Largest {
                    self.focus_on.set(there[to].clone(), &stops);
                    self.focused();
                }
            }
            _ => return Keyed::Not,
        }
        Keyed::Used
    }

    /// A key with a card up: Tab goes round what it asks, Enter does the one with the focus, Esc closes it. None other
    /// does anything, nor reaches what is under it.
    fn card_key(&mut self, key: VIRTUAL_KEY, shift: bool, repeat: bool) -> Keyed {
        self.next_frame = Instant::now();
        let stops = self.stops();
        match key {
            VK_ESCAPE => self.plate = None,
            VK_TAB => {
                self.keyboard = true;
                self.focus_on.step(&stops, shift, true);
            }
            // (Its ring not seen yet, the pointer used last: shown first.)
            VK_SPACE | VK_RETURN if !repeat && !std::mem::replace(&mut self.keyboard, true) => {}
            VK_SPACE | VK_RETURN if !repeat => {
                if let Some(on) = self.focus_on.on().filter(|on| stops.contains(on)).cloned() {
                    self.act(on);
                }
            }
            _ => {}
        }
        Keyed::Used
    }

    /// What the focus is on, where it is a thing of the drive's: a block of the map, a row of the largest files.
    pub(super) fn focused_about(&self) -> Option<paint::About> {
        match self.focus_on.on()? {
            Target::Map => self.block_selected().and_then(|at| self.laid.get(at)).map(|placed| self.about(&placed.shown, &placed.block.item)).filter(|about| about.info.is_none() && !matches!(about.what, Some(What::File { system: true }))),
            Target::Row(at) => self.row_about(*at),
            _ => None,
        }
    }

    fn menu_of_focused(&mut self) {
        let at = match (self.focus_on.on(), self.focused_block()) {
            (Some(Target::Map), Some((_, (x, y)))) => Rect { x, y, w: 0.0, h: 0.0 },
            (Some(target), _) => {
                let row = self.target_rect(target);
                Rect { x: row.x + 36.0, y: row.y, w: 0.0, h: row.h }
            }
            _ => return,
        };
        if let Some(about) = self.focused_about() {
            self.open_item_menu(about, at);
        }
    }

    /// The menu asked for since this was last asked: the window puts it up (see `controls::MenuAsked`), and tells what
    /// was chosen (`menu_done`).
    pub fn take_menu(&mut self) -> Option<MenuAsked> {
        if self.menu.is_none() {
            self.menu_up = false;
        }
        let menu = self.menu.as_ref().filter(|_| !self.menu_up)?;
        let (items, acts) = self.menu_items(menu).into_iter().unzip();
        let asked = MenuAsked { items, from: menu.under.into(), button: !matches!(menu.of, MenuOf::Item(_)) };
        self.menu_up = true;
        self.menu_acts = acts;
        Some(asked)
    }

    /// The menu put up done with: the item at `choice` chosen (none: left).
    pub fn menu_done(&mut self, choice: Option<usize>) {
        self.menu_up = false;
        self.next_frame = Instant::now();
        let Some(menu) = self.menu.clone() else { return };
        // (What the item chosen does as it was put up, whatever the list it told of is by now.)
        match choice.and_then(|at| std::mem::take(&mut self.menu_acts).into_iter().nth(at)) {
            Some(target) => self.act(target),
            None => self.menu = None,
        }
        // (Each act takes its menu away, or asks for one anew.)
        if self.menu == Some(menu) {
            self.menu = None;
        }
    }

    /// The ring round what has the focus, where it was last drawn.
    pub(super) fn paint_focus(&mut self, frame: &Frame, p: &Palette) {
        // (A card come up while the keyboard is in use: on the first of what it asks, which never is what cannot be
        // undone. One gone: back where the focus was.)
        if self.plate.is_some() {
            let stops = self.stops();
            if !self.focus_on.on().is_some_and(|on| stops.contains(on)) {
                if let Some(first) = stops.first().cloned() {
                    // (From one card to another, as its asking to be confirmed: what had it before the first.)
                    if let Some(on) = self.focus_on.on().filter(|on| !matches!(on, Target::PlateAct(_))) {
                        self.focus_before = Some(on.clone());
                    }
                    self.focus_on.set(first, &stops);
                }
            }
        } else if matches!(self.focus_on.on(), Some(Target::PlateAct(_))) {
            match self.focus_before.take() {
                Some(before) => self.focus_on.set(before, &[]),
                None => self.focus_on.lose(),
            }
        }
        // (A tool no longer there, as it did what it does: back on what it was a tool of.)
        match self.focus_on.on().filter(|on| !self.drawn(on)) {
            Some(Target::RowAdd(at) | Target::RowRelease(at)) => self.focus_on.set(Target::Row(*at), &[]),
            Some(Target::AddTool(_) | Target::ReleaseTool(_)) => self.focus_on.set(Target::Map, &[]),
            _ => {}
        }
        if !self.keyboard {
            return;
        }
        let Some(on) = self.focus_on.on().cloned() else { return };
        let r = match (&on, self.focused_block()) {
            (Target::Map, Some((at, _))) if self.anim.is_none() => {
                let block = self.block_boxes()[at];
                Rect { x: self.map_at.x + block.x, y: self.map_at.y + block.y, ..block }
            }
            // (On none of its blocks yet: round the map.)
            (Target::Map, None) if self.anim.is_none() => self.map_at,
            (Target::Map, _) => return,
            _ => self.target_rect(&on),
        };
        if r.w > 0.0 && r.h > 0.0 {
            controls::ring(frame, &p.window, r, -1.0);
        }
    }
}

/// The box of `boxes` the arrow `key` goes to from the one at `from`: the nearest past its edge that way, one beside it
/// before one aside of it.
fn toward(boxes: &[Rect], from: usize, key: VIRTUAL_KEY) -> Option<usize> {
    let here = boxes.get(from)?;
    // (Each box as it lies along the way gone and across it: its near edge, and what it spans across.)
    let along = |r: &Rect| match key {
        VK_RIGHT => (r.x, r.x + r.w, r.y, r.y + r.h),
        VK_LEFT => (-(r.x + r.w), -r.x, r.y, r.y + r.h),
        VK_DOWN => (r.y, r.y + r.h, r.x, r.x + r.w),
        _ => (-(r.y + r.h), -r.y, r.x, r.x + r.w),
    };
    let (near, far, start, end) = along(here);
    let middle = (start + end) / 2.0;
    boxes
        .iter()
        .enumerate()
        .filter(|(at, _)| *at != from)
        .filter_map(|(at, r)| {
            let (its_near, its_far, its_start, its_end) = along(r);
            // (Past it that way: beginning no nearer than it does, and ending farther.)
            if its_near < far - 1.0 && !(its_near > near && its_far > far + 1.0) || its_far <= far {
                return None;
            }
            let ahead = (its_near - far).max(0.0);
            let aside = (its_start - end).max(start - its_end).max(0.0);
            let off = (its_start - middle).max(middle - its_end).max(0.0);
            Some((at, ahead + 4.0 * aside + 0.1 * off))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Each box is come to by the arrows from any other: none of the map is out of the keyboard's reach.
    #[test]
    fn the_arrows_reach_every_block() {
        // A folder's name over two blocks, a tall block beside them, two short ones under the lot.
        let boxes = [boxed(0.0, 0.0, 100.0, 20.0), boxed(4.0, 22.0, 46.0, 60.0), boxed(52.0, 22.0, 44.0, 60.0), boxed(104.0, 0.0, 60.0, 84.0), boxed(0.0, 88.0, 90.0, 30.0), boxed(94.0, 88.0, 70.0, 30.0)];
        for from in 0..boxes.len() {
            let mut reached = vec![from];
            let mut next = 0;
            while next < reached.len() {
                for key in [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN] {
                    if let Some(to) = toward(&boxes, reached[next], key).filter(|to| !reached.contains(to)) {
                        reached.push(to);
                    }
                }
                next += 1;
            }
            assert_eq!(reached.len(), boxes.len(), "from {from}: {reached:?}");
        }
        assert_eq!(toward(&boxes, 1, VK_RIGHT), Some(2));
        assert_eq!(toward(&boxes, 1, VK_UP), Some(0));
        assert_eq!(toward(&boxes, 2, VK_RIGHT), Some(3));
        assert_eq!(toward(&boxes, 0, VK_LEFT), None);
        assert_eq!(toward(&boxes, 5, VK_DOWN), None);
    }
}
