//! Which programs hold a file open, as Windows' Restart Manager tells (the way Windows Installer finds what is in the
//! way of a file it replaces): each process, its name, what kind of program it is, and when it started (so a number
//! given again to another later is not taken for it). Nothing of another process is changed but by the user's press:
//! a program asked to quit (its windows sent WM_CLOSE, as their close button does), or ended (TerminateProcess). A
//! handle held in another process is never closed from here: what it was doing with the file would be left broken.

use std::path::Path;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_MORE_DATA, FILETIME, HWND, LPARAM, STILL_ACTIVE, WPARAM};
use windows::Win32::System::RestartManager::{RmEndSession, RmGetList, RmRegisterResources, RmStartSession, RM_APP_TYPE, RM_PROCESS_INFO, RmCritical, RmExplorer, RmService, CCH_RM_SESSION_KEY};
use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};

/// A process holding a file: its number and when it started (FILETIME's, as one number), its name as Windows gives it
/// (its window's title's program, or its file's description), what it is, and its file's path where that is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub started: u64,
    pub name: String,
    pub kind: Kind,
    pub path: Option<String>,
}

/// What kind of program holds it: one the user runs (asked to quit, then ended), File Explorer (its windows closed,
/// never the shell itself ended), a service (stopped by Windows alone), or one Windows cannot run without.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Program,
    Explorer,
    Service,
    Critical,
}

impl Kind {
    fn of(kind: RM_APP_TYPE) -> Kind {
        match kind {
            RmExplorer => Kind::Explorer,
            RmService => Kind::Service,
            RmCritical => Kind::Critical,
            _ => Kind::Program,
        }
    }

    /// Whether a press may ask it to quit (and end it, where it will not).
    pub fn closed_by_press(self) -> bool {
        matches!(self, Kind::Program | Kind::Explorer)
    }
}

/// The programs holding `files` open now, each once, in the order Windows lists them: none where Windows could not be
/// asked (another session of the Restart Manager's too many, a file it would not take).
pub fn holding(files: &[&Path]) -> Vec<Holder> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    if unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) }.is_err() {
        return Vec::new();
    }
    let names: Vec<HSTRING> = files.iter().map(|file| HSTRING::from(file.as_os_str())).collect();
    let pointers: Vec<PCWSTR> = names.iter().map(|name| PCWSTR(name.as_ptr())).collect();
    let mut found = Vec::new();
    if unsafe { RmRegisterResources(session, Some(&pointers), None, None) }.is_ok() {
        // (Asked again, with room for as many as it said there were, while more came in the meantime.)
        let mut room = 8usize;
        loop {
            let mut infos = vec![RM_PROCESS_INFO::default(); room];
            let (mut needed, mut given, mut reasons) = (0u32, room as u32, 0u32);
            let answer = unsafe { RmGetList(session, &mut needed, &mut given, Some(infos.as_mut_ptr()), &mut reasons) };
            if answer == ERROR_MORE_DATA {
                room = needed as usize + 4;
                continue;
            }
            if answer.is_ok() {
                infos.truncate(given as usize);
                found = infos.iter().map(holder_of).collect();
            }
            break;
        }
    }
    let _ = unsafe { RmEndSession(session) };
    let mut seen = std::collections::HashSet::new();
    found.retain(|holder: &Holder| seen.insert((holder.pid, holder.started)));
    found
}

fn holder_of(info: &RM_PROCESS_INFO) -> Holder {
    let text = |chars: &[u16]| String::from_utf16_lossy(&chars[..chars.iter().position(|&c| c == 0).unwrap_or(chars.len())]);
    let pid = info.Process.dwProcessId;
    let path = crate::ports::path_of(pid);
    let name = text(&info.strAppName);
    // (A name Windows has not for it: its file's, without .exe.)
    let name = if name.trim().is_empty() { path.as_deref().and_then(|path| Path::new(path).file_stem()).map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_else(|| pid.to_string()) } else { name };
    Holder { pid, started: filetime(info.Process.ProcessStartTime), name, kind: Kind::of(info.ApplicationType), path }
}

fn filetime(time: FILETIME) -> u64 {
    (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64
}

/// The windows on the screen of process `pid` (its top-level ones shown).
fn windows_of(pid: u32) -> Vec<HWND> {
    struct Looking {
        pid: u32,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let looking = unsafe { &mut *(lparam.0 as *mut Looking) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == looking.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            looking.found.push(hwnd);
        }
        true.into()
    }
    let mut looking = Looking { pid, found: Vec::new() };
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut looking as *mut Looking as isize)) };
    looking.found
}

/// The windows File Explorer shows folders in, of the shell's process `pid`.
fn folder_windows_of(pid: u32) -> Vec<HWND> {
    windows_of(pid)
        .into_iter()
        .filter(|&hwnd| {
            let mut class = [0u16; 64];
            let length = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut class) } as usize;
            String::from_utf16_lossy(&class[..length]) == "CabinetWClass"
        })
        .collect()
}

/// `holder` asked to quit, as its windows' close buttons ask (File Explorer: its folders' windows closed, the shell left
/// running): whether it had a window to ask. A program asked may ask in turn whether what is not saved is kept.
pub fn ask_to_quit(holder: &Holder) -> bool {
    let windows = match holder.kind {
        Kind::Explorer => folder_windows_of(holder.pid),
        Kind::Program => windows_of(holder.pid),
        Kind::Service | Kind::Critical => Vec::new(),
    };
    for &window in &windows {
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    !windows.is_empty()
}

/// Why a program could not be ended.
#[derive(Debug, PartialEq, Eq)]
pub enum NotEnded {
    /// It is gone already (or its number is another's now).
    Gone,
    /// Windows would not let this user end it (it runs elevated, or as another user).
    Refused,
}

/// `holder` ended, where it is still the process it was (the same number, started at the same time) and a program the
/// user runs: what it had not saved lost.
pub fn end(holder: &Holder) -> Result<(), NotEnded> {
    if holder.kind != Kind::Program {
        return Err(NotEnded::Refused);
    }
    let Ok(process) = (unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, false, holder.pid) }) else {
        return Err(if alive(holder) { NotEnded::Refused } else { NotEnded::Gone });
    };
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // (Ended already, though something still holds on to what it was, it is gone as well.)
    let mut code = 0u32;
    let running = unsafe { GetExitCodeProcess(process, &mut code) }.is_ok() && code == STILL_ACTIVE.0 as u32;
    let same = running && unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }.is_ok() && filetime(created) == holder.started;
    let ended = same && unsafe { TerminateProcess(process, 1) }.is_ok();
    let _ = unsafe { CloseHandle(process) };
    match (same, ended) {
        (false, _) => Err(NotEnded::Gone),
        (true, false) => Err(NotEnded::Refused),
        (true, true) => Ok(()),
    }
}

/// Whether process `holder.pid` is still listed by Windows (whoever it is now).
fn alive(holder: &Holder) -> bool {
    crate::audio::image_of(holder.pid).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file this process holds open, not shared for writing, is told held by this process, by its name and start;
    /// let go, by none; a file no one holds, by none.
    #[test]
    fn a_file_held_open_is_told_by_its_holder() {
        use std::os::windows::fs::OpenOptionsExt;
        let file = std::env::temp_dir().join(format!("glance-held-{}.txt", std::process::id()));
        std::fs::write(&file, b"held").unwrap();
        assert!(holding(&[&file]).is_empty());
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        let holders = holding(&[&file]);
        assert_eq!(holders.iter().map(|holder| holder.pid).collect::<Vec<_>>(), [std::process::id()], "{holders:?}");
        assert!(holders[0].started > 0 && !holders[0].name.is_empty());
        assert!(holders[0].path.as_deref().is_some_and(|path| Path::new(path).is_file()));
        drop(held);
        assert!(holding(&[&file]).is_empty());
        let _ = std::fs::remove_file(&file);
        assert!(holding(&[]).is_empty());
    }

    /// A process whose start is not the one told is never ended: its number is another's now.
    #[test]
    fn a_number_given_again_is_not_ended() {
        let me = Holder { pid: std::process::id(), started: 1, name: "x".into(), kind: Kind::Program, path: None };
        assert_eq!(end(&me), Err(NotEnded::Gone));
        assert_eq!(end(&Holder { kind: Kind::Service, ..me.clone() }), Err(NotEnded::Refused));
    }

    /// A program asked to quit and then ended, as a press does, where it will not: its holding gone.
    #[test]
    fn a_program_that_will_not_quit_is_ended() {
        let file = std::env::temp_dir().join(format!("glance-ended-{}.txt", std::process::id()));
        std::fs::write(&file, b"held").unwrap();
        // (A program holding it, with no window to be asked: PowerShell, waiting.)
        let script = format!("$f = [System.IO.File]::Open('{}', 'Open', 'Read', 'None'); Start-Sleep 30", file.display());
        let mut child = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script]).spawn().unwrap();
        let held = (0..100).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            holding(&[&file]).into_iter().find(|holder| holder.pid == child.id())
        });
        let held = held.expect("the child holding it");
        assert!(!ask_to_quit(&held));
        assert_eq!(end(&held), Ok(()));
        let _ = child.wait();
        assert!(holding(&[&file]).is_empty());
        assert_eq!(end(&held), Err(NotEnded::Gone));
        let _ = std::fs::remove_file(&file);
    }
}
