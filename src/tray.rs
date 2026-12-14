//! The tray icon, on the main thread. A left click shows the readings; a
//! right click, a short menu: the readings, the settings, a check for
//! updates, and quitting. Hidden as the settings ask, it is kept, unseen
//! (`NIS_HIDDEN`): the notifications it shows still show, and clicked open
//! the settings, as starting Glance again does.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_STATE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIS_HIDDEN, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, ASFW_ANY, DefWindowProcW, DestroyWindow, FindWindowW, MSGFLT_ALLOW, DispatchMessageW, GetMessageW, GetSystemMetrics, LoadImageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, HICON, IMAGE_ICON, LR_SHARED, MSG, SM_CXSMICON, SM_CYSMICON,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WNDCLASSW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, MapVirtualKeyW, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MAPVK_VK_TO_VSC, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};

use crate::settings::Shortcut;

/// What another start of Glance gives the running one by `WM_COPYDATA` (its `dwData`): paths to send to devices
/// nearby (UTF-16, each ended by a nought), from Explorer's Send to.
const SEND_PATHS: usize = 0x474C_5344;
/// Another start asking for the report (see `ask_for_report`): the file to write it to (UTF-16).
const REPORT_TO: usize = 0x474C_5250;

/// The icon's messages to its window, and another start of Glance asking
/// for the settings.
const NOTIFY: u32 = WM_APP + 1;
const SHOW_SETTINGS: u32 = WM_APP + 2;
/// The settings changed: the shortcut is registered again, or let go.
const FOLLOW_SETTINGS: u32 = WM_APP + 3;
const ICON_ID: u32 = 1;
const HOTKEY_ID: i32 = 1;
/// Search's shortcut.
const SEARCH_HOTKEY_ID: i32 = 2;

/// The tooltip: the readings in brief, kept for when the icon is added again.
static TIP: Mutex<String> = Mutex::new(String::new());
/// The icon's menu is up (see `open_menu`).
static MENU_UP: AtomicBool = AtomicBool::new(false);
/// The shortcut is wanted but another program has it; search's.
static HOTKEY_TAKEN: AtomicBool = AtomicBool::new(false);
static SEARCH_HOTKEY_TAKEN: AtomicBool = AtomicBool::new(false);
/// The keys that open search, as they are named, while they are its (none while it has none).
static SEARCH_KEYS: Mutex<String> = Mutex::new(String::new());
/// The shortcuts are let go while the settings take a new one.
static HOTKEY_HELD: AtomicBool = AtomicBool::new(false);

static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Sent to every top-level window when the taskbar is created again (after
/// Explorer restarts): the icon has to be added again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    };
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    data
}

/// Whether the settings hide the icon.
fn hidden() -> bool {
    crate::app().settings.lock().unwrap().tray_hidden
}

/// `data` saying the icon is hidden, or shown, as the settings have it.
fn with_state(mut data: NOTIFYICONDATAW) -> NOTIFYICONDATAW {
    data.uFlags |= NIF_STATE;
    data.dwState = if hidden() { NIS_HIDDEN } else { Default::default() };
    data.dwStateMask = NIS_HIDDEN;
    data
}

fn add_icon(hwnd: HWND) {
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = NOTIFY;
    // The program's icon, at the size the tray draws.
    data.hIcon = unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        HICON(
            LoadImageW(
                Some(instance.into()),
                PCWSTR(1 as _),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                // Shared: the system keeps one copy however often it is loaded.
                LR_SHARED,
            )
            .expect("program icon")
            .0,
        )
    };
    let tip = TIP.lock().unwrap();
    put(&mut data.szTip, if tip.is_empty() { "Glance" } else { &tip });
    let data = with_state(data);
    let added = unsafe {
        let added = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        added
    };
    if !added {
        crate::journal::note("tray: the icon not added (no taskbar yet?): added as the taskbar comes".to_string());
    }
    // What was to be told before the icon was there, told from it now.
    if added {
        show_waiting(&mut WAITING.lock().unwrap(), hwnd.0 as isize, |data| unsafe { Shell_NotifyIconW(NIM_MODIFY, data) }.as_bool());
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        NOTIFY => {
            // Version 4: the event in the low word.
            match (lparam.0 & 0xFFFF) as u32 {
                // Clicked, chosen with the mouse (a click tells it too, after the button's), or from the keyboard
                // (Win+B, then Enter or Space): the panel opened, as its menu no longer offers. (Told twice for one
                // choice: the panel opened already stays as it is.)
                WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => crate::app().controller.open_from_tray(),
                // Version 4: where to put the menu, in the WPARAM.
                WM_CONTEXTMENU => menu(hwnd, (wparam.0 & 0xFFFF) as u16 as i16 as i32, ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32),
                // A notification of ours clicked: the settings, at what it was about, poured out of the icon.
                NIN_BALLOONUSERCLICK => match TOLD.load(Ordering::Relaxed) {
                    OF_REPORTS => crate::show_reports(icon_on_screen(hwnd)),
                    OF_UPDATES => crate::show_updates(icon_on_screen(hwnd)),
                    _ => crate::show_settings(icon_on_screen(hwnd)),
                },
                _ => {}
            }
            LRESULT(0)
        }
        SHOW_SETTINGS => {
            crate::show_settings(None);
            LRESULT(0)
        }
        // Paths another start was given to send (see `ask_to_send`): chosen in the settings to send.
        windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA => {
            let data = unsafe { &*(lparam.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT) };
            // Its report asked for: written in its own folder, whatever comes with the asking (see `report_file`).
            // (Off this thread: the sensors are asked their lines, and answer within a second or two.)
            if data.dwData == REPORT_TO {
                std::thread::spawn(|| written_whole(&report_file(), &crate::diagnostics::report()));
                return LRESULT(1);
            }
            if data.lpData.is_null() {
                return LRESULT(0);
            }
            if data.dwData != SEND_PATHS {
                return LRESULT(0);
            }
            let units = unsafe { std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2) };
            let paths = units.split(|unit| *unit == 0).filter(|path| !path.is_empty()).map(|path| std::path::PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(path))).collect();
            crate::ui::settings_window::open_to_send(paths);
            LRESULT(1)
        }
        FOLLOW_SETTINGS => {
            register_hotkey(hwnd);
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &with_state(icon_data(hwnd))) };
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == HOTKEY_ID as usize => {
            crate::app().controller.toggle();
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == SEARCH_HOTKEY_ID as usize => {
            crate::ui::find::toggle();
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ if message == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            add_icon(hwnd);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// The tray's window class, which another start of the same Glance finds
/// (a debug build's is its own).
#[cfg(not(debug_assertions))]
const TRAY_CLASS: PCWSTR = w!("GlanceTray");
#[cfg(debug_assertions)]
const TRAY_CLASS: PCWSTR = w!("GlanceTray.Debug");

/// Shows the icon and runs the main thread's messages until Glance quits.
pub fn run() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap();
        let class = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance.into(), lpszClassName: TRAY_CLASS, ..Default::default() };
        RegisterClassW(&class);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        // A top-level window, though never shown: message-only windows do not
        // hear that the taskbar was created again.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            TRAY_CLASS,
            w!("Glance"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .expect("tray window");
        WINDOW.store(hwnd.0 as isize, Ordering::Release);
        // A start without administrator rights may ask too.
        let _ = ChangeWindowMessageFilterEx(hwnd, SHOW_SETTINGS, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(hwnd, windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA, MSGFLT_ALLOW, None);
        add_icon(hwnd);
        register_hotkey(hwnd);
        // A first start since an update says so, from the icon now there.
        crate::update::tell_if_updated();
        // The guide to Glance, shown once (see `settings_window::guide`).
        if !crate::app().settings.lock().unwrap().guided {
            crate::ui::settings_window::open_guide();
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

/// Asks the Glance already running to open its settings.
pub fn ask_for_settings() {
    if let Ok(hwnd) = unsafe { FindWindowW(TRAY_CLASS, None) } {
        // This start was the user's doing and may bring a window forward;
        // the running Glance may too.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let _ = unsafe { PostMessageW(Some(hwnd), SHOW_SETTINGS, WPARAM(0), LPARAM(0)) };
    }
}

/// Asks the running Glance to open its settings with `paths` chosen to send to devices nearby (see `SEND_PATHS`),
/// waiting a while for it to take them.
pub fn ask_to_send(paths: &[std::path::PathBuf]) {
    use std::os::windows::ffi::OsStrExt;
    let Ok(hwnd) = (unsafe { FindWindowW(TRAY_CLASS, None) }) else { return };
    let units: Vec<u16> = paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0])).collect();
    let data = windows::Win32::System::DataExchange::COPYDATASTRUCT { dwData: SEND_PATHS, cbData: (units.len() * 2) as u32, lpData: units.as_ptr() as *mut _ };
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageTimeoutW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            windows::Win32::UI::WindowsAndMessaging::SMTO_ABORTIFHUNG,
            10_000,
            None,
        );
    }
}

/// Where the running Glance writes the report it is asked for: in its own folder, never where the asker says. (Elevated,
/// it would write where any program asked it to, over what that program may not touch; the asker takes the report
/// from here and writes it where it wants, as itself: see `ask_for_report`.)
fn report_file() -> std::path::PathBuf {
    crate::settings::local_dir().join("report.txt")
}

/// What became of asking the running Glance for its report.
#[derive(Debug, PartialEq)]
pub enum Reported {
    Written,
    /// No Glance running answered.
    NotAsked,
    /// Asked, no report came in time, or it could not be put where it was asked for.
    NotWritten,
}

/// How long the report asked for is waited for (the sensors' lines in it take a second or two).
const REPORT_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Asks the running Glance for its report (see `diagnostics::report`), and writes it to `file` once it is ready.
pub fn ask_for_report(file: &std::path::Path) -> Reported {
    let written = report_file();
    // (One left from before is not taken for this one.)
    let _ = std::fs::remove_file(&written);
    if !ask_report() {
        return Reported::NotAsked;
    }
    if taken_into(&written, file, REPORT_WAIT) { Reported::Written } else { Reported::NotWritten }
}

/// The file `from`, once it is there (written whole: see `written_whole`), within `wait`, copied to `into` and taken
/// away; whether it was.
fn taken_into(from: &std::path::Path, into: &std::path::Path, wait: std::time::Duration) -> bool {
    let until = std::time::Instant::now() + wait;
    while !from.exists() {
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let copied = std::fs::copy(from, into).is_ok();
    let _ = std::fs::remove_file(from);
    copied
}

/// Asks the running Glance to write its report (see `report_file`); whether it said it would.
fn ask_report() -> bool {
    let Ok(hwnd) = (unsafe { FindWindowW(TRAY_CLASS, None) }) else { return false };
    let data = windows::Win32::System::DataExchange::COPYDATASTRUCT { dwData: REPORT_TO, cbData: 0, lpData: std::ptr::null_mut() };
    let mut answer = 0usize;
    let sent = unsafe {
        windows::Win32::UI::WindowsAndMessaging::SendMessageTimeoutW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            windows::Win32::UI::WindowsAndMessaging::SMTO_ABORTIFHUNG,
            10_000,
            Some(&mut answer),
        )
    };
    sent.0 != 0 && answer == 1
}

/// `report` written to `file`, whole: to a file beside it first, then put in its place, so that what waits for it
/// never reads it half written.
fn written_whole(file: &std::path::Path, report: &str) {
    let mut writing = file.as_os_str().to_owned();
    writing.push(".writing");
    if std::fs::write(&writing, report).is_ok() {
        let _ = std::fs::rename(&writing, file);
    }
}

/// Shows a notification from the icon, from any thread; clicking it opens
/// the settings.
pub fn notify(title: &str, text: &str) {
    show_notice(title, text, OF_SETTINGS);
}

/// What the last notification shown was about, which a click on it opens the settings at: anything (`OF_SETTINGS`),
/// news of a report the user sent (`OF_REPORTS`), or updates (`OF_UPDATES`: a release found, a notice of Glance's
/// site).
static TOLD: AtomicU8 = AtomicU8::new(OF_SETTINGS);
const OF_SETTINGS: u8 = 0;
const OF_REPORTS: u8 = 1;
const OF_UPDATES: u8 = 2;

/// Shows news of a report the user sent, as `notify` does: clicked, it opens the settings at the reports' page.
pub fn notify_reports(title: &str, text: &str) {
    show_notice(title, text, OF_REPORTS);
}

/// Shows what is about updates, as `notify` does: clicked, it opens the settings at them.
pub fn notify_updates(title: &str, text: &str) {
    show_notice(title, text, OF_UPDATES);
}

/// A notification not shown yet: asked for before the icon was there (Glance asks for the latest release, and hears
/// the site's notice, as it starts, before its icon is added), or not taken while the taskbar was not there (as at
/// sign-in, or as Explorer starts again). Shown as the icon is next added. A newer one takes its place.
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

struct Waiting {
    title: String,
    text: String,
    /// What it is about (`OF_SETTINGS`, `OF_REPORTS`, `OF_UPDATES`).
    of: u8,
}

fn show_notice(title: &str, text: &str, of: u8) {
    let mut waiting = WAITING.lock().unwrap();
    *waiting = Some(Waiting { title: title.to_string(), text: text.to_string(), of });
    show_waiting(&mut waiting, WINDOW.load(Ordering::Acquire), |data| unsafe { Shell_NotifyIconW(NIM_MODIFY, data) }.as_bool());
}

/// Shows the notification waiting, if any, from the icon of `window` (0: none yet) through `shell`: it waits on unless
/// the shell took it.
fn show_waiting(waiting: &mut Option<Waiting>, window: isize, shell: impl FnOnce(&NOTIFYICONDATAW) -> bool) {
    let Some(notice) = waiting.as_ref() else { return };
    if window == 0 {
        return;
    }
    let mut data = icon_data(HWND(window as *mut _));
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_INFO;
    put(&mut data.szInfoTitle, &notice.title);
    put(&mut data.szInfo, &notice.text);
    if shell(&data) {
        crate::journal::note(format!("tray: notification shown: {}", notice.title));
        TOLD.store(notice.of, Ordering::Relaxed);
        *waiting = None;
    } else {
        crate::journal::note(format!("tray: notification not taken by the shell, kept for the icon: {}", notice.title));
    }
}

/// `text` in a fixed buffer, cut to fit, a terminating nul left in place.
fn put(into: &mut [u16], text: &str) {
    let units: Vec<u16> = text.encode_utf16().take(into.len() - 1).collect();
    into[..units.len()].copy_from_slice(&units);
}

/// The icon's menu, at `(x, y)` on the screen: shown by the panel's thread,
/// which draws Glance's menus (see `open_menu`).
fn menu(_hwnd: HWND, x: i32, y: i32) {
    crate::app().controller.tray_menu(x, y);
}

/// The icon chosen with the mouse (WM_USER), and from the keyboard (NIN_SELECT | NINF_KEY, WM_USER + 1), as Windows
/// tells it.
const NIN_SELECT: u32 = 0x0400;
const NIN_KEYSELECT: u32 = 0x0401;

/// What the choices of the icon's menu are (see `open_menu`). (The panel is not one: the icon clicked, or chosen from
/// the keyboard, opens it.)
const SETTINGS: usize = 2;
const CHECK: usize = 3;
const QUIT: usize = 4;
const RECALL: usize = 5;

/// The icon's menu, opening up from `(x, y)` on the screen as the taskbar's do, up (see `menu::Menu`), with what each
/// of its choices is (see `chosen`). On the panel's thread.
/// (`over_the_panel`: opened with the panel up: see `Menu::over_the_panel`.)
pub fn open_menu(x: i32, y: i32, over_the_panel: bool) -> Option<(crate::ui::menu::Menu, Vec<usize>)> {
    use crate::ui::icons::Icon;
    use crate::ui::menu::{Item, Menu};
    let zh = crate::update::language() == crate::ui::text::Lang::Zh;
    let recall = crate::app().controller.widget_put_away();
    // Each choice, its icon, and whether a rule sets it off; no widget to
    // bring back, no choice for it.
    let mut choices = Vec::new();
    if recall {
        choices.push((RECALL, if zh { "召回小组件" } else { "Bring the widget back" }, Icon::Restore, false));
    }
    choices.push((SETTINGS, if zh { "设置" } else { "Settings" }, Icon::Settings, false));
    choices.push((CHECK, if zh { "检查更新" } else { "Check for updates" }, Icon::Update, false));
    choices.push((QUIT, if zh { "退出 Glance" } else { "Quit Glance" }, Icon::Quit, true));
    let items: Vec<Item<'static>> = choices.iter().map(|(_, label, icon, rule_before)| Item::new(*label, Some(crate::ui::menu::Mark::Icon(*icon)), false, *rule_before)).collect();
    MENU_UP.store(true, Ordering::Relaxed);
    show_tip(false);
    let Some(menu) = Menu::open_at(items, crate::ui::menu::Look::system(), POINT { x, y }, true, over_the_panel) else {
        chosen(None, &[]);
        return None;
    };
    Some((menu, choices.into_iter().map(|(choice, ..)| choice).collect()))
}

/// Where the icon is on the screen (physical px), if it shows (in the tray's overflow, its chevron's; hidden, none).
pub(crate) fn icon_place() -> Option<RECT> {
    let hwnd = WINDOW.load(Ordering::Acquire);
    (hwnd != 0).then(|| icon_on_screen(HWND(hwnd as *mut _)))?
}

/// Whether the icon's menu is up (Glance's own drawing, opened from the icon wherever it shows: in the tray's overflow
/// too, see `hidden_icons`).
pub fn menu_up() -> bool {
    MENU_UP.load(Ordering::Relaxed)
}

fn icon_on_screen(hwnd: HWND) -> Option<RECT> {
    use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
    if hidden() {
        return None;
    }
    let icon = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: hwnd, uID: ICON_ID, ..Default::default() };
    unsafe { Shell_NotifyIconGetRect(&icon) }.ok()
}

/// The icon's menu gone, `choice` chosen in it (of `choices`, as `open_menu` gave them), if one was: done. (What it
/// opens comes out of the icon, as the menu did, not the menu's row, gone as it opens.)
pub fn chosen(choice: Option<usize>, choices: &[usize]) {
    MENU_UP.store(false, Ordering::Relaxed);
    show_tip(true);
    match choice.map_or(0, |i| choices[i]) {
        RECALL => crate::app().controller.recall_widget(),
        SETTINGS => crate::show_settings(icon_place()),
        CHECK => crate::update::check_now(crate::update::Asker::Tray),
        QUIT => crate::quit(),
        _ => {}
    }
}

/// Sets the icon's tooltip, from any thread.
pub fn set_tip(text: &str) {
    *TIP.lock().unwrap() = text.to_string();
    show_tip(!MENU_UP.load(Ordering::Relaxed));
}

/// The icon's tooltip as it now reads, shown as the pointer rests on the
/// icon (`show`), or not (while the icon's menu is up, over which it would
/// show).
fn show_tip(show: bool) {
    let hwnd = WINDOW.load(Ordering::Acquire);
    if hwnd == 0 {
        return;
    }
    let text = TIP.lock().unwrap().clone();
    let mut data = icon_data(HWND(hwnd as *mut _));
    data.uFlags = if show { NIF_TIP | NIF_SHOWTIP } else { NIF_TIP };
    put(&mut data.szTip, if text.is_empty() { "Glance" } else { &text });
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Registers the shortcuts there are (the panel's, search's), unless they are held back while a new one is being
/// chosen, or lets them go.
fn register_hotkey(hwnd: HWND) {
    let (panel, search) = {
        let settings = crate::app().settings.lock().unwrap();
        (settings.shortcut, settings.search_shortcut)
    };
    register(hwnd, HOTKEY_ID, panel, &HOTKEY_TAKEN);
    register(hwnd, SEARCH_HOTKEY_ID, search, &SEARCH_HOTKEY_TAKEN);
    // (Held back a moment while one is chosen, they are said as they were.)
    if !HOTKEY_HELD.load(Ordering::Relaxed) {
        *SEARCH_KEYS.lock().unwrap() = search.filter(|_| !SEARCH_HOTKEY_TAKEN.load(Ordering::Relaxed)).map(shortcut_name).unwrap_or_default();
    }
}

/// Registers `shortcut` as the hotkey `id`, if there is one (and it is not held back); whether another program has
/// it kept in `taken`.
fn register(hwnd: HWND, id: i32, shortcut: Option<Shortcut>, taken: &AtomicBool) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), id);
    }
    let Some(shortcut) = shortcut.filter(|_| !HOTKEY_HELD.load(Ordering::Relaxed)) else {
        taken.store(false, Ordering::Relaxed);
        return;
    };
    let refused = unsafe { RegisterHotKey(Some(hwnd), id, modifiers_of(shortcut), u32::from(shortcut.key)) }.is_err();
    if refused && !taken.load(Ordering::Relaxed) {
        crate::journal::note(format!("{} is taken by another program", shortcut_name(shortcut)));
    }
    taken.store(refused, Ordering::Relaxed);
}

/// The modifiers `shortcut` holds, as a hotkey is registered with them (not repeated as its key is held).
pub fn modifiers_of(shortcut: Shortcut) -> HOT_KEY_MODIFIERS {
    let mut modifiers = MOD_NOREPEAT;
    for (held, flag) in [(shortcut.ctrl, MOD_CONTROL), (shortcut.alt, MOD_ALT), (shortcut.shift, MOD_SHIFT), (shortcut.win, MOD_WIN)] {
        if held {
            modifiers |= flag;
        }
    }
    modifiers
}

/// Lets the shortcut go while a new one is being chosen (its keys would
/// otherwise never reach the settings), or takes it up again.
pub fn hold_hotkey(held: bool) {
    HOTKEY_HELD.store(held, Ordering::Relaxed);
    follow_settings();
}

/// A shortcut as it is written: "Ctrl+Alt+G", the key by the name the
/// keyboard's layout gives it.
pub fn shortcut_name(shortcut: Shortcut) -> String {
    let mut parts: Vec<String> = Vec::new();
    // (The Windows key first, as Windows writes its own: Win+Shift+S.)
    for (held, name) in [(shortcut.win, "Win"), (shortcut.ctrl, "Ctrl"), (shortcut.alt, "Alt"), (shortcut.shift, "Shift")] {
        if held {
            parts.push(name.to_string());
        }
    }
    parts.push(key_name(shortcut.key));
    parts.join("+")
}

fn key_name(key: u16) -> String {
    match key {
        // Letters and digits as they are; the function keys by number.
        0x30..=0x39 | 0x41..=0x5A => char::from(key as u8).to_string(),
        0x70..=0x87 => format!("F{}", key - 0x6F),
        _ => {
            let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) };
            // The keys of the navigation block and the arrows are "extended":
            // without the flag their names are the number pad's.
            let extended = matches!(key, 0x21..=0x2E | 0x5B..=0x5D | 0x6F | 0x90);
            let lparam = ((scan as i32) << 16) | if extended { 1 << 24 } else { 0 };
            let mut name = [0u16; 64];
            let length = unsafe { GetKeyNameTextW(lparam, &mut name) };
            if length > 0 {
                String::from_utf16_lossy(&name[..length as usize])
            } else {
                format!("0x{key:02X}")
            }
        }
    }
}

/// Whether the shortcut is wanted but another program already has it.
pub fn hotkey_taken() -> bool {
    HOTKEY_TAKEN.load(Ordering::Relaxed)
}

/// Whether search's shortcut is wanted but another program already has it.
pub fn search_hotkey_taken() -> bool {
    SEARCH_HOTKEY_TAKEN.load(Ordering::Relaxed)
}

/// The keys that open search from anywhere, as they are named: none where none are set, or another program has them.
pub fn search_keys() -> String {
    SEARCH_KEYS.lock().unwrap().clone()
}

/// Has the shortcut, and whether the icon is hidden, follow the settings, from any thread.
pub fn follow_settings() {
    let hwnd = WINDOW.load(Ordering::Acquire);
    if hwnd != 0 {
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), FOLLOW_SETTINGS, WPARAM(0), LPARAM(0)) };
    }
}

/// Removes the icon and ends Glance.
pub fn quit() {
    let hwnd = WINDOW.load(Ordering::Acquire);
    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The report asked for is written in Glance's own folder, whatever the asker names (elevated, it wrote where any
    /// program asked); the asker takes it from there once it is whole, copies it where it asked, and takes it away.
    #[test]
    fn a_report_is_written_in_glances_own_folder_and_taken_from_there() {
        assert_eq!(report_file().parent(), Some(crate::settings::local_dir().as_path()));
        let folder = std::env::temp_dir().join(format!("glance-report-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (from, into) = (folder.join("report.txt"), folder.join("asked.txt"));
        let writing = from.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            written_whole(&writing, &"glance report line
".repeat(20));
        });
        assert!(taken_into(&from, &into, std::time::Duration::from_secs(10)));
        writer.join().unwrap();
        assert!(std::fs::read_to_string(&into).unwrap().len() > 100 && !from.exists());
        // Nothing written in time: none taken.
        assert!(!taken_into(&folder.join("never.txt"), &folder.join("none.txt"), std::time::Duration::from_millis(250)));
        assert!(!folder.join("none.txt").exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// A shortcut is written as Windows writes its own: the Windows key first, then Ctrl, Alt and Shift.
    #[test]
    fn shortcuts_are_written_as_windows_writes_them() {
        let keys = |win, ctrl, alt, shift, key: u8| shortcut_name(Shortcut { ctrl, alt, shift, win, key: u16::from(key) });
        assert_eq!(keys(true, false, false, true, b'S'), "Win+Shift+S");
        assert_eq!(keys(true, true, true, true, b'K'), "Win+Ctrl+Alt+Shift+K");
        assert_eq!(keys(false, true, true, false, b'G'), "Ctrl+Alt+G");
    }

    /// A notification asked for before the icon is there, or not taken by the shell, waits for the icon: it is shown
    /// from it as it comes, once, and not lost (the site's notice heard as Glance started was noted as told and never shown).
    #[test]
    fn a_notification_waits_for_the_icon() {
        let words = |data: &NOTIFYICONDATAW| String::from_utf16_lossy(&data.szInfoTitle).trim_end_matches('\0').to_string();
        let mut waiting = Some(Waiting { title: "A notice".into(), text: "Its words".into(), of: OF_UPDATES });
        let mut asked = 0;
        show_waiting(&mut waiting, 0, |_| {
            asked += 1;
            true
        });
        assert_eq!(asked, 0, "no icon to show it from");
        assert!(waiting.is_some(), "kept for the icon");
        show_waiting(&mut waiting, 1, |_| false);
        assert!(waiting.is_some(), "kept while the shell does not take it");
        let mut shown = Vec::new();
        show_waiting(&mut waiting, 1, |data| {
            shown.push(words(data));
            true
        });
        assert_eq!(shown, vec!["A notice".to_string()]);
        assert!(waiting.is_none(), "shown once");
        show_waiting(&mut waiting, 1, |data| {
            shown.push(words(data));
            true
        });
        assert_eq!(shown.len(), 1, "nothing left to show");
    }
}
