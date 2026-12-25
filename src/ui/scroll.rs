//! A list scrolled in a window of its own: by the wheel, which it goes after as every list does (see
//! `panel::SCROLL_EASE`), and by its bar's thumb, dragged. What it lists and where its bar is are its window's.

use std::time::Instant;

/// The least a thumb is tall (DIPs), and how far to either side of it a press still takes it.
const THUMB: f32 = 24.0;
const NEAR: f32 = 5.0;

/// How far a list is scrolled (DIPs): as drawn, where it is going, the most it can be, since when it was last eased, and
/// how far down its thumb it is held, while it is.
#[derive(Default)]
pub struct Scroll {
    at: f32,
    target: f32,
    most: f32,
    eased: Option<Instant>,
    held: Option<f32>,
}

impl Scroll {
    /// How far it is scrolled, as it is drawn.
    pub fn at(&self) -> f32 {
        self.at
    }

    /// Whether it lists more than shows.
    pub fn scrolls(&self) -> bool {
        self.most > 0.0
    }

    /// The most it can be scrolled now, kept within it.
    pub fn within(&mut self, most: f32) {
        self.most = most.max(0.0);
        self.at = self.at.clamp(0.0, self.most);
        self.target = self.target.clamp(0.0, self.most);
    }

    /// The wheel turned by `by` (DIPs, on down the list where more than none): gone after.
    pub fn by(&mut self, by: f32) {
        self.target = (self.target + by).clamp(0.0, self.most);
    }

    /// At `to` at once (another list, from its start).
    pub fn to(&mut self, to: f32) {
        (self.at, self.target) = (to, to);
    }

    /// What is from `top` to `foot` down the list brought into view, `room` of it showing, as near as it is: gone after.
    pub fn show(&mut self, top: f32, foot: f32, room: f32) {
        self.target = self.target.max(foot - room).min(top).clamp(0.0, self.most);
    }

    /// On its way at `now`: whether it still moves. (With Windows' animation effects off, there at once.)
    pub fn ease(&mut self, now: Instant) -> bool {
        let left = self.target - self.at;
        if left.abs() < 0.25 || super::motion::reduced() {
            (self.at, self.eased) = (self.target, None);
            return false;
        }
        let since = self.eased.replace(now).map_or(super::motion::frame(), |last| now.saturating_duration_since(last));
        let to = self.at + left * (1.0 - (-since.as_secs_f32() / crate::panel::SCROLL_EASE).exp());
        // (So far down a long list that a step so small is none, as it is counted: there.)
        if to == self.at && !since.is_zero() {
            (self.at, self.eased) = (self.target, None);
            return false;
        }
        self.at = to;
        true
    }

    /// Its bar's thumb, where the bar goes from `top` for `tall`: from where, how tall. None where all of it shows.
    pub fn thumb(&self, top: f32, tall: f32) -> Option<(f32, f32)> {
        if self.most <= 0.0 {
            return None;
        }
        let thumb = (tall * tall / (tall + self.most)).max(THUMB).min(tall);
        Some((top + (tall - thumb) * self.at / self.most, thumb))
    }

    /// The room a press on its thumb is taken in, the bar's middle at `middle` across (see `thumb`).
    pub fn thumb_hit(&self, middle: f32, top: f32, tall: f32) -> Option<(f32, f32, f32, f32)> {
        self.thumb(top, tall).map(|(at, thumb)| (middle - NEAR, at, 2.0 * NEAR, thumb))
    }

    /// Its thumb taken at `y`.
    pub fn hold(&mut self, y: f32, top: f32, tall: f32) {
        self.held = self.thumb(top, tall).map(|(at, _)| y - at);
        self.target = self.at;
    }

    pub fn held(&self) -> bool {
        self.held.is_some()
    }

    /// Its thumb, held, at `y` now: scrolled so as to be there, at once.
    pub fn drag(&mut self, y: f32, top: f32, tall: f32) {
        let (Some(grab), Some((_, thumb))) = (self.held, self.thumb(top, tall)) else { return };
        if tall > thumb {
            self.to(((y - grab - top) / (tall - thumb) * self.most).clamp(0.0, self.most));
        }
    }

    pub fn let_go(&mut self) {
        self.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn of(most: f32) -> Scroll {
        let mut scroll = Scroll::default();
        scroll.within(most);
        scroll
    }

    /// Taken anywhere on it, the thumb stays under the pointer, the list at its end as the thumb is at the bar's.
    #[test]
    fn the_thumb_follows_the_pointer() {
        let mut scroll = of(300.0);
        let (top, tall) = (50.0, 100.0);
        assert_eq!(scroll.thumb(top, tall), Some((50.0, 25.0)));
        scroll.hold(60.0, top, tall);
        assert!(scroll.held());
        scroll.drag(97.5, top, tall);
        assert_eq!(scroll.at(), 150.0);
        assert_eq!(scroll.thumb(top, tall), Some((87.5, 25.0)), "still 10 down it");
        scroll.drag(500.0, top, tall);
        assert_eq!(scroll.at(), 300.0);
        scroll.drag(-500.0, top, tall);
        assert_eq!(scroll.at(), 0.0);
        scroll.let_go();
        scroll.drag(97.5, top, tall);
        assert_eq!(scroll.at(), 0.0, "held no more");
        // (Of a long list, no smaller than may be taken.)
        assert_eq!(of(100_000.0).thumb(0.0, 100.0).unwrap().1, THUMB);
        assert_eq!(of(0.0).thumb(0.0, 100.0), None);
    }

    /// The wheel is gone after, coming to rest there. Fewer listed, it stays within them.
    #[test]
    fn the_wheel_is_gone_after() {
        let mut scroll = of(300.0);
        scroll.by(120.0);
        assert_eq!(scroll.at(), 0.0);
        let from = Instant::now();
        assert!(scroll.ease(from));
        let part = scroll.at();
        assert!(part > 0.0 && part < 120.0);
        for n in 1..200u64 {
            scroll.ease(from + Duration::from_millis(8 * n));
        }
        assert_eq!(scroll.at(), 120.0);
        scroll.within(40.0);
        assert_eq!(scroll.at(), 40.0);
    }

    /// Far down a very long list, where what is left is too little to be counted there, it comes to rest too.
    #[test]
    fn it_rests_far_down_a_long_list() {
        let mut scroll = of(3_000_000.0);
        scroll.to(2_231_496.0);
        scroll.by(-60.0);
        let from = Instant::now();
        let rested = (0..2000u64).find(|n| !scroll.ease(from + Duration::from_millis(16 * n)));
        assert!(rested.is_some_and(|frames| frames < 200), "{rested:?}");
        assert_eq!(scroll.at(), 2_231_436.0);
    }

    /// A row is brought into view by as little as shows it whole, not at all where it does.
    #[test]
    fn a_row_is_brought_into_view() {
        let mut scroll = of(300.0);
        scroll.show(0.0, 40.0, 100.0);
        assert_eq!(scroll.target, 0.0);
        scroll.show(80.0, 120.0, 100.0);
        assert_eq!(scroll.target, 20.0);
        scroll.show(10.0, 50.0, 100.0);
        assert_eq!(scroll.target, 10.0);
    }
}
