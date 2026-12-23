//! Presses on the calendar's lane (see `view::calendar`): the month turned, a day chosen, a to-do ticked, a meeting
//! joined, what its window must do for the rest (see `Act`).

pub mod add;
pub mod edit;

use crate::ui::view::calendar::{self as lane, CalendarHit, RowOf};
use crate::ui::view::TodoHit;

/// What a press asks of the window it was in.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    Nothing,
    /// The form to add written in: the window is to take the keys (see `todo::begin`).
    Write,
    /// The picker of the form's time opened, from its chip (see `pick::open_form`).
    Pick,
    /// The plate how the form's event repeats is set on opened, from its chip (see `repeat::open_form`).
    Repeat,
    /// The event of the row keyed so opened (its card).
    Event(u64),
    /// Why a calendar could not be read told (its card).
    Problem,
}

/// A press on the lane, on `hit`: done, or asked of its window (see `Act`).
pub fn pressed(hit: CalendarHit) -> Act {
    use crate::ui::todo;
    // (Another day chosen: the form to add on the one chosen put away.)
    if matches!(hit, CalendarHit::Before | CalendarHit::After | CalendarHit::Back | CalendarHit::Day(_)) {
        todo::close_form();
    }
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
        // The plus: the form put up on the day chosen, else (up) put away.
        CalendarHit::Add if todo::form_up() => todo::close_form(),
        CalendarHit::Add => {
            let snapshot = crate::calendar::store::snapshot();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            todo::open_form(lane::shown().1, now, crate::calendar::store::home(&snapshot).map(|calendar| calendar.key.clone()));
            return Act::Write;
        }
        CalendarHit::Field => return Act::Write,
        CalendarHit::Kind(event) => {
            todo::change_form(|adding| adding.switch(event));
            return Act::Write;
        }
        CalendarHit::When => return Act::Pick,
        CalendarHit::Repeat => return Act::Repeat,
        // (Its menu opened by the window: see `Hit::opens_menu`.)
        CalendarHit::Calendars => {}
        CalendarHit::Problem => return Act::Problem,
        CalendarHit::Undo => lane::undo(),
    }
    Act::Nothing
}

/// Whether the calendar shows its item `name` (its days' lunar days, the holidays, the to-dos), as `prefs` have it in
/// `lang`: as it was switched, else as it is by default (the first two in Chinese only). `prefs` are those of what
/// holds it, as a panel or a widget showing the workbench draws its lanes (see `Prefs::holding`): the workbench's
/// modules among them as the modules.
pub fn shows(prefs: &crate::ui::prefs::Prefs, name: &str, lang: crate::ui::text::Lang) -> bool {
    crate::ui::prefs::by_language(&prefs.modules, "calendar", name, lang)
}

/// Whether the calendar's days say their lunar days, as `prefs` have it in `lang` (in Chinese unless switched off).
pub fn lunar(prefs: &crate::ui::prefs::Prefs, lang: crate::ui::text::Lang) -> bool {
    shows(prefs, "lunar", lang)
}

/// The countries whose holidays the calendar shows, as `prefs` have them in `lang`: as chosen, else China's where the
/// calendar's switch of them was on (in Chinese unless switched off, as it was before the countries were chosen), and
/// the United States' where this PC's region is there and no calendar of their holidays (Google's) is shown, which
/// names them already.
pub fn holidays(prefs: &crate::ui::prefs::Prefs, lang: crate::ui::text::Lang) -> crate::ui::prefs::Holidays {
    prefs.calendar.holidays.unwrap_or_else(|| {
        let named = crate::calendar::store::snapshot().calendars.iter().any(|calendar| calendar.shown && calendar.holidays_of.as_deref() == Some("usa"));
        crate::ui::prefs::Holidays { china: shows(prefs, "holidays", lang), us: region().as_deref() == Some("US") && !named }
    })
}

/// This PC's region (Windows' Settings › Time and language › Region), as its two letters (ISO 3166-1), where it has one.
#[cfg(windows)]
pub fn region() -> Option<String> {
    let mut name = [0u16; 16];
    let length = unsafe { windows::Win32::Globalization::GetUserDefaultGeoName(&mut name) };
    (length > 1).then(|| String::from_utf16_lossy(&name[..length as usize - 1])).filter(|region| region.len() == 2)
}

#[cfg(not(windows))]
pub fn region() -> Option<String> {
    None
}

/// How the calendar's months are laid out: whether their days say their lunar days, and the weekday their weeks start
/// on (0 Monday to 6 Sunday).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Grid {
    pub lunar: bool,
    pub week_start: u32,
}

/// The calendar's months as `prefs` have them in `lang`.
pub fn grid(prefs: &crate::ui::prefs::Prefs, lang: crate::ui::text::Lang) -> Grid {
    Grid { lunar: lunar(prefs, lang), week_start: if prefs.calendar.sunday_first { 6 } else { 0 } }
}

/// The weekdays' names from `start` on (0 Monday to 6 Sunday), from `names` (Monday's first).
pub fn weekdays_from<T: Copy>(names: [T; 7], start: u32) -> [T; 7] {
    std::array::from_fn(|n| names[(n + start as usize) % 7])
}

/// The card of the event of the row keyed `key` (as the lane last made it) opened from the window `owner`, beside
/// `whole` (what it is drawn in, on the screen) on `side`, level with `row` (the row, on the screen), held or looked at
/// alone (`held`, see `edit`): any card resting over it put away. Whether it is up.
#[allow(clippy::too_many_arguments)]
pub fn open_card(owner: windows::Win32::Foundation::HWND, key: u64, whole: windows::Win32::Foundation::RECT, row: windows::Win32::Foundation::RECT, side: crate::ui::hover_card::Side, look: crate::ui::menu::Look, lang: crate::ui::text::Lang, grid: Grid, held: bool) -> bool {
    let Some(RowOf::Event { calendar, uid, slot, when }) = lane::drawn(key).map(|row| row.of) else { return false };
    crate::ui::hover_card::hide();
    edit::open(owner, edit::Of { calendar, uid, slot, when }, whole, row, side, look, lang, grid, held)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weekdays_are_named_from_the_one_weeks_start_on() {
        let names = ["一", "二", "三", "四", "五", "六", "日"];
        assert_eq!(weekdays_from(names, 0), names);
        assert_eq!(weekdays_from(names, 6), ["日", "一", "二", "三", "四", "五", "六"]);
    }

    /// The calendar's switches as the settings keep them (among the workbench's) are those its months are laid out by,
    /// in a panel or a widget showing the workbench, and in the picker either opens.
    #[test]
    fn the_months_follow_the_switches_kept_for_the_workbench() {
        use crate::settings::Part;
        use crate::ui::text::Lang;
        let stored = serde_json::json!({ "workbench": [{ "id": "calendar", "on": true, "items": { "lunar": false } }], "calendar": { "sunday_first": true } });
        let held = crate::ui::prefs::Prefs::resolve(&stored, &[]).holding(Part::Workbench);
        assert_eq!(grid(&held, Lang::Zh), Grid { lunar: false, week_start: 6 });
        let default = crate::ui::prefs::Prefs::resolve(&serde_json::Value::Null, &[]).holding(Part::Workbench);
        assert_eq!(grid(&default, Lang::Zh), Grid { lunar: true, week_start: 0 });
        assert_eq!(grid(&default, Lang::En), Grid { lunar: false, week_start: 0 });
        // China's holidays by default in Chinese (as its switch was), the United States' where this PC's region is
        // there, and as chosen once chosen.
        let us = region().as_deref() == Some("US");
        assert_eq!(holidays(&default, Lang::Zh), crate::ui::prefs::Holidays { china: true, us });
        assert_eq!(holidays(&default, Lang::En), crate::ui::prefs::Holidays { china: false, us });
        // (Not where Google's calendar of them is shown: it names them already.)
        let _pretending = crate::pretending();
        let listed = |shown: bool| {
            let text = "BEGIN:VCALENDAR
VERSION:2.0
END:VCALENDAR
";
            let component = crate::calendar::ics::read(text.as_bytes()).unwrap().remove(0);
            let mut calendar = crate::calendar::store::Calendar::of("acc-a:01", "美国节假日", 0, crate::calendar::store::Kind::Google, false, &component, crate::calendar::store::State::Ready);
            calendar.holidays_of = Some("usa".into());
            calendar.shown = shown;
            calendar
        };
        crate::calendar::store::pretend(vec![listed(true)]);
        assert!(!holidays(&default, Lang::Zh).us);
        crate::calendar::store::pretend(vec![listed(false)]);
        assert_eq!(holidays(&default, Lang::Zh).us, us);
        crate::calendar::store::pretend(Vec::new());
        let mut chosen = default.clone();
        chosen.calendar.holidays = Some(crate::ui::prefs::Holidays { china: false, us: true });
        assert_eq!(holidays(&chosen, Lang::Zh), crate::ui::prefs::Holidays { china: false, us: true });
    }
}
