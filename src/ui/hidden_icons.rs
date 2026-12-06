//! The notification area's hidden icons (the taskbar's own flyout of them, past its chevron) opened from Glance: a button
//! by the time of day, where it is shown, opens them under it as a menu would drop. The chevron is on the main screen's
//! taskbar alone, and a taskbar hidden till the pointer rests on its very edge hides it further (as the owner asked on
//! 2026-12-03). What only shows more opens as the pointer rests on it (see `outputs::Rest`), and closes as it leaves the
//! button, the flyout and the way between.
//!
//! The chevron is pressed as a reader of the screen presses it (UI Automation's Invoke, no pointer moved, no key sent),
//! and the flyout, once up, moved under what was pressed. Windows 11 draws the taskbar in XAML: the chevron is the first
//! of the tray's plain buttons drawn by a glyph (the icons' are pictures). Windows 10's is a window of its own, a button
//! in the notification area's.
//!
//! The flyout takes the front from the window that had it (what was being typed into), and closed, leaves it with the
//! taskbar (measured on 2026-12-03, Windows 11 26300): closed from here, the front is given back to that window, where
//! the taskbar still has it (where a program was opened from the flyout meanwhile, it is that program's).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, BSTR};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, TreeScope_Descendants, UIA_ClassNamePropertyId, UIA_InvokePatternId};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClassNameW, GetCursorPos, FindWindowW, GetAncestor, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetForegroundWindow, SetWindowPos, WindowFromPoint, GA_ROOT, GA_ROOTOWNER, GWL_STYLE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WS_POPUP,
};

/// While the chevron is being pressed (to open or to close): a press meanwhile does nothing more.
static BUSY: AtomicBool = AtomicBool::new(false);

/// The flyout opened from here, while it is up: its window, the window that had the front before, and the panel or
/// widget it was opened from (as `isize`s).
static OPENED: Mutex<Option<(isize, isize, isize)>> = Mutex::new(None);
/// The button it was opened from, on the screen, while it is up (see `holds`), and whether the pointer was on its way
/// from it to the flyout as last followed (see `followed`: followed there alone, one way, not twice apart).
static BUTTON: Mutex<Option<(RECT, bool)>> = Mutex::new(None);

/// The windows up as the flyout came up (as `isize`s): one come up since, a menu, was opened from one of its icons
/// (see `menu_up`).
static BEFORE: Mutex<Option<std::collections::HashSet<isize>>> = Mutex::new(None);

/// How long the flyout is waited for, once its chevron is pressed.
const WAIT: Duration = Duration::from_millis(1500);

/// The hidden icons opened under `button` (its rect on the screen) from `from` (the panel's or widget's window, which
/// alone follows the pointer to close them: see `up_from`): on a thread of its own, the taskbar's answers not waited for
/// where it was asked.
pub fn open(button: RECT, from: HWND) {
    if up().is_some() || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let (before, from) = (unsafe { GetForegroundWindow() }.0 as isize, from.0 as isize);
    let spawned = std::thread::Builder::new().name("glance: hidden icons".into()).spawn(move || {
        if let Some(flyout) = pressed(true) {
            *BEFORE.lock().unwrap() = Some(windows_up().into_iter().collect());
            *OPENED.lock().unwrap() = Some((flyout.0 as isize, before, from));
            *BUTTON.lock().unwrap() = Some((button, false));
            moved(flyout, button);
            BUSY.store(false, Ordering::Release);
            followed(flyout, button);
            return;
        }
        BUSY.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::Release);
    }
}

/// The pointer followed while the flyout opened from here under `button` is up: closed as it has left the button, the
/// flyout and the way between (see `outputs::on_way`) for `outputs::LEAVE`, as the sound's page is. Followed here, not by what
/// opened it: a panel gone as the pointer left it, or a widget no longer drawn, would leave it up till pressed away.
fn followed(flyout: HWND, button: RECT) {
    let mut away_since: Option<Instant> = None;
    let mut way = super::outputs::Way::default();
    while OPENED.lock().unwrap().is_some_and(|(opened, _, _)| opened == flyout.0 as isize) && shown(flyout) {
        let mut at = POINT::default();
        let mut plate = RECT::default();
        if unsafe { GetCursorPos(&mut at) }.is_ok() && unsafe { GetWindowRect(flyout, &mut plate) }.is_ok() {
            // (A menu opened from one of its icons, up: held, the pointer on its way to it or on it, as a menu holds
            // the submenu it opened. Closed, it took the menu with it.)
            let inside = super::outputs::on_way(at, plate, button, &mut way) || menu_up(at);
            if let Some((_, on_way)) = BUTTON.lock().unwrap().as_mut() {
                *on_way = inside;
            }
            match (inside, away_since) {
                (true, _) => away_since = None,
                (false, None) => away_since = Some(Instant::now()),
                (false, Some(since)) if since.elapsed() >= super::outputs::LEAVE => {
                    close();
                    return;
                }
                _ => {}
            }
        }
        // (Often: where the pointer leaves the button is where its way to the flyout is followed from, see `outputs::Way`.)
        std::thread::sleep(Duration::from_millis(10));
    }
    // (Gone otherwise, pressed away or by the taskbar: what it was opened from is no longer told of.)
    let mut opened = OPENED.lock().unwrap();
    if opened.is_some_and(|(opened, _, _)| opened == flyout.0 as isize) && !shown(flyout) {
        *opened = None;
        *BUTTON.lock().unwrap() = None;
    }
}

/// The flyout opened from here closed, where it is up: the front given back to the window that had it, where the
/// taskbar has it still.
pub fn close() {
    let Some((flyout, before, _)) = *OPENED.lock().unwrap() else { return };
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("glance: hidden icons".into()).spawn(move || {
        if shown(HWND(flyout as _)) {
            let _ = pressed(false);
        }
        *OPENED.lock().unwrap() = None;
        *BUTTON.lock().unwrap() = None;
        given_back(HWND(before as _));
        BUSY.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::Release);
    }
}

/// The flyout opened from here, while it is up: where it is on the screen. (Closed otherwise, by a press away from it
/// or on one of its icons, it is forgotten.)
pub fn up() -> Option<RECT> {
    let mut opened = OPENED.lock().unwrap();
    let (flyout, _, _) = (*opened)?;
    let flyout = HWND(flyout as _);
    let mut rect = RECT::default();
    if !shown(flyout) || unsafe { GetWindowRect(flyout, &mut rect) }.is_err() {
        *opened = None;
        return None;
    }
    Some(rect)
}

/// Whether the flyout is up, opened from `from` (a panel's or widget's window): each panel and widget follows the
/// pointer to close only what it opened (the others, the pointer away from their buttons, closed it as it came).
pub fn up_from(from: HWND) -> bool {
    up().is_some() && OPENED.lock().unwrap().is_some_and(|(_, _, opener)| opener == from.0 as isize)
}

/// Whether the pointer at `at` keeps the flyout opened from here up: on it, on its button, or on the way between (see
/// `outputs::on_way`).
pub fn holds(at: POINT) -> bool {
    up().is_some_and(|rect| match *BUTTON.lock().unwrap() {
        Some((button, on_way)) => on_way || super::outputs::resting(at, rect, button),
        None => at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom,
    } || menu_up(at))
}

/// Whether a menu opened from one of the flyout's icons (its right-click menu) is up, the pointer at `at`: Glance's own
/// icon's (its icon among the hidden ones), a popup window of another program's come up since the flyout did, under
/// the pointer (a menu a program draws itself: Qt's, Electron's, WPF's), or a menu of Windows' own (a program's
/// `TrackPopupMenu`, the shell's) come up since, wherever the pointer is (it stays up till chosen from or pressed away,
/// the flyout under it).
fn menu_up(at: POINT) -> bool {
    if crate::tray::menu_up() {
        return true;
    }
    let guard = BEFORE.lock().unwrap();
    let Some(before) = guard.as_ref() else { return false };
    let since = |window: HWND| !before.contains(&(window.0 as isize));
    let under = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    if !under.is_invalid() && since(under) && shown(under) && !taskbars(under) {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(under, Some(&mut process)) };
        if unsafe { GetWindowLongW(under, GWL_STYLE) } as u32 & WS_POPUP.0 != 0 && process != std::process::id() {
            return true;
        }
    }
    windows_up().into_iter().map(|window| HWND(window as _)).any(|window| since(window) && class_of(window) == "#32768")
}

/// The visible top-level windows, as `isize`s.
fn windows_up() -> Vec<isize> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(window) }.as_bool() {
            unsafe { &mut *(list.0 as *mut Vec<isize>) }.push(window.0 as isize);
        }
        true.into()
    }
    let mut list: Vec<isize> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut list as *mut Vec<isize> as isize)) };
    list
}

/// A window's class name.
fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

fn shown(window: HWND) -> bool {
    unsafe { IsWindow(Some(window)).as_bool() && IsWindowVisible(window).as_bool() }
}

/// The front given back to `before`, where the taskbar (its flyout, or the taskbar itself) has it: one taken by a
/// program opened from the flyout is that program's.
fn given_back(before: HWND) {
    let since = Instant::now();
    // (The taskbar takes it as the flyout goes, a moment after it was asked to.)
    while since.elapsed() < Duration::from_millis(300) {
        if taskbars(unsafe { GetForegroundWindow() }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if taskbars(unsafe { GetForegroundWindow() }) && !before.is_invalid() && unsafe { IsWindow(Some(before)) }.as_bool() && !taskbars(before) {
        let _ = unsafe { SetForegroundWindow(before) };
    }
}

/// Whether `window` is the taskbar's or its flyout's.
fn taskbars(window: HWND) -> bool {
    if window.is_invalid() {
        return false;
    }
    let root = unsafe { GetAncestor(window, GA_ROOTOWNER) };
    [w!("Shell_TrayWnd"), w!("TopLevelWindowForOverflowXamlIsland"), w!("NotifyIconOverflowWindow")]
        .into_iter()
        .any(|class| unsafe { FindWindowW(class, None) }.is_ok_and(|found| found == window || found == root))
}

/// The chevron pressed: where `wanted` (to open), the flyout's window as it is up (none where there is no chevron, the
/// taskbar holding every icon, or it did not come up).
fn pressed(wanted: bool) -> Option<HWND> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        // (Windows 10's: a button of its own in the notification area.)
        let area = FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None).ok();
        let (chevron, flyout) = match area.and_then(|area| FindWindowExW(Some(area), None, w!("Button"), None).ok()) {
            Some(button) => (automation.ElementFromHandle(button).ok()?, w!("NotifyIconOverflowWindow")),
            None => {
                let xaml = FindWindowExW(Some(taskbar), None, w!("Windows.UI.Composition.DesktopWindowContentBridge"), None).ok()?;
                (chevron_of(&automation, &automation.ElementFromHandle(xaml).ok()?)?, w!("TopLevelWindowForOverflowXamlIsland"))
            }
        };
        let invoke: IUIAutomationInvokePattern = chevron.GetCurrentPatternAs(UIA_InvokePatternId).ok()?;
        invoke.Invoke().ok()?;
        if !wanted {
            return None;
        }
        let since = Instant::now();
        while since.elapsed() < WAIT {
            if let Ok(window) = FindWindowW(flyout, None) {
                if IsWindowVisible(window).as_bool() {
                    return Some(window);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

/// Windows 11's chevron in its taskbar's XAML (`xaml`): of the tray's plain buttons, the first drawn by a glyph (one
/// character of the icons' font, in the private use area), not a picture.
fn chevron_of(automation: &IUIAutomation, xaml: &IUIAutomationElement) -> Option<IUIAutomationElement> {
    unsafe {
        let class = VARIANT::from(BSTR::from("SystemTray.NormalButton"));
        let buttons = xaml.FindAll(TreeScope_Descendants, &automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &class).ok()?).ok()?;
        let walker = automation.RawViewWalker().ok()?;
        for at in 0..buttons.Length().ok()? {
            let button = buttons.GetElement(at).ok()?;
            let mut child = walker.GetFirstChildElement(&button).ok();
            while let Some(one) = child {
                let name = one.CurrentName().map(|name| name.to_string()).unwrap_or_default();
                if glyph(&name) {
                    return Some(button);
                }
                child = walker.GetNextSiblingElement(&one).ok();
            }
        }
        None
    }
}

/// Whether `name` is one glyph of an icons' font: a character of the private use area alone.
fn glyph(name: &str) -> bool {
    let mut chars = name.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if ('\u{E000}'..='\u{F8FF}').contains(&c))
}

/// The flyout `flyout`, up, moved under `button` (see `dropped`).
fn moved(flyout: HWND, button: RECT) {
    let mut now = RECT::default();
    if unsafe { GetWindowRect(flyout, &mut now) }.is_err() {
        return;
    }
    let (work, gap) = super::hover_card::work_and_gap(button);
    let to = dropped(button, (now.right - now.left, now.bottom - now.top), gap, work);
    let _ = unsafe { SetWindowPos(flyout, None, to.left, to.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
}

/// Where a flyout `plate` large drops from `button`, as a menu does: `gap` under it, its right edge at the button's;
/// over it where there is no room under it, and kept in `work` (the screen's work area) along it.
fn dropped(button: RECT, plate: (i32, i32), gap: i32, work: RECT) -> RECT {
    let left = (button.right - plate.0).min(work.right - plate.0).max(work.left);
    let under = button.bottom + gap;
    let top = if under + plate.1 <= work.bottom { under } else { (button.top - gap - plate.1).max(work.top) };
    RECT { left, top, right: left + plate.0, bottom: top + plate.1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chevron is told from the icons by its glyph: one character of the icons' font, never words or a letter.
    #[test]
    fn a_glyph_is_one_character_of_the_icons_font() {
        assert!(glyph("\u{E971}"));
        assert!(!glyph(""));
        assert!(!glyph("中"));
        assert!(!glyph("\u{E971}\u{E971}"));
        assert!(!glyph("显示隐藏的图标"));
    }

    /// The flyout drops under the button, right edges together; over it where there is no room under it; never off
    /// the work area along it.
    #[test]
    fn the_flyout_drops_from_the_button_as_a_menu() {
        let work = RECT { left: 0, top: 0, right: 1000, bottom: 800 };
        let button = RECT { left: 600, top: 100, right: 630, bottom: 130 };
        assert_eq!(dropped(button, (300, 200), 8, work), RECT { left: 330, top: 138, right: 630, bottom: 338 });
        let low = RECT { left: 600, top: 700, right: 630, bottom: 730 };
        assert_eq!(dropped(low, (300, 200), 8, work), RECT { left: 330, top: 492, right: 630, bottom: 692 });
        let near_left = RECT { left: 10, top: 100, right: 40, bottom: 130 };
        assert_eq!(dropped(near_left, (300, 200), 8, work).left, 0);
    }
}
