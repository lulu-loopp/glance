//! What the disk organizer does on this PC: the drives it shows and their sizes, and what is asked of it there (files
//! moved to the Recycle Bin, OneDrive's files left in the cloud alone, shown in Explorer, the Recycle Bin emptied,
//! Windows' own pages for what it keeps opened). Each is run on a thread of its own, the window not waiting on it.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR};

/// A drive the organizer offers: its root ("C:\\"), its name as Explorer shows it ("Windows (C:)"'s "Windows"), how
/// large it is and how much is free (none, 0, till they are read: see `drives`), what it lies on, and how far it is
/// read.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub root: String,
    pub label: String,
    pub total: u64,
    pub free: u64,
    pub backing: crate::drives::Backing,
    pub read: Read,
}

/// How far a drive's files are read (by search: see `search::seen`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Read {
    /// All of them, kept current.
    Whole,
    /// Being read: how many were found so far, and whether it has not answered for a while (see
    /// `search::Standing::stalled`).
    Reading { found: u64, stalled: bool },
    /// None: one on no disk of this PC's, not asked to be read (see `search::read_drive_asked`).
    Not,
}

impl Drive {
    pub fn letter(&self) -> char {
        self.root.chars().next().unwrap_or('?')
    }

    /// Whether what is free is under 15 % of it.
    pub fn low(&self) -> bool {
        self.total > 0 && (self.free as f64) < self.total as f64 * 0.15
    }

    /// Whether it lies on no disk of this PC's, read only as asked (and so to be no longer).
    pub fn added(&self) -> bool {
        self.backing != crate::drives::Backing::Disk
    }
}

/// The drives searched (whose every file is known: see `search`) and those on no disk of this PC's not asked to be,
/// by their letters, as search holds them, with their sizes as they were read last (see `space`; none asked of a
/// drive not read): nothing of a drive waited for, so that a window may ask on its own thread, however slow a drive
/// is to answer.
pub fn drives() -> Vec<Drive> {
    offered(crate::search::standing(), &crate::search::seen(), |root| super::space::known(root).map_or((0, 0), |space| (space.total, space.free)))
}

/// The drives offered (see `drives`) of how search stands (`standing`), the letters it has seen, and their sizes as
/// `sized` tells them (asked only of a drive searched).
fn offered(standing: Vec<crate::search::Standing>, seen: &[crate::search::Seen], sized: impl Fn(&str) -> (u64, u64)) -> Vec<Drive> {
    let mut drives: Vec<Drive> = standing
        .into_iter()
        .map(|standing| {
            let (total, free) = sized(&standing.root);
            let read = if standing.ready { Read::Whole } else { Read::Reading { found: standing.found, stalled: standing.stalled } };
            Drive { label: label(&standing.label, standing.backing), backing: standing.backing, root: standing.root, total, free, read }
        })
        .collect();
    // (One on no disk not searched: asked to be and not opened yet, its server slow to answer, or not asked.)
    for seen in seen.iter().filter(|seen| seen.backing != crate::drives::Backing::Disk) {
        if drives.iter().any(|drive| drive.root == seen.root) {
            continue;
        }
        let read = if seen.asked { Read::Reading { found: 0, stalled: seen.stalled } } else { Read::Not };
        drives.push(Drive { root: seen.root.clone(), label: label(&seen.label, seen.backing), total: 0, free: 0, backing: seen.backing, read });
    }
    drives.sort_by(|a, b| a.root.cmp(&b.root));
    drives
}

/// A drive's name: its label, or, with none, what Explorer calls one with none (lying on what `backing` says).
fn label(label: &str, backing: crate::drives::Backing) -> String {
    if !label.trim().is_empty() {
        return label.to_string();
    }
    let lang = crate::update::language();
    match backing {
        crate::drives::Backing::Network => lang.pick("网络驱动器", "Network Drive"),
        _ => lang.pick("本地磁盘", "Local Disk"),
    }
    .to_string()
}

/// `act` run on a thread of its own, the shell's (COM's, single-threaded) set up for it.
pub fn by_the_shell(act: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("glance: disk organizer acts".into()).spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        act();
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    });
}

/// The file or folder at `path` moved to the Recycle Bin, as this user may: whether it was. (Where it would be deleted
/// for good, its drive having no Recycle Bin, Windows asks first: never deleted for good unasked.)
pub fn recycle(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_NO_CONNECTED_ELEMENTS, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW};
    // (Its path ended by two nulls, as the call reads a list of them. It alone: a page's folder of files, "x_files",
    // stays where the page goes, as only the page was chosen.)
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut operation = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_NOERRORUI | FOF_SILENT | FOF_NO_CONNECTED_ELEMENTS).0 as u16, ..Default::default() };
    unsafe { SHFileOperationW(&mut operation) == 0 && !operation.fAnyOperationsAborted.as_bool() && !path.exists() }
}

/// The file or folder that was at `path`, moved to the Recycle Bin at `since` (a file time: see `disk::now`) or after,
/// put back where it was, as the Recycle Bin's Restore does: of what the Recycle Bin of its drive holds for this user,
/// what it tells of each (in its `$I` file: where it was, and when it was moved there) read, the one last moved from
/// `path` moved back (its `$R` item) and what was told of it let go of. Whether it was: not where something is at
/// `path` again.
pub fn put_back(path: &Path, since: i64) -> bool {
    let Some(root) = path.to_str().and_then(|path| path.get(..3)).filter(|root| root.ends_with(":\\")) else { return false };
    if path.exists() {
        return false;
    }
    // (Two seconds' leeway: when it was moved is the Recycle Bin's clock's.)
    let since = since.saturating_sub(2 * 10_000_000);
    let wanted = path.to_string_lossy().to_lowercase();
    let mut last: Option<(i64, PathBuf)> = None;
    // (Each user's bin is a folder of its own, named by the user's SID: only this user's may be read.)
    let Ok(bins) = std::fs::read_dir(Path::new(root).join("$Recycle.Bin")) else { return false };
    for bin in bins.flatten() {
        let Ok(told) = std::fs::read_dir(bin.path()) else { continue };
        for told in told.flatten() {
            let name = told.file_name().to_string_lossy().into_owned();
            if !name.starts_with("$I") {
                continue;
            }
            let Ok(bytes) = std::fs::read(told.path()) else { continue };
            let Some((was, moved)) = recycled_from(&bytes) else { continue };
            if was.to_lowercase() == wanted && moved >= since && last.as_ref().is_none_or(|(at, _)| moved > *at) {
                last = Some((moved, told.path()));
            }
        }
    }
    let Some((_, told)) = last else { return false };
    let name = told.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let item = told.with_file_name(format!("$R{}", &name[2..]));
    if std::fs::rename(&item, path).is_err() {
        return false;
    }
    let _ = std::fs::remove_file(&told);
    true
}

/// What a Recycle Bin's `$I` file tells of the item it is for: where it was, and when it was moved there (a FILETIME).
/// Its version 2 (Windows 10 and later): its version, the item's size, when, the path's length in characters, the
/// path; version 1: the path in 260 characters.
fn recycled_from(bytes: &[u8]) -> Option<(String, i64)> {
    let number = |at: usize| bytes.get(at..at + 8).map(|b| i64::from_le_bytes(b.try_into().unwrap()));
    let version = number(0)?;
    let moved = number(16)?;
    let units: Vec<u16> = match version {
        2 => {
            let length = u32::from_le_bytes(bytes.get(24..28)?.try_into().ok()?) as usize;
            bytes.get(28..28 + 2 * length)?.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect()
        }
        1 => bytes.get(24..24 + 520)?.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect(),
        _ => return None,
    };
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    Some((String::from_utf16_lossy(&units[..end]), moved))
}

/// The Recycle Bin of the drive at `root` emptied, unasked (asked already in the window): whether it was.
pub fn empty_bin(root: &str) -> bool {
    use windows::Win32::UI::Shell::{SHEmptyRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND};
    unsafe { SHEmptyRecycleBinW(None, &HSTRING::from(root), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) }.is_ok()
}

/// The OneDrive file or folder at `path` (and all in it) kept in the cloud alone, as Explorer's "Free up space" does:
/// marked not to be kept on this PC, and no longer to be kept always, which OneDrive then does. How many it marked.
pub fn release(path: &Path) -> usize {
    use windows::Win32::Storage::FileSystem::{GetFileAttributesW, SetFileAttributesW, FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES};
    // FILE_ATTRIBUTE_PINNED and FILE_ATTRIBUTE_UNPINNED.
    const PINNED: u32 = 0x0008_0000;
    const UNPINNED: u32 = 0x0010_0000;
    let mark = |path: &Path| {
        let wide = HSTRING::from(path.as_os_str());
        let attributes = unsafe { GetFileAttributesW(&wide) };
        if attributes == INVALID_FILE_ATTRIBUTES {
            return false;
        }
        unsafe { SetFileAttributesW(&wide, FILE_FLAGS_AND_ATTRIBUTES((attributes & !PINNED) | UNPINNED)) }.is_ok()
    };
    let mut marked = usize::from(mark(path));
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            marked += usize::from(mark(&entry.path()));
            if kind.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    marked
}

/// `paths` shown in Explorer, selected: each folder they are in opened with those of them in it selected.
pub fn reveal(paths: &[PathBuf]) {
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFindLastID, ILFree, SHOpenFolderAndSelectItems};
    let mut folders: Vec<(PathBuf, Vec<&PathBuf>)> = Vec::new();
    for path in paths {
        let Some(parent) = path.parent() else { continue };
        match folders.iter_mut().find(|(folder, _)| folder == parent) {
            Some((_, inside)) => inside.push(path),
            None => folders.push((parent.to_path_buf(), vec![path])),
        }
    }
    for (folder, inside) in folders {
        unsafe {
            let held = ILCreateFromPathW(&HSTRING::from(folder.as_os_str()));
            if held.is_null() {
                continue;
            }
            let items: Vec<_> = inside.iter().map(|path| ILCreateFromPathW(&HSTRING::from(path.as_os_str()))).filter(|item| !item.is_null()).collect();
            let last: Vec<_> = items.iter().map(|item| ILFindLastID(*item) as *const _).collect();
            let _ = SHOpenFolderAndSelectItems(held, Some(&last), 0);
            items.into_iter().for_each(|item| ILFree(Some(item)));
            ILFree(Some(held));
        }
    }
}

/// The folder at `path` opened in Explorer.
pub fn open_folder(path: &Path) {
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(path.as_os_str()), PCWSTR::null(), PCWSTR::null(), windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL);
    }
}

/// One of Windows' own pages for what the system keeps on a drive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    /// System Properties › Advanced › Performance › Virtual memory's way in.
    Performance,
    /// System Properties › System Protection.
    Protection,
    /// Control Panel › Power Options › what the power buttons do (hibernation and fast startup).
    PowerButtons,
    /// Settings › System › Storage.
    Storage,
}

/// `page` opened.
pub fn open_page(page: Page) {
    let (file, parameters) = match page {
        Page::Performance => ("SystemPropertiesPerformance.exe", ""),
        Page::Protection => ("SystemPropertiesProtection.exe", ""),
        Page::PowerButtons => ("control.exe", "/name Microsoft.PowerOptions /page pageGlobalSettings"),
        Page::Storage => ("ms-settings:storagesense", ""),
    };
    let parameters = (!parameters.is_empty()).then(|| HSTRING::from(parameters));
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            windows::core::w!("open"),
            &HSTRING::from(file),
            parameters.as_ref().map_or(PCWSTR::null(), |parameters| PCWSTR(parameters.as_ptr())),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a Recycle Bin's `$I` file tells: where the item was, and when it was moved there, in either version.
    #[test]
    fn a_recycle_bins_record_tells_where_its_item_was() {
        let path: Vec<u16> = "D:\\文档\\预算.md".encode_utf16().chain([0]).collect();
        let mut two = Vec::new();
        two.extend(2i64.to_le_bytes());
        two.extend(1234i64.to_le_bytes());
        two.extend(133_000_000_000_000_000i64.to_le_bytes());
        two.extend((path.len() as u32).to_le_bytes());
        two.extend(path.iter().flat_map(|unit| unit.to_le_bytes()));
        assert_eq!(recycled_from(&two), Some(("D:\\文档\\预算.md".into(), 133_000_000_000_000_000)));
        let mut one = Vec::new();
        one.extend(1i64.to_le_bytes());
        one.extend(1234i64.to_le_bytes());
        one.extend(7i64.to_le_bytes());
        let mut units = path.clone();
        units.resize(260, 0);
        one.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        assert_eq!(recycled_from(&one), Some(("D:\\文档\\预算.md".into(), 7)));
        assert_eq!(recycled_from(&two[..20]), None);
    }

    /// A file moved to the Recycle Bin is put back where it was, with what it held; asked again, nothing is.
    #[test]
    #[ignore = "moves a file of its own through this user's Recycle Bin"]
    fn a_file_recycled_is_put_back() {
        let folder = std::env::temp_dir().join(format!("glance-put-back-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("预算 草案.txt");
        std::fs::write(&file, "年度预算").unwrap();
        let since = super::super::now();
        assert!(recycle(&file));
        assert!(!file.exists());
        assert!(put_back(&file, since));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "年度预算");
        assert!(!put_back(&file, since));
        std::fs::remove_dir_all(&folder).unwrap();
    }
    use crate::drives::Backing;
    use crate::search::{Seen, Standing};

    fn standing(root: &str, backing: Backing, ready: bool, found: u64, stalled: bool) -> Standing {
        Standing { root: root.into(), label: "Data".into(), backing, ready, names: found as usize, found, stalled, current: ready }
    }

    fn seen(root: &str, backing: Backing, asked: bool, stalled: bool) -> Seen {
        Seen { root: root.into(), label: "ECNU09".into(), backing, asked, stalled }
    }

    /// A drive on no disk of this PC's is offered though it is not searched, and how far it is read is told: not read
    /// (its size not asked of it), asked to be and not opened yet (not answering, as it may not), being read, read.
    /// One searched whose letter is no longer seen (its server gone, its thread held) is still told as on no disk.
    #[test]
    fn drives_on_no_disk_are_offered_and_told_how_far_they_are_read() {
        let asked = std::cell::RefCell::new(Vec::new());
        let sized = |root: &str| {
            asked.borrow_mut().push(root.to_string());
            (1 << 40, 1 << 39)
        };
        let drives = offered(
            vec![standing("C:\\", Backing::Disk, true, 900_000, false), standing("W:\\", Backing::Network, true, 12, false), standing("Y:\\", Backing::Unknown, false, 48_213, true)],
            &[
                seen("C:\\", Backing::Disk, true, false),
                seen("D:\\", Backing::Unknown, false, false),
                seen("E:\\", Backing::Disk, true, false),
                seen("X:\\", Backing::Network, true, true),
                seen("Y:\\", Backing::Unknown, true, false),
            ],
            sized,
        );
        let told: Vec<(&str, Backing, Read, u64)> = drives.iter().map(|drive| (drive.root.as_str(), drive.backing, drive.read, drive.total)).collect();
        assert_eq!(
            told,
            vec![
                ("C:\\", Backing::Disk, Read::Whole, 1 << 40),
                ("D:\\", Backing::Unknown, Read::Not, 0),
                ("W:\\", Backing::Network, Read::Whole, 1 << 40),
                ("X:\\", Backing::Network, Read::Reading { found: 0, stalled: true }, 0),
                ("Y:\\", Backing::Unknown, Read::Reading { found: 48_213, stalled: true }, 1 << 40),
            ]
        );
        // (A drive on a disk not searched, its volume not opened, is not offered: as before.)
        assert_eq!(*asked.borrow(), vec!["C:\\".to_string(), "W:\\".to_string(), "Y:\\".to_string()]);
        assert!(!drives[0].added() && drives[1].added() && drives[2].added() && drives[4].added());
    }
}
