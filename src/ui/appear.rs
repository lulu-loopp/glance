//! What opens as the pointer rests on what it opens from comes in the same way, from that (as the sound's plate in its
//! mock-up, which the owner asked on 2026-12-03 every such page to share): clear at first and seen whole within `FADE`,
//! moved `NEAR` DIPs toward what it opened from and a little smaller (`FROM` as large), about the point of its edge
//! nearest that (by the middle of what it opened from: else it grew from a corner, away from it), eased into place
//! within `SETTLE`. The sound's page beside (see `beside`), the list of the PCs opened from a name, and
//! the card of what the pointer rests on (see `hover_card`).

use std::time::Duration;

use windows_numerics::Matrix3x2;

pub const FADE: Duration = Duration::from_millis(160);
pub const SETTLE: Duration = Duration::from_millis(220);
pub const NEAR: f32 = 8.0;
pub const FROM: f32 = 0.985;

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
}

impl Appear {
    /// In place, seen whole.
    pub const IN: Appear = Appear { opacity: 1.0, by: (0.0, 0.0), size: 1.0, about: (0.0, 0.0) };

    /// `since` it was shown (none: shown in place at once), what it opened from `toward`, its page `area` large (DIPs),
    /// `along` its edge facing that how far the middle of what it opened from is (DIPs from that edge's start: its top,
    /// facing across; its left, facing up or down; kept on the edge).
    pub fn at(since: Option<Duration>, toward: Toward, area: (f32, f32), along: f32) -> Appear {
        let Some(since) = since else { return Appear::IN };
        let opacity = (since.as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        let left = 1.0 - super::morph::ease(since.as_secs_f32() / SETTLE.as_secs_f32());
        let (way, about) = match toward {
            Toward::Left => ((-1.0, 0.0), (0.0, along.clamp(0.0, area.1))),
            Toward::Right => ((1.0, 0.0), (area.0, along.clamp(0.0, area.1))),
            Toward::Up => ((0.0, -1.0), (along.clamp(0.0, area.0), 0.0)),
            Toward::Down => ((0.0, 1.0), (along.clamp(0.0, area.0), area.1)),
        };
        Appear { opacity, by: (way.0 * NEAR * left, way.1 * NEAR * left), size: 1.0 - (1.0 - FROM) * left, about }
    }

    /// Whether it is in place, seen whole.
    pub fn done(&self) -> bool {
        self.opacity >= 1.0 && self.by == (0.0, 0.0) && self.size >= 1.0
    }

    /// How its page is placed (DIPs, from the page's corner): made as large as it is about its point, then moved.
    pub fn matrix(&self) -> Matrix3x2 {
        self.matrix_in(1.0)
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
    /// within `FADE`, still settling after; in place by `SETTLE`, or at once with motion off.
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
        let seen = Appear::at(Some(Duration::from_millis(170)), Toward::Right, area, 0.0);
        assert!(seen.opacity == 1.0 && seen.by.0 > 0.0 && seen.by.0 < 1.0 && !seen.done(), "{seen:?}");
        assert!(Appear::at(Some(SETTLE), Toward::Right, area, 0.0).done());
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
