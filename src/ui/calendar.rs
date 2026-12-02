//! Presses on the calendar's lane (see `view::calendar`): the month turned, a day chosen, a to-do ticked, a meeting
//! joined, what its window must do for the rest (see `Act`).

pub mod edit;

use crate::ui::view::calendar::{self as lane, CalendarHit, RowOf};
use crate::ui::view::TodoHit;

/// What a press asks of the window it was in.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    Nothing,
    /// Something to be added on the day chosen.
    Add,
    /// The event of the row keyed so opened (its card).
    Event(u64),
    /// Why a calendar could not be read told (its card).
    Problem,
}

/// A press on the lane, on `hit`: done, or asked of its window (see `Act`).
pub fn pressed(hit: CalendarHit) -> Act {
    match hit {
        CalendarHit::Before => lane::turn(-1),
        CalendarHit::After => lane::turn(1),
        CalendarHit::Back => lane::back(),
        CalendarHit::Day(number) => lane::choose(crate::todo::Day::from_number(number)),
        CalendarHit::Tick(n, key) => {
            crate::ui::todo::pressed(TodoHit::Tick(n, key));
        }
        CalendarHit::Join(key) => {
            if let Some(meeting) = lane::drawn(key).and_then(|row| row.meeting) {
                open(&meeting.url);
            }
        }
        CalendarHit::Todo(..) => {}
        CalendarHit::Event(key) => return lane::drawn(key).filter(|row| matches!(row.of, RowOf::Event { .. })).map_or(Act::Nothing, |row| Act::Event(row.key)),
        CalendarHit::Add => return Act::Add,
        CalendarHit::Problem => return Act::Problem,
        CalendarHit::Undo => lane::undo(),
    }
    Act::Nothing
}

/// Whether the calendar's days say their lunar days, as `prefs` have it in `lang` (in Chinese unless switched off).
pub fn lunar(prefs: &crate::ui::prefs::Prefs, lang: crate::ui::text::Lang) -> bool {
    crate::ui::prefs::by_language(&prefs.modules, "calendar", "lunar", lang)
}

/// The card of the event of the row keyed `key` (as the lane last made it) opened from the window `owner`, beside
/// `whole` (what it is drawn in, on the screen) on `side`, level with `row` (the row, on the screen): any card resting
/// over it put away. Whether it is up.
#[allow(clippy::too_many_arguments)]
pub fn open_card(owner: windows::Win32::Foundation::HWND, key: u64, whole: windows::Win32::Foundation::RECT, row: windows::Win32::Foundation::RECT, side: crate::ui::hover_card::Side, look: crate::ui::menu::Look, lang: crate::ui::text::Lang, lunar: bool) -> bool {
    let Some(RowOf::Event { calendar, uid, slot, when }) = lane::drawn(key).map(|row| row.of) else { return false };
    crate::ui::hover_card::hide();
    edit::open(owner, edit::Of { calendar, uid, slot, when }, whole, row, side, look, lang, lunar)
}

/// `url` (a meeting's, an `https` link of a service Glance knows: see `calendar::meeting`) opened as Windows opens a
/// link: in the browser, or the meeting's app where it takes such links.
pub fn open(url: &str) {
    use windows::core::{HSTRING, PCWSTR};
    if !url.starts_with("https://") {
        return;
    }
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL);
    }
}
