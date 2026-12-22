//! Calendars read over CalDAV (RFC 4791): a server's address, a user's name and a password made for the purpose (an
//! app password, as iCloud, QQ Mail, DingTalk and Feishu give one), and each calendar the user has there read as a
//! calendar subscribed to is (see `subscribe`), never changed here.
//!
//! The calendars are found as the standard has them found (RFC 6764 and RFC 5397): the address given, else its
//! `/.well-known/caldav`, asked for the user's principal and the principal for where its calendars are, and those
//! listed. Each is then read whole for the time round now (see `SPAN`) by a `calendar-query` REPORT, its events put
//! together as one calendar, and read again only where its `getctag` (or `sync-token`) says it changed.
//!
//! The name and password go only to the site written and the sites beside it under the same parent (iCloud answers
//! `caldav.icloud.com` from `p12-caldav.icloud.com`), never on to another (see `trusted`).

use std::time::{Duration, SystemTime};

use crate::calendar::ics::{self, Component, Property};
use crate::net::{self, Redirects, Request, Response};

/// The most an answer may hold.
const MOST: usize = 16 << 20;
/// How far before and after now a calendar's events are read.
const SPAN: (Duration, Duration) = (Duration::from_secs(400 * 86_400), Duration::from_secs(800 * 86_400));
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
    let mut refused = false;
    for start in [written.clone(), well_known] {
        match home_from(&start, &site, login) {
            Ok(Some(home)) => return calendars_in(&home, &site, login),
            Ok(None) => {}
            Err(Why::Refused) => refused = true,
            Err(Why::Status(_) | Why::NotServer) => {}
            Err(why) => return Err(why),
        }
    }
    Err(if refused { Why::Refused } else { Why::NotServer })
}

/// The server's address as written, over HTTPS where it was written with no scheme (as Feishu and others give it, a
/// name alone: "caldav.feishu.cn").
fn with_scheme(server: &str) -> String {
    let server = server.trim();
    if server.contains("://") { server.to_string() } else { format!("https://{server}") }
}

/// Where the calendars are, asked from `start`: its own calendar home where it says it is one, else its principal's,
/// else none (it is no CalDAV server's).
fn home_from(start: &str, site: &str, login: &Login) -> Result<Option<String>, Why> {
    const ASKED: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:current-user-principal/><c:calendar-home-set/><d:resourcetype/></d:prop></d:propfind>"#;
    let (at, answer) = propfind(start, site, login, "0", ASKED)?;
    let Some(response) = answer.first() else { return Ok(None) };
    if let Some(home) = response.href_of(CALDAV, "calendar-home-set") {
        return Ok(Some(resolved(&at, &home)));
    }
    // (A calendar itself given: the home it is in listed, as its parent.)
    if response.is_calendar() {
        return Ok(Some(parent(&resolved(&at, &response.href))));
    }
    let Some(principal) = response.href_of(DAV, "current-user-principal") else { return Ok(None) };
    let principal = resolved(&at, &principal);
    const HOME: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#;
    let (at, answer) = propfind(&principal, site, login, "0", HOME)?;
    Ok(answer.first().and_then(|response| response.href_of(CALDAV, "calendar-home-set")).map(|home| resolved(&at, &home)))
}

/// The calendars of events in the calendar home `home`.
fn calendars_in(home: &str, site: &str, login: &Login) -> Result<Vec<Found>, Why> {
    const ASKED: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:resourcetype/><d:displayname/><c:supported-calendar-component-set/><a:calendar-color/><s:getctag/><d:sync-token/></d:prop></d:propfind>"#;
    let (at, answer) = propfind(home, site, login, "1", ASKED)?;
    let found: Vec<Found> = answer
        .iter()
        .filter(|response| response.is_calendar() && response.holds_events())
        .map(|response| {
            let url = resolved(&at, &response.href);
            let name = response.text_of(DAV, "displayname").filter(|name| !name.trim().is_empty()).map_or_else(|| last_part(&url), |name| name.trim().to_string());
            Found { colour: response.text_of(APPLE, "calendar-color").and_then(|colour| colour_of(&colour)), tag: response.tag(), url, name }
        })
        .collect();
    if found.is_empty() {
        return Err(Why::NoCalendars);
    }
    Ok(found)
}

/// The calendar at `url` read for `login`, where it changed since it was read at `since` (none: read whole); its
/// name `name` and colour `colour` written in it.
pub fn read(url: &str, login: &Login, since: Option<&str>, name: &str, now: SystemTime) -> Result<Read, Why> {
    let site = site(url).ok_or(Why::Address)?.to_string();
    const TAG: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:s="http://calendarserver.org/ns/"><d:prop><s:getctag/><d:sync-token/></d:prop></d:propfind>"#;
    let (_, answer) = propfind(url, &site, login, "0", TAG)?;
    let tag = answer.first().and_then(Said::tag);
    if since.is_some() && tag.as_deref() == since {
        return Ok(Read::Same);
    }
    let (from, till) = (now - SPAN.0, now + SPAN.1);
    let asked = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{}" end="{}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#,
        stamp(from),
        stamp(till)
    );
    let (_, answer) = ask("REPORT", url, &site, login, "1", &asked)?;
    let (mut datas, wanting) = held(&answer);
    // (Events the query named and did not give, as Feishu's server answers it: asked for by name, some at a time.)
    for some in wanting.chunks(MULTIGET_MOST) {
        let (_, got) = ask("REPORT", url, &site, login, "1", &multiget(some))?;
        datas.extend(held(&got).0);
    }
    Ok(Read::Changed(together(&datas, name).into_bytes(), tag))
}

/// What the responses `answer` hold: each event's data, where it is given, and the `href`s of those not given.
fn held(answer: &[Said]) -> (Vec<String>, Vec<String>) {
    let (mut datas, mut wanting) = (Vec::new(), Vec::new());
    for response in answer {
        match response.text_of(CALDAV, "calendar-data").filter(|data| !data.trim().is_empty()) {
            Some(data) => datas.push(data),
            None if !response.href.is_empty() => wanting.push(response.href.clone()),
            None => {}
        }
    }
    (datas, wanting)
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
/// written as one calendar named `name`.
fn together(datas: &[String], name: &str) -> String {
    let mut zones: Vec<Component> = Vec::new();
    let mut events: Vec<Component> = Vec::new();
    for data in datas {
        let Ok(read) = ics::read(data.as_bytes()) else { continue };
        for calendar in read.into_iter().filter(|component| component.name == "VCALENDAR") {
            for inner in calendar.components {
                match inner.name.as_str() {
                    "VTIMEZONE" if !zones.iter().any(|zone| zone.text("TZID") == inner.text("TZID")) => zones.push(inner),
                    "VEVENT" => events.push(inner),
                    _ => {}
                }
            }
        }
    }
    let property = |name: &str, value: &str| Property { name: name.into(), value: value.into(), ..Property::default() };
    let calendar = Component {
        name: "VCALENDAR".into(),
        properties: vec![property("VERSION", "2.0"), property("PRODID", "-//Glance//CalDAV//EN"), property("X-WR-CALNAME", &ics::text_written(name))],
        components: zones.into_iter().chain(events).collect(),
    };
    ics::written(&[calendar])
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
/// or at one beside it under the same parent where that parent is more than a top-level domain and its own (as
/// `p12-caldav.icloud.com` is beside `caldav.icloud.com`, under `icloud.com`), on the same port.
fn trusted(url: &str, site: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let at = rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let site = site.to_ascii_lowercase();
    if at == site {
        return true;
    }
    let split = |site: &str| -> (String, String) {
        match site.rsplit_once(':').filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit())) {
            Some((host, port)) => (host.to_string(), port.to_string()),
            None => (site.to_string(), String::new()),
        }
    };
    let ((host, port), (site_host, site_port)) = (split(&at), split(&site));
    let Some((_, parent)) = site_host.split_once('.') else { return false };
    port == site_port && parent.contains('.') && host.ends_with(&format!(".{parent}"))
}

/// A response of a multistatus: what it is of (its `href`), and the properties found for it (each `propstat` of
/// status 200, or of none).
struct Said {
    href: String,
    found: Vec<Prop>,
}

/// A property found: its namespace and name, its text, the `href`s in it, and the names of the elements within it
/// (namespace and name) with their `name` attribute where they have one.
struct Prop {
    space: String,
    name: String,
    text: String,
    hrefs: Vec<String>,
    within: Vec<(String, String, Option<String>)>,
}

impl Said {
    fn prop(&self, space: &str, name: &str) -> Option<&Prop> {
        self.found.iter().find(|prop| prop.space == space && prop.name == name)
    }

    fn text_of(&self, space: &str, name: &str) -> Option<String> {
        self.prop(space, name).map(|prop| prop.text.clone())
    }

    fn href_of(&self, space: &str, name: &str) -> Option<String> {
        self.prop(space, name).and_then(|prop| prop.hrefs.first().cloned())
    }

    /// Whether it is a calendar (its `resourcetype` says so).
    fn is_calendar(&self) -> bool {
        self.prop(DAV, "resourcetype").is_some_and(|prop| prop.within.iter().any(|(space, name, _)| space == CALDAV && name == "calendar"))
    }

    /// Whether it holds events: its components named, `VEVENT` among them, or none named (all held).
    fn holds_events(&self) -> bool {
        self.prop(CALDAV, "supported-calendar-component-set")
            .map(|prop| prop.within.iter().filter(|(space, name, _)| space == CALDAV && name == "comp").collect::<Vec<_>>())
            .is_none_or(|comps| comps.is_empty() || comps.iter().any(|(_, _, named)| named.as_deref().is_some_and(|named| named.eq_ignore_ascii_case("VEVENT"))))
    }

    /// What tells its state from a later one: its `getctag`, else its `sync-token`.
    fn tag(&self) -> Option<String> {
        [self.text_of(SERVER, "getctag"), self.text_of(DAV, "sync-token")].into_iter().flatten().map(|tag| tag.trim().to_string()).find(|tag| !tag.is_empty())
    }
}

/// The responses of a multistatus answer.
fn multistatus(answer: &Response) -> Option<Vec<Said>> {
    let text = std::str::from_utf8(&answer.body).ok()?;
    responses(text)
}

fn responses(text: &str) -> Option<Vec<Said>> {
    let document = roxmltree::Document::parse(text).ok()?;
    let root = document.root_element();
    let is = |node: &roxmltree::Node, space: &str, name: &str| node.is_element() && node.tag_name().namespace() == Some(space) && node.tag_name().name() == name;
    if !is(&root, DAV, "multistatus") {
        return None;
    }
    let text_in = |node: roxmltree::Node| node.descendants().filter(|node| node.is_text()).filter_map(|node| node.text()).collect::<String>();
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
                    .map(|prop| Prop {
                        space: prop.tag_name().namespace().unwrap_or_default().to_string(),
                        name: prop.tag_name().name().to_string(),
                        text: text_in(prop),
                        hrefs: prop.descendants().filter(|node| is(node, DAV, "href")).map(|node| text_in(node).trim().to_string()).collect(),
                        within: prop
                            .descendants()
                            .skip(1)
                            .filter(|node| node.is_element())
                            .map(|node| (node.tag_name().namespace().unwrap_or_default().to_string(), node.tag_name().name().to_string(), node.attribute("name").map(str::to_string)))
                            .collect(),
                    })
                    .collect();
                Some(Said { href, found })
            })
            .collect(),
    )
}

/// `href` (as a server writes one: a whole address, a path, or a path from where `at` is) as a whole address.
fn resolved(at: &str, href: &str) -> String {
    let href = href.trim();
    if href.starts_with("https://") || href.starts_with("http://") {
        return href.to_string();
    }
    let origin = origin(at).unwrap_or_default();
    if href.starts_with('/') {
        return format!("{origin}{href}");
    }
    let path = at.split(['?', '#']).next().unwrap_or(at);
    match path.rfind('/') {
        Some(slash) if slash >= origin.len() => format!("{}{href}", &path[..=slash]),
        _ => format!("{origin}/{href}"),
    }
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

/// The last part of `url`'s path, as a name where a calendar has none.
fn last_part(url: &str) -> String {
    url.trim_end_matches('/').rsplit('/').next().unwrap_or(url).to_string()
}

/// The colour `written` (`#RRGGBB`, with or without its alpha) is.
fn colour_of(written: &str) -> Option<u32> {
    let hex = written.trim().strip_prefix('#')?;
    (hex.len() == 6 || hex.len() == 8).then(|| u32::from_str_radix(&hex[..6], 16).ok()).flatten()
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
        let at = "https://caldav.example.com/123/calendars/";
        let found: Vec<Found> = responses(HOME)
            .unwrap()
            .iter()
            .filter(|response| response.is_calendar() && response.holds_events())
            .map(|response| Found { url: resolved(at, &response.href), name: response.text_of(DAV, "displayname").unwrap_or_default(), colour: response.text_of(APPLE, "calendar-color").and_then(|c| colour_of(&c)), tag: response.tag() })
            .collect();
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0], Found { url: "https://caldav.example.com/123/calendars/work/".into(), name: "工作".into(), colour: Some(0x34C759), tag: Some("\"ct-7\"".into()) });
        assert_eq!((found[1].url.as_str(), found[1].tag.as_deref(), found[1].colour), ("https://p12-caldav.icloud.com/123/calendars/home", Some("http://x/s/9"), None));
        assert_eq!(last_part(&found[1].url), "home");
    }

    #[test]
    fn a_principal_and_its_home_are_read_from_where_they_are_said() {
        let answer = r#"<d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav"><d:response><d:href>/</d:href><d:propstat><d:prop>
            <d:current-user-principal><d:href>/principals/users/u%40example.com/</d:href></d:current-user-principal>
            <cal:calendar-home-set><d:href>https://dav.example.com:8443/calendars/u%40example.com/</d:href></cal:calendar-home-set>
            </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        let response = &responses(answer).unwrap()[0];
        assert_eq!(response.href_of(DAV, "current-user-principal").as_deref(), Some("/principals/users/u%40example.com/"));
        assert_eq!(response.href_of(CALDAV, "calendar-home-set").as_deref(), Some("https://dav.example.com:8443/calendars/u%40example.com/"));
        assert!(!response.is_calendar());
        assert!(responses("<html><body>sign in</body></html>").is_none() && responses("not xml").is_none());
    }

    #[test]
    fn hrefs_are_read_against_where_they_were_answered_from() {
        assert_eq!(resolved("https://a.b/dav/x/", "/p/u/"), "https://a.b/p/u/");
        assert_eq!(resolved("https://a.b:8443/dav/x/", "/p/u/"), "https://a.b:8443/p/u/");
        assert_eq!(resolved("https://a.b/dav/x/", "cal/"), "https://a.b/dav/x/cal/");
        assert_eq!(resolved("https://a.b/dav/x", "cal/"), "https://a.b/dav/cal/");
        assert_eq!(resolved("https://a.b", "cal/"), "https://a.b/cal/");
        assert_eq!(resolved("https://a.b/x/", " https://c.d/e "), "https://c.d/e");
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
        assert!(!trusted("https://a.example.com/", "example.com"));
        assert!(trusted("https://dav.example.com:8443/x", "dav.example.com:8443"));
        assert!(!trusted("https://dav.example.com/x", "dav.example.com:8443"));
        assert!(!trusted("https://b.example.com:9/x", "a.example.com:8"));
    }

    /// Each event as the server holds it, a calendar of its own, put together as one: every event, each time zone once,
    /// the calendar named as asked.
    #[test]
    fn a_servers_events_are_put_together_as_one_calendar() {
        let zone = "BEGIN:VTIMEZONE\r\nTZID:Asia/Shanghai\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0800\r\nTZOFFSETTO:+0800\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n";
        let event = |uid: &str| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{zone}BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART;TZID=Asia/Shanghai:20261220T090000\r\nSUMMARY:会议 {uid}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let text = together(&[event("a"), event("b"), "not a calendar".into()], "工作; 日程");
        let calendar = ics::read(text.as_bytes()).unwrap().remove(0);
        assert_eq!(calendar.text("X-WR-CALNAME").as_deref(), Some("工作; 日程"));
        let (mut zones, mut events) = (Vec::new(), Vec::new());
        calendar.each("VTIMEZONE", &mut zones);
        calendar.each("VEVENT", &mut events);
        assert_eq!(zones.len(), 1);
        assert_eq!(events.iter().map(|event| event.text("UID").unwrap()).collect::<Vec<_>>(), ["a", "b"]);
    }

    /// A real server's calendars found and read, as `GLANCE_CALDAV_SERVER`, `_USER` and `_PASSWORD` say (none of them
    /// printed): how many calendars, and how many events each holds.
    #[test]
    #[ignore]
    fn reads_a_real_servers_calendars() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} not set"));
        let login = Login { user: var("GLANCE_CALDAV_USER"), password: var("GLANCE_CALDAV_PASSWORD") };
        let found = find(&var("GLANCE_CALDAV_SERVER"), &login).unwrap();
        for calendar in &found {
            let Read::Changed(bytes, tag) = read(&calendar.url, &login, None, &calendar.name, SystemTime::now()).unwrap() else { panic!("asked whole") };
            let mut events = Vec::new();
            let read = ics::read(&bytes).unwrap();
            read[0].each("VEVENT", &mut events);
            println!("{}: {} events, colour {:?}, tag {}", calendar.name, events.len(), calendar.colour, tag.is_some());
            // (Each of December 2026 and January 2027 as Glance reads it, at this PC: its title, and when, as walls here.)
            use crate::calendar::events::{expand, records, Range, When, Zones};
            use crate::calendar::zone::wall_of;
            let zones = Zones::of(&read[0]);
            let here = crate::calendar::zone::windows_zones::this_pc();
            let here = here.as_ref();
            let range = Range { from: crate::todo::Day::of(2026, 12, 1).unwrap(), to: crate::todo::Day::of(2027, 2, 1).unwrap(), here };
            for record in records(&read[0]) {
                for one in expand(&record, &zones, &range).occurrences {
                    match one.when {
                        When::Timed { start, end } => println!("  {} | {:?} to {:?} | {}", one.title, wall_of(here, start), wall_of(here, end), one.place),
                        other => println!("  {} | {:?} | {}", one.title, other, one.place),
                    }
                }
            }
            assert!(matches!(super::read(&calendar.url, &login, tag.as_deref(), &calendar.name, SystemTime::now()).unwrap(), Read::Same) || tag.is_none());
        }
        assert!(!found.is_empty());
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
        assert_eq!(datas, ["BEGIN:VCALENDAR"]);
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
