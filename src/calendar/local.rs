//! The calendar of this PC's own: an iCalendar file in Glance's settings folder, readable by any calendar app. Kept
//! whole: what Glance does not change of it (properties and components it does not know, events it is not changing) is
//! written back as it was read. Written as notes are (see `notes::store`): one changed outside since it was read is
//! never written over, what was written here kept beside it as a conflict's copy, one that is not iCalendar is never
//! written over at all.

use std::path::PathBuf;

use super::events::{self, Zones};
use super::ics::{self, Component, Property};
use super::values::{self, Moment};
use super::zone;
use crate::notes::store::{Folder, Stamp, Written};

/// Its file's name in the folder.
pub const FILE: &str = "calendar.ics";

/// What keeps it from being written.
#[derive(Clone, PartialEq, Debug)]
pub enum Problem {
    /// Its file is there and is not iCalendar (what is wrong with it): left as it is.
    Unreadable(ics::Wrong),
    /// It could not be written (the system's error).
    Unwritten(String),
}

pub struct Local {
    folder: Folder,
    /// Its calendar (the file's first VCALENDAR), and any other component the file holds after it, kept as read.
    calendar: Component,
    rest: Vec<Component>,
    /// Its file as last read or written here (none: not there).
    stamp: Option<Stamp>,
    /// Its file is there and could not be read yet: what is in it is not known, and nothing is written.
    unread: bool,
    /// Whether it was read since Glance started (or found not to be there): till it is, what it holds is not known at all.
    pub known: bool,
    /// Its file could not be read as last looked at: it is as it was read before.
    pub held: bool,
    pub problem: Option<Problem>,
    /// Whether what a save cut short left beside its place was put back (see `Folder::put_back_cut_short`).
    put_back: bool,
    /// The conflict's copy made of what that save was writing.
    pub apart: Option<String>,
}

/// An empty calendar, as Glance writes one.
pub fn empty() -> Component {
    Component {
        name: "VCALENDAR".into(),
        properties: vec![property("VERSION", "2.0"), property("PRODID", "-//Glance//Calendar//EN"), property("CALSCALE", "GREGORIAN")],
        components: Vec::new(),
    }
}

/// A property with no parameters.
pub fn property(name: &str, value: &str) -> Property {
    Property { name: name.into(), parameters: Vec::new(), value: value.into() }
}

impl Local {
    /// The calendar in `folder` (its file read, if there).
    pub fn open(folder: Folder) -> Local {
        let mut local = Local { folder, calendar: empty(), rest: Vec::new(), stamp: None, unread: false, known: false, held: false, problem: None, put_back: false, apart: None };
        local.read();
        local
    }

    pub fn path(&self) -> PathBuf {
        self.folder.path.join(FILE)
    }

    pub fn calendar(&self) -> &Component {
        &self.calendar
    }

    /// Its file read again where it changed outside since last read or written here (whether it did).
    pub fn refresh(&mut self) -> bool {
        // (What a save cut short left could not be put back before: tried again, though the file is what it was.)
        self.cut_short_put_back();
        let now = match self.folder.read(FILE) {
            Ok((_, stamp)) => Some(stamp),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            // (Not to be read now: as it was.)
            Err(_) => {
                self.held = true;
                return false;
            }
        };
        self.held = false;
        let same = match (&now, &self.stamp) {
            (Some(now), Some(was)) => now.same(was),
            (None, None) => !self.unread,
            _ => false,
        };
        if same {
            return false;
        }
        self.read();
        true
    }

    /// What a save of it cut short, by a power cut, left beside its place put back, where it was not yet.
    fn cut_short_put_back(&mut self) {
        if self.put_back {
            return;
        }
        let (all, copies) = self.folder.put_back_cut_short();
        self.put_back = all;
        self.apart = copies.last().cloned().or(self.apart.take());
    }

    fn read(&mut self) {
        self.problem = None;
        (self.unread, self.held) = (false, false);
        self.cut_short_put_back();
        let (text, stamp) = match self.folder.read(FILE) {
            Ok(read) => read,
            // (Beside its place still, it is not one there never was.)
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && self.put_back => {
                self.calendar = empty();
                self.rest.clear();
                self.stamp = None;
                self.known = true;
                return;
            }
            // (What it was last read as stands.)
            Err(error) => {
                (self.unread, self.held) = (true, true);
                self.problem = Some(Problem::Unwritten(error.to_string()));
                return;
            }
        };
        self.stamp = Some(stamp);
        self.known = true;
        match ics::read(text.as_bytes()) {
            Ok(mut components) => {
                let at = components.iter().position(|c| c.name == "VCALENDAR");
                self.calendar = at.map_or_else(empty, |at| components.remove(at));
                self.rest = components;
            }
            Err(wrong) => {
                self.calendar = empty();
                self.rest.clear();
                self.problem = Some(Problem::Unreadable(wrong));
            }
        }
    }

    /// `edit` made to the calendar and written (see the module): what became of it. Not written where its file is not
    /// iCalendar. Where its file had changed outside, the calendar is as the file is now, and what was written here is
    /// in the conflict's copy named.
    pub fn change(&mut self, edit: impl FnOnce(&mut Component)) -> Result<Written, Problem> {
        if self.unread {
            self.read();
            if let Some(problem) = self.problem.clone().filter(|_| self.unread) {
                return Err(problem);
            }
        }
        // (No calendar as it was read last, it may be one since.)
        if matches!(self.problem, Some(Problem::Unreadable(_))) {
            self.refresh();
        }
        if let Some(Problem::Unreadable(wrong)) = &self.problem {
            return Err(Problem::Unreadable(wrong.clone()));
        }
        let mut calendar = self.calendar.clone();
        edit(&mut calendar);
        let mut all = vec![calendar.clone()];
        all.extend(self.rest.iter().cloned());
        match self.folder.write(FILE, &ics::written(&all), self.stamp) {
            Ok(Written::Done(stamp)) => {
                self.calendar = calendar;
                self.stamp = Some(stamp);
                self.problem = None;
                Ok(Written::Done(stamp))
            }
            Ok(apart) => {
                self.read();
                Ok(apart)
            }
            Err(error) => {
                let problem = Problem::Unwritten(error.to_string());
                self.problem = Some(problem.clone());
                Err(problem)
            }
        }
    }
}

/// Whether `event` is the one of `uid` at `recurrence` (its RECURRENCE-ID's slot: none, the series itself).
fn is(event: &Component, uid: &str, recurrence: Option<events::Slot>, zones: &Zones) -> bool {
    event.name == "VEVENT"
        && event.property("UID").is_some_and(|p| p.value.trim() == uid)
        && event.property("RECURRENCE-ID").and_then(values::moment).and_then(|m| events::slot_of(&m, zones)) == recurrence
}

/// `event` put in `calendar`: in the place of the one of its UID and RECURRENCE-ID, else after the others. Where its
/// times are in a zone the calendar does not define, that zone (this PC's: the only one Glance writes in) is defined
/// in it too.
pub fn put(calendar: &mut Component, event: Component) {
    let zones = Zones::of(calendar);
    let uid = event.property("UID").map(|p| p.value.trim().to_string()).unwrap_or_default();
    let recurrence = event.property("RECURRENCE-ID").and_then(values::moment).and_then(|m| events::slot_of(&m, &zones));
    for name in ["DTSTART", "DTEND", "RECURRENCE-ID"] {
        if let Some(Moment::Zoned(_, zone_name)) = event.property(name).and_then(values::moment) {
            define(calendar, &zone_name);
        }
    }
    match calendar.components.iter().position(|c| is(c, &uid, recurrence, &zones)) {
        Some(at) => calendar.components[at] = event,
        None => calendar.components.push(event),
    }
}

/// This PC's zone, named `name`, defined in `calendar` where it is not (from 1970 to 2100: years enough for any event
/// written here).
#[cfg(windows)]
pub fn define(calendar: &mut Component, name: &str) {
    let defined = calendar.components.iter().any(|c| c.name == "VTIMEZONE" && c.property("TZID").is_some_and(|p| p.value.trim() == name));
    if defined || name != zone::windows_zones::this_pc_name() {
        return;
    }
    let (from, to) = (values::wall(crate::todo::Day { year: 1970, month: 1, day: 1 }, 0), values::wall(crate::todo::Day { year: 2100, month: 1, day: 1 }, 0));
    let at = calendar.components.iter().position(|c| c.name == "VEVENT").unwrap_or(calendar.components.len());
    calendar.components.insert(at, zone::vtimezone(name, &zone::windows_zones::this_pc(), from, to));
}

#[cfg(not(windows))]
pub fn define(_: &mut Component, _: &str) {}

/// The event `uid` taken out of `calendar`, every time it comes.
pub fn remove(calendar: &mut Component, uid: &str) {
    calendar.components.retain(|c| !(c.name == "VEVENT" && c.property("UID").is_some_and(|p| p.value.trim() == uid)));
}

/// The time of the event `uid` that its rules had come at `slot` (as its DTSTART is written) taken out: an EXDATE on
/// the series, and its exception, if it has one, taken away.
pub fn exclude(calendar: &mut Component, uid: &str, slot: &Moment) {
    let zones = Zones::of(calendar);
    let Some(at) = events::slot_of(slot, &zones) else { return };
    calendar.components.retain(|c| !is(c, uid, Some(at), &zones));
    if let Some(master) = calendar.components.iter_mut().find(|c| is(c, uid, None, &zones)) {
        master.properties.push(values::written("EXDATE", slot));
    }
}

/// The event `uid` ended before the time its rules had come at `slot` (as its DTSTART is written): its rules end
/// there (UNTIL in place of any COUNT or UNTIL), its exceptions from then on taken away. Where that is its first time,
/// the whole event is taken away. Whether it was.
pub fn end_before(calendar: &mut Component, uid: &str, slot: &Moment) -> bool {
    let zones = Zones::of(calendar);
    let Some(at) = events::slot_of(slot, &zones) else { return false };
    let Some(master) = calendar.components.iter().find(|c| is(c, uid, None, &zones)) else { return false };
    let Some(start) = master.property("DTSTART").and_then(values::moment).and_then(|m| events::slot_of(&m, &zones)) else { return false };
    if at <= start {
        remove(calendar, uid);
        return true;
    }
    // UNTIL a second (a day, of an event of days) before it, of the kind DTSTART is (a zone's time in UTC).
    let until = match slot {
        Moment::Date(day) => Moment::Date(day.plus(-1)),
        Moment::Floating(wall) => Moment::Floating(wall - 1),
        Moment::Utc(wall) => Moment::Utc(wall - 1),
        Moment::Zoned(..) => match at {
            events::Slot::Instant(utc) => Moment::Utc(utc - 1),
            _ => return false,
        },
    };
    let until = values::written("UNTIL", &until).value;
    calendar.components.retain(|c| {
        !(c.name == "VEVENT"
            && c.property("UID").is_some_and(|p| p.value.trim() == uid)
            && c.property("RECURRENCE-ID").and_then(values::moment).and_then(|m| events::slot_of(&m, &zones)).is_some_and(|s| s >= at))
    });
    let Some(master) = calendar.components.iter_mut().find(|c| is(c, uid, None, &zones)) else { return false };
    for rule in master.properties.iter_mut().filter(|p| p.name == "RRULE") {
        let mut parts: Vec<String> = rule.value.split(';').filter(|part| !part.to_ascii_uppercase().starts_with("COUNT=") && !part.to_ascii_uppercase().starts_with("UNTIL=")).map(str::to_string).collect();
        parts.push(format!("UNTIL={until}"));
        rule.value = parts.join(";");
    }
    // Dates added past the end, or taken out past it, no more.
    let day = values::day_of(slot.wall());
    let before = |moment: &Moment| match (moment, slot) {
        (Moment::Date(one), _) => *one < day,
        _ => events::slot_of(moment, &zones).is_none_or(|one| one < at),
    };
    master.properties = std::mem::take(&mut master.properties)
        .into_iter()
        .flat_map(|property| match property.name.as_str() {
            "RDATE" | "EXDATE" => values::moments(&property).iter().filter(|moment| before(moment)).map(|moment| values::written(&property.name, moment)).collect(),
            _ => vec![property],
        })
        .collect();
    true
}

/// `event`'s property `name` set to `property` alone (none: taken away).
pub fn set(event: &mut Component, name: &str, property: Option<Property>) {
    match event.properties.iter().position(|p| p.name == name) {
        Some(at) => {
            event.properties.retain(|p| p.name != name);
            if let Some(property) = property {
                event.properties.insert(at.min(event.properties.len()), property);
            }
        }
        None => event.properties.extend(property),
    }
}

/// A new event's UID: unique, from the time and a random number.
pub fn new_uid() -> String {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 12];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().expect("the system's random numbers");
    let random: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{random}@glance", now_text())
}

/// Now, as DTSTAMP and LAST-MODIFIED are written (UTC).
pub fn now_text() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    values::written("DTSTAMP", &Moment::Utc(now)).value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Day;

    fn folder(name: &str) -> Folder {
        let path = crate::test_path(&format!("calendar-test-{name}"));
        let _ = std::fs::remove_dir_all(&path);
        Folder { path, apart: " (conflicted copy)" }
    }

    fn event(uid: &str, start: Moment, rule: Option<&str>) -> Component {
        let mut properties = vec![property("UID", uid), property("DTSTAMP", "20261201T000000Z"), values::written("DTSTART", &start), property("SUMMARY", "Test")];
        properties.extend(rule.map(|rule| property("RRULE", rule)));
        Component { name: "VEVENT".into(), properties, components: Vec::new() }
    }

    fn at(y: i32, m: u32, d: u32, h: i64) -> i64 {
        values::wall(Day::of(y, m, d).unwrap(), h * 3600)
    }

    #[test]
    fn what_glance_does_not_know_is_written_back_as_read() {
        let folder = folder("keep");
        std::fs::create_dir_all(&folder.path).unwrap();
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nX-WR-CALNAME:Mine\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:kept\r\nEND:VTODO\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261201T010000Z\r\nX-OTHER;P=\"a:b\":kept too\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        std::fs::write(folder.path.join(FILE), text).unwrap();
        let mut local = Local::open(folder);
        let written = local.change(|calendar| put(calendar, event("b", Moment::Utc(at(2026, 12, 2, 1)), None))).unwrap();
        assert!(matches!(written, Written::Done(_)));
        let now = std::fs::read_to_string(local.path()).unwrap();
        assert!(now.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nX-WR-CALNAME:Mine\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:kept\r\nEND:VTODO\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261201T010000Z\r\nX-OTHER;P=\"a:b\":kept too\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b\r\n"), "{now}");
    }

    #[test]
    fn a_file_changed_outside_is_not_written_over() {
        let folder = folder("outside");
        let mut local = Local::open(folder);
        local.change(|calendar| put(calendar, event("a", Moment::Utc(at(2026, 12, 1, 1)), None))).unwrap();
        let outside = std::fs::read_to_string(local.path()).unwrap().replace("SUMMARY:Test", "SUMMARY:Changed outside");
        std::fs::write(local.path(), &outside).unwrap();
        let written = local.change(|calendar| put(calendar, event("b", Moment::Utc(at(2026, 12, 2, 1)), None))).unwrap();
        let Written::Apart(name, _) = written else { panic!("kept apart") };
        assert_eq!(name, "calendar (conflicted copy).ics");
        assert_eq!(std::fs::read_to_string(local.path()).unwrap(), outside);
        // The calendar is as the file is now.
        assert_eq!(local.calendar().components[0].text("SUMMARY").unwrap(), "Changed outside");
    }

    #[test]
    fn a_file_that_is_not_icalendar_is_never_written() {
        let folder = folder("unreadable");
        std::fs::create_dir_all(&folder.path).unwrap();
        std::fs::write(folder.path.join(FILE), "not a calendar\r\n").unwrap();
        let mut local = Local::open(folder);
        assert!(matches!(local.problem, Some(Problem::Unreadable(_))));
        assert!(local.change(|calendar| put(calendar, event("a", Moment::Utc(0), None))).is_err());
        assert_eq!(std::fs::read_to_string(local.path()).unwrap(), "not a calendar\r\n");
    }

    #[test]
    fn a_time_taken_out_and_a_series_ended() {
        let mut calendar = empty();
        put(&mut calendar, event("s", Moment::Utc(at(2026, 12, 1, 1)), Some("FREQ=DAILY;COUNT=10")));
        let mut moved = event("s", Moment::Utc(at(2026, 12, 6, 5)), None);
        moved.properties.push(values::written("RECURRENCE-ID", &Moment::Utc(at(2026, 12, 6, 1))));
        put(&mut calendar, moved.clone());
        // Put again: in its place, not twice.
        put(&mut calendar, moved);
        assert_eq!(calendar.components.len(), 2);
        exclude(&mut calendar, "s", &Moment::Utc(at(2026, 12, 3, 1)));
        assert!(end_before(&mut calendar, "s", &Moment::Utc(at(2026, 12, 5, 1))));
        assert_eq!(calendar.components.len(), 1);
        let master = &calendar.components[0];
        assert_eq!(master.property("RRULE").unwrap().value, "FREQ=DAILY;UNTIL=20261205T005959Z");
        assert_eq!(master.property("EXDATE").unwrap().value, "20261203T010000Z");
        // Told again: the 1st, 2nd and 4th.
        let zones = Zones::of(&calendar);
        let here = zone::Changes::fixed(0);
        let range = events::Range { from: Day::of(2026, 11, 1).unwrap(), to: Day::of(2027, 1, 1).unwrap(), here: &here };
        let told = events::expand(&events::records(&calendar)[0], &zones, &range);
        assert_eq!(told.occurrences.len(), 3);
        // Ended before its first time: taken away.
        assert!(end_before(&mut calendar, "s", &Moment::Utc(at(2026, 12, 1, 1))));
        assert!(calendar.components.is_empty());
    }

    /// The file held by another program: as Glance starts, nothing is written over it nor put apart, and what is added goes in
    /// it once it can be read. Held later, the calendar stays as it was last read.
    #[test]
    fn a_calendar_held_is_not_taken_for_an_empty_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = crate::test_path("calendar-held");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = || Folder { path: dir.clone(), apart: " (conflicted copy)" };
        let event = |uid: &str| Component { name: "VEVENT".into(), properties: vec![property("UID", uid), property("DTSTART", "20261226T100000")], components: Vec::new() };
        Local::open(folder()).change(|calendar| calendar.components.push(event("before"))).unwrap();
        let hold = || std::fs::File::options().read(true).share_mode(0).open(dir.join(FILE)).unwrap();
        let held = hold();
        let mut local = Local::open(folder());
        assert!(matches!(local.change(|calendar| calendar.components.push(event("new"))), Err(Problem::Unwritten(_))));
        assert!(!local.refresh());
        drop(held);
        assert!(matches!(local.change(|calendar| calendar.components.push(event("new"))).unwrap(), Written::Done(_)));
        let held = hold();
        assert!(!local.refresh() && local.calendar().components.len() == 2);
        drop(held);
        assert_eq!((Local::open(folder()).calendar().components.len(), std::fs::read_dir(&dir).unwrap().count()), (2, 1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A save of the calendar cut short between its two moves: it is there again as it was before it.
    #[test]
    fn a_calendar_whose_save_was_cut_short_is_not_empty() {
        let dir = crate::test_path("calendar-cut-short");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = || Folder { path: dir.clone(), apart: " (conflicted copy)" };
        let event = Component { name: "VEVENT".into(), properties: vec![property("UID", "kept"), property("DTSTART", "20261226T100000")], components: Vec::new() };
        Local::open(folder()).change(|calendar| calendar.components.push(event)).unwrap();
        std::fs::rename(dir.join(FILE), dir.join(format!(".{FILE}.00000000000000ab.glance-was"))).unwrap();
        std::fs::write(dir.join(format!(".{FILE}.00000000000000ab.glance-writing")), "half").unwrap();
        assert_eq!(Local::open(folder()).calendar().components.len(), 1);
        assert!(dir.join(FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What is there no calendar for a while: nothing is written over it, and what is added is once it is one again. What a save
    /// cut short left, held as Glance starts, is put back once it can be, the calendar's file as it was.
    #[test]
    fn a_calendar_is_taken_up_again_once_it_can_be() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = crate::test_path("calendar-taken-up");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = || Folder { path: dir.clone(), apart: " (conflicted copy)" };
        let event = |uid: &str| Component { name: "VEVENT".into(), properties: vec![property("UID", uid), property("DTSTART", "20261226T100000")], components: Vec::new() };
        Local::open(folder()).change(|calendar| calendar.components.push(event("before"))).unwrap();
        let whole = std::fs::read(dir.join(FILE)).unwrap();
        std::fs::write(dir.join(FILE), "BEGIN:VCAL").unwrap();
        let mut local = Local::open(folder());
        assert!(matches!(local.change(|calendar| calendar.components.push(event("new"))), Err(Problem::Unreadable(_))));
        std::fs::write(dir.join(FILE), &whole).unwrap();
        assert!(matches!(local.change(|calendar| calendar.components.push(event("new"))), Ok(Written::Done(_))));
        assert_eq!(local.calendar().components.len(), 2);

        let left = dir.join(format!(".{FILE}.00000000000000ab.glance-writing"));
        std::fs::write(&left, &whole).unwrap();
        let held = std::fs::File::options().read(true).share_mode(0).open(&left).unwrap();
        let mut local = Local::open(folder());
        assert!(!local.refresh() && local.apart.is_none());
        drop(held);
        assert!(!local.refresh() && local.apart.is_some() && !left.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
