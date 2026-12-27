//! Calendars subscribed to by their addresses: iCalendar files read over HTTPS (a `webcal://` address read as
//! `https://`), never changed here. Each is read as it is added, again every half hour while Glance runs (five minutes
//! after a reading failed), and kept on this PC as last read: shown so at once as Glance starts, and while a reading
//! fails (a red dot on the lane then, why in its hover card).
//!
//! An address may hold the calendar's own key (a private address of a Google calendar, a school's timetable): it is
//! kept on this PC alone, protected for this Windows user (see `secret`), never in the settings (which may go with the
//! user to another PC), nor in a log. The settings hold what the calendar is known by, its name and colour, and its
//! site. A reading asks only for what changed since the last (by its `ETag` and `Last-Modified`).
//!
//! A calendar on a CalDAV server is followed as one subscribed to is, known by a key of its own kind (`dav:`): its
//! address on the server and the user's name and password for it kept on this PC alone, protected as an address is,
//! and read as `caldav` reads one (again only where it changed, by the tag the server gives it).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime};

use crate::calendar::caldav;
use crate::calendar::ics::{self, Component};
use crate::calendar::store::{self, Calendar, Kind, State};
use crate::settings::CalendarSubscription;
use crate::ui::text::Lang;

/// How long a calendar read stands before it is read again: one at an address (asked whether it changed since, where
/// its server tells, else read whole), and one on a CalDAV server (asked first only whether it changed, as an account's
/// calendars are, see `account`).
pub const EVERY: Duration = Duration::from_secs(10 * 60);
const DAV_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long after a reading failed it is tried again.
const RETRY: Duration = Duration::from_secs(5 * 60);
/// The most a calendar's file may hold.
const MOST: usize = 16 << 20;
/// What addresses are protected with besides the user's own key (see `secret`).
const ENTROPY: &[u8] = b"Glance calendar address";

/// Why a calendar subscribed to was not read, or not added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// Not begun with `https://` or `webcal://`.
    Scheme,
    /// Begun so, and still no address (no site, a port that is no number, a space in it).
    Address,
    Unreached,
    TooLarge,
    /// Answered with this status.
    Status(u32),
    /// What it answered is no calendar.
    NotCalendar,
    /// Subscribed to already.
    Already,
    /// Its address is not kept on this PC (the settings came from another).
    Unkept,
    /// A CalDAV server refused the name or the password.
    Refused,
    /// What answered is no CalDAV server.
    NotServer,
    /// The account has no calendar of events on the server.
    NoCalendars,
}

impl From<caldav::Why> for Why {
    fn from(why: caldav::Why) -> Self {
        match why {
            caldav::Why::Address => Why::Address,
            caldav::Why::Unreached => Why::Unreached,
            caldav::Why::TooLarge => Why::TooLarge,
            caldav::Why::Refused => Why::Refused,
            caldav::Why::NotServer => Why::NotServer,
            caldav::Why::NoCalendars => Why::NoCalendars,
            caldav::Why::Status(status) => Why::Status(status),
        }
    }
}

impl Why {
    /// What is said of it, in `lang`.
    pub fn said(self, lang: Lang) -> String {
        let zh = lang == Lang::Zh;
        let pick = |a: &str, b: &str| if zh { a.to_string() } else { b.to_string() };
        match self {
            Why::Scheme => pick("地址应以 https:// 或 webcal:// 开头", "The address should begin with https:// or webcal://"),
            Why::Address => pick("地址无效", "The address isn't valid"),
            Why::Unreached => pick("无法连接到服务器", "Couldn't reach the server"),
            Why::TooLarge => pick("日历文件超过 16 MB", "The calendar file is over 16 MB"),
            Why::Status(401 | 403) => pick("服务器拒绝访问，地址可能已失效", "The server refused access. The address may have expired"),
            Why::Status(404 | 410) => pick("找不到此日历", "The calendar wasn't found"),
            Why::Status(status) if zh => format!("服务器返回错误 {status}"),
            Why::Status(status) => format!("The server returned error {status}"),
            Why::NotCalendar => pick("此地址不是日历的订阅地址", "This isn't a calendar subscription address"),
            Why::Already => pick("已订阅此日历", "Already subscribed"),
            Why::Unkept => pick("本机未保存订阅地址，请移除后重新添加", "Its address isn't kept on this PC. Remove it and add it again"),
            Why::Refused => pick("用户名或密码不正确", "The user name or password is incorrect"),
            Why::NotServer => pick("此地址不是 CalDAV 服务器", "This isn't a CalDAV server"),
            Why::NoCalendars => pick("此账号没有可显示的日历", "This account has no calendars to show"),
        }
    }
}

/// The address a calendar written as `written` is read from: `webcal://` and `webcals://` read over HTTPS, the rest as
/// written (HTTPS only, see `net`), spaces round it left out.
pub fn address(written: &str) -> Result<String, Why> {
    let written = written.trim();
    let (scheme, rest) = written.split_once("://").ok_or(Why::Scheme)?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "webcal" | "webcals" | "https" => "https",
        "http" => "http",
        _ => return Err(Why::Scheme),
    };
    // Its site: a name, and a port only as a number.
    let site = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = site.rsplit_once(':').unwrap_or((site, "0"));
    let named = !name.is_empty() && !name.contains(':') && !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
    if !named || rest.contains(char::is_whitespace) {
        return Err(Why::Address);
    }
    Ok(format!("{scheme}://{rest}"))
}

/// What a calendar newly subscribed to is known by: made up at random (one made of its address would tell it).
fn new_key() -> String {
    key_of("sub")
}

/// A key of kind `kind` made up at random (see `new_key`).
fn key_of(kind: &str) -> String {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 8];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().expect("the system's random numbers");
    format!("{kind}:{}", crate::secret::hex(&bytes))
}

/// Whether the calendar `key` is read from a CalDAV server (see `add_server`).
pub fn on_server(key: &str) -> bool {
    key.starts_with("dav:")
}

/// The name `calendar` read from `url` goes by: its own (`X-WR-CALNAME`), else its site's.
pub fn named(calendar: &Component, url: &str) -> String {
    calendar.text("X-WR-CALNAME").map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).unwrap_or_else(|| site_of(url).to_string())
}

/// The site `url` is of (its host, and its port where it names one).
fn site_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// The colour of a calendar subscribed to: its own (`X-APPLE-CALENDAR-COLOR`, `#RRGGBB` with or without its alpha),
/// else the first of the events' colours none of `taken` is (else one after them all, in turn).
pub fn colour(calendar: &Component, taken: &[u32]) -> u32 {
    let own = calendar.text("X-APPLE-CALENDAR-COLOR").and_then(|written| caldav::colour_of(&written));
    own.unwrap_or_else(|| {
        let colours = store::COLOURS.map(|colour| colour.1);
        colours.iter().copied().find(|colour| !taken.contains(colour)).unwrap_or(colours[taken.len() % colours.len()])
    })
}

/// What a reading found.
enum Read {
    /// The calendar as its text, as read, and what tells it from later ones (its `ETag` and `Last-Modified`).
    Changed(Vec<u8>, Component, Option<String>, Option<String>),
    /// The same as when `since` was read.
    Same,
}

/// The calendar at `url`, where it changed since the reading `since` (none: read whole).
fn fetch(url: &str, since: Option<&Kept>) -> Result<Read, Why> {
    let mut asked: Vec<(&str, &str)> = Vec::new();
    if let Some(tag) = since.and_then(|since| since.tag.as_deref()) {
        asked.push(("If-None-Match", tag));
    }
    if let Some(modified) = since.and_then(|since| since.modified.as_deref()) {
        asked.push(("If-Modified-Since", modified));
    }
    let request = crate::net::Request { headers: &asked, ..crate::net::Request::get(url, MOST) };
    let answer = crate::net::call(&request).map_err(|failed| match failed {
        crate::net::Failed::Address => Why::Address,
        crate::net::Failed::Unreached => Why::Unreached,
        crate::net::Failed::TooLarge => Why::TooLarge,
    })?;
    match answer.status {
        304 if since.is_some() => Ok(Read::Same),
        200 => {
            let calendar = calendar_of(&answer.body).ok_or(Why::NotCalendar)?;
            let (tag, modified) = (answer.header("ETag").map(str::to_string), answer.header("Last-Modified").map(str::to_string));
            Ok(Read::Changed(answer.body, calendar, tag, modified))
        }
        status => Err(Why::Status(status)),
    }
}

/// The calendar `bytes` hold (their first `VCALENDAR`).
fn calendar_of(bytes: &[u8]) -> Option<Component> {
    ics::read(bytes).ok()?.into_iter().find(|component| component.name.eq_ignore_ascii_case("VCALENDAR"))
}

/// The calendar written as `written` read, to be subscribed to (none of `kept` already): its key, name, colour and site,
/// and its address and text kept on this PC (shown at once as it is added). Takes as long as the reading does.
pub fn add(written: &str, kept: &[CalendarSubscription]) -> Result<CalendarSubscription, Why> {
    let url = address(written)?;
    if kept.iter().any(|subscription| kept_of(&subscription.key).and_then(|kept| kept.url()).as_deref() == Some(url.as_str())) {
        return Err(Why::Already);
    }
    let Read::Changed(bytes, calendar, tag, modified) = fetch(&url, None)? else { unreachable!("asked whole") };
    let key = new_key();
    let url_kept = crate::secret::protect_text(&url, ENTROPY).ok_or(Why::Unkept)?;
    if !keep(&key, &Kept { url: url_kept, tag, modified, read: seconds(SystemTime::now()), dav: None, day: None }, Some(&bytes)) {
        forget(&key);
        return Err(Why::Unkept);
    }
    let taken: Vec<u32> = kept.iter().map(|subscription| subscription.colour).collect();
    Ok(CalendarSubscription { name: named(&calendar, &url), colour: colour(&calendar, &taken), site: site_of(&url).to_string(), key })
}

/// The calendars of events `user` has on the CalDAV server at `server` (signed in with `password`), each to be followed
/// as one subscribed to (those of `kept` already left out): its key, name, colour and site, and its address on the
/// server, the name and password, and its text kept on this PC (shown at once as it is added). Those of `kept` followed
/// with another name or password (one made anew, the last let go of) are read with these from now on, as they are kept
/// and shown (see `renew`), and are not added again. Takes as long as the server's answers do. Each is read before any
/// is kept: one not read, or not kept, and none is added, nothing of them left on this PC. Already where each is
/// followed with these.
pub fn add_server(server: &str, user: &str, password: &str, kept: &[CalendarSubscription]) -> Result<Vec<CalendarSubscription>, Why> {
    let login = caldav::Login { user: user.trim().to_string(), password: password.to_string() };
    let found = caldav::find(server, &login)?;
    let (new, renewed) = sorted(found, kept, &login);
    if new.is_empty() && renewed.is_empty() {
        return Err(Why::Already);
    }
    let dav = crate::secret::protect_text(&serde_json::json!({ "user": login.user, "password": login.password }).to_string(), ENTROPY).ok_or(Why::Unkept)?;
    let mut taken: Vec<u32> = kept.iter().map(|subscription| subscription.colour).collect();
    let read_whole = |url: &str, name: &str| -> Result<(Vec<u8>, Option<String>, SystemTime), Why> {
        let now = SystemTime::now();
        let caldav::Read::Changed(bytes, tag) = caldav::read(url, &login, None, name, now)? else { unreachable!("asked whole") };
        Ok((bytes, tag, now))
    };
    let kept_as = |url: &str, tag: Option<String>, now: SystemTime| crate::secret::protect_text(url, ENTROPY).map(|url| Kept { url, tag, modified: None, read: seconds(now), dav: Some(dav.clone()), day: Some(day_of(now)) });
    let mut read = Vec::new();
    for found in new {
        let (bytes, tag, now) = read_whole(&found.url, &found.name)?;
        read.push((found, bytes, tag, now));
    }
    let mut read_again = Vec::new();
    for (subscription, url) in renewed {
        let (bytes, tag, now) = read_whole(&url, &subscription.name)?;
        read_again.push((subscription.key, kept_as(&url, tag, now), bytes));
    }
    let mut added: Vec<CalendarSubscription> = Vec::new();
    for (found, bytes, tag, now) in read {
        let key = key_of("dav");
        if !kept_as(&found.url, tag, now).is_some_and(|kept| keep(&key, &kept, Some(&bytes))) {
            for key in added.iter().map(|subscription| subscription.key.as_str()).chain([key.as_str()]) {
                forget(key);
            }
            return Err(Why::Unkept);
        }
        let colour = found.colour.unwrap_or_else(|| colour(&Component::default(), &taken));
        taken.push(colour);
        added.push(CalendarSubscription { key, name: found.name, colour, site: site_of(&found.url).to_string() });
    }
    for (key, kept, bytes) in read_again {
        if !kept.is_some_and(|kept| renew(&key, &kept, &bytes)) {
            let_go(&added);
            return Err(Why::Unkept);
        }
    }
    Ok(added)
}

/// Of the calendars `found` on a server with `login`, those none of `kept` follows, and those followed with another
/// name or password (each with its address on the server). Those followed with `login` are neither.
fn sorted(found: Vec<caldav::Found>, kept: &[CalendarSubscription], login: &caldav::Login) -> (Vec<caldav::Found>, Vec<(CalendarSubscription, String)>) {
    let followed: Vec<(&CalendarSubscription, Kept)> = kept.iter().filter(|subscription| on_server(&subscription.key)).filter_map(|subscription| Some((subscription, kept_of(&subscription.key)?))).collect();
    let (mut new, mut renewed) = (Vec::new(), Vec::new());
    for found in found {
        match followed.iter().find(|(_, kept)| kept.url().as_deref() == Some(found.url.as_str())) {
            None => new.push(found),
            Some((subscription, kept)) if kept.login().as_ref() != Some(login) => renewed.push(((*subscription).clone(), found.url)),
            Some(_) => {}
        }
    }
    (new, renewed)
}

/// What is kept on this PC of a calendar subscribed to, besides its text: its address (protected, see `secret`), what
/// tells its last reading from later ones, and when that was (seconds since 1970). And for one on a CalDAV server, the
/// name and password it is read with.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
struct Kept {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modified: Option<String>,
    read: u64,
    /// A calendar on a CalDAV server: the user's name and password there (protected, see `secret`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dav: Option<String>,
    /// And the day (see `day_of`) it was last read whole: its events read for the time round then (see `caldav::read`),
    /// read whole again on another day, the time round now gone on, whatever its tag says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    day: Option<u64>,
}

impl Kept {
    /// Its address, as it was protected.
    fn url(&self) -> Option<String> {
        crate::secret::unprotect_text(&self.url, ENTROPY)
    }

    /// The user's name and password on its CalDAV server, as they were protected.
    fn login(&self) -> Option<caldav::Login> {
        let login: serde_json::Value = serde_json::from_str(&crate::secret::unprotect_text(self.dav.as_deref()?, ENTROPY)?).ok()?;
        Some(caldav::Login { user: login["user"].as_str()?.to_string(), password: login["password"].as_str()?.to_string() })
    }

    /// When it was last read.
    fn read_at(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(self.read)
    }

    /// How long what was read of it stands (see `EVERY`).
    fn stands(&self) -> Duration {
        if self.dav.is_some() { DAV_EVERY } else { EVERY }
    }
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// The day `at` is in, counted from 1970-01-01 (UTC).
fn day_of(at: SystemTime) -> u64 {
    seconds(at) / 86_400
}

/// The folder the calendars subscribed to are kept in, and the name there of the calendar `key`'s file of `kind`.
fn folder() -> PathBuf {
    crate::settings::local_dir().join("calendars")
}

fn file(key: &str, kind: &str) -> String {
    format!("{}.{kind}", key.replace(':', "-"))
}

/// What is kept of the calendar `key` (see `Kept`), where it is.
fn kept_of(key: &str) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(folder().join(file(key, "json"))).ok()?).ok()
}

/// The calendar `key` as last read.
fn last(key: &str) -> Option<Component> {
    calendar_of(&std::fs::read(folder().join(file(key, "ics"))).ok()?)
}

/// `kept` kept as what is known of the calendar `key`, with its text where it was read anew (the text first: what is
/// kept never tells of a reading whose text is not there). Whether it was kept (where not, that is noted).
fn keep(key: &str, kept: &Kept, text: Option<&[u8]>) -> bool {
    let dir = folder();
    let written = std::fs::create_dir_all(&dir)
        .and_then(|()| text.map_or(Ok(()), |text| crate::elevation::write_in_place(&dir, &file(key, "ics"), text)))
        .and_then(|()| crate::elevation::write_in_place(&dir, &file(key, "json"), &serde_json::to_vec(kept).unwrap_or_default()));
    if let Err(error) = &written {
        crate::journal::note(format!("calendar: a subscription not kept ({error})"));
    }
    written.is_ok()
}

/// What is kept on this PC of the calendars `added` let go of: read to be added, and not added (the window they were
/// added from closed first).
pub fn let_go(added: &[CalendarSubscription]) {
    for subscription in added {
        forget(&subscription.key);
    }
}

/// What is kept of the calendar `key` let go of.
fn forget(key: &str) {
    for kind in ["ics", "json"] {
        let _ = std::fs::remove_file(folder().join(file(key, kind)));
    }
}

/// The calendars subscribed to, as the settings have them, whether they changed since the thread last looked, and those
/// whose kept reading was renewed since (see `renew`), by their keys.
struct Followed {
    subscriptions: Vec<CalendarSubscription>,
    changed: bool,
    renewed: Vec<String>,
}

impl Followed {
    fn follows(&self, key: &str) -> bool {
        self.subscriptions.iter().any(|subscription| subscription.key == key)
    }
}

static FOLLOWED: Mutex<Followed> = Mutex::new(Followed { subscriptions: Vec::new(), changed: false, renewed: Vec::new() });
static WAKE: Condvar = Condvar::new();
/// Held while what is kept of a calendar followed is written (by its thread, or renewed: see `renew`), so that one
/// written knows of the other.
static KEEPING: Mutex<()> = Mutex::new(());

/// The calendars subscribed to as `settings` have them: those added read, those taken away no longer shown, and what is
/// kept of them let go of at once (its address and password with it), not once the thread has read those due (it may
/// wait on another's server meanwhile, and Glance end before).
pub fn follow_settings(settings: &crate::settings::Settings) {
    let mut followed = FOLLOWED.lock().unwrap();
    if followed.subscriptions != settings.calendar_subscriptions {
        for gone in followed.subscriptions.iter().filter(|was| !settings.calendar_subscriptions.iter().any(|now| now.key == was.key)) {
            forget(&gone.key);
        }
        followed.subscriptions = settings.calendar_subscriptions.clone();
        followed.changed = true;
        WAKE.notify_one();
    }
}

/// `kept` kept for the calendar `key` with its text (see `keep`), by its thread, where it is followed still and what is
/// kept of it was not renewed since it was read (see `renew`): whether it was written, none where it was not to be.
/// (Taken away as it was written, nothing of it is left.)
fn kept_if_followed(key: &str, kept: &Kept, text: Option<&[u8]>) -> Option<bool> {
    let _keeping = KEEPING.lock().unwrap();
    let wanted = |followed: &Followed| followed.follows(key) && !followed.renewed.iter().any(|renewed| renewed == key);
    if !wanted(&FOLLOWED.lock().unwrap()) {
        return None;
    }
    let written = keep(key, kept, text);
    if !FOLLOWED.lock().unwrap().follows(key) {
        forget(key);
        return None;
    }
    Some(written)
}

/// What is kept of the calendar followed `key` written anew, as `kept` and its text `text` (read with another name or
/// password: see `add_server`), its thread told to take it up: whether it was kept (none of it where it is no longer
/// followed). What its thread was reading meanwhile is not kept over it (see `kept_if_followed`).
fn renew(key: &str, kept: &Kept, text: &[u8]) -> bool {
    let _keeping = KEEPING.lock().unwrap();
    let written = keep(key, kept, Some(text));
    let mut followed = FOLLOWED.lock().unwrap();
    if !followed.follows(key) {
        forget(key);
        return true;
    }
    if written {
        followed.renewed.push(key.to_string());
        followed.changed = true;
        WAKE.notify_one();
    }
    written
}

/// A calendar subscribed to as shown: as it was added, as last read (and what is kept of that), and when it is read
/// next.
struct Shown {
    subscription: CalendarSubscription,
    calendar: Option<Component>,
    kept: Option<Kept>,
    next: SystemTime,
}

/// The calendars subscribed to, by their keys.
pub(super) fn followed() -> Vec<String> {
    FOLLOWED.lock().unwrap().subscriptions.iter().map(|subscription| subscription.key.clone()).collect()
}

/// Reads the calendars subscribed to on a thread of its own, `told` after each change to what is shown.
pub fn start(told: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("glance: calendar subscriptions".into()).spawn(move || {
        let mut shown: HashMap<String, Shown> = HashMap::new();
        loop {
            let (subscriptions, renewed) = {
                let mut followed = FOLLOWED.lock().unwrap();
                followed.changed = false;
                (followed.subscriptions.clone(), std::mem::take(&mut followed.renewed))
            };
            let mut changed = false;
            // Taken away: no longer shown, nor kept.
            shown.retain(|key, _| {
                let stays = subscriptions.iter().any(|subscription| subscription.key == *key);
                if !stays {
                    store::unpublish(key);
                    forget(key);
                    changed = true;
                }
                stays
            });
            // Renewed: taken as it is kept now (as an added one is, below).
            for key in renewed {
                shown.remove(&key);
            }
            let now = SystemTime::now();
            for subscription in &subscriptions {
                match shown.get_mut(&subscription.key) {
                    // Added (or Glance started): shown as last read, read again once that is due.
                    None => {
                        let kept = kept_of(&subscription.key);
                        let calendar = kept.as_ref().and_then(|_| last(&subscription.key));
                        let next = match (&kept, &calendar) {
                            (Some(kept), Some(_)) => kept.read_at() + kept.stands(),
                            _ => now,
                        };
                        let state = if next > now { State::Ready } else { State::Reading };
                        publish(subscription, calendar.as_ref(), state);
                        shown.insert(subscription.key.clone(), Shown { subscription: subscription.clone(), calendar, kept, next });
                        changed = true;
                    }
                    // Renamed or coloured anew.
                    Some(was) if was.subscription != *subscription => {
                        was.subscription = subscription.clone();
                        publish(subscription, was.calendar.as_ref(), store::state_of(&subscription.key).unwrap_or(State::Ready));
                        changed = true;
                    }
                    Some(_) => {}
                }
            }
            if changed {
                told();
            }
            // Those due read, one at a time, while the settings stay as they were (else taken up first: one taken away
            // never asked for, nor what was read of it kept or shown).
            let due: Vec<String> = shown.iter().filter(|(_, shown)| shown.next <= now).map(|(key, _)| key.clone()).collect();
            for key in due {
                if FOLLOWED.lock().unwrap().changed {
                    break;
                }
                let Some(was) = shown.get_mut(&key) else { continue };
                // (Asked for what changed only where its text is there to be kept, and a CalDAV calendar's only where it
                // was read whole today.)
                let since = was.kept.as_ref().filter(|_| was.calendar.is_some());
                let today = day_of(SystemTime::now());
                let read = match was.kept.as_ref().map(|kept| (kept.url(), kept.dav.is_some().then(|| kept.login()))) {
                    Some((Some(url), Some(Some(login)))) => caldav::read(&url, &login, since.filter(|since| since.day == Some(today)).and_then(|since| since.tag.as_deref()), &was.subscription.name, SystemTime::now())
                        .map_err(Why::from)
                        .and_then(|read| match read {
                            caldav::Read::Same => Ok(Read::Same),
                            caldav::Read::Changed(bytes, tag) => calendar_of(&bytes).map(|calendar| Read::Changed(bytes, calendar, tag, None)).ok_or(Why::NotCalendar),
                        }),
                    Some((Some(url), None)) => fetch(&url, since),
                    _ => Err(Why::Unkept),
                };
                let Some(state) = taken(&key, was, read, today, SystemTime::now()) else { break };
                publish(&was.subscription, was.calendar.as_ref(), state);
                told();
            }
            // Till the next is due, or the settings change.
            let wait = shown.values().map(|shown| shown.next.duration_since(SystemTime::now()).unwrap_or_default()).min().unwrap_or(EVERY);
            let followed = FOLLOWED.lock().unwrap();
            let _ = WAKE.wait_timeout_while(followed, wait, |followed| !followed.changed).unwrap();
        }
    });
}

/// A reading `read` of the calendar `key` (shown as `was`), made on the day `today`, taken at `now`: what it read kept,
/// when it is read next, and how it is to be shown. None where it is not to be (taken away, or what is kept of it
/// renewed, as it was read: see `kept_if_followed`), nothing of it kept nor shown.
fn taken(key: &str, was: &mut Shown, read: Result<Read, Why>, today: u64, now: SystemTime) -> Option<State> {
    let wanted = |followed: &Followed| followed.follows(key) && !followed.renewed.iter().any(|renewed| renewed == key);
    if !wanted(&FOLLOWED.lock().unwrap()) {
        return None;
    }
    match read {
        Ok(Read::Changed(bytes, calendar, tag, modified)) => {
            let mut kept = was.kept.clone().unwrap_or_default();
            (kept.read, kept.tag, kept.modified) = (seconds(now), tag, modified);
            if kept.dav.is_some() {
                kept.day = Some(today);
            }
            // (What tells this reading from later ones taken only with its text kept: where that was not written, what
            // is kept still tells of the text kept, and the next reading asks for what changed since that.)
            if kept_if_followed(key, &kept, Some(&bytes))? {
                was.kept = Some(kept);
            }
            was.calendar = Some(calendar);
        }
        Ok(Read::Same) => {
            let kept = was.kept.get_or_insert_with(Kept::default);
            kept.read = seconds(now);
            kept_if_followed(key, kept, None)?;
        }
        Err(why) => {
            let said = why.said(crate::update::language());
            was.next = now + RETRY;
            return Some(if was.calendar.is_some() { State::Stale(said) } else { State::Problem(said) });
        }
    }
    was.next = now + was.kept.as_ref().map_or(EVERY, Kept::stands);
    Some(State::Ready)
}

/// `subscription` shown, as `calendar` holds it (none: nothing read yet), `state`.
fn publish(subscription: &CalendarSubscription, calendar: Option<&Component>, state: State) {
    let empty = Component { name: "VCALENDAR".into(), ..Component::default() };
    store::publish(Calendar::of(&subscription.key, &subscription.name, subscription.colour, Kind::Subscription, false, calendar.unwrap_or(&empty), state));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calendar(lines: &str) -> Component {
        calendar_of(format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{lines}END:VCALENDAR\r\n").as_bytes()).unwrap()
    }

    #[test]
    fn an_address_is_read_over_https_as_written() {
        assert_eq!(address("  webcal://p.example.edu/timetable.ics ").as_deref(), Ok("https://p.example.edu/timetable.ics"));
        assert_eq!(address("WEBCALS://a.b/c").as_deref(), Ok("https://a.b/c"));
        assert_eq!(address("https://calendar.google.com/calendar/ical/x/basic.ics").as_deref(), Ok("https://calendar.google.com/calendar/ical/x/basic.ics"));
        assert_eq!(address("https://a.b:8443/c?d=e:f").as_deref(), Ok("https://a.b:8443/c?d=e:f"));
        // (Plain HTTP passed on as it is, for `net` to refuse.)
        assert_eq!(address("http://127.0.0.1:8000/a.ics").as_deref(), Ok("http://127.0.0.1:8000/a.ics"));
        for wrong in ["", "calendar.ics", "ftp://a.b/c"] {
            assert_eq!(address(wrong), Err(Why::Scheme), "{wrong}");
        }
        // (The last two written over each other, as a paste twice may leave them.)
        for wrong in ["https://", "https:///x", "https://a b/c", "https://a.b:/c", "https://a.b:x/c", "webcal://127.0.0.1:8webcal://127.0.0.1:8790/a.ics"] {
            assert_eq!(address(wrong), Err(Why::Address), "{wrong}");
        }
    }

    /// A calendar subscribed to is known by a key made up for it, its address kept beside its text protected (the
    /// address nowhere in the clear), all of it let go of as it is taken away. An address subscribed to already is not
    /// added again.
    #[test]
    fn an_address_is_kept_protected_on_this_pc_alone() {
        let key = new_key();
        assert!(key.starts_with("sub:") && key.len() == 20 && key != new_key(), "{key}");
        let url = "https://p.example.edu/timetable.ics?token=made-up-1234";
        let kept = Kept { url: crate::secret::protect_text(url, ENTROPY).unwrap(), tag: Some("\"v1\"".into()), modified: None, read: 1_700_000_000, dav: None, day: None };
        keep(&key, &kept, Some(b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"));
        let written = std::fs::read_to_string(folder().join(file(&key, "json"))).unwrap();
        assert!(!written.contains("token") && !written.contains("example"), "{written}");
        assert!(!file(&key, "json").contains(':'));
        assert_eq!(kept_of(&key), Some(kept.clone()));
        assert_eq!(kept_of(&key).and_then(|kept| kept.url()).as_deref(), Some(url));
        assert!(last(&key).is_some());
        let subscribed = [CalendarSubscription { key: key.clone(), name: "t".into(), colour: 0, site: "p.example.edu".into() }];
        assert_eq!(add(" https://p.example.edu/timetable.ics?token=made-up-1234", &subscribed), Err(Why::Already));
        assert_eq!(add("webcal://p.example.edu/timetable.ics?token=made-up-1234", &subscribed), Err(Why::Already));
        assert_eq!(add("calendar.ics", &subscribed), Err(Why::Scheme));
        forget(&key);
        assert!(kept_of(&key).is_none() && last(&key).is_none());
    }

    #[test]
    fn a_calendar_is_named_and_coloured_as_it_says_else_by_its_site_and_a_colour_not_taken() {
        let own = calendar("X-WR-CALNAME:课程表\r\nX-APPLE-CALENDAR-COLOR:#34C759FF\r\n");
        assert_eq!(named(&own, "https://a.b/c.ics"), "课程表");
        assert_eq!(colour(&own, &[]), 0x34c759);
        let bare = calendar("X-WR-CALNAME: \r\n");
        assert_eq!(named(&bare, "https://p.example.edu/t.ics?u=1"), "p.example.edu");
        let first = store::COLOURS[0].1;
        assert_eq!(colour(&bare, &[]), first);
        assert_eq!(colour(&bare, &[first]), store::COLOURS[1].1);
        let all: Vec<u32> = store::COLOURS.map(|colour| colour.1).to_vec();
        assert_eq!(colour(&bare, &all), store::COLOURS[all.len() % all.len()].1);
    }

    /// The calendars followed as the tests below set them, one test at a time (see `follow_settings`).
    static FOLLOWING: Mutex<()> = Mutex::new(());

    fn following(subscriptions: &[CalendarSubscription]) {
        let mut settings = crate::settings::Settings::default();
        settings.calendar_subscriptions = subscriptions.to_vec();
        follow_settings(&settings);
    }

    fn dav_kept(url: &str, login: &caldav::Login, tag: &str) -> Kept {
        let dav = crate::secret::protect_text(&serde_json::json!({ "user": login.user, "password": login.password }).to_string(), ENTROPY);
        Kept { url: crate::secret::protect_text(url, ENTROPY).unwrap(), tag: Some(tag.into()), modified: None, read: 1_700_000_000, dav, day: Some(1) }
    }

    fn shown(subscription: &CalendarSubscription) -> Shown {
        Shown { subscription: subscription.clone(), calendar: last(&subscription.key), kept: kept_of(&subscription.key), next: SystemTime::now() }
    }

    const TEXT: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";

    /// A calendar taken away is let go of as the settings say so (its address and password with it), and what its
    /// thread was reading of it meanwhile is neither kept nor shown.
    #[test]
    fn a_calendar_taken_away_is_let_go_of_at_once() {
        let _one = FOLLOWING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let login = caldav::Login { user: "u".into(), password: "p".into() };
        let subscription = CalendarSubscription { key: key_of("dav"), name: "工作".into(), colour: 0, site: "dav.example.com".into() };
        assert!(keep(&subscription.key, &dav_kept("https://dav.example.com/cal/", &login, "t1"), Some(TEXT)));
        following(std::slice::from_ref(&subscription));
        let mut was = shown(&subscription);
        following(&[]);
        assert!(kept_of(&subscription.key).is_none() && last(&subscription.key).is_none());
        let read = Ok(Read::Changed(TEXT.to_vec(), calendar_of(TEXT).unwrap(), Some("t2".into()), None));
        assert!(taken(&subscription.key, &mut was, read, 1, SystemTime::now()).is_none());
        assert!(kept_of(&subscription.key).is_none() && last(&subscription.key).is_none());
        assert_eq!(was.kept.and_then(|kept| kept.tag).as_deref(), Some("t1"));
    }

    /// What tells a reading from later ones is kept only with the text it tells of: where that could not be written,
    /// the next reading asks for what changed since the text kept, and a reading that found nothing changed does not
    /// tell otherwise.
    #[test]
    fn what_tells_a_reading_is_kept_only_with_its_text() {
        let _one = FOLLOWING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let login = caldav::Login { user: "u".into(), password: "p".into() };
        let subscription = CalendarSubscription { key: key_of("dav"), name: "工作".into(), colour: 0, site: "dav.example.com".into() };
        assert!(keep(&subscription.key, &dav_kept("https://dav.example.com/cal/", &login, "t1"), Some(TEXT)));
        following(std::slice::from_ref(&subscription));
        let mut was = shown(&subscription);
        // (Its text's file held by a folder of that name: not written.)
        let text = folder().join(file(&subscription.key, "ics"));
        std::fs::remove_file(&text).unwrap();
        std::fs::create_dir(&text).unwrap();
        let read = || Ok(Read::Changed(TEXT.to_vec(), calendar_of(TEXT).unwrap(), Some("t2".into()), None));
        assert_eq!(taken(&subscription.key, &mut was, read(), 1, SystemTime::now()), Some(State::Ready));
        assert_eq!(was.kept.as_ref().and_then(|kept| kept.tag.as_deref()), Some("t1"));
        assert!(was.calendar.is_some());
        assert_eq!(taken(&subscription.key, &mut was, Ok(Read::Same), 1, SystemTime::now()), Some(State::Ready));
        assert_eq!(kept_of(&subscription.key).and_then(|kept| kept.tag).as_deref(), Some("t1"));
        // (Written once it can be.)
        std::fs::remove_dir(&text).unwrap();
        assert_eq!(taken(&subscription.key, &mut was, read(), 1, SystemTime::now()), Some(State::Ready));
        assert_eq!(kept_of(&subscription.key).and_then(|kept| kept.tag).as_deref(), Some("t2"));
        assert!(last(&subscription.key).is_some());
        following(&[]);
        assert!(kept_of(&subscription.key).is_none());
    }

    /// A server connected to again with another password: the calendars followed there read with it from now on (not
    /// answered as subscribed to already), their thread's reading with the last password not kept over it. Those
    /// followed with the same name and password are left as they are.
    #[test]
    fn a_server_connected_again_with_another_password_renews_those_followed() {
        let _one = FOLLOWING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (old, new) = (caldav::Login { user: "u".into(), password: "revoked".into() }, caldav::Login { user: "u".into(), password: "made-anew".into() });
        let subscription = CalendarSubscription { key: key_of("dav"), name: "我的工作".into(), colour: 0, site: "dav.example.com".into() };
        assert!(keep(&subscription.key, &dav_kept("https://dav.example.com/cal/work/", &old, "t1"), Some(TEXT)));
        let found = |url: &str| caldav::Found { url: url.into(), name: "工作".into(), colour: None, tag: None };
        let on_server = || vec![found("https://dav.example.com/cal/work/"), found("https://dav.example.com/cal/home/")];
        let (added, renewed) = sorted(on_server(), std::slice::from_ref(&subscription), &new);
        assert_eq!(added.iter().map(|found| found.url.as_str()).collect::<Vec<_>>(), ["https://dav.example.com/cal/home/"]);
        assert_eq!(renewed, [(subscription.clone(), "https://dav.example.com/cal/work/".to_string())]);
        let (added, renewed) = sorted(on_server(), std::slice::from_ref(&subscription), &old);
        assert_eq!((added.len(), renewed.len()), (1, 0));
        following(std::slice::from_ref(&subscription));
        let mut was = shown(&subscription);
        assert!(renew(&subscription.key, &dav_kept("https://dav.example.com/cal/work/", &new, "t5"), TEXT));
        assert!(FOLLOWED.lock().unwrap().renewed.contains(&subscription.key));
        let read = Ok(Read::Changed(TEXT.to_vec(), calendar_of(TEXT).unwrap(), Some("t2".into()), None));
        assert!(taken(&subscription.key, &mut was, read, 1, SystemTime::now()).is_none());
        let kept = kept_of(&subscription.key).unwrap();
        assert_eq!((kept.login(), kept.tag.as_deref()), (Some(new.clone()), Some("t5")));
        assert!(sorted(on_server(), std::slice::from_ref(&subscription), &new).1.is_empty());
        FOLLOWED.lock().unwrap().renewed.clear();
        following(&[]);
        assert!(kept_of(&subscription.key).is_none());
    }

    #[test]
    fn what_a_reading_failed_of_is_said() {
        assert_eq!(Why::Status(404).said(Lang::Zh), "找不到此日历");
        assert_eq!(Why::Status(500).said(Lang::Zh), "服务器返回错误 500");
        assert_eq!(Why::Status(403).said(Lang::En), "The server refused access. The address may have expired");
    }
}
