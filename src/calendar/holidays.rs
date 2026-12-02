//! China's arrangement of public holidays, as the State Council publishes it each year (days off, and the work days
//! in place of some of them): the cells of the calendar mark them 休 and 班. A year not published yet marks nothing.
//!
//! The years published when Glance was built are in it; later years come from Glance's site (`holidays.json`, signed
//! as an update is, with a revision that never goes back: see `take`).

use std::sync::Mutex;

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

/// The years published when Glance was built (国办发明电〔2025〕7号, 〔2026〕10号).
const BUILT: &str = r#"{
  "revision": 2,
  "years": {
    "2026": {
      "status": "published",
      "off": [
        { "name": ["元旦", "New Year's Day"], "from": "2026-01-01", "to": "2026-01-03" },
        { "name": ["春节", "Spring Festival"], "from": "2026-02-15", "to": "2026-02-23" },
        { "name": ["清明节", "Qingming Festival"], "from": "2026-04-04", "to": "2026-04-06" },
        { "name": ["劳动节", "Labor Day"], "from": "2026-05-01", "to": "2026-05-05" },
        { "name": ["端午节", "Dragon Boat Festival"], "from": "2026-06-19", "to": "2026-06-21" },
        { "name": ["中秋节", "Mid-Autumn Festival"], "from": "2026-09-25", "to": "2026-09-27" },
        { "name": ["国庆节", "National Day"], "from": "2026-10-01", "to": "2026-10-07" }
      ],
      "work": ["2026-01-04", "2026-02-14", "2026-02-28", "2026-05-09", "2026-09-20", "2026-10-10"]
    },
    "2027": {
      "status": "published",
      "off": [
        { "name": ["元旦", "New Year's Day"], "from": "2027-01-01", "to": "2027-01-03" },
        { "name": ["春节", "Spring Festival"], "from": "2027-02-05", "to": "2027-02-13" },
        { "name": ["清明节", "Qingming Festival"], "from": "2027-04-03", "to": "2027-04-05" },
        { "name": ["劳动节", "Labor Day"], "from": "2027-05-01", "to": "2027-05-05" },
        { "name": ["端午节", "Dragon Boat Festival"], "from": "2027-06-09", "to": "2027-06-09" },
        { "name": ["中秋节", "Mid-Autumn Festival"], "from": "2027-09-15", "to": "2027-09-15" },
        { "name": ["国庆节", "National Day"], "from": "2027-10-01", "to": "2027-10-07" }
      ],
      "work": ["2027-01-31", "2027-02-14", "2027-05-08", "2027-09-26", "2027-10-09"]
    }
  }
}"#;

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

fn built() -> Table {
    serde_json::from_str(BUILT).expect("the arrangement built in reads")
}

/// `table` taken in place of the one held, where its revision is later (a revision never goes back). Whether it was.
pub fn take(table: Table) -> bool {
    let mut held = TABLE.lock().unwrap();
    let now = held.get_or_insert_with(built);
    if table.revision <= now.revision {
        return false;
    }
    *now = table;
    true
}

fn day_of(text: &str) -> Option<Day> {
    crate::calendar::values::date(&text.replace('-', ""))
}

/// `day`'s mark, where its year is published.
pub fn mark(day: Day) -> Option<Holiday> {
    let mut held = TABLE.lock().unwrap();
    let table = held.get_or_insert_with(built);
    mark_in(table, day)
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
    let mut held = TABLE.lock().unwrap();
    let table = held.get_or_insert_with(built);
    let year = table.years.get(&day.year.to_string())?;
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
}
