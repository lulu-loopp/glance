//! How large each drive is and how much of it is free, read on a thread of that drive's own: a drive slow to answer (a
//! USB hard drive busy copying, a drive on the network whose server does not answer) holds that thread alone, never
//! the one asking, nor the reading of another drive. Each drive is read once at a time, however many ask.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};
use windows::core::HSTRING;

/// How long a reading is taken as it is: asked after, the drive is read anew.
const FRESH: Duration = Duration::from_secs(1);
/// How long a drive's thread waits to be asked again before it ends (a drive asked of no more, or gone).
const IDLE: Duration = Duration::from_secs(60);

/// A drive's size and what is free of it, as Windows tells it (to anyone: as Explorer tells it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

/// A drive's readings, and its thread's asking.
#[derive(Default)]
struct Reading {
    /// What was read last (none where Windows did not tell it: a locked BitLocker drive), and when.
    read: Option<(Option<Space>, Instant)>,
    /// How many readings were ended (each one waited for ends with one more).
    ended: u64,
    /// Whether a reading is asked and not yet begun, and whether one is going on.
    asked: bool,
    busy: bool,
    /// Whether its thread is there (asked, reading, or waiting to be).
    reader: bool,
}

struct Drive {
    reading: Mutex<Reading>,
    changed: Condvar,
}

static DRIVES: LazyLock<Mutex<HashMap<String, Arc<Drive>>>> = LazyLock::new(Default::default);

/// Drives' sizes as if they were this PC's (see `search::pretend_drives`): each's root and its size.
#[cfg(test)]
static PRETENDED: Mutex<Vec<(String, Space)>> = Mutex::new(Vec::new());

/// The drives at the roots in `drives` taken to be as large as told; none: as they are.
#[cfg(test)]
pub fn pretend(drives: Vec<(String, Space)>) {
    *PRETENDED.lock().unwrap() = drives;
}

#[cfg(test)]
fn pretended(root: &str) -> Option<Space> {
    PRETENDED.lock().unwrap().iter().find(|(path, _)| path.eq_ignore_ascii_case(root)).map(|(_, space)| *space)
}

/// The drive at `root` ("C:\"), as its readings are kept (by its letter).
fn drive(root: &str) -> Arc<Drive> {
    let key = root.to_ascii_uppercase();
    DRIVES.lock().unwrap().entry(key).or_insert_with(|| Arc::new(Drive { reading: Mutex::new(Reading::default()), changed: Condvar::new() })).clone()
}

/// What was read last of the drive at `root`, a reading asked anew where it is older than `FRESH`: none waited for.
/// None where none was read yet, or Windows did not tell it.
pub fn known(root: &str) -> Option<Space> {
    #[cfg(test)]
    if let Some(space) = pretended(root) {
        return Some(space);
    }
    let drive = drive(root);
    let mut reading = drive.reading.lock().unwrap();
    ask(root, &drive, &mut reading);
    reading.read.and_then(|(space, _)| space)
}

/// The drive at `root` read now, or as it was last where it does not answer by `until`.
pub fn read(root: &str, until: Instant) -> Option<Space> {
    #[cfg(test)]
    if let Some(space) = pretended(root) {
        return Some(space);
    }
    let drive = drive(root);
    let mut reading = drive.reading.lock().unwrap();
    if !ask(root, &drive, &mut reading) {
        return reading.read.and_then(|(space, _)| space);
    }
    // (The reading asked, after the one going on, which began before it was asked.)
    let enough = reading.ended + 1 + u64::from(reading.busy);
    while reading.ended < enough {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        reading = drive.changed.wait_timeout(reading, left).unwrap().0;
    }
    reading.read.and_then(|(space, _)| space)
}

/// A reading of the drive asked, where what was read last is older than `FRESH` (its thread started where it has
/// none). Whether one was.
fn ask(root: &str, drive: &Arc<Drive>, reading: &mut Reading) -> bool {
    if reading.read.is_some_and(|(_, at)| at.elapsed() < FRESH) {
        return false;
    }
    reading.asked = true;
    if !reading.reader {
        reading.reader = true;
        let (root, drive) = (root.to_string(), drive.clone());
        let started = std::thread::Builder::new().name(format!("glance: space of {}", &root[..1])).spawn(move || reader(&root, &drive));
        if started.is_err() {
            reading.reader = false;
        }
    }
    drive.changed.notify_all();
    true
}

/// A drive's thread: each reading asked read, till none is asked for `IDLE`.
fn reader(root: &str, drive: &Drive) {
    let mut reading = drive.reading.lock().unwrap();
    loop {
        while !reading.asked {
            let (waited, timeout) = drive.changed.wait_timeout(reading, IDLE).unwrap();
            reading = waited;
            if timeout.timed_out() && !reading.asked {
                reading.reader = false;
                drive.changed.notify_all();
                return;
            }
        }
        (reading.asked, reading.busy) = (false, true);
        drop(reading);
        let space = asked(root);
        reading = drive.reading.lock().unwrap();
        reading.busy = false;
        reading.read = Some((space, Instant::now()));
        reading.ended += 1;
        drive.changed.notify_all();
    }
}

#[cfg(not(test))]
fn asked(root: &str) -> Option<Space> {
    space(root)
}

#[cfg(test)]
fn asked(root: &str) -> Option<Space> {
    tests::asked(root)
}

/// The drive at `root` asked how large it is, and how much is free (none where Windows does not tell it).
fn space(root: &str) -> Option<Space> {
    let (mut total, mut free) = (0u64, 0u64);
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(root), None, Some(&mut total), Some(&mut free)) }.ok()?;
    Some(Space { total, free })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// How many times the drive that does not answer was asked.
    static HUNG_ASKED: AtomicUsize = AtomicUsize::new(0);

    /// A drive asked as Windows is, but for "hung\", which never answers (a server gone).
    pub(super) fn asked(root: &str) -> Option<Space> {
        if root == "hung\\" {
            HUNG_ASKED.fetch_add(1, Ordering::Relaxed);
            loop {
                std::thread::park();
            }
        }
        space(root)
    }

    /// A drive that does not answer holds no one asking past when they wait till, nor another drive's reading, and is
    /// asked once however many ask.
    #[test]
    fn a_drive_not_answering_holds_no_one() {
        let begun = Instant::now();
        assert_eq!(read("hung\\", Instant::now() + Duration::from_millis(300)), None);
        assert_eq!(read("hung\\", Instant::now() + Duration::from_millis(300)), None);
        assert_eq!(known("hung\\"), None);
        assert!(begun.elapsed() < Duration::from_secs(3));
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap_or("C:".into()));
        assert!(read(&root, Instant::now() + Duration::from_secs(10)).is_some());
        assert_eq!(HUNG_ASKED.load(Ordering::Relaxed), 1);
    }

    /// The system drive is read, at once and as it was then.
    #[test]
    fn reads_the_system_drive() {
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap_or("C:".into()));
        let read = read(&root, Instant::now() + Duration::from_secs(10)).expect("the system drive tells its size");
        assert!(read.total > 0 && read.free <= read.total);
        assert_eq!(known(&root), Some(read));
    }

    /// A drive not there is told as none, without waiting long.
    #[test]
    fn a_drive_not_there_is_none() {
        let missing = (b'A'..=b'Z').rev().map(|letter| format!("{}:\\", letter as char)).find(|root| !std::path::Path::new(root).exists()).unwrap();
        let begun = Instant::now();
        assert_eq!(read(&missing, Instant::now() + Duration::from_secs(10)), None);
        assert!(begun.elapsed() < Duration::from_secs(5));
    }
}
