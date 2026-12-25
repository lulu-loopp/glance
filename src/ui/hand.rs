//! The pointer on words written where they show on the panel or a widget (a to-do's field, a to-do, the calendar's form,
//! a name): alike in both, as in every box (see `typing::Hand`).

use windows::Win32::Foundation::HWND;

use super::canvas::Font;
use super::gfx::Gfx;
use super::keys::Clicks;
use super::typing::Hand;
use super::view::calendar::CalendarHit;
use super::view::{Hit, TodoHit};
use super::{naming, todo};

/// What a window has of it: its presses on such words, to tell a double one, and the words pressed and held (where
/// they are pressed, from how far across, see `view::HitBox`).
#[derive(Default)]
pub struct OnWords {
    pub clicks: Clicks,
    pub held: Option<(Hit, f32)>,
}

/// Whether words are written where `hit` is.
pub fn writes(hit: Hit) -> bool {
    matches!(hit, Hit::Naming | Hit::Todo(TodoHit::Field | TodoHit::Words(..)) | Hit::Calendar(CalendarHit::Field))
}

/// Whether the words where `hit` is are written in now in the window `owner`, which takes the keys for them.
pub fn writing_in(owner: HWND, hit: Hit) -> bool {
    if hit == Hit::Naming { naming::writing(owner) } else { todo::writing(owner) && todo::caret_in(owner) == hit }
}

/// The pointer on those words, `into` DIPs across `hit`, a lane's laid out by `gfx` in `font`: `how` it is there.
pub fn act(owner: HWND, hit: Hit, gfx: &Gfx, font: Font, into: f32, how: Hand) {
    if hit == Hit::Naming {
        naming::by_hand(owner, gfx, into, how);
    } else if let Some(at) = todo::place(owner, hit, gfx, font, into) {
        todo::by_hand(at, how);
    }
}
