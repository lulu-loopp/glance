//! China's arrangement of public holidays, as the State Council publishes it each year (days off, and the work days
//! in place of some of them): the cells of the calendar mark them 休 and 班. A year not published yet marks nothing.
//!
//! The years published when Glance was built are in it (`holidays.json` beside this). Later years come from Glance's
//! site, the same file there with its signature beside it (`holidays.json.sig`, made by `scripts\update-signature.ps1
//! -Holidays` with the update key): asked for as the holidays are first marked, then once a day, and taken only where
//! the signature is Glance's own and its revision later than the one held (a revision never goes back: see `take`).
//! What was taken is kept, signature and all, and read again (and checked again) as Glance next starts.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::todo::Day;

/// A day's mark: a day off (休), or a work day in place of one (班).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Holiday {
    Off,
    Work,
}

/// The arrangement as `holidays.json` holds it: its revision, and each year's.
#[derive(Clone, Deserialize, PartialEq, Debug)]
pub struct Table {
    pub revision: u32,
    pub years: std::collections::BTreeMap<String, Year>,
}

/// A year's: whether it is published, its holidays (each a name and its days off, first to last), its work days.
#[derive(Clone, Deserialize, PartialEq, Debug)]
pub struct Year {
    pub status: Status,
    #[serde(default)]
    pub off: Vec<Off>,
    #[serde(default)]
    pub work: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Published,
    Unknown,
}

#[derive(Clone, Deserialize, PartialEq, Debug)]
pub struct Off {
    pub name: [String; 2],
    pub from: String,
    pub to: String,
}

/// The years published when Glance was built (国办发明电〔2025〕7号, 〔2026〕10号), as the site holds them too.
const BUILT: &str = include_str!("holidays.json");

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

fn built() -> Table {
    serde_json::from_str(BUILT).expect("the arrangement built in reads")
}

/// The table held: the one built in, or the one kept where it is later (see `KEPT`).
fn held() -> std::sync::MutexGuard<'static, Option<Table>> {
    let mut held = TABLE.lock().unwrap();
    if held.is_none() {
        let built = built();
        let kept = kept().filter(|kept| kept.revision > built.revision);
        *held = Some(kept.unwrap_or(built));
    }
    held
}

/// `table` taken in place of the one held, where its revision is later (a revision never goes back). Whether it was.
pub fn take(table: Table) -> bool {
    let mut held = held();
    let now = held.as_mut().expect("held");
    if table.revision <= now.revision {
        return false;
    }
    *now = table;
    true
}

/// The table in `bytes` (`holidays.json`), where `signature` (`holidays.json.sig`) is Glance's own on it as its
/// revision.
pub fn verified(bytes: &[u8], signature: &[u8]) -> Option<Table> {
    let table: Table = serde_json::from_slice(bytes).ok()?;
    crate::own_signature::is_glances_holidays(table.revision, bytes, signature).then_some(table)
}

/// Where the table taken from the site is kept, in Glance's local folder: its signature on the first line, then the
/// table as it came.
pub const KEPT: &str = "holidays";
/// Larger than any table (a year is under 2 KB).
const MOST: u64 = 1 << 20;

fn kept() -> Option<Table> {
    let bytes = crate::elevation::read_bytes_in_place(&crate::settings::local_dir(), KEPT, MOST)?;
    let (signature, table) = bytes.split_at(bytes.iter().position(|&b| b == b'\n')?);
    verified(&table[1..], signature)
}

fn keep(bytes: &[u8], signature: &[u8]) {
    let kept = [signature.trim_ascii(), b"\n", bytes].concat();
    if let Err(error) = crate::elevation::write_in_place(&crate::settings::local_dir(), KEPT, &kept) {
        crate::journal::note(format!("holidays: not kept ({error})"));
    }
}

/// When the site is next asked for the table: none before it is first asked.
static DUE: Mutex<Option<Instant>> = Mutex::new(None);
/// How long after the site answered it is asked again, and after it did not.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const AGAIN: Duration = Duration::from_secs(60 * 60);

/// The site asked for the table, on a thread of its own, where it is due (never in a test).
fn ask_if_due() {
    if cfg!(test) {
        return;
    }
    let mut due = DUE.lock().unwrap();
    if due.is_some_and(|due| Instant::now() < due) {
        return;
    }
    // (Not due again while it is asked.)
    *due = Some(Instant::now() + EVERY);
    drop(due);
    let _ = std::thread::Builder::new().name("glance: holidays".into()).spawn(|| {
        let answered = ask();
        if !answered {
            *DUE.lock().unwrap() = Some(Instant::now() + AGAIN);
        }
    });
}

/// The table and its signature asked of the site, and taken where they are Glance's own and later than the one held.
/// Whether the site answered with them.
fn ask() -> bool {
    let address = format!("{}/holidays.json", crate::update::own_site());
    let (Some(bytes), Some(signature)) = (crate::update::get(&address), crate::update::get(&format!("{address}.sig"))) else { return false };
    // (Asked again within the hour all the same: the table and its signature may be had as one was changed and the
    // other not yet.)
    let Some(table) = verified(&bytes, &signature) else {
        crate::journal::note("holidays: the site's table is not signed by Glance; not taken".to_string());
        return false;
    };
    let revision = table.revision;
    if take(table) {
        keep(&bytes, &signature);
        crate::journal::note(format!("holidays: revision {revision} taken from the site"));
        crate::app().controller.calendar_changed();
    }
    true
}

fn day_of(text: &str) -> Option<Day> {
    crate::calendar::values::date(&text.replace('-', ""))
}

/// `day`'s mark, where its year is published. (The holidays marked, the site is asked for a later table where due.)
pub fn mark(day: Day) -> Option<Holiday> {
    ask_if_due();
    let held = held();
    mark_in(held.as_ref().expect("held"), day)
}

fn mark_in(table: &Table, day: Day) -> Option<Holiday> {
    let year = table.years.get(&day.year.to_string()).filter(|year| year.status == Status::Published)?;
    if year.work.iter().filter_map(|w| day_of(w)).any(|w| w == day) {
        return Some(Holiday::Work);
    }
    year.off.iter().any(|off| matches!((day_of(&off.from), day_of(&off.to)), (Some(from), Some(to)) if from <= day && day <= to)).then_some(Holiday::Off)
}

/// The holiday `day` is a day off of, its name in Chinese or English.
pub fn name(day: Day, zh: bool) -> Option<String> {
    let held = held();
    let year = held.as_ref().expect("held").years.get(&day.year.to_string())?;
    let off = year.off.iter().find(|off| matches!((day_of(&off.from), day_of(&off.to)), (Some(from), Some(to)) if from <= day && day <= to))?;
    Some(off.name[usize::from(!zh)].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    #[test]
    fn days_off_and_work_days_are_marked_as_published() {
        let table = built();
        assert_eq!(mark_in(&table, day(2027, 2, 5)), Some(Holiday::Off));
        assert_eq!(mark_in(&table, day(2027, 2, 13)), Some(Holiday::Off));
        assert_eq!(mark_in(&table, day(2027, 1, 31)), Some(Holiday::Work));
        assert_eq!(mark_in(&table, day(2026, 10, 10)), Some(Holiday::Work));
        assert_eq!(mark_in(&table, day(2027, 2, 15)), None);
        // A year not published marks nothing.
        assert_eq!(mark_in(&table, day(2028, 1, 1)), None);
        // Each year's work days are Saturdays or Sundays, and its days off hold no work day.
        for year in table.years.values() {
            for work in &year.work {
                let work = day_of(work).unwrap();
                assert!(work.weekday() >= 5, "{work:?}");
            }
        }
    }

    #[test]
    fn a_revision_never_goes_back() {
        let mut older = built();
        older.revision -= 1;
        assert!(!take(older));
    }

    /// The site's table is the one built in, signed: what the site holds (glance-private\website\holidays.json, with
    /// its .sig) is these bytes and this signature, made by `scripts\update-signature.ps1 -Holidays`.
    const SIGNATURE: &[u8] = b"cc54cde2511eb524f5e3bc4d9dd97c2c47137dac9f255a74001a3dad8aec709bacb948d938e083a6045c2b1b0fa844931900c91bb250efc075f7f4ebe74a8b05";

    #[test]
    fn the_table_signed_by_glance_is_believed_and_no_other() {
        assert_eq!(verified(BUILT.as_bytes(), SIGNATURE), Some(built()));
        // Altered by a day, it is not.
        let altered = BUILT.replace("2027-10-09", "2027-10-10");
        assert_eq!(verified(altered.as_bytes(), SIGNATURE), None);
        // Under another revision, it is not (an older table cannot be passed off as a later one).
        let renumbered = BUILT.replace("\"revision\": 2", "\"revision\": 3");
        assert_eq!(verified(renumbered.as_bytes(), SIGNATURE), None);
        // An installer's signature on the same bytes is no table's.
        assert_eq!(verified(BUILT.as_bytes(), b"b833527066209c6858f83789fd1977f4f2133b59ea18828696660d73621a483e6828f24e7ceec1500324f7b379e2bc896d20f9621de0d1e69e7a31cc9047762e"), None);
        assert_eq!(verified(b"not a table", SIGNATURE), None);
    }

    /// A table taken is kept with its signature, and read back as it was. One altered where it is kept is not.
    #[test]
    fn a_table_kept_is_read_back_checked() {
        keep(BUILT.as_bytes(), SIGNATURE);
        assert_eq!(kept(), Some(built()));
        let altered = [SIGNATURE, b"\n", BUILT.replace("2027-10-09", "2027-10-10").as_bytes()].concat();
        crate::elevation::write_in_place(&crate::settings::local_dir(), KEPT, &altered).unwrap();
        assert_eq!(kept(), None);
        assert!(crate::elevation::remove_in_place(&crate::settings::local_dir(), KEPT));
    }
}
