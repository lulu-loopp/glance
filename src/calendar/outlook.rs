//! Outlook's calendars (Microsoft Graph): an account's calendars, their events read and kept up to date (a calendar
//! view's delta within a window of days, then only what changed, by the delta link Graph gives: where a calendar has
//! no delta, its view read whole each time), and a change made in Glance sent back.
//!
//! Graph's calendar view gives each time of a repeating event as an event of its own (an occurrence, or an exception),
//! and the event itself (its series master, which has its pattern) by its id: the two are put together as iCalendar has
//! them, a VEVENT with its rule, its exceptions, and the times it does not come at (those its pattern makes in the
//! window read that Graph did not give). Every call asks for ids that do not change as an event moves between folders
//! (`IdType="ImmutableId"`) and for times in UTC.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use super::edit;
use super::events::{self, Range, Record, Slot, Zones};
use super::ics::{self, Component, Property};
use super::local;
use super::remote::{self, Call, Failure};
use super::repeat::{self, Repeat};
use super::rule::{Frequency, Rule};
use super::values::{self, Moment};
use super::zone;
use crate::todo::Day;

const API: &str = "https://graph.microsoft.com/v1.0";
const PREFER: &str = "odata.maxpagesize=200, outlook.timezone=\"UTC\", IdType=\"ImmutableId\"";

/// A calendar of the account (see `google::Listed`).
pub use super::google::Listed;

/// Outlook's named calendar colours, as Outlook on the web shows them.
fn named_colour(name: &str) -> Option<u32> {
    Some(match name {
        "lightBlue" => 0x4f9be8,
        "lightGreen" => 0x5cb85c,
        "lightOrange" => 0xf0a35a,
        "lightGray" => 0xa0a0a8,
        "lightYellow" => 0xe8c547,
        "lightTeal" => 0x3fbfb4,
        "lightPink" => 0xe57fb5,
        "lightBrown" => 0xb08c6a,
        "lightRed" => 0xe5605a,
        _ => return None,
    })
}

/// Whether `url` (a page's next link or a delta link Graph gave) is Graph's own: no token goes elsewhere.
fn graphs(url: &str) -> bool {
    url.starts_with("https://graph.microsoft.com/")
}

/// The account's calendars.
pub fn calendars(token: &str) -> Result<Vec<Listed>, Failure> {
    let mut listed = Vec::new();
    let mut url = format!("{API}/me/calendars?$top=100&$select=id,name,hexColor,color,isDefaultCalendar,canEdit");
    loop {
        let (_, json) = remote::call(token, &Call { method: "GET", url: &url, json: None, headers: &[("Prefer", PREFER)] })?;
        // (A list with no items is no list: the server failed, nothing taken from it.)
        for item in json.get("value").and_then(Value::as_array).ok_or(Failure::Server(200))? {
            let Some(id) = remote::text(item, "id") else { continue };
            let own = remote::text(item, "hexColor").and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok());
            let colour = own.or_else(|| remote::text(item, "color").and_then(named_colour)).unwrap_or(0x4ea1ff);
            let primary = item.get("isDefaultCalendar").and_then(Value::as_bool) == Some(true);
            let writable = item.get("canEdit").and_then(Value::as_bool) == Some(true);
            listed.push(Listed { id: id.to_string(), name: remote::text(item, "name").unwrap_or(id).to_string(), colour, primary, writable });
        }
        match remote::text(&json, "@odata.nextLink").filter(|next| graphs(next)) {
            Some(next) => url = next.to_string(),
            None => return Ok(listed),
        }
    }
}

/// What a reading found (see `google::Read`): the cursor is the delta link, or none where the calendar's view was read
/// whole (it has no delta).
pub struct Read {
    pub events: Vec<Value>,
    pub cursor: Option<String>,
    pub whole: bool,
}

/// The events of the calendar `id` changed since `cursor` (a delta link), else (none) all of those from `from` up to
/// `to`: by its view's delta where it has one, else its view read whole.
pub fn read(token: &str, id: &str, cursor: Option<&str>, from: Day, to: Day) -> Result<Read, Failure> {
    let window = format!("startDateTime={}T00:00:00Z&endDateTime={}T00:00:00Z", remote::day_text(from), remote::day_text(to));
    let calendar = super::oauth::escaped(id);
    let first = match cursor {
        Some(cursor) if graphs(cursor) => cursor.to_string(),
        Some(_) => return Err(Failure::Gone),
        None => format!("{API}/me/calendars/{calendar}/calendarView/delta?{window}"),
    };
    match pages(token, &first, true) {
        Ok((events, delta)) => Ok(Read { events, cursor: delta, whole: cursor.is_none() }),
        // (A calendar with no delta: its view read whole.)
        Err(Failure::Refused(400 | 404 | 501)) if cursor.is_none() => {
            let (events, _) = pages(token, &format!("{API}/me/calendars/{calendar}/calendarView?{window}&$top=200"), false)?;
            Ok(Read { events, cursor: None, whole: true })
        }
        Err(failure) => Err(failure),
    }
}

/// Every page from `url` on: their events, and the delta link the last gave (where `delta` is asked).
fn pages(token: &str, url: &str, delta: bool) -> Result<(Vec<Value>, Option<String>), Failure> {
    let mut events = Vec::new();
    let mut url = url.to_string();
    loop {
        let (_, json) = remote::call(token, &Call { method: "GET", url: &url, json: None, headers: &[("Prefer", PREFER)] })?;
        events.extend(json.get("value").and_then(Value::as_array).ok_or(Failure::Server(200))?.iter().cloned());
        if let Some(next) = remote::text(&json, "@odata.nextLink").filter(|next| graphs(next)) {
            url = next.to_string();
            continue;
        }
        let link = remote::text(&json, "@odata.deltaLink").filter(|link| graphs(link)).map(str::to_string);
        if delta && link.is_none() {
            return Err(Failure::Refused(200));
        }
        return Ok((events, link));
    }
}

/// What of a series is asked for by name: all that is told of an event (see `vevent`) and of when it comes, and only so
/// what was changed of its times on their own, and which were taken out of it (each `OID.<series>.<its day>`).
const SERIES_FIELDS: &str = "id,type,seriesMasterId,subject,start,end,isAllDay,isCancelled,responseStatus,location,body,bodyPreview,onlineMeeting,onlineMeetingUrl,isOnlineMeeting,showAs,isOrganizer,attendees,recurrence,originalStart,originalStartTimeZone";
pub const OWN_TIMES: &str = "exceptionOccurrences";
pub const CANCELLED: &str = "cancelledOccurrences";

/// The series of the events `kept` read, where they are to be: those not kept yet, those among `changed` or a time of
/// which is (their ids), and those changed in Glance since (`OUT`). One no time of is kept is let go of.
pub fn read_series(token: &str, kept: &mut BTreeMap<String, Value>, changed: &BTreeSet<String>) -> Result<(), Failure> {
    let mut series: BTreeMap<String, bool> = BTreeMap::new();
    for (id, event) in kept.iter() {
        if let Some(master) = remote::text(event, "seriesMasterId") {
            *series.entry(master.to_string()).or_default() |= changed.contains(id);
        }
    }
    kept.retain(|id, event| remote::text(event, "type") != Some("seriesMaster") || series.contains_key(id));
    for (id, of_its_times) in series {
        if !(of_its_times || changed.contains(&id)) && kept.get(&id).is_some_and(|master| master.get(OUT).is_none()) {
            continue;
        }
        // (With what was changed or taken out of its times, those outside the window read among them.)
        let url = format!("{API}/me/events/{}?$select={SERIES_FIELDS},{OWN_TIMES},{CANCELLED}&$expand={OWN_TIMES}", super::oauth::escaped(&id));
        match remote::call(token, &Call { method: "GET", url: &url, json: None, headers: &[("Prefer", PREFER)] }) {
            Ok((_, master)) => {
                kept.insert(id, master);
            }
            // (Not to be had: its times told each alone, as they were given.)
            Err(Failure::Refused(_) | Failure::Gone) => {
                kept.remove(&id);
            }
            Err(failure) => return Err(failure),
        }
    }
    Ok(())
}

/// `changed` (ids read as changed) with the series of each time among them, as `kept` has them before they are taken in:
/// of a time removed its id alone is told, and its series has it among its own times still, to be read anew without it.
pub fn with_series(changed: &mut BTreeSet<String>, kept: &BTreeMap<String, Value>) {
    let series: Vec<String> = changed.iter().filter_map(|id| remote::text(kept.get(id)?, "seriesMasterId")).map(str::to_string).collect();
    changed.extend(series);
}

/// The events kept of a calendar, `changed` taken in: one removed (`@removed`) or cancelled taken away, the others in
/// place of what was kept of them. Read whole, what was kept and is no longer there goes.
pub fn take(kept: &mut std::collections::BTreeMap<String, Value>, changed: Vec<Value>, whole: bool) {
    if whole {
        kept.clear();
    }
    for mut event in changed {
        let Some(id) = remote::text(&event, "id").map(str::to_string) else { continue };
        if event.get("@removed").is_some() || event.get("isCancelled").and_then(Value::as_bool) == Some(true) {
            kept.remove(&id);
            continue;
        }
        // (A series answered as it was changed: what was read of its times is not told with it.)
        if let Some(before) = kept.get(&id) {
            for name in [OWN_TIMES, CANCELLED] {
                if let (None, Some(told)) = (event.get(name), before.get(name)) {
                    event[name] = told.clone();
                }
            }
        }
        kept.insert(id, event);
    }
}

fn plain(name: &str, value: String) -> Property {
    Property { name: name.into(), parameters: Vec::new(), value }
}

/// A time as Graph gives one, in UTC (`{dateTime, timeZone}`), as iCalendar's: a day where the event is of days.
fn moment(time: &Value, days: bool) -> Option<Moment> {
    let text = remote::text(time, "dateTime")?;
    if days {
        return remote::day_of(text.split('T').next()?).map(Moment::Date);
    }
    remote::moment_of(text, Some(remote::text(time, "timeZone").unwrap_or("UTC")))
}

/// The event Graph gives as `event` as iCalendar has it (none where it is none to be shown), its colour the one chosen
/// in Glance where there is one (`colour`: Outlook keeps none of its own per event).
pub fn vevent(event: &Value, colour: Option<u8>) -> Option<Component> {
    let id = remote::text(event, "id")?;
    if event.get("isCancelled").and_then(Value::as_bool) == Some(true) || event.pointer("/responseStatus/response").and_then(Value::as_str) == Some("declined") {
        return None;
    }
    let days = event.get("isAllDay").and_then(Value::as_bool) == Some(true);
    let mut properties = vec![plain("UID", id.into()), values::written("DTSTART", &moment(event.get("start")?, days)?)];
    if let Some(end) = event.get("end").and_then(|end| moment(end, days)) {
        properties.push(values::written("DTEND", &end));
    }
    let place = event.pointer("/location/displayName").and_then(Value::as_str);
    // (Its notes: the body where it is plain text, else its first words as text.)
    let plain_body = event.get("body").filter(|body| remote::text(body, "contentType") == Some("text")).and_then(|body| remote::text(body, "content"));
    for (name, text) in [("SUMMARY", remote::text(event, "subject")), ("LOCATION", place), ("DESCRIPTION", plain_body.or_else(|| remote::text(event, "bodyPreview")))] {
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            properties.push(plain(name, ics::text_written(text)));
        }
    }
    let join = event.pointer("/onlineMeeting/joinUrl").and_then(Value::as_str).or_else(|| remote::text(event, "onlineMeetingUrl"));
    if let Some(join) = join.filter(|join| !join.is_empty()) {
        properties.push(plain("X-MICROSOFT-ONLINEMEETINGEXTERNALLINK", ics::text_written(join)));
    }
    if remote::text(event, "showAs") == Some("tentative") {
        properties.push(plain("STATUS", "TENTATIVE".into()));
    }
    // (Its notes whole, where Graph gave them: in HTML, as Outlook writes them.)
    if let Some(body) = event.get("body").filter(|body| remote::text(body, "contentType") == Some("html")).and_then(|body| remote::text(body, "content")).filter(|text| !text.is_empty()) {
        properties.push(Property { name: "X-ALT-DESC".into(), parameters: vec![("FMTTYPE".into(), vec!["text/html".into()])], value: ics::text_written(body) });
    }
    if event.get("isOrganizer").and_then(Value::as_bool) == Some(false) {
        properties.push(plain("X-GLANCE-OTHERS", "TRUE".into()));
    }
    // (Bound to its account: others invited to it, a meeting made for it. A time of a series: Graph gives each alone.)
    if event.get("attendees").and_then(Value::as_array).is_some_and(|attendees| !attendees.is_empty()) {
        properties.push(plain("X-GLANCE-INVITED", "TRUE".into()));
    }
    if event.get("isOnlineMeeting").and_then(Value::as_bool) == Some(true) || join.is_some_and(|join| !join.is_empty()) {
        properties.push(plain("X-GLANCE-MEETING", "TRUE".into()));
    }
    if remote::text(event, "type").is_some_and(|kind| kind != "singleInstance") {
        properties.push(plain("X-GLANCE-SERIES", "TRUE".into()));
    }
    if let Some(colour) = colour {
        properties.push(plain("X-GLANCE-COLOR", colour.to_string()));
    }
    Some(Component { name: "VEVENT".into(), properties, components: Vec::new() })
}

/// A calendar's events as iCalendar has them, each with the colour chosen for it in Glance (`colours`, by its id, a time
/// of a series by `colour_key`), read within `window` (from its first day up to its last, not with it).
pub fn calendar_of(events: &BTreeMap<String, Value>, colours: &BTreeMap<String, u8>, window: (Day, Day)) -> Component {
    let mut components = Vec::new();
    let mut series: BTreeMap<&str, Vec<(&String, &Value)>> = BTreeMap::new();
    let repeats = |event: &Value| event.get("recurrence").is_some_and(Value::is_object);
    for (id, event) in events {
        match remote::text(event, "seriesMasterId") {
            _ if repeats(event) => {
                series.entry(id).or_default();
            }
            Some(master) => series.entry(master).or_default().push((id, event)),
            None => components.extend(vevent(event, colours.get(id).copied())),
        }
    }
    for (id, times) in series {
        let master = events.get(id).filter(|event| repeats(event));
        // (Declined whole: nothing of it is shown.)
        if master.is_some_and(|master| vevent(master, None).is_none()) {
            continue;
        }
        match master.and_then(|master| series_of(id, master, &times, colours, window)) {
            Some(series) => components.extend(series),
            // (Its pattern not to be had, or not known: each of its times alone.)
            None => components.extend(times.iter().filter_map(|(id, event)| vevent(event, colours.get(*id).copied()))),
        }
    }
    Component { name: "VCALENDAR".into(), properties: vec![plain("VERSION", "2.0".into())], components }
}

/// What a series changed in Glance and sent is told by till it is read again: the times taken out of it (each a day,
/// or an instant), its times as Graph gave them no longer what they are.
pub const OUT: &str = "glanceOut";

/// `at` as it is told whatever the clock: a day, or an instant.
fn told(at: &Moment) -> Moment {
    if at.is_date() { at.clone() } else { instant_of(at).map_or_else(|| at.clone(), Moment::Utc) }
}

/// What Glance's colour of the time at `at` (a RECURRENCE-ID) of the series `uid` is kept by.
pub fn colour_key(uid: &str, at: &Moment) -> String {
    format!("{uid}@{}", values::written("RECURRENCE-ID", &told(at)).value)
}

/// The times taken out of `event`, as `OUT` keeps them.
pub fn taken_out(event: &Component) -> Vec<String> {
    event.all("EXDATE").flat_map(values::moments).map(|at| values::written("EXDATE", &told(&at)).value).collect()
}

/// The zone a series comes by: the one it was made in, as IANA names it where it does.
fn zone_of(master: &Value) -> String {
    let named = remote::text(master, "originalStartTimeZone").or_else(|| master.pointer("/recurrence/range/recurrenceTimeZone").and_then(Value::as_str));
    // (One Outlook on the desktop made up has no name: this PC's.)
    #[cfg(windows)]
    return named.and_then(zone::windows_zones::iana).unwrap_or_else(zone::windows_zones::this_pc_name);
    #[cfg(not(windows))]
    named.unwrap_or("UTC").to_string()
}

/// `moment`, an instant, as the clock of the zone `name` has it.
fn on_clock(moment: Moment, name: &str, zones: &Zones) -> Moment {
    match (&moment, zones.zone(name)) {
        (Moment::Utc(utc), Some(zone)) => Moment::Zoned(zone::wall_of(zone.as_ref(), *utc), name.to_string()),
        _ => moment,
    }
}

/// When the time `event` of a series was to come by its pattern (`days`: a day, else by the clock of the zone `name`).
fn slot_of_time(event: &Value, days: bool, name: &str, zones: &Zones) -> Option<Moment> {
    let exception = remote::text(event, "type") == Some("exception");
    let Some((utc, _)) = remote::text(event, "originalStart").filter(|_| exception).and_then(remote::date_time) else {
        return Some(on_clock(moment(event.get("start")?, days)?, name, zones));
    };
    if !days {
        return Some(on_clock(Moment::Utc(utc), name, zones));
    }
    // (A day's midnight, told as UTC's or as the instant it is in its zone.)
    let wall = if values::seconds_of(utc) == 0 { utc } else { zones.zone(name).map_or(utc, |zone| zone::wall_of(zone.as_ref(), utc)) };
    Some(Moment::Date(values::day_of(wall)))
}

/// The series `master`, known by `id`, as iCalendar has it: its event, by its rule, with the exceptions among its
/// `times`, and the times it does not come at within `window`. None where its pattern is not known.
fn series_of(id: &str, master: &Value, times: &[(&String, &Value)], colours: &BTreeMap<String, u8>, window: (Day, Day)) -> Option<Vec<Component>> {
    let zones = Zones::default();
    let mut series = vevent(master, colours.get(id).copied())?;
    let name = zone_of(master);
    let days = master.get("isAllDay").and_then(Value::as_bool) == Some(true);
    for part in ["DTSTART", "DTEND"] {
        if let Some(moment) = series.property(part).and_then(values::moment) {
            local::set(&mut series, part, Some(values::written(part, &on_clock(moment, &name, &zones))));
        }
    }
    let mut start = series.property("DTSTART").and_then(values::moment)?;
    let rule = rule_of(master.get("recurrence")?, &start, &zones)?;
    // (Its first time may be later than the day its pattern is told from.)
    let begins = Rule::read(&rule)?.first(start.wall(), days)?;
    let later = begins - start.wall();
    if later != 0 {
        for part in ["DTSTART", "DTEND"] {
            if let Some(moment) = series.property(part).and_then(values::moment) {
                local::set(&mut series, part, Some(values::written(part, &moment.at(moment.wall() + later))));
            }
        }
        start = start.at(begins);
    }
    series.properties.push(plain("RRULE", rule));
    let slot = |moment: &Moment| events::slot_of(moment, &zones);
    let mut exceptions = Vec::new();
    let mut came: BTreeSet<Slot> = BTreeSet::new();
    let mut plain_times = Vec::new();
    // (Those changed on their own outside the window are told with the series alone.)
    let own: Vec<(String, &Value)> = master.get(OWN_TIMES).and_then(Value::as_array).into_iter().flatten().filter_map(|event| Some((remote::text(event, "id")?.to_string(), event))).collect();
    let far = own.iter().filter(|(own, _)| !times.iter().any(|(id, _)| *id == own)).map(|(id, event)| (id, *event));
    for (time_id, event) in times.iter().copied().chain(far) {
        let at = slot_of_time(event, days, &name, &zones)?;
        let colour = colours.get(&colour_key(id, &at)).or_else(|| colours.get(time_id)).copied();
        let exception = if remote::text(event, "type") == Some("exception") {
            // (Declined alone, or called off: as one taken out.)
            let Some(exception) = vevent(event, colour.or_else(|| colours.get(id).copied())) else { continue };
            Some(exception)
        } else {
            // (Given a colour of its own in Glance, which Outlook does not keep.)
            colour.and_then(|colour| {
                let mut time = edit::series_time(&series, &at)?;
                local::set(&mut time, "X-GLANCE-COLOR", Some(plain("X-GLANCE-COLOR", colour.to_string())));
                Some(time)
            })
        };
        came.extend(slot(&at));
        let Some(mut exception) = exception else {
            plain_times.push(at);
            continue;
        };
        local::set(&mut exception, "UID", Some(plain("UID", id.into())));
        local::set(&mut exception, "RECURRENCE-ID", Some(values::written("RECURRENCE-ID", &at)));
        local::set(&mut exception, "X-GLANCE-ID", Some(plain("X-GLANCE-ID", time_id.clone())));
        exceptions.push(exception);
    }
    if let Some(out) = master.get(OUT) {
        // (Changed in Glance since it was read: its times as they are now not known yet, but for those taken out.)
        for at in out.as_array().into_iter().flatten().filter_map(Value::as_str) {
            let at = values::date(at).map(Moment::Date).or_else(|| values::date_time(at).map(|(utc, _)| on_clock(Moment::Utc(utc), &name, &zones)));
            series.properties.extend(at.map(|at| values::written("EXDATE", &at)));
        }
    } else {
        let written = |slot: Slot| match slot {
            Slot::Day(day) => Moment::Date(day),
            Slot::Instant(utc) => on_clock(Moment::Utc(utc), &name, &zones),
            Slot::Floating(wall) => Moment::Floating(wall),
        };
        // (Its days read by its own clock, those at the window's ends, which are told or not as the window's clock has
        // them, left as they are.)
        let within = |slot: &Slot| {
            let day = values::day_of(written(*slot).wall());
            day > window.0 && day < window.1.plus(-1)
        };
        let record = Record { uid: id.to_string(), master: Some(series.clone()), exceptions: Vec::new() };
        let here = zones.zone(&name)?;
        let made = events::expand(&record, &zones, &Range { from: window.0, to: window.1, here: here.as_ref() });
        let made: BTreeSet<Slot> = made.occurrences.iter().map(|one| one.slot).collect();
        let mut out: BTreeSet<Slot> = made.difference(&came).filter(|slot| within(slot)).copied().collect();
        // (Those told as taken out, by their days: outside the window, by that alone.)
        let days_out = master.get(CANCELLED).and_then(Value::as_array).into_iter().flatten().filter_map(|one| remote::day_of(one.as_str()?.rsplit('.').next()?));
        out.extend(days_out.filter_map(|day| slot(&start.at(values::wall(day, values::seconds_of(start.wall()))))).filter(|slot| !came.contains(slot)));
        series.properties.extend(out.into_iter().map(|slot| values::written("EXDATE", &written(slot))));
        // (Those its pattern, as told here, does not make: Outlook's all the same.)
        series.properties.extend(plain_times.iter().filter(|at| slot(at).is_some_and(|slot| within(&slot) && !made.contains(&slot))).map(|at| values::written("RDATE", at)));
    }
    exceptions.insert(0, series);
    Some(exceptions)
}

const WEEKDAYS: [(&str, &str); 7] = [("monday", "MO"), ("tuesday", "TU"), ("wednesday", "WE"), ("thursday", "TH"), ("friday", "FR"), ("saturday", "SA"), ("sunday", "SU")];
const PLACES: [(&str, i32); 5] = [("first", 1), ("second", 2), ("third", 3), ("fourth", 4), ("last", -1)];

/// Graph's pattern and range (`recurrence`) of an event begun at `start` as an RRULE's value: none where it is not one
/// of those it documents. A month without its date has the event on its last day, as Outlook has it.
fn rule_of(recurrence: &Value, start: &Moment, zones: &Zones) -> Option<String> {
    let (pattern, range) = (recurrence.get("pattern")?, recurrence.get("range")?);
    let number = |of: &Value, name: &str| of.get(name).and_then(Value::as_i64).filter(|n| *n > 0);
    let days = || -> Option<String> {
        let named: Vec<&str> = pattern.get("daysOfWeek")?.as_array()?.iter().filter_map(Value::as_str).collect();
        let days: Vec<&str> = WEEKDAYS.iter().filter(|(name, _)| named.iter().any(|one| one.eq_ignore_ascii_case(name))).map(|(_, day)| *day).collect();
        (!days.is_empty()).then(|| days.join(","))
    };
    let date = || {
        let day = number(pattern, "dayOfMonth").filter(|day| *day <= 31)?;
        let up_to = || (28..=day).map(|day| day.to_string()).collect::<Vec<_>>().join(",");
        Some(if day <= 28 { format!("BYMONTHDAY={day}") } else { format!("BYMONTHDAY={};BYSETPOS=-1", up_to()) })
    };
    let place = || {
        let index = remote::text(pattern, "index").unwrap_or("first");
        let place = PLACES.iter().find(|(name, _)| index.eq_ignore_ascii_case(name))?.1;
        Some(format!("BYDAY={};BYSETPOS={place}", days()?))
    };
    let month = || number(pattern, "month").filter(|month| *month <= 12).map(|month| format!("BYMONTH={month}"));
    let (frequency, parts) = match remote::text(pattern, "type")? {
        "daily" => ("DAILY", vec![]),
        "weekly" => {
            let first = remote::text(pattern, "firstDayOfWeek").unwrap_or("sunday");
            let first = WEEKDAYS.iter().find(|(name, _)| first.eq_ignore_ascii_case(name))?.1;
            ("WEEKLY", vec![format!("WKST={first}"), format!("BYDAY={}", days()?)])
        }
        "absoluteMonthly" => ("MONTHLY", vec![date()?]),
        "relativeMonthly" => ("MONTHLY", vec![place()?]),
        "absoluteYearly" => ("YEARLY", vec![month()?, date()?]),
        "relativeYearly" => ("YEARLY", vec![month()?, place()?]),
        _ => return None,
    };
    let mut rule = vec![format!("FREQ={frequency}"), format!("INTERVAL={}", number(pattern, "interval").unwrap_or(1))];
    rule.extend(parts);
    match remote::text(range, "type")? {
        "noEnd" => {}
        "numbered" => rule.push(format!("COUNT={}", number(range, "numberOfOccurrences")?)),
        "endDate" => rule.push(repeat::until(remote::day_of(remote::text(range, "endDate")?)?, start, zones)),
        _ => return None,
    }
    Some(rule.join(";"))
}

/// The rule of `event` (a series) as Graph takes one, all that `rule_of` reads among them: none where it is one Graph
/// cannot have.
pub fn recurrence(event: &Component) -> Option<Value> {
    let start = event.property("DTSTART").and_then(values::moment)?;
    let mut rules = event.all("RRULE");
    let rule = Rule::read(&rules.next()?.value)?;
    let of_days = rule.seconds.is_empty() && rule.minutes.is_empty() && rule.hours.is_empty() && rule.year_days.is_empty() && rule.weeks.is_empty();
    if rule.unknown || !of_days || rules.next().is_some() || event.property("EXRULE").is_some() {
        return None;
    }
    let day = values::day_of(start.wall());
    let frequency = rule.frequency;
    if !matches!(frequency, Frequency::Daily | Frequency::Weekly | Frequency::Monthly | Frequency::Yearly) {
        return None;
    }
    // (Begun on a day its rule does not come on: that day is one of its times all the same, which Graph has not.)
    if !rule.makes(start.wall(), start.is_date()) {
        return None;
    }
    let names = |days: Vec<u32>| days.into_iter().map(|day| WEEKDAYS[day as usize].0).collect::<Vec<_>>();
    let mut on: Vec<u32> = rule.weekdays.iter().map(|(_, day)| *day).collect();
    on.sort_unstable();
    on.dedup();
    let plain = rule.weekdays.iter().all(|(which, _)| *which == 0);
    let month = match rule.months.as_slice() {
        [] => day.month,
        [month] => *month,
        _ => return None,
    };
    // Its date in the month. (One some months have not, or some years: Outlook would have it on their last day.)
    let date = || -> Option<u32> {
        let least = if frequency == Frequency::Yearly && month != 2 { Day::month_days(day.year, month) } else { 28 };
        match (rule.month_days.as_slice(), rule.set_positions.as_slice()) {
            ([], []) => Some(day.day).filter(|date| *date <= least),
            ([date], []) if *date > 0 => Some(*date as u32).filter(|date| *date <= least),
            ([-1], []) => Some(31),
            (dates, [-1]) if dates.len() > 1 && dates.iter().copied().eq(28..28 + dates.len() as i32) => Some(27 + dates.len() as u32),
            _ => None,
        }
    };
    // Which of its weekdays in the month: said with the one, or as the place among all of them.
    let place = || -> Option<&str> {
        let place = match (rule.weekdays.as_slice(), rule.set_positions.as_slice()) {
            _ if !rule.month_days.is_empty() => return None,
            ([(which, _)], []) => *which,
            (_, [which]) if plain => *which,
            _ => return None,
        };
        PLACES.iter().find(|(_, which)| *which == place).map(|(name, _)| *name)
    };
    let days = on.is_empty();
    let no_more = rule.month_days.is_empty() && rule.months.is_empty() && rule.set_positions.is_empty();
    let mut pattern = match frequency {
        Frequency::Daily if days && no_more => json!({ "type": "daily" }),
        Frequency::Weekly if plain && no_more => json!({ "type": "weekly", "daysOfWeek": names(if days { vec![day.weekday()] } else { on }), "firstDayOfWeek": WEEKDAYS[rule.week_start as usize].0 }),
        Frequency::Monthly if !rule.months.is_empty() => return None,
        Frequency::Monthly if days => json!({ "type": "absoluteMonthly", "dayOfMonth": date()? }),
        Frequency::Monthly => json!({ "type": "relativeMonthly", "daysOfWeek": names(on), "index": place()? }),
        // (A date alone, or a weekday, with no month: of every month, or of the year.)
        Frequency::Yearly if rule.months.is_empty() && !(days && rule.month_days.is_empty()) => return None,
        Frequency::Yearly if days => json!({ "type": "absoluteYearly", "dayOfMonth": date()?.min(Day::month_days(2024, month)), "month": month }),
        Frequency::Yearly => json!({ "type": "relativeYearly", "daysOfWeek": names(on), "index": place()?, "month": month }),
        _ => return None,
    };
    pattern["interval"] = rule.interval.into();
    let mut range = json!({ "startDate": remote::day_text(day), "recurrenceTimeZone": zone_name(&start) });
    match (rule.count, &rule.until) {
        (None, None) => range["type"] = "noEnd".into(),
        (Some(count), None) => {
            range["type"] = "numbered".into();
            range["numberOfOccurrences"] = count.into();
        }
        (None, Some(until)) => {
            range["type"] = "endDate".into();
            range["endDate"] = remote::day_text(repeat::last_day(until, &start, &Zones::default())?).into();
        }
        (Some(_), Some(_)) => return None,
    }
    Some(json!({ "pattern": pattern, "range": range }))
}

/// `event`, of a calendar of Outlook's, as it will have it: a month without its date with it on its last day.
pub fn as_held(event: &mut Component) {
    let Some(start) = event.property("DTSTART").and_then(values::moment) else { return };
    let zones = Zones::default();
    for rule in event.properties.iter_mut().filter(|p| p.name == "RRULE") {
        let Some(repeat) = Repeat::read(&rule.value, &start, &zones).filter(|repeat| !repeat.clamped) else { continue };
        let held = Repeat { clamped: true, ..repeat };
        if !held.same(&repeat, values::day_of(start.wall())) {
            rule.value = held.written(&start, &zones);
        }
    }
}

/// The zone Graph is told `moment` in (one told by no clock of its own: this PC's, which it is shown by).
fn zone_name(moment: &Moment) -> String {
    match moment {
        Moment::Zoned(_, name) => name.clone(),
        #[cfg(windows)]
        Moment::Floating(_) => super::zone::windows_zones::this_pc_name(),
        _ => "UTC".to_string(),
    }
}

/// The instant `moment` is (a day: its midnight in UTC, as Graph takes an event of days told in UTC).
fn instant_of(moment: &Moment) -> Option<i64> {
    Some(match moment {
        Moment::Date(day) => values::wall(*day, 0),
        Moment::Utc(utc) => *utc,
        #[cfg(windows)]
        Moment::Zoned(wall, zone) => super::zone::instant(super::zone::windows_zones::named(zone)?.as_ref(), *wall),
        #[cfg(windows)]
        Moment::Floating(wall) => super::zone::instant(super::zone::windows_zones::this_pc().as_ref(), *wall),
        #[cfg(not(windows))]
        Moment::Zoned(wall, _) | Moment::Floating(wall) => *wall,
    })
}

/// The fields of `event` Glance changes, as Graph writes them (its colour is Glance's own: not among them).
fn fields(event: &Component) -> Map<String, Value> {
    let mut fields = Map::new();
    let text = |name: &str| event.text(name).unwrap_or_default();
    fields.insert("subject".into(), text("SUMMARY").into());
    fields.insert("location".into(), json!({ "displayName": text("LOCATION") }));
    // (Its notes: never changed in Glance, sent with an event made anew.)
    if let Some(html) = event.text("X-ALT-DESC").filter(|html| !html.is_empty()) {
        fields.insert("body".into(), json!({ "contentType": "html", "content": html }));
    } else if let Some(note) = event.text("DESCRIPTION").filter(|note| !note.is_empty()) {
        fields.insert("body".into(), json!({ "contentType": "text", "content": note }));
    }
    let start = event.property("DTSTART").and_then(values::moment);
    let end = event.property("DTEND").and_then(values::moment);
    if let Some(start) = &start {
        fields.insert("isAllDay".into(), start.is_date().into());
    }
    // (A series comes by a clock: its times told by it, not as instants.)
    if let Some(recurrence) = recurrence(event).filter(|_| event.property("RECURRENCE-ID").is_none()) {
        fields.insert("recurrence".into(), recurrence);
        for (name, moment) in [("start", start), ("end", end)] {
            if let Some(moment) = moment {
                fields.insert(name.into(), json!({ "dateTime": remote::wall_text(moment.wall()), "timeZone": zone_name(&moment) }));
            }
        }
        return fields;
    }
    for (name, moment) in [("start", start), ("end", end)] {
        if let Some(utc) = moment.as_ref().and_then(instant_of) {
            fields.insert(name.into(), json!({ "dateTime": remote::wall_text(utc), "timeZone": "UTC" }));
        }
    }
    fields
}

/// The fields `after` changes of `before` (all of them, where it is new).
pub fn patch(before: Option<&Component>, after: &Component) -> Value {
    let repeats = |event: &Component| event.property("RRULE").is_some();
    let no_longer = before.is_some_and(repeats) && !repeats(after);
    let after = fields(after);
    let Some(before) = before.map(fields) else { return Value::Object(after) };
    // (When a series is and how it repeats go together. No longer one: how it repeated emptied.)
    let timed = ["start", "end", "isAllDay", "recurrence"];
    let series = after.contains_key("recurrence") && timed.iter().any(|name| before.get(*name) != after.get(*name));
    let mut changed: Map<String, Value> = after.into_iter().filter(|(name, value)| before.get(name) != Some(value) || (series && timed.contains(&name.as_str()))).collect();
    if no_longer {
        changed.insert("recurrence".into(), Value::Null);
    }
    Value::Object(changed)
}

/// Whether Outlook makes the times of the series `before` anew as it is changed to `after` (when it is, or how it
/// repeats): what was changed of single times, or taken out, it lets go of then, and is to be sent again.
pub fn made_anew(before: &Component, after: &Component) -> bool {
    patch(Some(before), after).as_object().is_some_and(|fields| ["start", "end", "recurrence"].iter().any(|name| fields.contains_key(*name)))
}

/// The id of the time of the series `uid` that was to come at `at`, asked of Graph (none where there is no such time).
fn time_id(token: &str, uid: &str, at: &Moment) -> Result<Option<String>, Failure> {
    let Some(utc) = instant_of(at) else { return Ok(None) };
    let around = |by: i64| super::oauth::escaped(&remote::utc_text(utc + by * values::DAY));
    let mut url = format!("{API}/me/events/{}/instances?startDateTime={}&endDateTime={}&$top=50", super::oauth::escaped(uid), around(-1), around(2));
    let zones = Zones::default();
    let slot = events::slot_of(at, &zones);
    loop {
        let (_, json) = match remote::call(token, &Call { method: "GET", url: &url, json: None, headers: &[("Prefer", PREFER)] }) {
            Err(Failure::Refused(404) | Failure::Gone) => return Ok(None),
            answered => answered?,
        };
        for event in json.get("value").and_then(Value::as_array).into_iter().flatten() {
            let found = slot_of_time(event, at.is_date(), &zone_name(at), &zones).and_then(|at| events::slot_of(&at, &zones));
            if found.is_some() && found == slot {
                return Ok(remote::text(event, "id").map(str::to_string));
            }
        }
        match remote::text(&json, "@odata.nextLink").filter(|next| graphs(next)) {
            Some(next) => url = next.to_string(),
            None => return Ok(None),
        }
    }
}

/// The event `id` taken away (one gone already: as asked).
fn delete(token: &str, id: &str) -> Result<(), Failure> {
    let url = format!("{API}/me/events/{}", super::oauth::escaped(id));
    match remote::call(token, &Call { method: "DELETE", url: &url, json: None, headers: &[("Prefer", PREFER)] }) {
        Ok(_) | Err(Failure::Gone) | Err(Failure::Refused(404)) => Ok(()),
        Err(failure) => Err(failure),
    }
}

/// The times taken out of `after` that were not of `before`, or are to be taken out again as Outlook makes its times anew
/// (see `made_anew`): each to be taken away by its own id (see `account`), after the series.
pub fn taken_since(before: Option<&Component>, after: &Component) -> Vec<Moment> {
    let out_of = |event: &Component| -> Vec<Moment> { event.all("EXDATE").flat_map(values::moments).collect() };
    let had = before.filter(|before| !made_anew(before, after)).map(out_of).unwrap_or_default();
    out_of(after).into_iter().filter(|at| !had.contains(at)).collect()
}

/// The times at `out` of the series `uid` among the events `kept` let go of, and kept of it as taken out.
pub fn let_go(kept: &mut BTreeMap<String, Value>, uid: &str, out: &[Moment]) {
    let zones = Zones::default();
    let Some(master) = kept.get(uid) else { return };
    let (name, days) = (zone_of(master), master.get("isAllDay").and_then(Value::as_bool) == Some(true));
    let slots: Vec<Slot> = out.iter().filter_map(|at| events::slot_of(at, &zones)).collect();
    let stays = |event: &Value| !slot_of_time(event, days, &name, &zones).and_then(|at| events::slot_of(&at, &zones)).is_some_and(|slot| slots.contains(&slot));
    kept.retain(|_, event| remote::text(event, "seriesMasterId") != Some(uid) || stays(event));
    let Some(Value::Object(master)) = kept.get_mut(uid) else { return };
    if let Some(Value::Array(own)) = master.get_mut(OWN_TIMES) {
        own.retain(stays);
    }
    let gone = out.iter().map(|at| Value::from(format!("OID.{uid}.{}", remote::day_text(values::day_of(at.wall())))));
    match master.get_mut(CANCELLED) {
        Some(Value::Array(cancelled)) => cancelled.extend(gone),
        _ => {
            master.insert(CANCELLED.into(), gone.collect());
        }
    }
}

/// What Graph answered a change sent to the event `uid` of the calendar `calendar` (`before` none: made anew, by `uid`
/// as its transaction, so sent again after an answer lost it is not made twice): the event as it is now (none: it was
/// taken away, or nothing of it Graph keeps changed). A time of a series (with a RECURRENCE-ID) is sent by its own id. The
/// times taken out of a series are not sent with it (see `taken_since`).
pub fn send(token: &str, calendar: &str, uid: &str, before: Option<&Component>, after: Option<&Component>) -> Result<Option<Value>, Failure> {
    let headers = [("Prefer", PREFER)];
    let changed = |id: &str, body: &Value| {
        let url = format!("{API}/me/events/{}", super::oauth::escaped(id));
        remote::call(token, &Call { method: "PATCH", url: &url, json: Some(body), headers: &headers }).map(|(_, json)| Some(json))
    };
    let empty = |body: &Value| body.as_object().is_some_and(Map::is_empty);
    if let Some(at) = after.or(before).and_then(|event| event.property("RECURRENCE-ID")).and_then(values::moment) {
        let body = after.map(|event| patch(before, event));
        if body.as_ref().is_some_and(empty) {
            return Ok(None);
        }
        let id = match after.or(before).and_then(|event| event.text("X-GLANCE-ID")) {
            Some(id) => Some(id),
            None => time_id(token, uid, &at)?,
        };
        return match (id, body) {
            (Some(id), Some(body)) => changed(&id, &body),
            (Some(id), None) => delete(token, &id).map(|()| None),
            // (No such time any more: as asked, where it was to go.)
            (None, None) => Ok(None),
            (None, Some(_)) => Err(Failure::Refused(404)),
        };
    }
    match (before, after) {
        (_, None) => delete(token, uid).map(|()| None),
        (None, Some(event)) => {
            let mut body = patch(None, event);
            body["transactionId"] = uid.into();
            let url = format!("{API}/me/calendars/{}/events", super::oauth::escaped(calendar));
            remote::call(token, &Call { method: "POST", url: &url, json: Some(&body), headers: &headers }).map(|(_, made)| Some(made))
        }
        (Some(before), Some(event)) => {
            let body = patch(Some(before), event);
            if empty(&body) { Ok(None) } else { changed(uid, &body) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A time of a series removed, of which its id alone is told, has its series read anew too.
    #[test]
    fn a_time_removed_has_its_series_read_again() {
        let kept: BTreeMap<String, Value> = [("T1".to_string(), json!({ "id": "T1", "seriesMasterId": "S" })), ("S".to_string(), json!({ "id": "S", "type": "seriesMaster" })), ("X".to_string(), json!({ "id": "X" }))].into();
        let mut changed: BTreeSet<String> = ["T1".to_string(), "X".to_string(), "new".to_string()].into();
        with_series(&mut changed, &kept);
        assert!(changed.contains("S") && changed.len() == 4);
    }

    /// A series told by no clock of its own is given Outlook by this PC's, which it is shown by, not in UTC.
    #[cfg(windows)]
    #[test]
    fn a_floating_series_keeps_its_hour() {
        let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:f\r\nDTSTART:20270104T090000\r\nDTEND:20270104T100000\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let event = crate::calendar::ics::read(text.as_bytes()).unwrap().remove(0).components.remove(0);
        let fields = fields(&event);
        let here = super::super::zone::windows_zones::this_pc_name();
        assert_eq!(fields["start"], json!({ "dateTime": "2027-01-04T09:00:00", "timeZone": here.clone() }));
        assert_eq!(fields["end"]["timeZone"], json!(here.clone()));
        assert_eq!(fields["recurrence"]["range"]["recurrenceTimeZone"], json!(here));
    }
    use crate::calendar::events::{self, Range, When};
    use crate::calendar::zone::Changes;

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    #[test]
    fn graph_s_events_are_told_in_utc_and_days_as_days() {
        let mut kept = std::collections::BTreeMap::new();
        let timed = json!({ "id": "AAMk1", "subject": "周会", "isAllDay": false, "start": { "dateTime": "2026-12-07T02:00:00.0000000", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-07T03:00:00.0000000", "timeZone": "UTC" }, "isOrganizer": false, "onlineMeeting": { "joinUrl": "https://teams.microsoft.com/l/meetup-join/19%3ameeting" }, "location": { "displayName": "A 201" } });
        let days = json!({ "id": "AAMk2", "subject": "出差", "isAllDay": true, "start": { "dateTime": "2026-12-08T00:00:00.0000000", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-10T00:00:00.0000000", "timeZone": "UTC" }, "isOrganizer": true });
        let declined = json!({ "id": "AAMk3", "subject": "x", "isAllDay": false, "start": { "dateTime": "2026-12-07T02:00:00", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-07T03:00:00", "timeZone": "UTC" }, "responseStatus": { "response": "declined" } });
        take(&mut kept, vec![timed, days, declined], true);
        let mut colours = std::collections::BTreeMap::new();
        colours.insert("AAMk2".to_string(), 10u8);
        let calendar = calendar_of(&kept, &colours, (day(2026, 11, 1), day(2027, 12, 1)));
        let zones = events::Zones::of(&calendar);
        let here = Changes::fixed(8 * 3600);
        let range = Range { from: day(2026, 12, 1), to: day(2027, 1, 1), here: &here };
        let told: Vec<events::Occurrence> = events::records(&calendar).iter().flat_map(|record| events::expand(record, &zones, &range).occurrences).collect();
        assert_eq!(told.len(), 2);
        let at = |h: i64| values::wall(day(2026, 12, 7), h * 3600);
        assert_eq!(told[0].when, When::Timed { start: at(2), end: at(3) });
        assert_eq!((told[0].title.as_str(), told[0].place.as_str()), ("周会", "A 201"));
        assert!(told[0].meeting.is_some());
        assert!(calendar.components[0].property("X-GLANCE-OTHERS").is_some());
        assert_eq!(told[1].when, When::Days { first: day(2026, 12, 8), end: day(2026, 12, 10) });
        assert_eq!(told[1].colour, Some(10));
        // Removed, it goes (one declined is kept, not shown). Read whole, what is not there goes too.
        take(&mut kept, vec![json!({ "id": "AAMk1", "@removed": { "reason": "deleted" } })], false);
        assert_eq!(kept.keys().collect::<Vec<_>>(), ["AAMk2", "AAMk3"]);
        take(&mut kept, Vec::new(), true);
        assert!(kept.is_empty());
    }

    /// An event others are invited to, one with an online meeting, one time of a series are marked so. Its notes are
    /// its body whole, sent with it made anew.
    #[test]
    fn an_event_s_guests_meeting_and_series_are_marked_and_its_body_kept_whole() {
        let start = json!({ "dateTime": "2026-12-07T02:00:00", "timeZone": "UTC" });
        let plain_event = vevent(&json!({ "id": "a", "start": start, "type": "singleInstance", "attendees": [], "body": { "contentType": "text", "content": "整段备注" }, "bodyPreview": "整段" }), None).unwrap();
        assert!(["X-GLANCE-INVITED", "X-GLANCE-MEETING", "X-GLANCE-SERIES"].iter().all(|name| plain_event.property(name).is_none()));
        assert_eq!(plain_event.text("DESCRIPTION").as_deref(), Some("整段备注"));
        assert_eq!(patch(None, &plain_event)["body"], json!({ "contentType": "text", "content": "整段备注" }));
        let bound = vevent(&json!({ "id": "b", "start": start, "type": "occurrence", "isOnlineMeeting": true, "attendees": [{ "emailAddress": { "address": "you@x" } }], "body": { "contentType": "html", "content": "<p>议程</p>" }, "bodyPreview": "议程" }), None).unwrap();
        assert!(["X-GLANCE-INVITED", "X-GLANCE-MEETING", "X-GLANCE-SERIES"].iter().all(|name| bound.property(name).is_some()));
        assert_eq!(bound.text("DESCRIPTION").as_deref(), Some("议程"));
        assert_eq!(patch(None, &bound)["body"], json!({ "contentType": "html", "content": "<p>议程</p>" }));
    }

    #[test]
    fn a_change_sends_its_times_in_utc_and_the_fields_changed_alone() {
        let event = vevent(&json!({ "id": "e", "subject": "a", "isAllDay": false, "start": { "dateTime": "2026-12-07T02:00:00", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-07T03:00:00", "timeZone": "UTC" } }), None).unwrap();
        let mut renamed = event.clone();
        crate::calendar::local::set(&mut renamed, "SUMMARY", Some(plain("SUMMARY", "b".into())));
        crate::calendar::local::set(&mut renamed, "X-GLANCE-COLOR", Some(plain("X-GLANCE-COLOR", "3".into())));
        assert_eq!(patch(Some(&event), &renamed), json!({ "subject": "b" }));
        let mut days = event.clone();
        crate::calendar::local::set(&mut days, "DTSTART", Some(values::written("DTSTART", &Moment::Date(day(2026, 12, 7)))));
        crate::calendar::local::set(&mut days, "DTEND", Some(values::written("DTEND", &Moment::Date(day(2026, 12, 8)))));
        assert_eq!(patch(Some(&event), &days), json!({ "isAllDay": true, "start": { "dateTime": "2026-12-07T00:00:00", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-08T00:00:00", "timeZone": "UTC" } }));
        assert!(graphs("https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=x") && !graphs("https://graph.microsoft.com.evil.example/x") && !graphs("http://graph.microsoft.com/x"));
    }

    /// A series of Outlook's as Graph gives it, made in Shanghai, at ten there: `recurrence` its pattern and range.
    fn master(pattern: Value, range: Value) -> Value {
        json!({ "id": "S", "type": "seriesMaster", "subject": "组会", "isAllDay": false, "originalStartTimeZone": "China Standard Time",
            "start": { "dateTime": "2026-12-07T02:00:00.0000000", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-07T03:00:00.0000000", "timeZone": "UTC" },
            "recurrence": { "pattern": pattern, "range": range } })
    }

    fn weekly() -> Value {
        master(json!({ "type": "weekly", "interval": 1, "daysOfWeek": ["monday"], "firstDayOfWeek": "sunday" }), json!({ "type": "noEnd", "startDate": "2026-12-07", "recurrenceTimeZone": "China Standard Time" }))
    }

    fn time(id: &str, d: u32) -> Value {
        json!({ "id": id, "type": "occurrence", "seriesMasterId": "S", "start": { "dateTime": format!("2026-12-{d:02}T02:00:00.0000000"), "timeZone": "UTC" }, "end": { "dateTime": format!("2026-12-{d:02}T03:00:00.0000000"), "timeZone": "UTC" } })
    }

    fn kept(events: Vec<Value>) -> BTreeMap<String, Value> {
        events.into_iter().map(|event| (event["id"].as_str().unwrap().to_string(), event)).collect()
    }

    /// The days its events come on till the end of January, on Shanghai's clock, with their titles.
    fn told_days(calendar: &Component) -> Vec<(Day, String)> {
        let zones = Zones::of(calendar);
        let here = Changes::fixed(8 * 3600);
        let range = Range { from: day(2026, 12, 1), to: day(2027, 2, 1), here: &here };
        let mut all: Vec<events::Occurrence> = events::records(calendar).iter().flat_map(|record| events::expand(record, &zones, &range).occurrences).collect();
        all.sort_by_key(|one| events::sort_key(&one.when, &here));
        all.into_iter()
            .map(|one| match one.when {
                When::Timed { start, .. } => (values::day_of(start + 8 * 3600), one.title),
                When::Days { first, .. } => (first, one.title),
                When::Floating { start, .. } => (values::day_of(start), one.title),
            })
            .collect()
    }

    /// A series is one event by its rule: the time Graph does not give within the window taken out of it, the one
    /// changed its exception, one coloured in Glance too, those past the window as its rule has them.
    #[test]
    fn a_series_is_told_by_its_rule_with_its_own_times() {
        let moved = json!({ "id": "x", "type": "exception", "seriesMasterId": "S", "subject": "组会改期", "isAllDay": false, "originalStart": "2026-12-21T02:00:00Z", "start": { "dateTime": "2026-12-22T06:00:00.0000000", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-22T07:00:00.0000000", "timeZone": "UTC" } });
        let events = kept(vec![weekly(), time("a", 7), time("c", 28), moved]);
        let at = Moment::Utc(values::wall(day(2026, 12, 28), 2 * 3600));
        let colours = BTreeMap::from([("S".to_string(), 2u8), (colour_key("S", &at), 11u8)]);
        let calendar = calendar_of(&events, &colours, (day(2026, 11, 1), day(2027, 1, 2)));
        let is = |d: Day, title: &str| (d, title.to_string());
        let titled: Vec<(Day, String)> = told_days(&calendar);
        assert_eq!(titled, [is(day(2026, 12, 7), "组会"), is(day(2026, 12, 22), "组会改期"), is(day(2026, 12, 28), "组会"), is(day(2027, 1, 4), "组会"), is(day(2027, 1, 11), "组会"), is(day(2027, 1, 18), "组会"), is(day(2027, 1, 25), "组会")]);
        assert_eq!(calendar.components.len(), 3, "one series, one changed, one coloured");
        let series = &calendar.components[0];
        assert_eq!(series.property("DTSTART").unwrap().parameter("TZID"), Some("Asia/Shanghai"));
        assert_eq!(taken_out(series), ["20261214T020000Z"]);
        let colour = |n: usize| calendar.components[n].text("X-GLANCE-COLOR");
        let of = |title: &str| calendar.components[1..].iter().position(|c| c.text("SUMMARY").as_deref() == Some(title)).unwrap() + 1;
        assert_eq!((colour(0), colour(of("组会改期")), colour(of("组会"))), (Some("2".into()), Some("2".into()), Some("11".into())));
        // Its series not kept yet: each time alone, as it was given.
        assert_eq!(calendar_of(&kept(vec![time("a", 7), time("b", 14)]), &colours, (day(2026, 11, 1), day(2027, 1, 2))).components.len(), 2);
        // Told with the series: a time changed and one taken out past the window, there as they are. Its title changed,
        // they are kept.
        let mut far = weekly();
        far[OWN_TIMES] = json!([{ "id": "z", "subject": "年会", "isAllDay": false, "originalStart": "2027-01-18T02:00:00Z", "start": { "dateTime": "2027-01-19T02:00:00", "timeZone": "UTC" }, "end": { "dateTime": "2027-01-19T03:00:00", "timeZone": "UTC" }, "type": "exception", "seriesMasterId": "S" }]);
        far[CANCELLED] = json!(["OID.S.2027-01-11"]);
        let mut events = kept(vec![far, time("a", 7), time("b", 14), time("c", 21), time("d", 28)]);
        take(&mut events, vec![weekly()], false);
        let on = |events: &BTreeMap<String, Value>| told_days(&calendar_of(events, &BTreeMap::new(), (day(2026, 11, 1), day(2027, 1, 2))));
        assert_eq!(on(&events)[4..], [is(day(2027, 1, 4), "组会"), is(day(2027, 1, 19), "年会"), is(day(2027, 1, 25), "组会")]);
        // Taken out in Glance and sent: gone alone, in the window and past it, the others as they are.
        let at = |d: Day| Moment::Zoned(values::wall(d, 10 * 3600), "Asia/Shanghai".into());
        let_go(&mut events, "S", &[at(day(2026, 12, 14)), at(day(2027, 1, 18)), at(day(2027, 1, 25))]);
        assert_eq!(on(&events), [is(day(2026, 12, 7), "组会"), is(day(2026, 12, 21), "组会"), is(day(2026, 12, 28), "组会"), is(day(2027, 1, 4), "组会")]);
        // Its first time later than the day its pattern is told from: its count from that on.
        let late = master(json!({ "type": "weekly", "interval": 1, "daysOfWeek": ["wednesday"], "firstDayOfWeek": "sunday" }), json!({ "type": "numbered", "startDate": "2026-12-07", "numberOfOccurrences": 3 }));
        let days: Vec<u32> = on(&kept(vec![late, time("a", 9), time("b", 16), time("c", 23)])).into_iter().map(|(d, _)| d.day).collect();
        assert_eq!(days, [9, 16, 23]);
        // Changed in Glance and not read again: by its rule, but for what was taken out.
        let mut sent = weekly();
        sent[OUT] = json!(["20261214T020000Z"]);
        assert_eq!(told_days(&calendar_of(&kept(vec![sent]), &BTreeMap::new(), (day(2026, 11, 1), day(2027, 1, 2))))[..2], [is(day(2026, 12, 7), "组会"), is(day(2026, 12, 21), "组会")]);
    }

    /// Whole days, their times told as midnights of UTC or of where the series was made.
    #[test]
    fn a_series_of_whole_days_keeps_its_days() {
        let mut master = master(json!({ "type": "daily", "interval": 2 }), json!({ "type": "numbered", "startDate": "2026-12-07", "numberOfOccurrences": 4 }));
        master["isAllDay"] = true.into();
        master["start"]["dateTime"] = "2026-12-07T00:00:00.0000000".into();
        master["end"]["dateTime"] = "2026-12-08T00:00:00.0000000".into();
        let of = |id: &str, d: u32| json!({ "id": id, "type": "occurrence", "seriesMasterId": "S", "start": { "dateTime": format!("2026-12-{d:02}T00:00:00.0000000"), "timeZone": "UTC" } });
        for original in ["2026-12-11T00:00:00Z", "2026-12-10T16:00:00Z"] {
            let named = json!({ "id": "x", "type": "exception", "seriesMasterId": "S", "subject": "休", "isAllDay": true, "originalStart": original, "start": { "dateTime": "2026-12-11T00:00:00", "timeZone": "UTC" }, "end": { "dateTime": "2026-12-12T00:00:00", "timeZone": "UTC" } });
            let calendar = calendar_of(&kept(vec![master.clone(), of("a", 7), of("b", 9), of("c", 13), named]), &BTreeMap::new(), (day(2026, 11, 1), day(2027, 1, 2)));
            let days: Vec<(u32, String)> = told_days(&calendar).into_iter().map(|(d, title)| (d.day, title)).collect();
            assert_eq!(days, [(7, "组会".into()), (9, "组会".into()), (11, "休".into()), (13, "组会".into())], "{original}");
        }
    }

    /// Every pattern Graph has is read as a rule, and those that can be set in Glance sent back as they came.
    #[test]
    fn patterns_are_read_and_sent_as_they_came() {
        let zones = Zones::default();
        let start = |d: Day| Moment::Zoned(values::wall(d, 10 * 3600), "Asia/Shanghai".into());
        let event = |start: &Moment, rule: String| Component { name: "VEVENT".into(), properties: vec![values::written("DTSTART", start), plain("RRULE", rule)], components: Vec::new() };
        let last = day(2026, 12, 31);
        for (first, pattern) in [
            (last, json!({ "type": "daily", "interval": 3 })),
            (last, json!({ "type": "weekly", "interval": 2, "daysOfWeek": ["monday", "thursday"], "firstDayOfWeek": "sunday" })),
            (last, json!({ "type": "absoluteMonthly", "interval": 1, "dayOfMonth": 31 })),
            (day(2026, 12, 15), json!({ "type": "absoluteMonthly", "interval": 1, "dayOfMonth": 15 })),
            (day(2026, 12, 23), json!({ "type": "relativeMonthly", "interval": 1, "daysOfWeek": ["wednesday"], "index": "fourth" })),
            (last, json!({ "type": "relativeMonthly", "interval": 2, "daysOfWeek": ["thursday"], "index": "last" })),
            (last, json!({ "type": "absoluteYearly", "interval": 1, "dayOfMonth": 31, "month": 12 })),
            // (The last working day of a month, the second weekend day of a February, and the 30th, begun on a shorter
            // month's last day.)
            (last, json!({ "type": "relativeMonthly", "interval": 1, "daysOfWeek": ["monday", "tuesday", "wednesday", "thursday", "friday"], "index": "last" })),
            (day(2026, 2, 8), json!({ "type": "relativeYearly", "interval": 1, "daysOfWeek": ["saturday", "sunday"], "index": "third", "month": 2 })),
            (day(2027, 2, 28), json!({ "type": "absoluteMonthly", "interval": 1, "dayOfMonth": 30 })),
        ] {
            for range in [json!({ "type": "noEnd" }), json!({ "type": "numbered", "numberOfOccurrences": 5 }), json!({ "type": "endDate", "endDate": "2027-06-30" })] {
                let mut range = range;
                range["startDate"] = remote::day_text(first).into();
                range["recurrenceTimeZone"] = "Asia/Shanghai".into();
                let given = json!({ "pattern": pattern, "range": range });
                let rule = rule_of(&given, &start(first), &zones).unwrap();
                assert_eq!(recurrence(&event(&start(first), rule.clone())), Some(given), "{rule}");
            }
        }
        // The last working day of a month, by all of them and which.
        let working = json!({ "pattern": { "type": "relativeMonthly", "interval": 1, "daysOfWeek": ["monday", "tuesday", "wednesday", "thursday", "friday"], "index": "last" }, "range": { "type": "noEnd" } });
        let rule = rule_of(&working, &start(last), &zones).unwrap();
        assert_eq!(rule, "FREQ=MONTHLY;INTERVAL=1;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1");
        // Two rules, or one with times taken from it by another, are none of Graph's, nor one begun on another day.
        let mut two = event(&start(last), rule.clone());
        two.properties.push(plain("RRULE", "FREQ=DAILY".into()));
        assert_eq!(recurrence(&two), None);
        assert_eq!(recurrence(&event(&start(last.plus(-1)), rule)), None);
        // The 31st as Google and iCalendar have it, months without it passed over: not one of Outlook's.
        assert_eq!(recurrence(&event(&start(last), "FREQ=MONTHLY;BYMONTHDAY=31".into())), None);
        assert_eq!(rule_of(&json!({ "pattern": { "type": "lunar" }, "range": { "type": "noEnd" } }), &start(last), &zones), None);
    }

    /// A change to a series sends when it is with how it repeats, by its clock, a title alone its title.
    #[test]
    fn a_series_changed_sends_its_times_by_its_clock() {
        let calendar = calendar_of(&kept(vec![weekly()]), &BTreeMap::new(), (day(2026, 11, 1), day(2027, 1, 2)));
        let series = calendar.components[0].clone();
        let mut titled = series.clone();
        local::set(&mut titled, "SUMMARY", Some(plain("SUMMARY", "例会".into())));
        assert_eq!(patch(Some(&series), &titled), json!({ "subject": "例会" }));
        assert!(!made_anew(&series, &titled));
        let mut two = series.clone();
        local::set(&mut two, "RRULE", Some(plain("RRULE", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO".into())));
        let sent = patch(Some(&series), &two);
        assert_eq!(sent["recurrence"]["pattern"]["interval"], json!(2));
        assert_eq!(sent["start"], json!({ "dateTime": "2026-12-07T10:00:00", "timeZone": "Asia/Shanghai" }));
        assert!(made_anew(&series, &two) && sent.get("subject").is_none());
        let mut once = series.clone();
        local::set(&mut once, "RRULE", None);
        let sent = patch(Some(&series), &once);
        assert_eq!(sent["recurrence"], Value::Null);
        assert_eq!(sent["start"], json!({ "dateTime": "2026-12-07T02:00:00", "timeZone": "UTC" }));
        assert!(patch(Some(&once), &series)["recurrence"].is_object());
    }
}
