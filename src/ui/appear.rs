//! What opens as the pointer rests on what it opens from comes in the same way, from that (as the sound's plate in its
//! mock-up, which the owner asked on 2026-12-03 every such page to share): clear at first, moved `NEAR` DIPs toward
//! what it opened from and a little smaller (`FROM` as large), about the point of its edge nearest that (by the middle
//! of what it opened from: else it grew from a corner, away from it), seen whole and in place within `IN`, all on the
//! one curve, as a small thing comes on the screen (see `motion`). It goes back the same way from as far as it had come,
//! in two thirds of the time (`OUT`), as a thing leaves. With Windows' animation effects off, it fades in place over
//! `motion::REDUCED` instead, and back out in two thirds of that (see `takes_in`). The sound's page beside (see
//! `beside`), the lists and menus opened from a button or by a press (see `menu`), and the card of what the pointer
//! rests on (see `hover_card`).

use std::time::Duration;

use windows_numerics::Matrix3x2;

use super::motion;

pub const IN: Duration = motion::STANDARD;
pub const OUT: Duration = motion::leaving(IN);
pub const NEAR: f32 = 8.0;
pub const FROM: f32 = 0.985;

/// How long a page takes to come in: `IN`, or with Windows' animation effects off, `motion::REDUCED` (a fade alone).
pub fn takes_in() -> Duration {
    if motion::reduced() { motion::REDUCED } else { IN }
}

/// How long a page takes to go: two thirds of `takes_in`.
pub fn takes_out() -> Duration {
    motion::leaving(takes_in())
}

/// How far in a page is (0 to 1), `came` after it was shown: from `from` (as far as it was, shown again as it went).
pub fn coming(from: f32, came: Duration) -> f32 {
    from + (1.0 - from) * motion::ENTER.at(came.as_secs_f32() / takes_in().as_secs_f32())
}

/// How far in a page is (0 to 1), `went` after it began to go from as far in as `had`.
pub fn going(had: f32, went: Duration) -> f32 {
    had * (1.0 - motion::LEAVE.at(went.as_secs_f32() / takes_out().as_secs_f32()))
}

/// Where what a page opened from is, from the page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toward {
    Left,
    Right,
    Up,
    Down,
}

/// How far in a page is, coming in (see the top).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Appear {
    pub opacity: f32,
    /// How far toward what it opened from (DIPs, across and down), and how large about which point of its page.
    pub by: (f32, f32),
    pub size: f32,
    pub about: (f32, f32),
    /// How clear what is on its page is, its page aside (0 to 1): what it shows of something else coming in over the
    /// page, which stays (a card gliding from one thing's place to another's).
    pub content: f32,
}

impl Appear {
    /// In place, seen whole.
    pub const IN: Appear = Appear { opacity: 1.0, by: (0.0, 0.0), size: 1.0, about: (0.0, 0.0), content: 1.0 };

    /// `since` it was shown (none: shown in place at once), what it opened from `toward`, its page `area` large (DIPs),
    /// `along` its edge facing that how far the middle of what it opened from is (DIPs from that edge's start: its top,
    /// facing across; its left, facing up or down; kept on the edge).
    pub fn at(since: Option<Duration>, toward: Toward, area: (f32, f32), along: f32) -> Appear {
        match since {
            Some(since) => Appear::shown(coming(0.0, since), toward, area, along),
            None => Appear::IN,
        }
    }

    /// `shown` of the way in (0 to 1: see `coming` and `going`), as `at` says of the rest. (With Windows' animation
    /// effects off, faded alone, in place and as large as it is.)
    pub fn shown(shown: f32, toward: Toward, area: (f32, f32), along: f32) -> Appear {
        let opacity = shown.clamp(0.0, 1.0);
        let left = if motion::reduced() { 0.0 } else { 1.0 - opacity };
        let (way, about) = match toward {
            Toward::Left => ((-1.0, 0.0), (0.0, along.clamp(0.0, area.1))),
            Toward::Right => ((1.0, 0.0), (area.0, along.clamp(0.0, area.1))),
            Toward::Up => ((0.0, -1.0), (along.clamp(0.0, area.0), 0.0)),
            Toward::Down => ((0.0, 1.0), (along.clamp(0.0, area.0), area.1)),
        };
        Appear { opacity, by: (way.0 * NEAR * left, way.1 * NEAR * left), size: 1.0 - (1.0 - FROM) * left, about, content: 1.0 }
    }

    /// Whether it is in place, seen whole.
    pub fn done(&self) -> bool {
        self.opacity >= 1.0 && self.by == (0.0, 0.0) && self.size >= 1.0 && self.content >= 1.0
    }

    /// How its page is placed (DIPs, from the page's corner): made as large as it is about its point, then moved.
    pub fn matrix(&self) -> Matrix3x2 {
        self.matrix_in(1.0)
    }

    /// Where on its page (DIPs, from the page's corner) the point `at` it is drawn at is: what is pressed there as it
    /// moves in, tested where it is drawn, not where it is to come to.
    pub fn back(&self, at: (f32, f32)) -> (f32, f32) {
        let size = self.size.max(f32::EPSILON);
        ((at.0 - self.about.0 - self.by.0) / size + self.about.0, (at.1 - self.about.1 - self.by.1) / size + self.about.1)
    }

    /// As `matrix`, in px `scale` DIPs to a pixel.
    pub fn matrix_in(&self, scale: f32) -> Matrix3x2 {
        let (x, y) = (self.about.0 * scale, self.about.1 * scale);
        Matrix3x2::translation(-x, -y) * Matrix3x2 { M11: self.size, M12: 0.0, M21: 0.0, M22: self.size, M31: 0.0, M32: 0.0 } * Matrix3x2::translation(x + self.by.0 * scale, y + self.by.1 * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It starts clear, `NEAR` toward what it opened from and `FROM` as large, about its corner nearest that; seen whole
    /// and in place by `IN`, both on the one curve, or at once with motion off. Going, it goes from as far as it had
    /// come, gone by `OUT`.
    #[test]
    fn a_page_comes_in_from_what_it_opened_from() {
        let area = (300.0, 200.0);
        let start = Appear::at(Some(Duration::ZERO), Toward::Right, area, 0.0);
        assert_eq!((start.opacity, start.by, start.size, start.about), (0.0, (NEAR, 0.0), FROM, (area.0, 0.0)));
        assert_eq!(Appear::at(Some(Duration::ZERO), Toward::Left, area, 0.0).by, (-NEAR, 0.0));
        assert_eq!(Appear::at(Some(Duration::ZERO), Toward::Up, area, 0.0).by, (0.0, -NEAR));
        let down = Appear::at(Some(Duration::ZERO), Toward::Down, area, 40.0);
        assert_eq!((down.by, down.about), ((0.0, NEAR), (40.0, area.1)));
        // (About the point of its edge by the middle of what it opened from, kept on the edge.)
        assert_eq!(Appear::at(Some(Duration::ZERO), Toward::Left, area, 90.0).about, (0.0, 90.0));
        assert_eq!(Appear::at(Some(Duration::ZERO), Toward::Right, area, 900.0).about, (area.0, area.1));
        let half = Appear::at(Some(IN / 2), Toward::Right, area, 0.0);
        assert!(half.opacity > 0.5 && half.opacity < 1.0 && (half.by.0 - NEAR * (1.0 - half.opacity)).abs() < 1e-4, "{half:?}");
        assert!(Appear::at(Some(IN), Toward::Right, area, 0.0).done());
        // (Going: from as far as it had come, less and less in, gone by `OUT`.)
        let had = coming(0.0, IN / 2);
        assert!((going(had, Duration::ZERO) - had).abs() < 1e-6);
        assert!(going(had, OUT / 2) < had && going(had, OUT / 2) > 0.0);
        assert_eq!(going(had, OUT), 0.0);
        // (Shown again as it went: from as far as it was.)
        assert!((coming(0.3, Duration::ZERO) - 0.3).abs() < 1e-6 && coming(0.3, IN) == 1.0);
        assert!(Appear::at(None, Toward::Right, area, 0.0).done());
        // (Its corner by what it opened from stays there as it grows, but for how far it is moved.)
        let m = start.matrix();
        let corner = (area.0 * m.M11 + m.M31, m.M32);
        assert!((corner.0 - (area.0 + NEAR)).abs() < 1e-3 && corner.1.abs() < 1e-3, "{corner:?}");
        // (In px, the same as drawn at twice the size.)
        let px = start.matrix_in(2.0);
        assert!((area.0 * 2.0 * px.M11 + px.M31 - (area.0 + NEAR) * 2.0).abs() < 1e-3);
    }
}
