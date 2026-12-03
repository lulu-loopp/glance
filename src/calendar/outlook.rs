//! Outlook's calendars (Microsoft Graph): an account's calendars, their events read and kept up to date (a calendar
//! view's delta within a window of days, then only what changed, by the delta link Graph gives: where a calendar has
//! no delta, its view read whole each time), and a change made in Glance sent back.
//!
//! Graph's calendar view gives each time of a repeating event as an event of its own (an occurrence, or an exception),
//! so each is told as a single VEVENT: a change made in Glance is made to that time alone. Every call asks for ids that
//! do not change as an event moves between folders (`IdType="ImmutableId"`) and for times in UTC.

use serde_json::{json, Map, Value};

use super::ics::{self, Component, Property};
use super::remote::{self, Call, Failure};
use super::values::{self, Moment};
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

/// The events kept of a calendar, `changed` taken in: one removed (`@removed`) or cancelled taken away, the others in
/// place of what was kept of them. Read whole, what was kept and is no longer there goes.
pub fn take(kept: &mut std::collections::BTreeMap<String, Value>, changed: Vec<Value>, whole: bool) {
    if whole {
        kept.clear();
    }
    for event in changed {
        let Some(id) = remote::text(&event, "id").map(str::to_string) else { continue };
        if event.get("@removed").is_some() || event.get("isCancelled").and_then(Value::as_bool) == Some(true) {
            kept.remove(&id);
            continue;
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

/// A calendar's events as iCalendar has them, each with the colour chosen for it in Glance (`colours`, by its id).
pub fn calendar_of(events: &std::collections::BTreeMap<String, Value>, colours: &std::collections::BTreeMap<String, u8>) -> Component {
    let components = events.iter().filter_map(|(id, event)| vevent(event, colours.get(id).copied())).collect();
    Component { name: "VCALENDAR".into(), properties: vec![plain("VERSION", "2.0".into())], components }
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
    for (name, moment) in [("start", start), ("end", end)] {
        if let Some(utc) = moment.as_ref().and_then(instant_of) {
            fields.insert(name.into(), json!({ "dateTime": remote::wall_text(utc), "timeZone": "UTC" }));
        }
    }
    fields
}

/// The fields `after` changes of `before` (all of them, where it is new).
pub fn patch(before: Option<&Component>, after: &Component) -> Value {
    let after = fields(after);
    let Some(before) = before.map(fields) else { return Value::Object(after) };
    Value::Object(after.into_iter().filter(|(name, value)| before.get(name) != Some(value)).collect())
}

/// What Graph answered a change sent to the event `uid` of the calendar `calendar` (`before` none: made anew, by `uid`
/// as its transaction, so sent again after an answer lost it is not made twice): the event as it is now (none: it was
/// taken away, or nothing of it Graph keeps changed).
pub fn send(token: &str, calendar: &str, uid: &str, before: Option<&Component>, after: Option<&Component>) -> Result<Option<Value>, Failure> {
    let headers = [("Prefer", PREFER)];
    match (before, after) {
        (_, None) => {
            let url = format!("{API}/me/events/{}", super::oauth::escaped(uid));
            match remote::call(token, &Call { method: "DELETE", url: &url, json: None, headers: &headers }) {
                Ok(_) | Err(Failure::Gone) | Err(Failure::Refused(404)) => Ok(None),
                Err(failure) => Err(failure),
            }
        }
        (None, Some(event)) => {
            let mut body = patch(None, event);
            body["transactionId"] = uid.into();
            let url = format!("{API}/me/calendars/{}/events", super::oauth::escaped(calendar));
            remote::call(token, &Call { method: "POST", url: &url, json: Some(&body), headers: &headers }).map(|(_, json)| Some(json))
        }
        (Some(before), Some(event)) => {
            let body = patch(Some(before), event);
            if body.as_object().is_some_and(Map::is_empty) {
                return Ok(None);
            }
            let url = format!("{API}/me/events/{}", super::oauth::escaped(uid));
            remote::call(token, &Call { method: "PATCH", url: &url, json: Some(&body), headers: &headers }).map(|(_, json)| Some(json))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let calendar = calendar_of(&kept, &colours);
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
}
