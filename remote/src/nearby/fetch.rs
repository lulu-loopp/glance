//! What a paired PC may read of this one's files (see `docs/multi-pc.md`, step 2, "What a paired PC may read"): a path
//! checked, as it is written and where it really leads; a folder's files listed; a file opened to be read. All as the
//! user this helper runs as may read them, less the places where Windows and programs keep their own, and never a file
//! only in the cloud (reading it would download it onto this PC).

use std::fs::File;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::OnceLock;
use std::time::SystemTime;

use super::Refused;

/// The most files fetching a folder may take (as a sending's, and a receipt's).
pub const MOST_FILES: usize = super::MOST_FILES;

/// A file a fetch takes: the name it is told by (its place from the folder fetched, the folder's own name first,
/// `trip/a.jpg`, or the file's own name), how large it is, when it was last written (ms since 1970), and where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub size: u64,
    pub written: u64,
    pub path: PathBuf,
}

/// What fetching a file or a folder takes: its own name, its files, and how many of its files were not to be read
/// (not opened by this user, or only in the cloud).
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub root: String,
    pub files: Vec<Listed>,
    pub skipped: usize,
}

/// The path a paired PC asks of, as it is written, where it is one this PC serves: absolute, on a drive of this PC's
/// that lies on a disk (fixed or removable: not a network drive, not a share), named plainly (no `\\?\` or `\\.\`, no
/// `.` or `..`, no stream), and in none of the places not served.
pub fn local_path(said: &str) -> Option<PathBuf> {
    let (letter, path) = plain_path(said)?;
    (on_a_disk(letter) && served(&path)).then_some(path)
}

/// The path `said`, as it is written, where it is plainly one of a drive letter's (with that letter): absolute, named
/// plainly (no `\\?\` or `\\.\`, no `.` or `..`, no stream). Nothing of this PC's is looked at: it may be another
/// PC's.
pub fn plain_path(said: &str) -> Option<(char, PathBuf)> {
    let path = Path::new(said);
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return None };
    let Prefix::Disk(letter) = prefix.kind() else { return None };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    // (A name with a colon would be a stream of a file. `components` already leaves out a `.` within a path, so the
    // words are read again for one.)
    if !parts.all(|part| matches!(part, Component::Normal(name) if !name.to_string_lossy().contains(':'))) {
        return None;
    }
    if said.split(['\\', '/']).any(|part| part == "." || part == "..") {
        return None;
    }
    Some((letter as char, path.to_path_buf()))
}

/// Whether the drive of `letter` lies on a disk of this PC's (fixed or removable).
fn on_a_disk(letter: char) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    let kind = unsafe { GetDriveTypeW(&HSTRING::from(format!("{letter}:\\"))) };
    kind == DRIVE_REMOVABLE || kind == DRIVE_FIXED
}

/// The places not served, as this user's known folders name them (folded, each ending in `\`): the Windows folder,
/// ProgramData, the user's AppData (Roaming, Local and LocalLow each where it is, one moved elsewhere too, and the
/// profile's own AppData folder); and the user's profile folder, in which a name with a dot first is not served.
struct Places {
    not_served: Vec<String>,
    profile: Option<String>,
}

fn places() -> &'static Places {
    static PLACES: OnceLock<Places> = OnceLock::new();
    PLACES.get_or_init(|| {
        use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow, FOLDERID_ProgramData, FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_Windows};
        let profile = known(&FOLDERID_Profile);
        let mut not_served: Vec<PathBuf> = [FOLDERID_Windows, FOLDERID_ProgramData, FOLDERID_RoamingAppData, FOLDERID_LocalAppData, FOLDERID_LocalAppDataLow].iter().filter_map(known).collect();
        not_served.extend(profile.as_ref().map(|profile| profile.join("AppData")));
        Places { not_served: not_served.iter().map(|path| folded_folder(path)).collect(), profile: profile.map(|path| folded_folder(&path)) }
    })
}

/// The known folder `id` of this user.
fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    let said = unsafe { path.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(path.0 as *const _)) };
    said.map(PathBuf::from)
}

/// `path` folded (lower case), ending in `\`, as a folder's path is compared.
fn folded_folder(path: &Path) -> String {
    let mut folded = path.to_string_lossy().to_lowercase();
    if !folded.ends_with('\\') {
        folded.push('\\');
    }
    folded
}

/// Whether `path` (absolute, plain) is in none of the places not served: the known folders above, a drive's recycle
/// bin and System Volume Information, a name with a dot first in the user's profile folder.
pub fn served(path: &Path) -> bool {
    let folded = folded_folder(path);
    let places = places();
    if places.not_served.iter().any(|place| folded.starts_with(place.as_str())) {
        return false;
    }
    // ("c:\" then the first name.)
    let first = folded.get(3..).and_then(|rest| rest.split('\\').next()).unwrap_or_default();
    if first == "$recycle.bin" || first == "system volume information" {
        return false;
    }
    match places.profile.as_deref().and_then(|profile| folded.strip_prefix(profile)) {
        Some(inside) => !inside.starts_with('.'),
        None => true,
    }
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Whether `file` (opened as itself), which `meta` says of, is a link: a symbolic link, a junction, or another reparse
/// point, but a cloud file's (OneDrive's and its kind's: a file as any other, here or only in the cloud, see
/// `in_the_cloud`).
fn a_link(file: &File, meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 && !reparse_tag(file).is_some_and(a_cloud_tag))
}

/// Whether what is at `path`, which `meta` (of it, not followed) says of, is a link, as `a_link` tells: opened as
/// itself to read its reparse point's tag (where it has one), nothing of it read (a file only in the cloud is not
/// downloaded so).
fn a_link_at(path: &Path, meta: &std::fs::Metadata) -> bool {
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    if meta.file_type().is_symlink() {
        return true;
    }
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return false;
    }
    let itself = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path);
    !itself.ok().and_then(|file| reparse_tag(&file)).is_some_and(a_cloud_tag)
}

/// The tag of the reparse point the opened `file` is (opened as itself), none where it is none.
fn reparse_tag(file: &File) -> Option<u32> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FileAttributeTagInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_TAG_INFO};
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    unsafe { GetFileInformationByHandleEx(HANDLE(file.as_raw_handle()), FileAttributeTagInfo, &mut info as *mut _ as *mut std::ffi::c_void, std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32) }.ok()?;
    (info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0).then_some(info.ReparseTag)
}

/// Whether `tag` is a cloud file's (`IO_REPARSE_TAG_CLOUD` and its 15 kinds, which differ in 0xF000 alone).
fn a_cloud_tag(tag: u32) -> bool {
    tag & !0xF000 == 0x9000_001A
}

/// Whether what `meta` says of is only in the cloud: read, it would be downloaded (recalled as it is opened or read),
/// or it is offline.
pub(super) fn in_the_cloud(meta: &std::fs::Metadata) -> bool {
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS) != 0
}

/// When `meta` says it was last written, in ms since 1970.
fn written_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |since| since.as_millis() as u64)
}

/// Why `error`, met opening something asked of, refuses the asking: not there (404), else not to be read (403).
fn refused(error: &std::io::Error) -> Refused {
    if error.kind() == std::io::ErrorKind::NotFound {
        (404, "not there")
    } else {
        (403, "cannot be read")
    }
}

/// The file or folder at `path` opened to be read (not a link: one asked of is opened as itself, and refused), and
/// where it really is: the opened handle's final path, checked as a path asked of is (a folder on the way to it may be
/// a link elsewhere, to a share, or to a place not served).
fn opened_here(path: &Path) -> Result<(File, std::fs::Metadata, PathBuf), Refused> {
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path).map_err(|error| refused(&error))?;
    let meta = file.metadata().map_err(|error| refused(&error))?;
    if a_link(&file, &meta) {
        return Err((403, "cannot be read"));
    }
    let real = final_path(&file).ok_or((403, "cannot be read"))?;
    let real = local_path(&real).ok_or((403, "cannot be read"))?;
    Ok((file, meta, real))
}

/// Where the opened `file` really is, as a drive's path (`C:\…`; a share's, as `UNC\…`, which no check takes).
fn final_path(file: &File) -> Option<String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, GETFINALPATHNAMEBYHANDLE_FLAGS, VOLUME_NAME_DOS};
    let handle = HANDLE(file.as_raw_handle());
    let mut buffer = vec![0u16; 1024];
    loop {
        let length = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0)) } as usize;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            let said = String::from_utf16_lossy(&buffer[..length]);
            return Some(said.strip_prefix(r"\\?\").unwrap_or(&said).to_string());
        }
        buffer.resize(length + 1, 0);
    }
}

/// What fetching `path` takes: a file, itself; a folder, every file in it at any depth this user can open to read
/// (walked where the folder really is, no link or junction in it followed, none of the places not served), named by
/// its place from the folder's own name, `most` at most (more: 413). A drive's root is not fetched (400); a file only
/// in the cloud is refused, and skipped in a folder.
pub fn listed(path: &Path, most: usize) -> Result<Listing, Refused> {
    let (_, meta, real) = opened_here(path)?;
    let root = real.file_name().map(|name| name.to_string_lossy().into_owned()).ok_or((400, "not understood"))?;
    if meta.is_file() {
        if in_the_cloud(&meta) {
            return Err((403, "in the cloud"));
        }
        return Ok(Listing { files: vec![Listed { name: root.clone(), size: meta.len(), written: written_ms(&meta), path: real }], root, skipped: 0 });
    }
    if !meta.is_dir() {
        return Err((403, "cannot be read"));
    }
    let mut listing = Listing { root: root.clone(), files: Vec::new(), skipped: 0 };
    // (Depth first, by name, so that what is fetched comes in an order the user can follow.)
    let mut folders = vec![(real, root)];
    while let Some((folder, named)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            listing.skipped += 1;
            continue;
        };
        let mut entries: Vec<(String, PathBuf, std::fs::Metadata)> =
            entries.flatten().filter_map(|entry| Some((entry.file_name().to_string_lossy().into_owned(), entry.path(), entry.metadata().ok()?))).collect();
        entries.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        let mut inner = Vec::new();
        for (name, path, meta) in entries {
            if a_link_at(&path, &meta) || !served(&path) {
                continue;
            }
            let named = format!("{named}/{name}");
            if meta.is_dir() {
                inner.push((path, named));
            } else if meta.is_file() {
                if in_the_cloud(&meta) || File::open(&path).is_err() {
                    listing.skipped += 1;
                    continue;
                }
                if listing.files.len() == most {
                    return Err((413, "too many files"));
                }
                listing.files.push(Listed { name: named, size: meta.len(), written: written_ms(&meta), path });
            }
        }
        // (A folder's own files, then the folders in it, the first by name first.)
        folders.extend(inner.into_iter().rev());
    }
    Ok(listing)
}

/// The file at `path` opened to be read, as `listed` would list it (a file on a disk, not a link, where it really is
/// served, not only in the cloud), with how long it is and when it was last written (ms since 1970).
pub fn opened(path: &Path) -> Result<(File, u64, u64), Refused> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};
    let (file, meta, _) = opened_here(path)?;
    if !meta.is_file() || unsafe { GetFileType(HANDLE(file.as_raw_handle())) } != FILE_TYPE_DISK {
        return Err((403, "cannot be read"));
    }
    if in_the_cloud(&meta) {
        return Err((403, "in the cloud"));
    }
    Ok((file, meta.len(), written_ms(&meta)))
}

/// What a look at the file or folder at `path` is: one only in the cloud, what it is told (its name, size and time,
/// nothing read of it); else where it really is, for Glance to make the look of (the place checked, not the path as
/// it was written).
pub enum Look {
    InTheCloud(serde_json::Value),
    At(PathBuf),
}

pub fn look_at(path: &Path) -> Result<Look, Refused> {
    let (_, meta, real) = opened_here(path)?;
    if !in_the_cloud(&meta) {
        return Ok(Look::At(real));
    }
    let name = real.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(Look::InTheCloud(serde_json::json!({ "name": name, "size": meta.len(), "written": written_ms(&meta), "folder": meta.is_dir(), "picture": null, "words": null, "cut": false })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for a test, outside AppData (where the temporary folder is, which is not served).
    fn temp(name: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("fetch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn junction(link: &Path, to: &Path) {
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(to).output().unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    /// Only a plain path on a drive of this PC's is served: not a relative one, a share's, a device's, one with `..`
    /// or `.` in it, a file's stream, nor one in the places where Windows and programs keep their own.
    #[test]
    fn only_a_plain_path_on_this_pcs_drive_is_served() {
        let profile = std::env::var("USERPROFILE").unwrap();
        let documents = format!(r"{profile}\Documents");
        assert_eq!(local_path(&documents), Some(PathBuf::from(&documents)));
        let windows = std::env::var("SystemRoot").unwrap();
        let app_data = std::env::var("APPDATA").unwrap();
        let local = std::env::var("LOCALAPPDATA").unwrap();
        let program_data = std::env::var("ProgramData").unwrap();
        for said in [
            r"Windows\System32".to_string(),
            r"\Windows".into(),
            r"\\server\share\a.txt".into(),
            format!(r"\\?\{documents}"),
            format!(r"\\.\{documents}"),
            format!(r"{documents}\..\Desktop"),
            format!(r"{documents}\.\a.txt"),
            format!(r"{documents}\a.txt:secret"),
            "C:Windows".into(),
            String::new(),
            windows.clone(),
            format!(r"{windows}\System32\config\SAM"),
            format!(r"{app_data}\dev.weiyi.glance.remote\nearby-key.der"),
            format!(r"{}\Glance", local.to_uppercase()),
            format!(r"{profile}\AppData\LocalLow\x"),
            format!(r"{program_data}\Microsoft"),
            format!(r"{profile}\.ssh\id_ed25519"),
            format!(r"{profile}\.aws"),
            r"C:\$Recycle.Bin\S-1-5-21".into(),
            r"C:\System Volume Information".into(),
        ] {
            assert_eq!(local_path(&said), None, "{said}");
        }
        // (A name with a dot first deeper than the profile's own folder is a user's.)
        assert!(served(Path::new(&format!(r"{documents}\.notes"))));
    }

    /// Only a cloud file's reparse point is not a link (each kind of it), a junction's or a symbolic link's is.
    #[test]
    fn a_cloud_file_s_reparse_point_is_no_link() {
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
        assert!(a_cloud_tag(0x9000_001A) && a_cloud_tag(0x9000_101A) && a_cloud_tag(0x9000_F01A));
        assert!(!a_cloud_tag(IO_REPARSE_TAG_MOUNT_POINT) && !a_cloud_tag(IO_REPARSE_TAG_SYMLINK) && !a_cloud_tag(0x8000_0023));
        // (A junction, opened as itself, is told by its tag.)
        let root = temp("tag");
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        junction(&root.join("link"), &root.join("elsewhere"));
        let meta = std::fs::symlink_metadata(root.join("link")).unwrap();
        assert!(a_link_at(&root.join("link"), &meta));
        assert!(!a_link_at(&root.join("elsewhere"), &std::fs::symlink_metadata(root.join("elsewhere")).unwrap()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A folder's files are listed by their places from its own name, in the order they are shown (depth first, by
    /// name), a link in it not followed; past the most, it is refused; a file is listed as itself.
    #[test]
    fn a_folders_files_are_listed_by_their_places() {
        let root = temp("list");
        let trip = root.join("trip");
        std::fs::create_dir_all(trip.join("day 2")).unwrap();
        std::fs::write(trip.join("b.jpg"), b"bb").unwrap();
        std::fs::write(trip.join("A.jpg"), b"a").unwrap();
        std::fs::write(trip.join("day 2").join("c.jpg"), b"ccc").unwrap();
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        std::fs::write(root.join("elsewhere").join("secret.txt"), b"s").unwrap();
        junction(&trip.join("link"), &root.join("elsewhere"));

        let listing = listed(&trip, MOST_FILES).unwrap();
        let names: Vec<(&str, u64)> = listing.files.iter().map(|listed| (listed.name.as_str(), listed.size)).collect();
        assert_eq!((listing.root.as_str(), names, listing.skipped), ("trip", vec![("trip/A.jpg", 1), ("trip/b.jpg", 2), ("trip/day 2/c.jpg", 3)], 0));
        assert!(listing.files.iter().all(|listed| listed.written > 1_600_000_000_000));
        assert_eq!(listed(&trip, 2), Err((413, "too many files")));
        let one = listed(&trip.join("b.jpg"), MOST_FILES).unwrap();
        assert_eq!((one.root.as_str(), one.files[0].name.as_str(), one.files[0].size), ("b.jpg", "b.jpg", 2));
        assert_eq!(listed(&trip.join("gone.jpg"), MOST_FILES), Err((404, "not there")));
        assert_eq!(opened(&trip).err(), Some((403, "cannot be read")));
        let drive = format!("{}\\", &root.to_string_lossy()[..2]);
        assert_eq!(listed(Path::new(&drive), MOST_FILES).err(), Some((400, "not understood")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A link asked of is refused; a path through a junction is taken where it really leads: on this PC's disk,
    /// read; into a place not served, refused (and its files listed as where they are).
    #[test]
    fn a_path_is_taken_where_it_really_leads() {
        let root = temp("leads");
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        std::fs::write(root.join("elsewhere").join("note.txt"), b"n").unwrap();
        junction(&root.join("link"), &root.join("elsewhere"));
        assert_eq!(listed(&root.join("link"), MOST_FILES).err(), Some((403, "cannot be read")));
        assert_eq!(opened(&root.join("link").join("note.txt")).map(|(_, size, _)| size), Ok(1));
        // (A junction into AppData: what is behind it is not served, however it is reached.)
        junction(&root.join("into"), Path::new(&std::env::var("APPDATA").unwrap()));
        let through = root.join("into");
        let first = std::fs::read_dir(&through).unwrap().flatten().find(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).unwrap();
        assert_eq!(listed(&first.path(), MOST_FILES).err(), Some((403, "cannot be read")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
