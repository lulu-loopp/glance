//! Google Calendar (its API v3): an account's calendars, their events read and kept up to date (a full reading within
//! a window of days, then only what changed, by the sync token Google gives), and a change made in Glance sent back.
//!
//! An event is kept as Google gives it (its JSON) and told to the rest of Glance as iCalendar has it (a VEVENT): a
//! repeating one with its rules (Google writes them as iCalendar lines), its changed times as exceptions
//! (RECURRENCE-ID), a time taken out as a cancelled exception (Google's way), so all of it is told by `events` alone.

use serde_json::{json, Map, Value};

use super::ics::{self, Component, Property};
use super::remote::{self, Call, Failure};
use super::values::{self, Moment};
use crate::todo::Day;

const API: &str = "https://www.googleapis.com/calendar/v3";

/// A calendar of the account: its id, name, colour, whether it is the account's own (primary) one, and whether events
/// may be written to it (the user owns it, or may write it).
#[derive(Clone, PartialEq, Debug)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub colour: u32,
    pub primary: bool,
    pub writable: bool,
}

/// The region whose public holidays a calendar of Google's is (one of those Google offers, as "Holidays in the United
/// States"), by its id: `en.usa#holiday@group.v.calendar.google.com` (and `en.usa.official#holiday@…`) is `usa`'s.
pub fn holidays_of(id: &str) -> Option<&str> {
    let named = id.strip_suffix("#holiday@group.v.calendar.google.com")?;
    named.split('.').nth(1).filter(|region| !region.is_empty())
}

/// The account's calendars, as its calendar list has them (hidden ones left out, as Google's own page leaves them).
pub fn calendars(token: &str) -> Result<Vec<Listed>, Failure> {
    let mut listed = Vec::new();
    let mut page: Option<String> = None;
    loop {
        let url = match &page {
            Some(page) => format!("{API}/users/me/calendarList?maxResults=250&pageToken={}", super::oauth::escaped(page)),
            None => format!("{API}/users/me/calendarList?maxResults=250"),
        };
        let (_, json) = remote::call(token, &Call::get(&url))?;
        // (A list with no items is no list: the server failed, nothing taken from it.)
        for item in json.get("items").and_then(Value::as_array).ok_or(Failure::Server(200))? {
            if item.get("hidden").and_then(Value::as_bool) == Some(true) || item.get("deleted").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(id) = remote::text(item, "id") else { continue };
            let name = remote::text(item, "summaryOverride").or_else(|| remote::text(item, "summary")).unwrap_or(id);
            let colour = remote::text(item, "backgroundColor").and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()).unwrap_or(0x4ea1ff);
            let access = remote::text(item, "accessRole").unwrap_or_default();
            listed.push(Listed { id: id.to_string(), name: name.to_string(), colour, primary: item.get("primary").and_then(Value::as_bool) == Some(true), writable: matches!(access, "owner" | "writer") });
        }
        match remote::text(&json, "nextPageToken") {
            Some(next) => page = Some(next.to_string()),
            None => return Ok(listed),
        }
    }
}

/// What a reading of a calendar's events found: the events changed (or all of them, read whole), and the cursor the
/// next reading goes on from.
pub struct Read {
    pub events: Vec<Value>,
    pub cursor: String,
}

/// The events of the calendar `id` changed since `cursor`, else (none) all of those from `from` up to `to`: repeating
/// ones as their series (with their exceptions), cancelled ones too (a time taken out is one).
pub fn read(token: &str, id: &str, cursor: Option<&str>, from: Day, to: Day) -> Result<Read, Failure> {
    let base = format!("{API}/calendars/{}/events?maxResults=2500&showDeleted=true&singleEvents=false", super::oauth::escaped(id));
    let first = match cursor {
        Some(cursor) => format!("{base}&syncToken={}", super::oauth::escaped(cursor)),
        None => format!("{base}&timeMin={}&timeMax={}", super::oauth::escaped(&format!("{}T00:00:00Z", remote::day_text(from))), super::oauth::escaped(&format!("{}T00:00:00Z", remote::day_text(to)))),
    };
    let mut events = Vec::new();
    let mut url = first;
    loop {
        let (_, json) = remote::call(token, &Call::get(&url))?;
        events.extend(json.get("items").and_then(Value::as_array).ok_or(Failure::Server(200))?.iter().cloned());
        if let Some(next) = remote::text(&json, "nextPageToken") {
            url = match cursor {
                Some(cursor) => format!("{base}&syncToken={}&pageToken={}", super::oauth::escaped(cursor), super::oauth::escaped(next)),
                None => format!("{}&pageToken={}", url.split("&pageToken=").next().unwrap_or(&url), super::oauth::escaped(next)),
            };
            continue;
        }
        let cursor = remote::text(&json, "nextSyncToken").ok_or(Failure::Refused(200))?;
        return Ok(Read { events, cursor: cursor.to_string() });
    }
}

/// The events kept of a calendar, `changed` taken in: a cancelled one taken away (a series with its exceptions), a
/// cancelled time of a series kept as one (it takes that time out), the others in place of what was kept of them.
pub fn take(kept: &mut std::collections::BTreeMap<String, Value>, changed: Vec<Value>) {
    for event in changed {
        let Some(id) = remote::text(&event, "id").map(str::to_string) else { continue };
        let cancelled = remote::text(&event, "status") == Some("cancelled");
        if cancelled && event.get("recurringEventId").is_none() {
            kept.remove(&id);
            kept.retain(|_, other| remote::text(other, "recurringEventId") != Some(id.as_str()));
            continue;
        }
        kept.insert(id, event);
    }
}

/// A time as Google writes one (`{date}` or `{dateTime, timeZone}`) as iCalendar's.
fn moment(time: &Value) -> Option<Moment> {
    if let Some(day) = remote::text(time, "date") {
        return remote::day_of(day).map(Moment::Date);
    }
    remote::moment_of(remote::text(time, "dateTime")?, remote::text(time, "timeZone"))
}

fn plain(name: &str, value: String) -> Property {
    Property { name: name.into(), parameters: Vec::new(), value }
}

/// The properties written in `line`s of iCalendar (as Google's `recurrence` holds them).
fn lines_read(lines: &[Value]) -> Vec<Property> {
    let text: String = lines.iter().filter_map(Value::as_str).map(|line| format!("{line}\r\n")).collect();
    let wrapped = format!("BEGIN:VEVENT\r\n{text}END:VEVENT\r\n");
    ics::read(wrapped.as_bytes()).ok().and_then(|mut read| read.pop()).map(|event| event.properties).unwrap_or_default()
}

/// Whether the user is not the event's organizer: a meeting of another's (or one Google made, a birthday): shown, its
/// times not changed here.
fn of_another(event: &Value) -> bool {
    let organizer_is_this_calendar = event.get("organizer").is_none_or(|organizer| organizer.get("self").and_then(Value::as_bool) == Some(true));
    let kind = remote::text(event, "eventType").unwrap_or("default");
    !organizer_is_this_calendar || kind != "default"
}

/// Whether anyone but the user is invited to the event (a person, a room).
fn invites_others(event: &Value) -> bool {
    event.get("attendees").and_then(Value::as_array).into_iter().flatten().any(|attendee| attendee.get("self").and_then(Value::as_bool) != Some(true))
}

/// Whether the user declined the event (not shown, nor told of).
fn declined(event: &Value) -> bool {
    event.get("attendees").and_then(Value::as_array).into_iter().flatten().any(|attendee| attendee.get("self").and_then(Value::as_bool) == Some(true) && remote::text(attendee, "responseStatus") == Some("declined"))
}

/// The event Google gives as `event` as iCalendar has it (none where it is no event to be shown).
pub fn vevent(event: &Value) -> Option<Component> {
    let id = remote::text(event, "id")?;
    let cancelled = remote::text(event, "status") == Some("cancelled");
    let series = remote::text(event, "recurringEventId");
    let mut properties = Vec::new();
    // An exception is its series', by the time it was to come.
    match series {
        Some(series) => {
            properties.push(plain("UID", series.into()));
            properties.push(values::written("RECURRENCE-ID", &moment(event.get("originalStartTime")?)?));
            properties.push(plain("X-GLANCE-ID", id.into()));
        }
        None => properties.push(plain("UID", id.into())),
    }
    // (A time of a series declined alone: as a time taken out of it, for the user.)
    if cancelled || (series.is_some() && declined(event)) {
        // (A time taken out of its series.)
        series?;
        properties.push(plain("STATUS", "CANCELLED".into()));
        properties.push(values::written("DTSTART", &moment(event.get("originalStartTime")?)?));
        return Some(Component { name: "VEVENT".into(), properties, components: Vec::new() });
    }
    if declined(event) {
        return None;
    }
    properties.push(values::written("DTSTART", &moment(event.get("start")?)?));
    if let Some(end) = event.get("end").and_then(moment) {
        properties.push(values::written("DTEND", &end));
    }
    for (name, field) in [("SUMMARY", "summary"), ("LOCATION", "location"), ("DESCRIPTION", "description")] {
        if let Some(text) = remote::text(event, field).filter(|text| !text.is_empty()) {
            properties.push(plain(name, ics::text_written(text)));
        }
    }
    if let Some(link) = remote::text(event, "hangoutLink") {
        properties.push(plain("X-GOOGLE-CONFERENCE", ics::text_written(link)));
    }
    let video = event.pointer("/conferenceData/entryPoints").and_then(Value::as_array).into_iter().flatten().find(|entry| remote::text(entry, "entryPointType") == Some("video"));
    if let Some(uri) = video.and_then(|entry| remote::text(entry, "uri")) {
        properties.push(plain("URL", uri.into()));
    }
    if let Some(colour) = remote::text(event, "colorId") {
        properties.push(plain("X-GLANCE-COLOR", colour.into()));
    }
    if remote::text(event, "status") == Some("tentative") {
        properties.push(plain("STATUS", "TENTATIVE".into()));
    }
    if of_another(event) {
        properties.push(plain("X-GLANCE-OTHERS", "TRUE".into()));
    }
    // (Bound to its account: others invited to it, a meeting made for it.)
    if invites_others(event) {
        properties.push(plain("X-GLANCE-INVITED", "TRUE".into()));
    }
    if event.get("conferenceData").is_some() || event.get("hangoutLink").is_some() {
        properties.push(plain("X-GLANCE-MEETING", "TRUE".into()));
    }
    if series.is_none() {
        if let Some(lines) = event.get("recurrence").and_then(Value::as_array) {
            properties.extend(lines_read(lines).into_iter().filter(|p| matches!(p.name.as_str(), "RRULE" | "RDATE" | "EXDATE" | "EXRULE")));
        }
    }
    Some(Component { name: "VEVENT".into(), properties, components: Vec::new() })
}

/// A calendar's events as iCalendar has them.
pub fn calendar_of(events: &std::collections::BTreeMap<String, Value>) -> Component {
    Component { name: "VCALENDAR".into(), properties: vec![plain("VERSION", "2.0".into())], components: events.values().filter_map(vevent).collect() }
}

/// A time as Google takes one: a day, else a zone's time with its zone (this PC's for a floating one), else UTC. The
/// members of the other kind are written empty, so that a patch turning a day into a time (or a time into a day)
/// takes away what the event had of the other (Google merges a patch's objects into the event's).
fn time_of(moment: &Moment) -> Value {
    match moment {
        Moment::Date(day) => json!({ "date": remote::day_text(*day), "dateTime": null, "timeZone": null }),
        Moment::Zoned(wall, zone) => json!({ "date": null, "dateTime": remote::wall_text(*wall), "timeZone": zone }),
        Moment::Utc(utc) => json!({ "date": null, "dateTime": remote::utc_text(*utc), "timeZone": "UTC" }),
        #[cfg(windows)]
        Moment::Floating(wall) => json!({ "date": null, "dateTime": remote::wall_text(*wall), "timeZone": super::zone::windows_zones::this_pc_name() }),
        #[cfg(not(windows))]
        Moment::Floating(wall) => json!({ "date": null, "dateTime": remote::wall_text(*wall), "timeZone": null }),
    }
}

/// `body` without its empty members (a new event has nothing to take away).
fn without_empty(body: Value) -> Value {
    match body {
        Value::Object(map) => Value::Object(map.into_iter().filter(|(_, value)| !value.is_null()).map(|(name, value)| (name, without_empty(value))).collect()),
        other => other,
    }
}

/// The fields of `event` Glance changes, as Google writes them (its rules, where it is a series).
fn fields(event: &Component) -> Map<String, Value> {
    let mut fields = Map::new();
    let text = |name: &str| event.text(name).unwrap_or_default();
    fields.insert("summary".into(), text("SUMMARY").into());
    fields.insert("location".into(), text("LOCATION").into());
    // (Its notes, as written in HTML where they were so: never changed in Glance, sent with an event made anew.)
    if let Some(note) = event.text("X-ALT-DESC").or_else(|| event.text("DESCRIPTION")).filter(|note| !note.is_empty()) {
        fields.insert("description".into(), note.into());
    }
    fields.insert("colorId".into(), event.property("X-GLANCE-COLOR").map_or(Value::Null, |p| p.value.trim().into()));
    if let Some(start) = event.property("DTSTART").and_then(values::moment) {
        fields.insert("start".into(), time_of(&start));
    }
    if let Some(end) = event.property("DTEND").and_then(values::moment) {
        fields.insert("end".into(), time_of(&end));
    }
    if event.property("RECURRENCE-ID").is_none() {
        let rules: Vec<Value> = event.properties.iter().filter(|p| matches!(p.name.as_str(), "RRULE" | "RDATE" | "EXDATE" | "EXRULE")).map(|p| ics::line(p).into()).collect();
        if !rules.is_empty() {
            fields.insert("recurrence".into(), rules.into());
        }
    }
    fields
}

/// The fields `after` changes of `before` (all of them, where it is new).
pub fn patch(before: Option<&Component>, after: &Component) -> Value {
    let after = fields(after);
    let Some(before) = before.map(fields) else { return Value::Object(after) };
    let rules_gone = before.contains_key("recurrence") && !after.contains_key("recurrence");
    // (Made to repeat, or to repeat otherwise: when it is goes with it, the zone it comes by named.)
    let with_times = after.get("recurrence").is_some_and(|rules| before.get("recurrence") != Some(rules));
    let mut changed: Map<String, Value> = after.into_iter().filter(|(name, value)| before.get(name) != Some(value) || (with_times && matches!(name.as_str(), "start" | "end"))).collect();
    // (Rules taken away: the field emptied.)
    if rules_gone {
        changed.insert("recurrence".into(), Value::Array(Vec::new()));
    }
    Value::Object(changed)
}

/// The id Google knows the time of a series `uid` at `recurrence` (a RECURRENCE-ID) by: its exception's own where
/// Google gave one, else as Google makes them (the series' id, and when it was to come in UTC, or its day).
fn instance_id(event: &Component, uid: &str) -> Option<String> {
    if let Some(own) = event.text("X-GLANCE-ID") {
        return Some(own);
    }
    let recurrence = values::moment(event.property("RECURRENCE-ID")?)?;
    Some(match recurrence {
        Moment::Date(day) => format!("{uid}_{:04}{:02}{:02}", day.year, day.month, day.day),
        other => {
            #[cfg(windows)]
            let utc = match &other {
                Moment::Zoned(wall, zone) => super::zone::instant(super::zone::windows_zones::named(zone)?.as_ref(), *wall),
                Moment::Floating(wall) => super::zone::instant(super::zone::windows_zones::this_pc().as_ref(), *wall),
                Moment::Utc(utc) => *utc,
                Moment::Date(_) => unreachable!(),
            };
            #[cfg(not(windows))]
            let utc = other.wall();
            format!("{uid}_{}", values::written("RECURRENCE-ID", &Moment::Utc(utc)).value)
        }
    })
}

/// What Google answered a change sent: the event as it is now (none: it was taken away).
pub fn send(token: &str, calendar: &str, uid: &str, before: Option<&Component>, after: Option<&Component>) -> Result<Option<Value>, Failure> {
    let calendar = super::oauth::escaped(calendar);
    let exception = after.or(before).is_some_and(|event| event.property("RECURRENCE-ID").is_some());
    let id = match (exception, after.or(before)) {
        (true, Some(event)) => instance_id(event, uid).ok_or(Failure::Refused(0))?,
        _ => uid.to_string(),
    };
    let with_attendees = after.or(before).is_some_and(|event| event.property("X-GLANCE-OTHERS").is_none());
    let notify = if with_attendees { "?sendUpdates=all" } else { "" };
    let url = format!("{API}/calendars/{calendar}/events/{}{notify}", super::oauth::escaped(&id));
    match (before, after) {
        (_, None) => match remote::call(token, &Call { method: "DELETE", url: &url, json: None, headers: &[] }) {
            // (Taken away already: as asked.)
            Ok(_) | Err(Failure::Gone) | Err(Failure::Refused(404)) => Ok(None),
            Err(failure) => Err(failure),
        },
        // A new event, by its own id: sent again after an answer lost, it is not made twice (Google answers 409).
        (None, Some(event)) if !exception => {
            let mut body = without_empty(patch(None, event));
            body["id"] = uid.into();
            let url = format!("{API}/calendars/{calendar}/events{notify}");
            match remote::call(token, &Call { method: "POST", url: &url, json: Some(&body), headers: &[] }) {
                Ok((_, json)) => Ok(Some(json)),
                Err(Failure::Refused(409)) => Ok(None),
                Err(failure) => Err(failure),
            }
        }
        (before, Some(event)) => {
            let body = patch(before, event);
            if body.as_object().is_some_and(Map::is_empty) {
                return Ok(None);
            }
            remote::call(token, &Call { method: "PATCH", url: &url, json: Some(&body), headers: &[] }).map(|(_, json)| Some(json))
        }
    }
}

/// The event `uid` (a series, with its times) moved from the calendar `calendar` to `to`, of the same account: kept as
/// it is, its id and those invited (who are not told: nothing of the event changed for them). What Google answered:
/// the event as it is now (none: it was gone).
pub fn move_event(token: &str, calendar: &str, uid: &str, to: &str) -> Result<Option<Value>, Failure> {
    let url = format!("{API}/calendars/{}/events/{}/move?destination={}&sendUpdates=none", super::oauth::escaped(calendar), super::oauth::escaped(uid), super::oauth::escaped(to));
    match remote::call(token, &Call { method: "POST", url: &url, json: None, headers: &[] }) {
        Ok((_, json)) => Ok(Some(json)),
        Err(Failure::Gone) | Err(Failure::Refused(404)) => Ok(None),
        Err(failure) => Err(failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Google's holiday calendars are told by their ids, in whatever language they are named.
    #[test]
    fn a_holiday_calendar_is_told_by_its_id() {
        assert_eq!(holidays_of("en.usa#holiday@group.v.calendar.google.com"), Some("usa"));
        assert_eq!(holidays_of("zh-cn.usa#holiday@group.v.calendar.google.com"), Some("usa"));
        assert_eq!(holidays_of("en.usa.official#holiday@group.v.calendar.google.com"), Some("usa"));
        assert_eq!(holidays_of("zh-cn.china#holiday@group.v.calendar.google.com"), Some("china"));
        assert_eq!(holidays_of("someone@gmail.com"), None);
        assert_eq!(holidays_of("addressbook#contacts@group.v.calendar.google.com"), None);
    }
    use crate::calendar::events::{self, Range, When};
    use crate::calendar::zone::Changes;

    /// An event others are invited to (not the user alone), or one a meeting was made for, is marked so: it is bound to
    /// its account. Its notes are sent with it made anew.
    #[test]
    fn an_event_s_guests_and_meeting_are_marked_and_its_notes_sent_made_anew() {
        let at = json!({ "dateTime": "2026-12-07T10:00:00+08:00", "timeZone": "Asia/Shanghai" });
        let alone = vevent(&json!({ "id": "a", "start": at, "attendees": [{ "email": "me@x", "self": true, "organizer": true }] })).unwrap();
        let guests = vevent(&json!({ "id": "b", "start": at, "attendees": [{ "email": "me@x", "self": true }, { "email": "you@x" }] })).unwrap();
        let meet = vevent(&json!({ "id": "c", "start": at, "hangoutLink": "https://meet.google.com/abc-defg-hij", "description": "带上\n报告" })).unwrap();
        assert!(alone.property("X-GLANCE-INVITED").is_none() && alone.property("X-GLANCE-MEETING").is_none());
        assert!(guests.property("X-GLANCE-INVITED").is_some() && guests.property("X-GLANCE-MEETING").is_none());
        assert!(meet.property("X-GLANCE-MEETING").is_some());
        assert_eq!(patch(None, &meet)["description"], json!("带上\n报告"));
        assert!(patch(Some(&meet), &meet).as_object().unwrap().is_empty());
    }

    fn day(y: i32, m: u32, d: u32) -> Day {
        Day::of(y, m, d).unwrap()
    }

    fn occurrences(events: Vec<Value>, from: Day, to: Day) -> Vec<events::Occurrence> {
        let mut kept = std::collections::BTreeMap::new();
        take(&mut kept, events);
        let calendar = calendar_of(&kept);
        let zones = events::Zones::of(&calendar);
        let here = Changes::fixed(8 * 3600);
        let range = Range { from, to, here: &here };
        events::records(&calendar).iter().flat_map(|record| events::expand(record, &zones, &range).occurrences).collect()
    }

    /// A weekly series with one time moved and one cancelled, as Google gives them, is told as Google's own page shows
    /// it.
    #[test]
    fn a_series_with_its_exceptions_is_told_as_google_shows_it() {
        let series = json!({ "id": "s1", "status": "confirmed", "summary": "组会", "start": { "dateTime": "2026-12-07T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "end": { "dateTime": "2026-12-07T11:00:00+08:00", "timeZone": "Asia/Shanghai" }, "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=4"], "organizer": { "self": true } });
        let moved = json!({ "id": "s1_20261214T020000Z", "recurringEventId": "s1", "originalStartTime": { "dateTime": "2026-12-14T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "status": "confirmed", "summary": "组会（改期）", "start": { "dateTime": "2026-12-15T14:00:00+08:00" }, "end": { "dateTime": "2026-12-15T15:00:00+08:00" } });
        let cancelled = json!({ "id": "s1_20261221T020000Z", "recurringEventId": "s1", "originalStartTime": { "dateTime": "2026-12-21T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "status": "cancelled" });
        let told = occurrences(vec![series, moved, cancelled], day(2026, 12, 1), day(2027, 1, 1));
        let titles: Vec<&str> = told.iter().map(|o| o.title.as_str()).collect();
        assert_eq!(titles, ["组会", "组会（改期）", "组会"]);
        let starts: Vec<When> = told.iter().map(|o| o.when).collect();
        let at = |d: u32, h: i64| values::wall(day(2026, 12, d), h * 3600) - 8 * 3600;
        assert_eq!(starts, [When::Timed { start: at(7, 10), end: at(7, 11) }, When::Timed { start: at(15, 14), end: at(15, 15) }, When::Timed { start: at(28, 10), end: at(28, 11) }]);
    }

    /// One time of a meeting declined alone is not shown, the meeting's other times are.
    #[test]
    fn one_time_declined_alone_is_not_shown() {
        let series = json!({ "id": "s1", "summary": "周会", "start": { "dateTime": "2026-12-07T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "end": { "dateTime": "2026-12-07T11:00:00+08:00", "timeZone": "Asia/Shanghai" }, "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=3"], "attendees": [{ "self": true, "responseStatus": "accepted" }] });
        let declined = json!({ "id": "s1_20261214T020000Z", "recurringEventId": "s1", "originalStartTime": { "dateTime": "2026-12-14T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "summary": "周会", "start": { "dateTime": "2026-12-14T10:00:00+08:00" }, "end": { "dateTime": "2026-12-14T11:00:00+08:00" }, "attendees": [{ "self": true, "responseStatus": "declined" }] });
        let told = occurrences(vec![series, declined], day(2026, 12, 1), day(2027, 1, 1));
        let days: Vec<i64> = told.iter().map(|o| match o.when { When::Timed { start, .. } => (start + 8 * 3600).div_euclid(values::DAY), _ => 0 }).collect();
        assert_eq!(days, [day(2026, 12, 7).number(), day(2026, 12, 21).number()]);
    }

    /// A series cancelled takes its exceptions with it, a day's event is told as days, a meeting declined is not told,
    /// another's meeting is marked so.
    #[test]
    fn cancelled_declined_and_others_events_are_told_as_they_are() {
        let series = json!({ "id": "s1", "status": "confirmed", "summary": "a", "start": { "date": "2026-12-07" }, "end": { "date": "2026-12-09" }, "recurrence": ["RRULE:FREQ=DAILY;COUNT=2"] });
        let exception = json!({ "id": "s1_20261208", "recurringEventId": "s1", "originalStartTime": { "date": "2026-12-08" }, "status": "confirmed", "summary": "b", "start": { "date": "2026-12-08" }, "end": { "date": "2026-12-09" } });
        let mut kept = std::collections::BTreeMap::new();
        take(&mut kept, vec![series.clone(), exception]);
        assert_eq!(kept.len(), 2);
        take(&mut kept, vec![json!({ "id": "s1", "status": "cancelled" })]);
        assert!(kept.is_empty());
        let told = occurrences(vec![json!({ "id": "d", "summary": "假期", "start": { "date": "2026-12-07" }, "end": { "date": "2026-12-09" } })], day(2026, 12, 1), day(2027, 1, 1));
        assert_eq!(told[0].when, When::Days { first: day(2026, 12, 7), end: day(2026, 12, 9) });
        let declined = json!({ "id": "m", "summary": "x", "start": { "dateTime": "2026-12-07T10:00:00Z" }, "end": { "dateTime": "2026-12-07T11:00:00Z" }, "attendees": [{ "self": true, "responseStatus": "declined" }] });
        assert!(vevent(&declined).is_none());
        let theirs = json!({ "id": "m", "summary": "x", "start": { "dateTime": "2026-12-07T10:00:00Z" }, "end": { "dateTime": "2026-12-07T11:00:00Z" }, "organizer": { "email": "boss@example.com" }, "hangoutLink": "https://meet.google.com/abc-defg-hij", "colorId": "11" });
        let event = vevent(&theirs).unwrap();
        assert!(event.property("X-GLANCE-OTHERS").is_some());
        let told = occurrences(vec![theirs], day(2026, 12, 1), day(2027, 1, 1));
        assert_eq!(told[0].colour, Some(11));
        assert!(told[0].meeting.is_some());
    }

    /// A change sent is the fields changed alone: its time in its zone, a day as a day, a colour taken away as none.
    #[test]
    fn a_change_sends_the_fields_changed_alone() {
        let event = vevent(&json!({ "id": "e", "summary": "a", "location": "b", "colorId": "4", "start": { "dateTime": "2026-12-07T10:00:00+08:00", "timeZone": "Asia/Shanghai" }, "end": { "dateTime": "2026-12-07T11:00:00+08:00", "timeZone": "Asia/Shanghai" } })).unwrap();
        let mut moved = event.clone();
        let eleven = values::wall(day(2026, 12, 7), 11 * 3600);
        crate::calendar::local::set(&mut moved, "DTSTART", Some(values::written("DTSTART", &Moment::Zoned(eleven, "Asia/Shanghai".into()))));
        crate::calendar::local::set(&mut moved, "X-GLANCE-COLOR", None);
        assert_eq!(patch(Some(&event), &moved), json!({ "start": { "date": null, "dateTime": "2026-12-07T11:00:00", "timeZone": "Asia/Shanghai" }, "colorId": null }));
        assert_eq!(patch(Some(&event), &event), json!({}));
        let mut days = event.clone();
        crate::calendar::local::set(&mut days, "DTSTART", Some(values::written("DTSTART", &Moment::Date(day(2026, 12, 7)))));
        crate::calendar::local::set(&mut days, "DTEND", Some(values::written("DTEND", &Moment::Date(day(2026, 12, 8)))));
        // (A time made a day: its time taken away, or Google keeps both.)
        assert_eq!(patch(Some(&event), &days), json!({ "start": { "date": "2026-12-07", "dateTime": null, "timeZone": null }, "end": { "date": "2026-12-08", "dateTime": null, "timeZone": null } }));
        // (A new event sends nothing empty.)
        assert_eq!(without_empty(patch(None, &days))["start"], json!({ "date": "2026-12-07" }));
    }

    /// A time of a series is known by the id Google gave its exception, else by the one Google makes for it.
    #[test]
    fn a_time_of_a_series_is_known_by_its_instance_s_id() {
        let at = |text: &str| {
            let mut event = Component { name: "VEVENT".into(), ..Component::default() };
            let read = ics::read(format!("BEGIN:VEVENT\r\n{text}\r\nEND:VEVENT\r\n").as_bytes()).unwrap();
            event.properties = read[0].properties.clone();
            event
        };
        assert_eq!(instance_id(&at("RECURRENCE-ID;TZID=Asia/Shanghai:20261214T100000"), "s1").as_deref(), Some("s1_20261214T020000Z"));
        assert_eq!(instance_id(&at("RECURRENCE-ID:20261214T020000Z"), "s1").as_deref(), Some("s1_20261214T020000Z"));
        assert_eq!(instance_id(&at("RECURRENCE-ID;VALUE=DATE:20261214"), "s1").as_deref(), Some("s1_20261214"));
        assert_eq!(instance_id(&at("RECURRENCE-ID:20261214T020000Z\r\nX-GLANCE-ID:own"), "s1").as_deref(), Some("own"));
    }

    /// An event made to repeat is sent with when it is (Google asks for the zone a series comes by), one made not to
    /// repeat with its rules emptied.
    #[test]
    fn an_event_made_to_repeat_is_sent_with_its_zone() {
        let once = vevent(&json!({ "id": "a", "start": { "dateTime": "2026-12-23T19:00:00+08:00", "timeZone": "Asia/Shanghai" }, "end": { "dateTime": "2026-12-23T20:00:00+08:00", "timeZone": "Asia/Shanghai" } })).unwrap();
        let mut weekly = once.clone();
        weekly.properties.push(plain("RRULE", "FREQ=WEEKLY;BYDAY=WE".into()));
        let sent = patch(Some(&once), &weekly);
        assert_eq!(sent["recurrence"], json!(["RRULE:FREQ=WEEKLY;BYDAY=WE"]));
        assert_eq!(sent["start"], json!({ "date": null, "dateTime": "2026-12-23T19:00:00", "timeZone": "Asia/Shanghai" }));
        assert_eq!(patch(Some(&weekly), &once), json!({ "recurrence": [] }));
    }
}
