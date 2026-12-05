//! Whether anything Glance shows can be seen: not while the session is locked (the lock screen in front of the
//! desktop, then the desktop of the sign-in), nor while the console's displays are turned off (by the power plan, by
//! hand). Windows tells each as it changes, to the panel's thread's message window (see `listen`): unseen, the panels,
//! the widgets and the overlay draw nothing, and the widgets look at nothing behind them, what they would draw being
//! seen by no one. Told again they can be seen, they are drawn at once, before the lock screen has gone or the displays
//! have woken: the first frame seen is of now. (Readings are taken and kept all the while, by threads of their own.)

use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSQuerySessionInformationW, WTSRegisterSessionNotification, WTSSessionInfoEx, NOTIFY_FOR_THIS_SESSION, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE,
    WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::{
    MsgWaitForMultipleObjects, DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE, QS_ALLINPUT, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};

static LOCKED: AtomicBool = AtomicBool::new(false);
static DISPLAYS_OFF: AtomicBool = AtomicBool::new(false);
/// Set while what is shown can be seen (an event made by hand, not reset by a wait): what waits for it to be seen
/// again waits on it (see `wait_till_seen`).
static SEEN: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

fn seen_event() -> HANDLE {
    HANDLE(*SEEN.get_or_init(|| unsafe { CreateEventW(None, true, !unseen(), None) }.expect("an event made").0 as isize) as *mut _)
}

/// Waits till what is shown can be seen again, or a message comes to this thread's windows (which it then takes).
pub fn wait_till_seen() {
    unsafe { MsgWaitForMultipleObjects(Some(&[seen_event()]), false, INFINITE, QS_ALLINPUT) };
}

/// What can be seen changed to `now_unseen`: told to what waits for it.
fn tell(now_unseen: bool) {
    let event = seen_event();
    let _ = unsafe { if now_unseen { ResetEvent(event) } else { SetEvent(event) } };
    if !now_unseen {
        crate::ui::motion::frames::seen_again();
    }
}

/// Whether nothing Glance shows can be seen now.
pub fn unseen() -> bool {
    LOCKED.load(Ordering::Relaxed) || DISPLAYS_OFF.load(Ordering::Relaxed)
}

/// Told to `window` from now, its messages handed to `heard`: the session locked and unlocked, the console's displays
/// turned off and on (Windows tells how they are at once). Whether the session is locked as this begins, asked.
pub fn listen(window: HWND) {
    unsafe {
        if let Err(error) = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) {
            crate::journal::note(format!("unseen: the session's locking not told ({error})"));
        }
        if let Err(error) = RegisterPowerSettingNotification(HANDLE(window.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE) {
            crate::journal::note(format!("unseen: the displays' turning off not told ({error})"));
        }
    }
    LOCKED.store(locked_now(), Ordering::Relaxed);
    tell(unseen());
}

/// Whether this session is locked, as Windows says now (not, where it does not).
fn locked_now() -> bool {
    let mut info = windows::core::PWSTR::null();
    let mut bytes = 0u32;
    if unsafe { WTSQuerySessionInformationW(Some(WTS_CURRENT_SERVER_HANDLE), WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut info, &mut bytes) }.is_err() || info.is_null() {
        return false;
    }
    let locked = (bytes as usize) >= size_of::<WTSINFOEXW>() && {
        let info = unsafe { &*(info.0 as *const WTSINFOEXW) };
        info.Level == 1 && unsafe { info.Data.WTSInfoExLevel1 }.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
    };
    unsafe { WTSFreeMemory(info.0 as *mut _) };
    locked
}

/// A message `listen`'s window was sent or posted: whether it told of the session or the displays (`None` if of
/// neither), and then whether it changed what can be seen.
pub fn heard(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<bool> {
    let was = unseen();
    match message {
        WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
            WTS_SESSION_LOCK => LOCKED.store(true, Ordering::Relaxed),
            WTS_SESSION_UNLOCK => LOCKED.store(false, Ordering::Relaxed),
            _ => return Some(false),
        },
        WM_POWERBROADCAST if wparam.0 as u32 == PBT_POWERSETTINGCHANGE && lparam.0 != 0 => {
            let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
            if setting.PowerSetting != GUID_CONSOLE_DISPLAY_STATE || setting.DataLength < 4 {
                return Some(false);
            }
            // (0 off, 1 on, 2 dimmed: dimmed, what is on them is seen still.)
            let state = unsafe { std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32) };
            DISPLAYS_OFF.store(state == 0, Ordering::Relaxed);
        }
        _ => return None,
    }
    let now = unseen();
    if now != was {
        crate::journal::note(if now { "unseen: nothing shown can be seen (the session locked or the displays off), nothing drawn" } else { "unseen: seen again, drawn at once" });
        tell(now);
    }
    Some(now != was)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Windows tells, read: locked and unlocked, the displays off, dimmed (seen still) and on; another power
    /// setting, and other messages, changing nothing. Whether each changed what can be seen, as told.
    #[test]
    fn what_windows_tells_is_read() {
        let session = |what: u32| heard(WM_WTSSESSION_CHANGE, WPARAM(what as usize), LPARAM(0));
        let display = |state: u32, of: windows::core::GUID| {
            let setting = POWERBROADCAST_SETTING { PowerSetting: of, DataLength: 4, Data: [0] };
            // (Its data a u32 past its first byte, as Windows lays it out.)
            let mut bytes = vec![0u8; size_of::<POWERBROADCAST_SETTING>() + 4];
            unsafe {
                std::ptr::write_unaligned(bytes.as_mut_ptr() as *mut POWERBROADCAST_SETTING, setting);
                std::ptr::write_unaligned(bytes.as_mut_ptr().add(std::mem::offset_of!(POWERBROADCAST_SETTING, Data)) as *mut u32, state);
            }
            heard(WM_POWERBROADCAST, WPARAM(PBT_POWERSETTINGCHANGE as usize), LPARAM(bytes.as_ptr() as isize))
        };
        assert!(!unseen());
        assert_eq!(session(WTS_SESSION_LOCK), Some(true));
        assert!(unseen());
        assert_eq!(display(0, GUID_CONSOLE_DISPLAY_STATE), Some(false), "locked already");
        assert_eq!(session(WTS_SESSION_UNLOCK), Some(false), "the displays off still");
        assert!(unseen());
        assert_eq!(display(2, GUID_CONSOLE_DISPLAY_STATE), Some(true), "dimmed, seen");
        assert!(!unseen());
        assert_eq!(display(0, windows::core::GUID::zeroed()), Some(false), "another setting");
        assert_eq!(display(1, GUID_CONSOLE_DISPLAY_STATE), Some(false));
        // (A session's other news: not of what is seen.)
        assert_eq!(session(1), Some(false));
        assert_eq!(heard(windows::Win32::UI::WindowsAndMessaging::WM_TIMER, WPARAM(0), LPARAM(0)), None);
        assert!(!unseen());
    }
}
