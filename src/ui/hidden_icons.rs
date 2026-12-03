//! The notification area's hidden icons (the taskbar's own flyout of them, past its chevron) opened from Glance: the
//! time of day pressed, where it is shown, opens them beside it. The chevron is on the main screen's taskbar alone, and
//! a taskbar hidden till the pointer rests on its very edge hides it further (as the owner asked on 2026-12-03).
//!
//! The chevron is pressed as a reader of the screen presses it (UI Automation's Invoke, no pointer moved, no key sent),
//! and the flyout, once up, moved beside what was pressed. Windows 11 draws the taskbar in XAML: the chevron is the
//! first of the tray's plain buttons drawn by a glyph (the icons' are pictures). Windows 10's is a window of its own,
//! a button in the notification area's.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, BSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, TreeScope_Descendants, UIA_ClassNamePropertyId, UIA_InvokePatternId};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible, SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER};

use super::hover_card::Side;

/// While the flyout is being opened (a press meanwhile does nothing more).
static OPENING: AtomicBool = AtomicBool::new(false);

/// How long the flyout is waited for, once its chevron is pressed.
const WAIT: Duration = Duration::from_millis(1500);

/// The hidden icons opened beside `by` (a panel's or a widget's window on the screen) on `side` of it, along `about`
/// (the time pressed): on a thread of its own, the taskbar's answers not waited for where the press was taken.
pub fn open(by: RECT, about: RECT, side: Side) {
    if OPENING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("glance: hidden icons".into()).spawn(move || {
        if let Some(flyout) = pressed() {
            moved(flyout, by, about, side);
        }
        OPENING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        OPENING.store(false, Ordering::Release);
    }
}

/// The chevron pressed: the flyout's window, as it is up (none where there is no chevron, the taskbar holding every icon,
/// or it did not come up).
fn pressed() -> Option<HWND> {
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

/// The flyout `flyout`, up, moved beside `by` on `side`, along `about` (see `hover_card::stand`).
fn moved(flyout: HWND, by: RECT, about: RECT, side: Side) {
    let mut now = RECT::default();
    if unsafe { GetWindowRect(flyout, &mut now) }.is_err() {
        return;
    }
    let to = super::hover_card::stand(by, about, side, (now.right - now.left, now.bottom - now.top));
    let _ = unsafe { SetWindowPos(flyout, None, to.left, to.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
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
}
