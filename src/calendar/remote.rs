//! What Google's and Microsoft's calendars have in common as Glance calls them: a call made with an account's token,
//! what went wrong with it, and the times their JSON writes (RFC 3339).

use serde_json::Value;

use super::values::{self, Moment, Utc, Wall};
use crate::net::{Redirects, Request};

/// How large an answer may be: a page of events.
const MOST: usize = 32 << 20;

/// Why a call came to nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Failure {
    /// The token was refused: had anew, else the account signs in again.
    Token,
    /// What the cursor stood for is gone (Google 410, Graph 410 or syncStateNotFound): read whole again.
    Gone,
    /// Not reached, or the server failed (its status): tried again later.
    Unreached,
    Server(u32),
    /// Too many calls: tried again later (no sooner than the seconds the server asked, where it said).
    Limited(Option<u64>),
    /// Refused as asked (its status: 400, 403, 404, 409, 412): not tried again.
    Refused(u32),
}

impl Failure {
    /// Whether what failed is tried again later as it was.
    pub fn passes(&self) -> bool {
        matches!(self, Failure::Unreached | Failure::Server(_) | Failure::Limited(_) | Failure::Token)
    }
}

/// A call: its method, its address (whole), its JSON (if it sends any), and its headers besides the token's.
pub struct Call<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub json: Option<&'a Value>,
    pub headers: &'a [(&'a str, &'a str)],
}

impl<'a> Call<'a> {
    pub fn get(url: &'a str) -> Call<'a> {
        Call { method: "GET", url, json: None, headers: &[] }
    }
}

/// What `call` was answered with `token`: its status and JSON (none where it sent none: a 204).
pub fn call(token: &str, call: &Call) -> Result<(u32, Value), Failure> {
    let authorization = format!("Bearer {token}");
    let mut headers: Vec<(&str, &str)> = vec![("Authorization", &authorization), ("Accept", "application/json")];
    headers.extend_from_slice(call.headers);
    let body = call.json.map(|json| json.to_string());
    if body.is_some() {
        headers.push(("Content-Type", "application/json; charset=utf-8"));
    }
    let request = Request { method: call.method, url: call.url, headers: &headers, body: body.as_deref().map(str::as_bytes), most: MOST, redirects: Redirects::SameSite };
    let answer = crate::net::call(&request).map_err(|_| Failure::Unreached)?;
    let json = if answer.body.is_empty() { Value::Null } else { serde_json::from_slice(&answer.body).unwrap_or(Value::Null) };
    // (How long the server asked to wait, where it said in seconds.)
    let wait = answer.header("Retry-After").and_then(|after| after.trim().parse().ok());
    match answer.status {
        // (An answer that is no JSON, where JSON was sent: the server failed.)
        200..=299 if json.is_null() && !answer.body.is_empty() => Err(Failure::Server(answer.status)),
        200..=299 => Ok((answer.status, json)),
        401 => Err(Failure::Token),
        410 => Err(Failure::Gone),
        429 => Err(Failure::Limited(wait)),
        // (Google says a rate's limit with a 403, its reason telling it.)
        403 if reason_of(&json).is_some_and(|reason| reason.contains("ateLimit")) => Err(Failure::Limited(wait)),
        // (Graph says a delta's state is gone with a 400 at times.)
        400 if reason_of(&json).is_some_and(|reason| reason.contains("syncStateNotFound") || reason.contains("SyncStateNotFound")) => Err(Failure::Gone),
        status @ 500..=599 => Err(Failure::Server(status)),
        status => Err(Failure::Refused(status)),
    }
}

/// The reason an error's JSON gives (Google's `error.errors[0].reason` or `error.status`, Graph's `error.code`).
fn reason_of(json: &Value) -> Option<String> {
    let error = json.get("error")?;
    let google = error.get("errors").and_then(|errors| errors.get(0)).and_then(|first| first.get("reason")).and_then(Value::as_str);
    google.or_else(|| error.get("code").and_then(Value::as_str)).or_else(|| error.get("status").and_then(Value::as_str)).map(str::to_string)
}

/// The text of `json`'s field `name`, where it is one.
pub fn text<'a>(json: &'a Value, name: &str) -> Option<&'a str> {
    json.get(name).and_then(Value::as_str)
}

/// An RFC 3339 date-time (`2026-12-03T10:00:00+08:00`, `…Z`, `…T10:00:00.1234567`), as an instant where it names its
/// offset (none: as a wall time of no clock, its own `false`).
pub fn date_time(text: &str) -> Option<(Wall, bool)> {
    let text = text.trim();
    let (date, rest) = text.split_once(['T', 't'])?;
    let day = day_of(date)?;
    let time_end = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(time_end);
    let time = time.split('.').next()?;
    let mut parts = time.split(':');
    let (hour, minute): (i64, i64) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let second: i64 = parts.next().map_or(Some(0), |s| s.parse().ok())?;
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let wall = values::wall(day, hour * 3600 + minute * 60 + second);
    match zone {
        "" => Some((wall, false)),
        "Z" | "z" => Some((wall, true)),
        offset => {
            let sign = if offset.starts_with('-') { -1 } else { 1 };
            let (hours, minutes) = offset[1..].split_once(':').unwrap_or((&offset[1..], "0"));
            let offset = sign * (hours.parse::<i64>().ok()? * 3600 + minutes.parse::<i64>().ok()? * 60);
            Some((wall - offset, true))
        }
    }
}

/// `2026-12-03`.
pub fn day_of(text: &str) -> Option<crate::todo::Day> {
    let mut parts = text.trim().split('-');
    let day = crate::todo::Day::of(parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?)?;
    parts.next().is_none().then_some(day)
}

/// `day` as JSON writes it (`2026-12-03`).
pub fn day_text(day: crate::todo::Day) -> String {
    format!("{:04}-{:02}-{:02}", day.year, day.month, day.day)
}

/// `wall` as JSON writes a date-time with no offset (`2026-12-03T10:00:00`).
pub fn wall_text(wall: Wall) -> String {
    let seconds = values::seconds_of(wall);
    format!("{}T{:02}:{:02}:{:02}", day_text(values::day_of(wall)), seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// The instant `utc` as JSON writes it in UTC (`2026-12-03T02:00:00Z`).
pub fn utc_text(utc: Utc) -> String {
    format!("{}Z", wall_text(utc))
}

/// A time JSON tells (a date-time, and the zone its event is in where it names one) as iCalendar writes it: in that
/// zone where Glance knows it (so a repeating event keeps its time of day across a change of the clocks), else as the
/// instant it is.
pub fn moment_of(date_time: &str, zone: Option<&str>) -> Option<Moment> {
    let (wall, instant) = self::date_time(date_time)?;
    if !instant {
        return Some(match zone {
            Some(zone) if zone.eq_ignore_ascii_case("UTC") => Moment::Utc(wall),
            Some(zone) => Moment::Zoned(wall, zone.to_string()),
            None => Moment::Floating(wall),
        });
    }
    #[cfg(windows)]
    if let Some(name) = zone.filter(|zone| !zone.eq_ignore_ascii_case("UTC")) {
        if let Some(known) = super::zone::windows_zones::named(name) {
            return Some(Moment::Zoned(super::zone::wall_of(known.as_ref(), wall), name.to_string()));
        }
    }
    Some(Moment::Utc(wall))
}

/// A random name, of `count` bytes, in base32hex lower case (letters a to v and digits: what Google takes for an
/// event's id, and is a UID besides).
pub fn new_id(count: usize) -> String {
    const DIGITS: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";
    super::oauth::random(count).iter().flat_map(|byte| [DIGITS[(byte >> 3) as usize], DIGITS[(byte & 7) as usize]]).map(char::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Day;

    #[test]
    fn rfc_3339_times_are_read_as_instants_where_they_say_their_offset() {
        let ten = values::wall(Day::of(2026, 12, 3).unwrap(), 10 * 3600);
        assert_eq!(date_time("2026-12-03T10:00:00+08:00"), Some((ten - 8 * 3600, true)));
        assert_eq!(date_time("2026-12-03T10:00:00Z"), Some((ten, true)));
        assert_eq!(date_time("2026-12-03T10:00:00-05:30"), Some((ten + 5 * 3600 + 1800, true)));
        assert_eq!(date_time("2026-12-03T10:00:00.0000000"), Some((ten, false)));
        assert_eq!(date_time("2026-12-03T10:00"), Some((ten, false)));
        assert_eq!(date_time("2026-12-03"), None);
        assert_eq!(date_time("2026-12-03T25:00:00Z"), None);
        assert_eq!(utc_text(ten), "2026-12-03T10:00:00Z");
        assert_eq!(day_of("2026-12-03"), Day::of(2026, 12, 3));
        assert_eq!(day_of("2026-12-03-1"), None);
    }

    #[test]
    fn a_time_is_kept_in_its_event_s_zone_where_known() {
        let ten = values::wall(Day::of(2026, 12, 3).unwrap(), 10 * 3600);
        assert_eq!(moment_of("2026-12-03T10:00:00+08:00", Some("Asia/Shanghai")), Some(Moment::Zoned(ten, "Asia/Shanghai".into())));
        assert_eq!(moment_of("2026-12-03T02:00:00Z", None), Some(Moment::Utc(ten - 8 * 3600)));
        assert_eq!(moment_of("2026-12-03T10:00:00.0000000", Some("UTC")), Some(Moment::Utc(ten)));
        assert_eq!(moment_of("2026-12-03T02:00:00Z", Some("Nowhere/Made_Up")), Some(Moment::Utc(ten - 8 * 3600)));
    }

    #[test]
    fn a_new_id_is_as_google_takes_one() {
        let id = new_id(16);
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b)), "{id}");
        assert_ne!(id, new_id(16));
    }
}
