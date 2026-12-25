//! Calendars read over CalDAV (RFC 4791): a server's address, a user's name and a password made for the purpose (an
//! app password, as iCloud, QQ Mail, DingTalk and Feishu give one), and each calendar the user has there read as a
//! calendar subscribed to is (see `subscribe`), never changed here.
//!
//! The calendars are found as the standard has them found (RFC 6764 and RFC 5397): the address given, else its
//! `/.well-known/caldav`, asked for the user's principal and the principal for where its calendars are, and those
//! listed. Each is then read whole for the time round now (see `SPAN`) by a `calendar-query` REPORT, its events put
//! together as one calendar, and read again only where its `getctag` (or `sync-token`) says it changed (and whole each
//! day, the time round now gone on: see `subscribe`).
//!
//! The name and password go only to the site written and the other sites of its owner's domain, as the Public Suffix
//! List tells one owner's from another's (iCloud answers `caldav.icloud.com` from `p12-caldav.icloud.com`), never on to
//! another, nor a calendar any server lists elsewhere (see `trusted`).

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, SystemTime};

use crate::calendar::ics::{self, Component, Property};
use crate::net::{self, Redirects, Request, Response};

/// The most an answer may hold.
const MOST: usize = 16 << 20;
/// How far before and after now a calendar's events are read.
const SPAN: (Duration, Duration) = (Duration::from_secs(400 * 86_400), Duration::from_secs(800 * 86_400));
/// The longest time one query asks for: a server may refuse a longer one, as DingTalk's does past about two years
/// (400 Bad Request).
const QUERY_MOST: Duration = Duration::from_secs(600 * 86_400);
/// When DingTalk came out (the end of 2014), as far back as its calendars are asked for what comes again (see
/// `asked_before`): one written there with a first time before it is not found.
const DINGTALK_BEGAN: Duration = Duration::from_secs(1_417_392_000);
/// The shortest time asked for again in halves where the answer of the whole was too large.
const QUERY_LEAST: Duration = Duration::from_secs(86_400);
/// How many redirects and links are followed in finding the calendars.
const HOPS: usize = 6;
/// How many events one calendar-multiget asks for at most.
const MULTIGET_MOST: usize = 100;

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const SERVER: &str = "http://calendarserver.org/ns/";
const APPLE: &str = "http://apple.com/ns/ical/";

/// Why a server's calendars were not found or read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// Its address is no address (see `subscribe::address`).
    Address,
    Unreached,
    TooLarge,
    /// The name or the password was refused.
    Refused,
    /// What answered is no CalDAV server.
    NotServer,
    /// The account has no calendar of events there.
    NoCalendars,
    /// Answered with this status.
    Status(u32),
}

/// A user's name and password on a server.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Login {
    pub user: String,
    pub password: String,
}

impl Login {
    /// The header it is sent as (HTTP's Basic).
    fn header(&self) -> String {
        format!("Basic {}", crate::diagnostics::base64(format!("{}:{}", self.user, self.password).as_bytes()))
    }
}

/// A calendar found on a server: where it is, its name, its colour where it has one, and what tells it from a later
/// state of itself.
#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    pub url: String,
    pub name: String,
    pub colour: Option<u32>,
    pub tag: Option<String>,
}

/// What a reading of a calendar found.
pub enum Read {
    /// The calendar as its text, its events put together, and what tells it from later ones.
    Changed(Vec<u8>, Option<String>),
    /// The same as it was at the tag it was read with.
    Same,
}

/// The calendars of events `login` has on the server at `server` (see the module's notes). Takes as long as the
/// server's answers do.
pub fn find(server: &str, login: &Login) -> Result<Vec<Found>, Why> {
    let written = crate::calendar::subscribe::address(&with_scheme(server)).map_err(|_| Why::Address)?;
    let site = site(&written).ok_or(Why::Address)?.to_string();
    let well_known = format!("{}/.well-known/caldav", origin(&written).ok_or(Why::Address)?);
    let mut tried: Vec<Why> = Vec::new();
    for start in [written.clone(), well_known] {
        match homes_from(&start, &site, login) {
            Ok(homes) if !homes.is_empty() => return calendars_in(&homes, &site, login),
            Ok(_) => tried.push(Why::NotServer),
            Err(why @ (Why::Refused | Why::Status(_) | Why::NotServer)) => tried.push(why),
            Err(why) => return Err(why),
        }
    }
    Err(found_none(&tried))
}

/// Why no calendars were found where each place asked answered as `tried` says: the name or the password refused at
/// any, else a server failing for the while (its status), else no CalDAV server there.
fn found_none(tried: &[Why]) -> Why {
    // (A status of the server or of the time, as HTTP has them (RFC 9110 15.5.9, 15.6, RFC 6585 4): not that the address
    // is wrong. 501 is a server that does not do what was asked, as one that is no CalDAV server answers.)
    let failing = |status: u32| status == 408 || status == 429 || (500..600).contains(&status) && status != 501;
    if tried.contains(&Why::Refused) {
        return Why::Refused;
    }
    tried.iter().copied().find(|why| matches!(why, Why::Status(status) if failing(*status))).unwrap_or(Why::NotServer)
}

/// The server's address as written, over HTTPS where it was written with no scheme (as Feishu and others give it, a
/// name alone: "caldav.feishu.cn").
fn with_scheme(server: &str) -> String {
    let server = server.trim();
    if server.contains("://") { server.to_string() } else { format!("https://{server}") }
}

/// Where the calendars are, asked from `start`: the calendar homes it says it has, else the one it is in where it is a
/// calendar itself, else its principal's, else none (it is no CalDAV server's).
fn homes_from(start: &str, site: &str, login: &Login) -> Result<Vec<String>, Why> {
    const ASKED: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:current-user-principal/><c:calendar-home-set/><d:resourcetype/></d:prop></d:propfind>"#;
    let (at, answer) = propfind(start, site, login, "0", ASKED)?;
    let Some(response) = answer.first() else { return Ok(Vec::new()) };
    let homes = response.hrefs_of(CALDAV, "calendar-home-set");
    if !homes.is_empty() {
        return Ok(homes.iter().map(|home| resolved(&at, home)).collect());
    }
    // (A calendar itself given: the home it is in listed, as its parent.)
    if response.is_calendar() {
        return Ok(vec![parent(&resolved(&at, &response.href))]);
    }
    let Some(principal) = response.hrefs_of(DAV, "current-user-principal").into_iter().next() else { return Ok(Vec::new()) };
    let principal = resolved(&at, &principal);
    const HOME: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#;
    let (at, answer) = propfind(&principal, site, login, "0", HOME)?;
    Ok(answer.first().map(|response| response.hrefs_of(CALDAV, "calendar-home-set").iter().map(|home| resolved(&at, home)).collect()).unwrap_or_default())
}

/// The calendars of events in the calendar homes `homes`, each once, those the name and password may be sent to alone
/// (given for `site`: see `trusted`).
fn calendars_in(homes: &[String], site: &str, login: &Login) -> Result<Vec<Found>, Why> {
    const ASKED: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:resourcetype/><d:displayname/><c:supported-calendar-component-set/><a:calendar-color/><s:getctag/><d:sync-token/></d:prop></d:propfind>"#;
    let mut found: Vec<Found> = Vec::new();
    for home in homes {
        let (at, answer) = propfind(home, site, login, "1", ASKED)?;
        listed(&at, &answer, site, &mut found);
    }
    if found.is_empty() {
        return Err(Why::NoCalendars);
    }
    Ok(found)
}

/// The calendars of events a home's listing `answer` (answered from `at`) holds put among `found`, those not there
/// already and that the name and password given for `site` may be sent to (see `trusted`).
fn listed(at: &str, answer: &[Said], site: &str, found: &mut Vec<Found>) {
    for response in answer.iter().filter(|response| response.is_calendar() && response.holds_events()) {
        let url = resolved(at, &response.href);
        if !trusted(&url, site) || found.iter().any(|found| found.url == url) {
            continue;
        }
        let name = response.text_of(DAV, "displayname").filter(|name| !name.trim().is_empty()).map_or_else(|| last_part(&url), |name| name.trim().to_string());
        found.push(Found { colour: response.text_of(APPLE, "calendar-color").and_then(|colour| colour_of(&colour)), tag: response.tag(), url, name });
    }
}

/// The calendar at `url` read for `login`, where it changed since it was read at `since` (none: read whole); its
/// name `name` written in it. Where an event it named was not given, or what was given of one is no calendar with an
/// event in it, the rest is the calendar read, told with no tag: read whole again the next time. No more than `MOST` of
/// what was given.
pub fn read(url: &str, login: &Login, since: Option<&str>, name: &str, now: SystemTime) -> Result<Read, Why> {
    let site = site(url).ok_or(Why::Address)?.to_string();
    const TAG: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:s="http://calendarserver.org/ns/"><d:prop><s:getctag/><d:sync-token/></d:prop></d:propfind>"#;
    let (_, answer) = propfind(url, &site, login, "0", TAG)?;
    let tag = answer.first().and_then(Said::tag);
    if since.is_some() && tag.as_deref() == since {
        return Ok(Read::Same);
    }
    let mut datas: Vec<String> = Vec::new();
    let mut whole = true;
    let mut size: usize = 0;
    // (Where each event given so far is: one that lasts, or comes again, past a query's end is in the next
    // one's answer too.)
    let mut met: HashSet<String> = HashSet::new();
    // (In whole seconds, as a query writes them: no query is of a time that begins as it ends.)
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs()));
    let (from, till) = (now - SPAN.0, now + SPAN.1);
    // (The time round now first, so that an event in it is taken there, whatever it is.)
    let mut waiting: VecDeque<(SystemTime, SystemTime)> = queries(from, till).into();
    waiting.extend(asked_before(&site, from).map(|began| queries(began, from)).unwrap_or_default());
    while let Some((start, end)) = waiting.pop_front() {
        let asked = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{}" end="{}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#,
            stamp(start),
            stamp(end)
        );
        // (Of the time before, only what comes again is taken: the rest was over by then.)
        let wanted = |data: &String| start >= from || !comes_once(data);
        let (queried, answer) = match ask("REPORT", url, &site, login, "1", &asked) {
            Err(Why::TooLarge) if end.duration_since(start).is_ok_and(|long| long > QUERY_LEAST) => {
                let middle = start + Duration::from_secs(end.duration_since(start).map_or(0, |long| long.as_secs() / 2));
                waiting.push_front((middle, end));
                waiting.push_front((start, middle));
                continue;
            }
            answer => answer?,
        };
        let (given, wanting) = unmet(&queried, held(&answer), &mut met);
        let given: Vec<String> = given.into_iter().filter(wanted).collect();
        size += given.iter().map(String::len).sum::<usize>();
        datas.extend(given);
        // (Events the query named and did not give, as Feishu's server answers it: asked for by name, some at a time,
        // of the calendar where the query was answered from, each found given by where it is, whatever way the server
        // writes that.)
        for some in wanting.chunks(MULTIGET_MOST) {
            if size > MOST {
                return Err(Why::TooLarge);
            }
            let (at, got) = ask("REPORT", &queried, &site, login, "1", &multiget(some))?;
            let (given, _) = held(&got);
            let (taken, all_given) = asked_for(&queried, some, &at, given);
            whole &= all_given;
            let taken = taken.into_iter().map(|(href, data)| {
                met.insert(href);
                data
            });
            let taken: Vec<String> = taken.filter(wanted).collect();
            size += taken.iter().map(String::len).sum::<usize>();
            datas.extend(taken);
        }
        if size > MOST {
            return Err(Why::TooLarge);
        }
    }
    let (calendar, all_read) = together(&datas, name);
    Ok(Read::Changed(calendar.into_bytes(), tag.filter(|_| whole && all_read)))
}

/// The time from `from` to `till` as the queries it is asked in, one after another with nothing between them, each no
/// longer than `QUERY_MOST` (each in whole seconds where both are, as a query writes them: see `stamp`).
fn queries(from: SystemTime, till: SystemTime) -> Vec<(SystemTime, SystemTime)> {
    let mut asked = Vec::new();
    let mut at = from;
    while at < till {
        let end = till.min(at + QUERY_MOST);
        asked.push((at, end));
        at = end;
    }
    asked
}

/// Since when the time before `from` is asked for too, of the server at `site`: none where it is not. A query's answer
/// is to hold each event that comes again in the time asked for, whenever it first was (RFC 4791 9.9), and DingTalk's
/// holds only those whose first time is in it (a weekly event was not in the answer for any week after its first, on
/// 2026-12-25): those begun before `from` are found by asking for the time they began in.
fn asked_before(site: &str, from: SystemTime) -> Option<SystemTime> {
    let host = site.split(':').next().unwrap_or_default().to_ascii_lowercase();
    let began = SystemTime::UNIX_EPOCH + DINGTALK_BEGAN;
    ((host == "dingtalk.com" || host.ends_with(".dingtalk.com")) && began < from).then_some(began)
}

/// Whether the calendar `data` holds events and none of them comes again. (What holds none or is not read is not told to
/// be so: it is kept, for the reading to be told as not whole. See `together`.)
fn comes_once(data: &String) -> bool {
    let read = ics::read(data.as_bytes()).unwrap_or_default();
    let mut events = read.iter().filter(|calendar| calendar.name == "VCALENDAR").flat_map(|calendar| &calendar.components).filter(|inner| inner.name == "VEVENT").peekable();
    events.peek().is_some() && events.all(|event| event.property("RRULE").is_none() && event.property("RDATE").is_none())
}

/// Of the events a query answered from `at` gave and named (see `held`), the data of those given and the `href`s of
/// those named that are not among `met` (where each given is, as `same_form` has it), those given put there. (One only
/// named is not: where asking for it by name fails, another query may give it.)
fn unmet(at: &str, (given, wanting): (Vec<(String, String)>, Vec<String>), met: &mut HashSet<String>) -> (Vec<String>, Vec<String>) {
    let place = |href: &str| same_form(&resolved(at, href));
    let given = given.into_iter().filter(|(href, _)| met.insert(place(href))).map(|(_, data)| data).collect();
    let wanting = wanting.into_iter().filter(|href| !met.contains(&place(href))).collect();
    (given, wanting)
}

/// What the responses `answer` hold: each event given, where it is and its data, and the `href`s of those not given.
fn held(answer: &[Said]) -> (Vec<(String, String)>, Vec<String>) {
    let (mut datas, mut wanting) = (Vec::new(), Vec::new());
    for response in answer {
        match response.text_of(CALDAV, "calendar-data").filter(|data| !data.trim().is_empty()) {
            Some(data) => datas.push((response.href.clone(), data)),
            None if !response.href.is_empty() => wanting.push(response.href.clone()),
            None => {}
        }
    }
    (datas, wanting)
}

/// The data of those of `given` (answered from `at`) that `asked` named (as named from `asked_at`), each taken once, and
/// whether each asked for was given: where each is (as `same_form` has it) and its data. (What was not asked for is left
/// out, given where it was not asked: an answer of another event is not the event asked for.)
fn asked_for(asked_at: &str, asked: &[String], at: &str, given: Vec<(String, String)>) -> (Vec<(String, String)>, bool) {
    let mut waiting: Vec<String> = Vec::new();
    for href in asked.iter().map(|href| same_form(&resolved(asked_at, href))) {
        if !waiting.contains(&href) {
            waiting.push(href);
        }
    }
    let mut taken = Vec::new();
    for (href, data) in given {
        let href = same_form(&resolved(at, &href));
        if let Some(found) = waiting.iter().position(|waiting| *waiting == href) {
            waiting.swap_remove(found);
            taken.push((href, data));
        }
    }
    (taken, waiting.is_empty())
}

/// The whole address `url` as RFC 3986 compares addresses (6.2.2): its scheme and site in lower case, the digits of
/// each percent-encoding in upper case, and those of characters that need none decoded (`%7E` is `~`, `%2F` stays as
/// it is, never a `/`), HTTPS's own port, 443, left out (RFC 9110 4.2.3).
fn same_form(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let authority = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (scheme, mut at_site) = (scheme.to_ascii_lowercase(), rest[..authority].to_ascii_lowercase());
    if scheme == "https" {
        at_site.truncate(at_site.strip_suffix(":443").or(at_site.strip_suffix(':')).map_or(at_site.len(), str::len));
    }
    let mut form = format!("{scheme}://{at_site}").into_bytes();
    let after = rest[authority..].as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let mut at = 0;
    while at < after.len() {
        match (after[at], after.get(at + 1).copied().and_then(digit), after.get(at + 2).copied().and_then(digit)) {
            (b'%', Some(high), Some(low)) => {
                let byte = (high * 16 + low) as u8;
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    form.push(byte);
                } else {
                    form.extend(format!("%{byte:02X}").into_bytes());
                }
                at += 3;
            }
            (byte, _, _) => {
                form.push(byte);
                at += 1;
            }
        }
    }
    // (Characters of one byte put for characters of one byte alone: what was UTF-8 is still.)
    String::from_utf8(form).expect("an address in UTF-8")
}

/// A calendar-multiget of the events at `hrefs` (as the server named them), their data asked.
fn multiget(hrefs: &[String]) -> String {
    let named: String = hrefs.iter().map(|href| format!("<d:href>{}</d:href>", xml_escaped(href))).collect();
    format!(r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-multiget xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop>{named}</c:calendar-multiget>"#)
}

/// `text` as XML's text writes it.
fn xml_escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The events (and the time zones they name) of each of `datas` (a calendar each, as a CalDAV server holds each event)
/// written as one calendar named `name`, and whether each of them was a calendar with an event in it (as the query
/// asked each for). A zone's name (its TZID) is its calendar's own: one named as another calendar's zone and not the
/// same is named anew (its name and a number after it, a name none of them gives a zone of its own), with its events.
fn together(datas: &[String], name: &str) -> (String, bool) {
    use std::collections::HashMap;
    let mut zones: Vec<Component> = Vec::new();
    let mut events: Vec<Component> = Vec::new();
    let mut all = true;
    let mut read: Vec<Component> = Vec::new();
    for data in datas {
        let calendars: Vec<Component> = ics::read(data.as_bytes()).map(|read| read.into_iter().filter(|component| component.name == "VCALENDAR").collect()).unwrap_or_default();
        if !calendars.iter().any(|calendar| calendar.components.iter().any(|inner| inner.name == "VEVENT")) {
            all = false;
            continue;
        }
        read.extend(calendars);
    }
    // (Each zone kept by its name as given and as it is written under that name. The names given held for their own
    // zones, before any is named anew: a zone named anew is never named as another calendar's own.)
    let given: HashSet<String> = read.iter().flat_map(|calendar| calendar.components.iter()).filter(|inner| inner.name == "VTIMEZONE").filter_map(|zone| zone.property("TZID").map(|tzid| tzid.value.clone())).collect();
    let mut zones_as: HashMap<(String, String), String> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    for calendar in read {
        let (own_zones, own_events): (Vec<Component>, Vec<Component>) = calendar.components.into_iter().filter(|inner| inner.name == "VTIMEZONE" || inner.name == "VEVENT").partition(|inner| inner.name == "VTIMEZONE");
        let mut named: Vec<(String, String)> = Vec::new();
        for mut zone in own_zones {
            let Some(id) = zone.property("TZID").map(|tzid| tzid.value.clone()) else { continue };
            let written = ics::written(std::slice::from_ref(&zone));
            let as_named = match zones_as.get(&(id.clone(), written.clone())) {
                Some(as_named) => as_named.clone(),
                None => {
                    let mut as_named = id.clone();
                    let mut nth = 1;
                    while taken.contains(&as_named) || nth > 1 && given.contains(&as_named) {
                        nth += 1;
                        as_named = format!("{id}-{nth}");
                    }
                    taken.insert(as_named.clone());
                    zone_named(&mut zone, &as_named);
                    zones.push(zone);
                    zones_as.insert((id.clone(), written), as_named.clone());
                    as_named
                }
            };
            if as_named != id {
                named.push((id, as_named));
            }
        }
        for mut event in own_events {
            zones_renamed(&mut event, &named);
            events.push(event);
        }
    }
    let property = |name: &str, value: &str| Property { name: name.into(), value: value.into(), ..Property::default() };
    let calendar = Component {
        name: "VCALENDAR".into(),
        properties: vec![property("VERSION", "2.0"), property("PRODID", "-//Glance//CalDAV//EN"), property("X-WR-CALNAME", &ics::text_written(name))],
        components: zones.into_iter().chain(events).collect(),
    };
    (ics::written(&[calendar]), all)
}

/// The zone `zone` named `name` (its TZID).
fn zone_named(zone: &mut Component, name: &str) {
    if let Some(tzid) = zone.properties.iter_mut().find(|property| property.name == "TZID") {
        tzid.value = name.to_string();
    }
}

/// The zones `component` (and what is within it) names by their TZID parameters named as `named` has them anew.
fn zones_renamed(component: &mut Component, named: &[(String, String)]) {
    for property in &mut component.properties {
        for value in property.parameters.iter_mut().filter(|(parameter, _)| parameter == "TZID").flat_map(|(_, values)| values.iter_mut()) {
            if let Some((_, to)) = named.iter().find(|(from, _)| from == value) {
                *value = to.clone();
            }
        }
    }
    for inner in &mut component.components {
        zones_renamed(inner, named);
    }
}

/// `when` as iCalendar writes a moment in UTC.
fn stamp(when: SystemTime) -> String {
    let seconds = when.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs()) as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil(days);
    format!("{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// The date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// A PROPFIND of `url` (see `ask`).
fn propfind(url: &str, site: &str, login: &Login, depth: &str, body: &str) -> Result<(String, Vec<Said>), Why> {
    ask("PROPFIND", url, site, login, depth, body)
}

/// `body` sent to `url` as `method` at `depth`, with `login`, redirects followed within the sites trusted with it (see
/// `trusted`): where it was answered from, and its multistatus' responses.
fn ask(method: &str, url: &str, site: &str, login: &Login, depth: &str, body: &str) -> Result<(String, Vec<Said>), Why> {
    let authorization = login.header();
    let headers = [("Authorization", authorization.as_str()), ("Depth", depth), ("Content-Type", "application/xml; charset=utf-8")];
    let mut at = url.to_string();
    for _ in 0..HOPS {
        if !trusted(&at, site) {
            return Err(Why::NotServer);
        }
        let request = Request { method, url: &at, headers: &headers, body: Some(body.as_bytes()), most: MOST, redirects: Redirects::Never };
        let answer = net::call(&request).map_err(|failed| match failed {
            net::Failed::Address => Why::Address,
            net::Failed::Unreached => Why::Unreached,
            net::Failed::TooLarge => Why::TooLarge,
        })?;
        match answer.status {
            301 | 302 | 303 | 307 | 308 => {
                let to = answer.header("Location").ok_or(Why::NotServer)?;
                at = resolved(&at, to);
            }
            207 => return Ok((at, multistatus(&answer).ok_or(Why::NotServer)?)),
            401 | 403 => return Err(Why::Refused),
            200 => return Err(Why::NotServer),
            status => return Err(Why::Status(status)),
        }
    }
    Err(Why::NotServer)
}

/// Whether `url` may be sent the name and password given for the site `site` (as written): over HTTPS, at that site,
/// or at another of its owner's domain (as the Public Suffix List tells it: `p12-caldav.icloud.com` of `icloud.com`, as
/// `caldav.icloud.com` is, never `b.co.uk` for `a.co.uk`), on the same port (HTTPS's own, 443, where none is written).
/// A site written as its number is its own alone.
fn trusted(url: &str, site: &str) -> bool {
    let Some(rest) = url.get(..8).filter(|scheme| scheme.eq_ignore_ascii_case("https://")).map(|_| &url[8..]) else { return false };
    let at = rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let site = site.to_ascii_lowercase();
    // (Its host, and its port as a number: none where it is no port.)
    let split = |site: &str| -> (String, Option<u16>) {
        match site.rsplit_once(':').filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit())) {
            Some((host, "")) => (host.to_string(), Some(443)),
            Some((host, port)) => (host.to_string(), port.parse().ok()),
            None => (site.to_string(), Some(443)),
        }
    };
    let ((host, port), (site_host, site_port)) = (split(&at), split(&site));
    if port.is_none() || port != site_port {
        return false;
    }
    if host == site_host {
        return true;
    }
    let numbered = |host: &str| host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok();
    if numbered(&host) || numbered(&site_host) {
        return false;
    }
    psl::domain_str(&site_host).is_some_and(|owned| psl::domain_str(&host) == Some(owned))
}

/// A response of a multistatus: what it is of (its `href`), and the properties found for it (each `propstat` of
/// status 200, or of none).
struct Said {
    href: String,
    found: Vec<Prop>,
}

/// A property found (one of the namespaces read: see `SPACES`): its namespace and name, its text, the `href`s in it,
/// and the names of the CalDAV elements within it with their `name` attribute where they have one. (Nothing is copied
/// of the rest: what is kept is no more than the answer, whatever is nested in it.)
struct Prop {
    space: &'static str,
    name: String,
    text: String,
    hrefs: Vec<String>,
    within: Vec<(String, Option<String>)>,
}

/// The namespaces whose properties are read.
const SPACES: [&str; 4] = [DAV, CALDAV, SERVER, APPLE];

impl Said {
    fn prop(&self, space: &str, name: &str) -> Option<&Prop> {
        self.found.iter().find(|prop| prop.space == space && prop.name == name)
    }

    fn text_of(&self, space: &str, name: &str) -> Option<String> {
        self.prop(space, name).map(|prop| prop.text.clone())
    }

    fn hrefs_of(&self, space: &str, name: &str) -> Vec<String> {
        self.prop(space, name).map(|prop| prop.hrefs.clone()).unwrap_or_default()
    }

    /// Whether it is a calendar (its `resourcetype` says so).
    fn is_calendar(&self) -> bool {
        self.prop(DAV, "resourcetype").is_some_and(|prop| prop.within.iter().any(|(name, _)| name == "calendar"))
    }

    /// Whether it holds events: its components named, `VEVENT` among them, or none named (all held).
    fn holds_events(&self) -> bool {
        self.prop(CALDAV, "supported-calendar-component-set")
            .map(|prop| prop.within.iter().filter(|(name, _)| name == "comp").collect::<Vec<_>>())
            .is_none_or(|comps| comps.is_empty() || comps.iter().any(|(_, named)| named.as_deref().is_some_and(|named| named.eq_ignore_ascii_case("VEVENT"))))
    }

    /// What tells its state from a later one: its `getctag`, else its `sync-token`.
    fn tag(&self) -> Option<String> {
        [self.text_of(SERVER, "getctag"), self.text_of(DAV, "sync-token")].into_iter().flatten().map(|tag| tag.trim().to_string()).find(|tag| !tag.is_empty())
    }
}

/// The responses of a multistatus answer.
fn multistatus(answer: &Response) -> Option<Vec<Said>> {
    responses(&decoded(&answer.body)?)
}

/// XML's text as it was sent: UTF-16 where it begins with its byte-order mark (as XML has UTF-16 begin), else UTF-8.
fn decoded(body: &[u8]) -> Option<String> {
    let units = |big: bool| body[2..].chunks_exact(2).map(|pair| if big { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) }).collect::<Vec<u16>>();
    match body {
        [0xFF, 0xFE, ..] => String::from_utf16(&units(false)).ok(),
        [0xFE, 0xFF, ..] => String::from_utf16(&units(true)).ok(),
        _ => std::str::from_utf8(body.strip_prefix(b"\xEF\xBB\xBF".as_slice()).unwrap_or(body)).ok().map(str::to_string),
    }
}

fn responses(text: &str) -> Option<Vec<Said>> {
    let document = roxmltree::Document::parse(text).ok()?;
    let root = document.root_element();
    let is = |node: &roxmltree::Node, space: &str, name: &str| node.is_element() && node.tag_name().namespace() == Some(space) && node.tag_name().name() == name;
    if !is(&root, DAV, "multistatus") {
        return None;
    }
    let text_in = |node: roxmltree::Node| node.descendants().filter(|node| node.is_text()).filter_map(|node| node.text()).collect::<String>();
    let own_text = |node: roxmltree::Node| node.children().filter(|node| node.is_text()).filter_map(|node| node.text()).collect::<String>();
    // (What is in a property as WebDAV has it, directly: what an element it does not know holds is not read, RFC 4918 17.)
    Some(
        root.children()
            .filter(|node| is(node, DAV, "response"))
            .filter_map(|response| {
                let href = response.children().find(|node| is(node, DAV, "href")).map(text_in)?.trim().to_string();
                let found = response
                    .children()
                    .filter(|node| is(node, DAV, "propstat"))
                    .filter(|propstat| propstat.children().find(|node| is(node, DAV, "status")).map(text_in).is_none_or(|status| status.split_whitespace().nth(1) == Some("200")))
                    .flat_map(|propstat| propstat.children().filter(|node| is(node, DAV, "prop")).flat_map(|prop| prop.children().filter(|node| node.is_element())).collect::<Vec<_>>())
                    .filter_map(|prop| {
                        let space = SPACES.into_iter().find(|space| prop.tag_name().namespace() == Some(*space))?;
                        Some(Prop {
                            space,
                            name: prop.tag_name().name().to_string(),
                            text: own_text(prop),
                            hrefs: prop.children().filter(|node| is(node, DAV, "href")).map(|node| own_text(node).trim().to_string()).collect(),
                            within: prop
                                .children()
                                .filter(|node| node.is_element() && node.tag_name().namespace() == Some(CALDAV))
                                .map(|node| (node.tag_name().name().to_string(), node.attribute("name").map(str::to_string)))
                                .collect(),
                        })
                    })
                    .collect();
                Some(Said { href, found })
            })
            .collect(),
    )
}

/// `href` (as a server writes one, or a redirect's `Location`: a whole address, one with no scheme, a path, a path from
/// where `at` is, a query or a fragment alone) as a whole address, read from `at` as RFC 3986 reads it (5.2).
fn resolved(at: &str, href: &str) -> String {
    let href = href.trim();
    let schemed = href.find(':').is_some_and(|colon| colon > 0 && href[..colon].bytes().enumerate().all(|(i, byte)| byte.is_ascii_alphabetic() || i > 0 && (byte.is_ascii_digit() || b"+-.".contains(&byte))));
    if schemed {
        return dots_removed_in(href);
    }
    let Some((scheme, rest)) = at.split_once("://") else { return href.to_string() };
    if let Some(network) = href.strip_prefix("//") {
        return dots_removed_in(&format!("{scheme}://{network}"));
    }
    let authority = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let origin = format!("{scheme}://{}", &rest[..authority]);
    let after = &rest[authority..];
    let path_ends = after.find(['?', '#']).unwrap_or(after.len());
    let (base_path, base_query) = (&after[..path_ends], after[path_ends..].split('#').next().unwrap_or_default());
    let (path, rest) = href.split_at(href.find(['?', '#']).unwrap_or(href.len()));
    if path.is_empty() {
        // (A query alone, or a fragment alone, of the address it is read from.)
        return if rest.starts_with('?') { format!("{origin}{base_path}{rest}") } else { format!("{origin}{base_path}{base_query}{rest}") };
    }
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        match base_path.rfind('/') {
            Some(slash) => format!("{}{path}", &base_path[..=slash]),
            None => format!("/{path}"),
        }
    };
    format!("{origin}{}{rest}", without_dots(&path))
}

/// The whole address `url` with the dots of its path taken out (see `without_dots`), its scheme in lower case.
fn dots_removed_in(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let authority = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let after = &rest[authority..];
    let path_ends = after.find(['?', '#']).unwrap_or(after.len());
    // (Its scheme as it is in any case: in lower case.)
    format!("{}://{}{}{}", scheme.to_ascii_lowercase(), &rest[..authority], without_dots(&after[..path_ends]), &after[path_ends..])
}

/// `path` with its `.` and `..` taken out, as RFC 3986 takes them (5.2.4).
fn without_dots(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').collect();
    let mut kept: Vec<&str> = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        let last = i + 1 == segments.len();
        match *segment {
            "." => {}
            ".." => {
                if kept.len() > 1 {
                    kept.pop();
                }
            }
            other => {
                kept.push(other);
                continue;
            }
        }
        if last {
            kept.push("");
        }
    }
    kept.join("/")
}

/// The scheme and site `url` is at, as `https://site`.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    Some(format!("{scheme}://{}", rest.split(['/', '?', '#']).next()?))
}

/// The site `url` is at (its host and port).
fn site(url: &str) -> Option<&str> {
    url.split_once("://")?.1.split(['/', '?', '#']).next().filter(|site| !site.is_empty())
}

/// The collection `url` is in.
fn parent(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(slash) if slash > origin(url).map_or(0, |origin| origin.len()) => trimmed[..=slash].to_string(),
        _ => url.to_string(),
    }
}

/// The last part of `url`'s path (its query and fragment left out), as a name where a calendar has none.
fn last_part(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string()
}

/// The colour `written` (`#RRGGBB`, with or without its alpha) is.
pub fn colour_of(written: &str) -> Option<u32> {
    let hex = written.trim().strip_prefix('#')?;
    ((hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| u32::from_str_radix(&hex[..6], 16).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A calendar home's listing, as RFC 4791 and iCloud write one: the home itself, a calendar of events, one of
    /// to-dos only, a calendar with no components named, and the inbox.
    const HOME: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<multistatus xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:CS="http://calendarserver.org/ns/" xmlns:A="http://apple.com/ns/ical/">
  <response><href>/123/calendars/</href><propstat><prop><resourcetype><collection/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>
  <response>
    <href>/123/calendars/work/</href>
    <propstat><prop><resourcetype><collection/><C:calendar/></resourcetype><displayname>工作</displayname><A:calendar-color>#34C759FF</A:calendar-color><CS:getctag>"ct-7"</CS:getctag>
      <C:supported-calendar-component-set><C:comp name="VEVENT"/></C:supported-calendar-component-set></prop><status>HTTP/1.1 200 OK</status></propstat>
    <propstat><prop><sync-token/></prop><status>HTTP/1.1 404 Not Found</status></propstat>
  </response>
  <response><href>/123/calendars/tasks/</href><propstat><prop><resourcetype><collection/><C:calendar/></resourcetype><displayname>Tasks</displayname>
      <C:supported-calendar-component-set><C:comp name="VTODO"/></C:supported-calendar-component-set></prop><status>HTTP/1.1 200 OK</status></propstat></response>
  <response><href>https://p12-caldav.icloud.com/123/calendars/home</href><propstat><prop><resourcetype><collection/><C:calendar/></resourcetype><displayname></displayname><sync-token>http://x/s/9</sync-token></prop><status>HTTP/1.1 200 OK</status></propstat></response>
  <response><href>/123/inbox/</href><propstat><prop><resourcetype><collection/><C:schedule-inbox/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>
</multistatus>"##;

    #[test]
    fn a_homes_calendars_of_events_are_found_by_their_names_colours_and_tags() {
        let mut found = Vec::new();
        listed("https://caldav.icloud.com/123/calendars/", &responses(HOME).unwrap(), "caldav.icloud.com", &mut found);
        // (Listed twice, as by two homes: each once.)
        listed("https://caldav.icloud.com/123/calendars/", &responses(HOME).unwrap(), "caldav.icloud.com", &mut found);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0], Found { url: "https://caldav.icloud.com/123/calendars/work/".into(), name: "工作".into(), colour: Some(0x34C759), tag: Some("\"ct-7\"".into()) });
        assert_eq!((found[1].url.as_str(), found[1].name.as_str(), found[1].tag.as_deref(), found[1].colour), ("https://p12-caldav.icloud.com/123/calendars/home", "home", Some("http://x/s/9"), None));
        // (A calendar listed at another owner's site is not one to send the name and password to.)
        let mut found = Vec::new();
        listed("https://caldav.example.com/123/calendars/", &responses(HOME).unwrap(), "caldav.example.com", &mut found);
        assert_eq!(found.iter().map(|found| found.url.as_str()).collect::<Vec<_>>(), ["https://caldav.example.com/123/calendars/work/"]);
        assert_eq!(last_part("https://a.b/cals/work?token=secret#x"), "work");
    }

    /// A colour of any other form is none, whatever characters it holds.
    #[test]
    fn a_colour_is_read_only_as_written_in_hexadecimal() {
        assert_eq!(colour_of(" #34C759FF "), Some(0x34C759));
        assert_eq!(colour_of("#34c759"), Some(0x34C759));
        assert_eq!(colour_of("#12345中"), None);
        assert_eq!(colour_of("#1234"), None);
        assert_eq!(colour_of("34C759"), None);
    }

    #[test]
    fn a_principal_and_its_home_are_read_from_where_they_are_said() {
        let answer = r#"<d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/</d:href><d:propstat><d:prop>
            <d:current-user-principal><d:href>/principals/users/u%40example.com/</d:href></d:current-user-principal>
            <cal:calendar-home-set><d:href>https://dav.example.com:8443/calendars/u%40example.com/</d:href></cal:calendar-home-set>
            </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        let response = &responses(answer).unwrap()[0];
        assert_eq!(response.hrefs_of(DAV, "current-user-principal"), ["/principals/users/u%40example.com/"]);
        assert_eq!(response.hrefs_of(CALDAV, "calendar-home-set"), ["https://dav.example.com:8443/calendars/u%40example.com/"]);
        assert!(!response.is_calendar());
        assert!(responses("<html><body>sign in</body></html>").is_none() && responses("not xml").is_none());
        // (Each home a principal has, and an answer sent as UTF-16 read as sent.)
        let two = r#"<d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/p/</d:href><d:propstat><d:prop>
            <cal:calendar-home-set><d:href>/home/a/</d:href><d:href>/home/b/</d:href></cal:calendar-home-set>
            </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        // (What an element it does not know holds is not read: not a home, nor its words.)
        let nested = r#"<d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav" xmlns:x="urn:example"><d:response><d:href>/p/</d:href><d:propstat><d:prop>
            <cal:calendar-home-set><d:href>/home/a/</d:href><x:more><d:href>https://elsewhere.example/</d:href></x:more></cal:calendar-home-set>
            <d:displayname>工作<x:note>secret</x:note></d:displayname>
            </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        let said = responses(nested).unwrap();
        assert_eq!((said[0].hrefs_of(CALDAV, "calendar-home-set"), said[0].text_of(DAV, "displayname").as_deref()), (vec!["/home/a/".to_string()], Some("工作")));
        let sixteen: Vec<u8> = [0xFF, 0xFE].into_iter().chain(two.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        for body in [two.as_bytes().to_vec(), sixteen] {
            let said = responses(&decoded(&body).unwrap()).unwrap();
            assert_eq!(said[0].hrefs_of(CALDAV, "calendar-home-set"), ["/home/a/", "/home/b/"]);
        }
    }

    #[test]
    fn hrefs_are_read_against_where_they_were_answered_from() {
        assert_eq!(resolved("https://a.b/dav/x/", "/p/u/"), "https://a.b/p/u/");
        assert_eq!(resolved("https://a.b:8443/dav/x/", "/p/u/"), "https://a.b:8443/p/u/");
        assert_eq!(resolved("https://a.b/dav/x/", "cal/"), "https://a.b/dav/x/cal/");
        assert_eq!(resolved("https://a.b/dav/x", "cal/"), "https://a.b/dav/cal/");
        assert_eq!(resolved("https://a.b", "cal/"), "https://a.b/cal/");
        assert_eq!(resolved("https://a.b/x/", " https://c.d/e "), "https://c.d/e");
        // (As RFC 3986 reads them: a site with no scheme, a query or a fragment alone, dots.)
        assert_eq!(resolved("https://a.b/users/me", "//p12.a.b/dav/"), "https://p12.a.b/dav/");
        assert_eq!(resolved("https://a.b/users/me?x=1", "?calendar=1"), "https://a.b/users/me?calendar=1");
        assert_eq!(resolved("https://a.b/users/me?x=1", "#top"), "https://a.b/users/me?x=1#top");
        assert_eq!(resolved("https://a.b/dav/x/y", "../cal/./work/"), "https://a.b/dav/cal/work/");
        assert_eq!(resolved("https://a.b/dav/", "/../../c"), "https://a.b/c");
        assert_eq!(resolved("https://a.b/dav/x/", ".."), "https://a.b/dav/");
        assert_eq!(resolved("https://a.b/", "HTTPS://c.d/e/../f"), "https://c.d/f");
        assert_eq!(parent("https://a.b/cals/work/"), "https://a.b/cals/");
        assert_eq!(parent("https://a.b/"), "https://a.b/");
        assert_eq!(origin("https://a.b:1/c?d").as_deref(), Some("https://a.b:1"));
    }

    /// The name and password go to the site written and those beside it under its own parent, over HTTPS, and nowhere
    /// else: not to a site under a top-level domain alone, nor on another port.
    #[test]
    fn a_login_goes_only_to_its_site_and_those_beside_it() {
        assert!(trusted("https://caldav.icloud.com/", "caldav.icloud.com"));
        assert!(trusted("https://p12-caldav.icloud.com/123/", "caldav.icloud.com"));
        assert!(trusted("https://CalDAV.iCloud.com/", "caldav.icloud.com"));
        assert!(!trusted("http://caldav.icloud.com/", "caldav.icloud.com"));
        assert!(!trusted("https://icloud.com.evil.example/", "caldav.icloud.com"));
        assert!(!trusted("https://evil-icloud.com/", "caldav.icloud.com"));
        assert!(!trusted("https://other.com/", "example.com"));
        assert!(trusted("https://a.example.com/", "example.com"));
        // (Sites of one suffix alone are not one owner's, nor addresses by number alike.)
        assert!(!trusted("https://unrelated.co.uk/", "example.co.uk"));
        assert!(trusted("https://dav.example.co.uk/", "caldav.example.co.uk"));
        assert!(!trusted("https://bob.github.io/", "alice.github.io"));
        assert!(!trusted("https://other.s3.amazonaws.com/", "dav.amazonaws.com"));
        assert!(trusted("HTTPS://p12-caldav.icloud.com/", "caldav.icloud.com"));
        assert!(!trusted("https://20.1.2.3/", "10.1.2.3"));
        assert!(trusted("https://10.1.2.3/x", "10.1.2.3"));
        assert!(!trusted("https://[::2]/", "[::1]"));
        assert!(trusted("https://dav.example.com:8443/x", "dav.example.com:8443"));
        assert!(!trusted("https://dav.example.com/x", "dav.example.com:8443"));
        assert!(!trusted("https://b.example.com:9/x", "a.example.com:8"));
        // (HTTPS's own port written or not, the same port.)
        assert!(trusted("https://dav.example.com/x", "dav.example.com:443"));
        assert!(trusted("https://dav.example.com:443/x", "dav.example.com"));
        assert!(trusted("https://p2.example.com:443/x", "dav.example.com"));
        assert!(trusted("https://10.1.2.3:443/x", "10.1.2.3"));
        assert!(trusted("https://[::1]/x", "[::1]:443"));
        assert!(!trusted("https://dav.example.com:8443/x", "dav.example.com:443"));
        assert!(!trusted("https://dav.example.com:99999/x", "dav.example.com:99999"));
    }

    /// Where neither place asked has calendars, why: the name or the password refused, a server failing for the while,
    /// else no CalDAV server there.
    #[test]
    fn why_no_calendars_were_found_is_told_as_the_server_answered() {
        assert_eq!(found_none(&[Why::Status(503), Why::Status(503)]), Why::Status(503));
        assert_eq!(found_none(&[Why::Status(404), Why::Status(502)]), Why::Status(502));
        assert_eq!(found_none(&[Why::Status(429), Why::NotServer]), Why::Status(429));
        assert_eq!(found_none(&[Why::Status(503), Why::Refused]), Why::Refused);
        assert_eq!(found_none(&[Why::Status(404), Why::Status(405)]), Why::NotServer);
        assert_eq!(found_none(&[Why::Status(501), Why::NotServer]), Why::NotServer);
    }

    /// What a multiget answers is taken only for the events asked for, each once, wherever the query was answered
    /// from and however the server writes where each is.
    #[test]
    fn a_multiget_gives_only_the_events_asked_for() {
        let given = |all: &[(&str, &str)]| all.iter().map(|(href, data)| (href.to_string(), data.to_string())).collect::<Vec<_>>();
        let asked = ["a.ics".to_string(), "/u/~me/b.ics".to_string()];
        // (Another event given for one asked, and one asked given twice.)
        let (taken, all) = asked_for("https://a.b/u/new/", &asked, "https://a.b/u/new/", given(&[("/u/new/c.ics", "C"), ("/u/new/a.ics", "A"), ("/u/new/a.ics", "A again")]));
        assert_eq!((taken, all), (given(&[("https://a.b/u/new/a.ics", "A")]), false));
        // (Asked for from where the query was answered (a calendar moved), written in another form of the same.)
        let (taken, all) = asked_for("https://a.b/u/new/", &asked, "https://A.B/u/new/", given(&[("https://a.b/u/%7eme/b.ics", "B"), ("/u/new/%61.ics", "A")]));
        assert_eq!((taken, all), (given(&[("https://a.b/u/~me/b.ics", "B"), ("https://a.b/u/new/a.ics", "A")]), true));
        let (taken, all) = asked_for("https://a.b/u/new/", &["x.ics".to_string(), "x.ics".to_string()], "https://a.b/u/new/", given(&[("x.ics", "X")]));
        assert_eq!((taken, all), (given(&[("https://a.b/u/new/x.ics", "X")]), true));
        assert_eq!(same_form("HTTPS://Dav.Example.com/a%2fb/%7E%e4%bd%a0?q=%41#%zz"), "https://dav.example.com/a%2Fb/~%E4%BD%A0?q=A#%zz");
        assert_eq!(same_form("https://a.b/日程%"), "https://a.b/日程%");
        assert_eq!((same_form("https://a.b:443/x"), same_form("https://a.b:/x"), same_form("https://a.b:8443/x")), ("https://a.b/x".into(), "https://a.b/x".into(), "https://a.b:8443/x".to_string()));
    }

    /// Each event as the server holds it, a calendar of its own, put together as one: every event, each time zone once,
    /// the calendar named as asked.
    #[test]
    fn a_servers_events_are_put_together_as_one_calendar() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Asia/Shanghai\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0800\r\nTZOFFSETTO:+0800\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let event = |uid: &str| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{zone}BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART;TZID=Asia/Shanghai:20261220T090000\r\nSUMMARY:会议 {uid}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let (text, all) = together(&[event("a"), event("b"), "not a calendar".into()], "工作; 日程");
        assert!(!all);
        assert!(!together(&["BEGIN:VEVENT\r\nUID:x\r\nEND:VEVENT\r\n".into()], "x").1, "an event not in a calendar");
        let calendar = ics::read(text.as_bytes()).unwrap().remove(0);
        assert_eq!(calendar.text("X-WR-CALNAME").as_deref(), Some("工作; 日程"));
        let (mut zones, mut events) = (Vec::new(), Vec::new());
        calendar.each("VTIMEZONE", &mut zones);
        calendar.each("VEVENT", &mut events);
        assert_eq!(zones.len(), 1);
        assert_eq!(events.iter().map(|event| event.text("UID").unwrap()).collect::<Vec<_>>(), ["a", "b"]);
        // (Two zones of one name and not the same: the other named anew, with what its own events say of it.)
        let other = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Asia/Shanghai\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0900\r\nTZOFFSETTO:+0900\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:c\r\nDTSTART;TZID=Asia/Shanghai:20261220T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let (text, all) = together(&[event("a"), other.into(), event("b"), other.into()], "工作");
        assert!(all);
        let calendar = ics::read(text.as_bytes()).unwrap().remove(0);
        let (mut zones, mut events) = (Vec::new(), Vec::new());
        calendar.each("VTIMEZONE", &mut zones);
        calendar.each("VEVENT", &mut events);
        assert_eq!(zones.iter().map(|zone| zone.text("TZID").unwrap()).collect::<Vec<_>>(), ["Asia/Shanghai", "Asia/Shanghai-2"]);
        assert_eq!(events.len(), 4);
        let zone_of = |uid: &str| events.iter().find(|event| event.text("UID").as_deref() == Some(uid)).and_then(|event| event.property("DTSTART")?.parameter("TZID").map(str::to_string));
        assert_eq!((zone_of("a").as_deref(), zone_of("b").as_deref(), zone_of("c").as_deref()), (Some("Asia/Shanghai"), Some("Asia/Shanghai"), Some("Asia/Shanghai-2")));
        // (A zone named anew never named as another calendar gives one of its own, whichever comes first.)
        let own = |uid: &str, tzid: &str, offset: &str| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:{tzid}\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:{offset}\r\nTZOFFSETTO:{offset}\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART;TZID={tzid}:20261220T090000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        for datas in [[own("a", "Office", "+0100"), own("b", "Office", "+0200"), own("c", "Office-2", "+0300")], [own("c", "Office-2", "+0300"), own("a", "Office", "+0100"), own("b", "Office", "+0200")]] {
            let (text, all) = together(&datas, "工作");
            assert!(all);
            let calendar = ics::read(text.as_bytes()).unwrap().remove(0);
            let (mut zones, mut events) = (Vec::new(), Vec::new());
            calendar.each("VTIMEZONE", &mut zones);
            calendar.each("VEVENT", &mut events);
            let offset_of = |uid: &str| {
                let event = events.iter().find(|event| event.text("UID").as_deref() == Some(uid)).unwrap();
                let tzid = event.property("DTSTART").unwrap().parameter("TZID").unwrap();
                let zone = zones.iter().filter(|zone| zone.text("TZID").as_deref() == Some(tzid)).collect::<Vec<_>>();
                assert_eq!(zone.len(), 1, "{tzid}");
                zone[0].components[0].text("TZOFFSETTO").unwrap()
            };
            assert_eq!((offset_of("a"), offset_of("b"), offset_of("c")), ("+0100".to_string(), "+0200".to_string(), "+0300".to_string()));
        }
        // (An event's resource holding no event, as no query asks for: not read, as one that is no calendar is not.)
        let (text, all) = together(&[event("a"), "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nEND:VTODO\r\nEND:VCALENDAR\r\n".into(), "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n".into()], "工作");
        assert!(!all);
        let (read, mut events) = (ics::read(text.as_bytes()).unwrap(), Vec::new());
        read[0].each("VEVENT", &mut events);
        assert_eq!(events.len(), 1);
        assert!(together(&[], "工作").1, "a calendar with no events in the time asked");
    }

    /// A real server's calendars found and read, as `GLANCE_CALDAV_SERVER`, `_USER` and `_PASSWORD` say (none of them
    /// printed): how many calendars, and how many events each holds.
    #[test]
    #[ignore]
    fn reads_a_real_servers_calendars() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} not set"));
        let login = Login { user: var("GLANCE_CALDAV_USER"), password: var("GLANCE_CALDAV_PASSWORD") };
        let found = find(&var("GLANCE_CALDAV_SERVER"), &login).unwrap();
        // (Read as it will be this many days from now, where that is said: what began long ago is in it still.)
        let later: u64 = std::env::var("GLANCE_CALDAV_DAYS_ON").map_or(0, |days| days.parse().unwrap());
        for calendar in &found {
            let Read::Changed(bytes, tag) = read(&calendar.url, &login, None, &calendar.name, SystemTime::now() + Duration::from_secs(later * 86_400)).unwrap() else { panic!("asked whole") };
            let mut events = Vec::new();
            let read = ics::read(&bytes).unwrap();
            read[0].each("VEVENT", &mut events);
            println!("{}: {} events, colour {:?}, tag {}", calendar.name, events.len(), calendar.colour, tag.is_some());
            // (Each of the 60 days from the day it is read as, as Glance reads it, at this PC: its title, and when, as walls here.)
            use crate::calendar::events::{expand, records, Range, When, Zones};
            use crate::calendar::zone::wall_of;
            let zones = Zones::of(&read[0]);
            let here = crate::calendar::zone::windows_zones::this_pc();
            let here = here.as_ref();
            let first = crate::todo::Day::today().plus(later as i64);
            let range = Range { from: first, to: first.plus(60), here };
            let mut shown = 0;
            for record in records(&read[0]) {
                for one in expand(&record, &zones, &range).occurrences {
                    shown += 1;
                    match one.when {
                        When::Timed { start, end } => println!("  {} | {:?} to {:?} | {}", one.title, wall_of(here, start), wall_of(here, end), one.place),
                        other => println!("  {} | {:?} | {}", one.title, other, one.place),
                    }
                }
            }
            // (Where it is read as at a later day, the account is to have an event that comes again without end.)
            assert!(later == 0 || shown > 0, "nothing that comes again is found {later} days on");
            assert!(matches!(super::read(&calendar.url, &login, tag.as_deref(), &calendar.name, SystemTime::now()).unwrap(), Read::Same) || tag.is_none());
        }
        assert!(!found.is_empty());
    }

    /// The time read is asked for in queries that meet end to end, none longer than a server may take.
    #[test]
    fn a_long_time_is_asked_for_in_queries_end_to_end() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_000_000);
        let (from, till) = (now - SPAN.0, now + SPAN.1);
        let asked = queries(from, till);
        assert_eq!((asked[0].0, asked[asked.len() - 1].1), (from, till));
        assert!(asked.windows(2).all(|two| two[0].1 == two[1].0));
        let day = Duration::from_secs(86_400);
        // (DingTalk's server took 731 days and refused 733, on 2026-12-25.)
        assert!(asked.iter().all(|(from, till)| from < till && till.duration_since(*from).unwrap() <= 730 * day));
        assert_eq!(queries(now, now + day), vec![(now, now + day)]);
        assert_eq!(queries(now, now + QUERY_MOST + day), vec![(now, now + QUERY_MOST), (now + QUERY_MOST, now + QUERY_MOST + day)]);
    }

    /// DingTalk alone is asked for the time since it came out, up to the time round now.
    #[test]
    fn dingtalk_is_asked_for_what_began_before() {
        let from = SystemTime::UNIX_EPOCH + Duration::from_secs(1_763_000_000);
        let began = SystemTime::UNIX_EPOCH + DINGTALK_BEGAN;
        assert_eq!(stamp(began), "20141201T000000Z");
        for site in ["calendar.dingtalk.com", "Calendar.DingTalk.com:443"] {
            assert_eq!(asked_before(site, from), Some(began));
        }
        for site in ["caldav.feishu.cn", "caldav.icloud.com", "notdingtalk.com", "dingtalk.com.example.com"] {
            assert_eq!(asked_before(site, from), None);
        }
        assert_eq!(asked_before("calendar.dingtalk.com", began), None);
    }

    /// An event comes again by its rule or by its dates, its zone's rules not being its own.
    #[test]
    fn an_event_that_comes_again_is_told_from_one_that_does_not() {
        let event = |more: &str| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Z\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0800\r\nTZOFFSETTO:+0800\r\nRRULE:FREQ=YEARLY\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Z:20200101T090000\r\n{more}END:VEVENT\r\nEND:VCALENDAR\r\n");
        assert!(comes_once(&event("")));
        assert!(comes_once(&event("DESCRIPTION:RRULE:FREQ=WEEKLY\r\n")));
        assert!(!comes_once(&event("RRULE:FREQ=WEEKLY\r\n")));
        assert!(!comes_once(&event("RDATE;TZID=Z:20200103T090000\r\n")));
        // (Not read, or with no event in it: not told to come once, so that it is not left out unsaid.)
        assert!(!comes_once(&"nothing".to_string()));
        assert!(!comes_once(&"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n".to_string()));
    }

    /// An event in two queries' answers is taken once, however each writes where it is, given or only named.
    #[test]
    fn an_event_in_two_queries_is_taken_once() {
        let at = "https://dav.example.com/u/primary/";
        let given = |href: &str, data: &str| (href.to_string(), data.to_string());
        let mut met = HashSet::new();
        let first = unmet(at, (vec![given("/u/primary/a.ics", "a"), given("b%7E.ics", "b")], vec!["c.ics".into()]), &mut met);
        assert_eq!(first, (vec!["a".to_string(), "b".into()], vec!["c.ics".to_string()]));
        let second = unmet(at, (vec![given("https://DAV.example.com/u/primary/a.ics", "a"), given("d.ics", "d")], vec!["/u/primary/b~.ics".into(), "c.ics".into(), "e.ics".into()]), &mut met);
        // (`c.ics`, named and not given yet, is asked for still, and taken where a later query gives it.)
        assert_eq!(second, (vec!["d".to_string()], vec!["c.ics".to_string(), "e.ics".into()]));
        let third = unmet(at, (vec![given("https://dav.example.com:443/u/primary/c.ics", "c")], vec!["e.ics".into()]), &mut met);
        assert_eq!(third, (vec!["c".to_string()], vec!["e.ics".to_string()]));
        assert_eq!(unmet(at, (vec![given("c.ics", "c")], Vec::new()), &mut met), (Vec::new(), Vec::new()));
    }

    /// Events a query names without their data (as Feishu's server answers) are asked for by name in a multiget; those
    /// given are taken as they are.
    #[test]
    fn events_named_without_their_data_are_asked_for() {
        let answer = responses(concat!(
            r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">"#,
            r#"<D:response><D:href>/u/cal/a.ics</D:href><D:propstat><D:prop><D:getetag>1</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>"#,
            r#"<D:propstat><D:prop><C:calendar-data/></D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat></D:response>"#,
            r#"<D:response><D:href>/u/cal/b&amp;c.ics</D:href><D:propstat><D:prop><C:calendar-data>BEGIN:VCALENDAR</C:calendar-data></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"#,
            r#"</D:multistatus>"#
        ))
        .unwrap();
        let (datas, wanting) = held(&answer);
        assert_eq!(datas, [("/u/cal/b&c.ics".to_string(), "BEGIN:VCALENDAR".to_string())]);
        assert_eq!(wanting, ["/u/cal/a.ics"]);
        let asked = multiget(&["/u/cal/a.ics".into(), "/u/cal/b&c.ics".into()]);
        assert!(asked.contains("<c:calendar-multiget") && asked.contains("<d:href>/u/cal/a.ics</d:href><d:href>/u/cal/b&amp;c.ics</d:href>"));
        assert!(roxmltree::Document::parse(&asked).is_ok());
    }

    /// A server written as its name alone is asked over HTTPS, one written with its scheme as written.
    #[test]
    fn a_server_written_without_its_scheme_is_asked_over_https() {
        assert_eq!(with_scheme(" caldav.feishu.cn "), "https://caldav.feishu.cn");
        assert_eq!(with_scheme("caldav.feishu.cn/dav/"), "https://caldav.feishu.cn/dav/");
        assert_eq!(with_scheme("https://caldav.icloud.com"), "https://caldav.icloud.com");
        assert_eq!(with_scheme("http://nas.local:5232"), "http://nas.local:5232");
    }

    #[test]
    fn a_moment_is_written_in_utc_as_icalendar_has_it() {
        assert_eq!(stamp(SystemTime::UNIX_EPOCH), "19700101T000000Z");
        assert_eq!(stamp(SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_243_199)), "20261225T235959Z");
        assert_eq!(stamp(SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400)), "20000229T000000Z");
    }
}
