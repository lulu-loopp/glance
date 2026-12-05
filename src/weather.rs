//! The weather (the workbench's "weather" module): where this PC is (Windows' location service, else the city the user
//! chose in the module's settings), and Open-Meteo's forecast there (open-meteo.com: free, no key), read on a thread of
//! its own every half hour, at once as the place or the unit changes, and five minutes after a reading failed. The last
//! forecast read is kept on disk, shown at once as Glance starts (and while the PC is offline, with when it was read).
//!
//! Nothing is located nor read while the module is off. Only Open-Meteo is asked anything (and Windows' own location
//! and maps services); the place is sent to it rounded to two decimals (about a kilometre).

use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::settings::{Settings, WeatherPlace};
use crate::todo::Day as Date;

/// How often the forecast is read again, how soon after a reading failed, and how long a place found by Windows is
/// trusted before it is asked again.
const EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY: Duration = Duration::from_secs(5 * 60);
const LOCATED_FOR: Duration = Duration::from_secs(60 * 60);
/// The most an answer may be (the forecast is ~30 KB).
const MOST: usize = 1 << 20;
/// How many hours the hours' row holds (the view shows as many as fit).
const HOURS: usize = 24;

/// The sky as a weather code tells it (WMO's, as Open-Meteo gives them).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Sky {
    Clear,
    Partly,
    Overcast,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Storm,
}

/// The sky WMO weather code `code` stands for.
pub fn sky_of(code: u8) -> Sky {
    match code {
        0 | 1 => Sky::Clear,
        2 => Sky::Partly,
        3 => Sky::Overcast,
        45 | 48 => Sky::Fog,
        51..=57 => Sky::Drizzle,
        61..=67 | 80..=82 => Sky::Rain,
        71..=77 | 85 | 86 => Sky::Snow,
        95..=99 => Sky::Storm,
        _ => Sky::Overcast,
    }
}

impl Sky {
    /// What it is called.
    pub fn name(self, zh: bool) -> &'static str {
        let (z, e) = match self {
            Sky::Clear => ("晴", "Clear"),
            Sky::Partly => ("多云", "Partly cloudy"),
            Sky::Overcast => ("阴", "Cloudy"),
            Sky::Fog => ("雾", "Fog"),
            Sky::Drizzle => ("小雨", "Drizzle"),
            Sky::Rain => ("雨", "Rain"),
            Sky::Snow => ("雪", "Snow"),
            Sky::Storm => ("雷雨", "Thunderstorm"),
        };
        if zh { z } else { e }
    }

    /// Whether it falls (its chance worth telling).
    pub fn wet(self) -> bool {
        matches!(self, Sky::Drizzle | Sky::Rain | Sky::Snow | Sky::Storm)
    }
}

/// What a cell of the hours' row is: the hour now, a later hour, or the sun rising or setting at its minute.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub enum HourKind {
    Now,
    Hour,
    Sunrise,
    Sunset,
}

/// A cell of the hours' row: what it is, its time (hour, minute), the temperature then and the sky (by day or not).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Hour {
    pub kind: HourKind,
    pub at: (u8, u8),
    pub temp: i32,
    pub sky: Sky,
    pub day: bool,
}

/// A day of the week's rows: its weekday (Monday 0 to Sunday 6), its sky, its lowest and highest, and its chance of
/// rain or snow (percent).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Day {
    pub weekday: u8,
    pub sky: Sky,
    pub low: i32,
    pub high: i32,
    pub rain: u8,
}

/// The forecast as it is shown: where, whether that place was found by Windows (else chosen), when it was read (Unix
/// seconds), the temperature and the sky now, the hours from now, the days from today, and in which unit.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Forecast {
    pub place: String,
    pub automatic: bool,
    pub read_at: i64,
    pub temp: i32,
    pub sky: Sky,
    pub day: bool,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
    pub fahrenheit: bool,
}

/// Why there is no forecast to show, or none newer than the one shown.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Why {
    /// Being read for the first time.
    Reading,
    /// Windows' location is off (or found nothing) and no city is chosen.
    NoPlace,
    /// Open-Meteo could not be reached, or answered nothing readable.
    Unread,
}

/// What the module shows: the forecast last read (if any), and why it is not newer.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Shown {
    pub forecast: Option<Forecast>,
    pub why: Option<Why>,
}

/// `(hour, minute)` of a local time written `YYYY-MM-DDTHH:MM`.
fn clock_of(time: &str) -> Option<(u8, u8)> {
    let (_, clock) = time.split_once('T')?;
    let (hour, minute) = clock.split_once(':')?;
    Some((hour.parse().ok()?, minute.get(..2)?.parse().ok()?))
}

/// The day of a local date written `YYYY-MM-DD…`.
fn date_of(time: &str) -> Option<Date> {
    let mut parts = time.get(..10)?.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    Some(Date { year, month, day })
}

/// Open-Meteo's answer `json` as it is shown, for `place`: the hours from the one now, the sun's rising and setting
/// put among them at their minute (those within the hours shown), the days from today.
pub fn parse(json: &serde_json::Value, place: &str, automatic: bool, fahrenheit: bool, read_at: i64) -> Option<Forecast> {
    let round = |value: &serde_json::Value| value.as_f64().map(|v| v.round() as i32);
    let current = &json["current"];
    let now_time = current["time"].as_str()?;
    let temp = round(&current["temperature_2m"])?;
    let sky = sky_of(current["weather_code"].as_u64()? as u8);
    let day = current["is_day"].as_u64().unwrap_or(1) == 1;

    let hourly = &json["hourly"];
    let times = hourly["time"].as_array()?;
    let hour_now = now_time.get(..13)?;
    let first = times.iter().position(|time| time.as_str().is_some_and(|time| time.get(..13) == Some(hour_now)))?;
    let mut hours = Vec::new();
    for at in first..(first + HOURS).min(times.len()) {
        let time = times[at].as_str()?;
        let is_now = at == first;
        hours.push((
            time.to_string(),
            Hour {
                kind: if is_now { HourKind::Now } else { HourKind::Hour },
                at: clock_of(time)?,
                temp: if is_now { temp } else { round(&hourly["temperature_2m"][at])? },
                sky: if is_now { sky } else { sky_of(hourly["weather_code"][at].as_u64()? as u8) },
                day: if is_now { day } else { hourly["is_day"][at].as_u64().unwrap_or(1) == 1 },
            },
        ));
    }

    let daily = &json["daily"];
    let dates = daily["time"].as_array()?;
    let mut days = Vec::new();
    for (at, date) in dates.iter().enumerate() {
        let date = date_of(date.as_str()?)?;
        days.push(Day {
            weekday: date.weekday() as u8,
            sky: sky_of(daily["weather_code"][at].as_u64()? as u8),
            low: round(&daily["temperature_2m_min"][at])?,
            high: round(&daily["temperature_2m_max"][at])?,
            rain: daily["precipitation_probability_max"][at].as_u64().unwrap_or(0).min(100) as u8,
        });
    }
    if days.is_empty() || hours.is_empty() {
        return None;
    }
    // Today's lowest and highest take in the temperature now (as the day's bar's dot must sit on it).
    days[0].low = days[0].low.min(temp);
    days[0].high = days[0].high.max(temp);

    // The sun's risings and settings within the hours shown, each after the hour it falls in.
    let (from, to) = (now_time.to_string(), hours.last()?.0.clone());
    let mut suns: Vec<(String, HourKind)> = Vec::new();
    for (key, kind) in [("sunrise", HourKind::Sunrise), ("sunset", HourKind::Sunset)] {
        for time in daily[key].as_array().into_iter().flatten().filter_map(|time| time.as_str()) {
            if time > from.as_str() && time.get(..13) <= to.get(..13) {
                suns.push((time.to_string(), kind));
            }
        }
    }
    suns.sort();
    for (time, kind) in suns {
        let Some(after) = hours.iter().rposition(|(hour, _)| hour.get(..13) <= time.get(..13)) else { continue };
        let (hour_at, at) = (hours[after].1.clone(), clock_of(&time)?);
        hours.insert(after + 1, (time, Hour { kind, at, temp: hour_at.temp, sky: hour_at.sky, day: kind == HourKind::Sunrise }));
    }

    Some(Forecast { place: place.to_string(), automatic, read_at, temp, sky, day, hours: hours.into_iter().map(|(_, hour)| hour).collect(), days, fahrenheit })
}

/// Open-Meteo's forecast's address for (`latitude`, `longitude`).
fn forecast_url(latitude: f64, longitude: f64, fahrenheit: bool) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={latitude:.2}&longitude={longitude:.2}\
         &current=temperature_2m,weather_code,is_day\
         &hourly=temperature_2m,weather_code,is_day\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset\
         &timezone=auto&forecast_days=7{}",
        if fahrenheit { "&temperature_unit=fahrenheit" } else { "" }
    )
}

/// What a GET of `url` was answered, read as JSON.
fn get_json(url: &str) -> Option<serde_json::Value> {
    let answer = crate::net::call(&crate::net::Request::get(url, MOST)).ok()?;
    (answer.status == 200).then(|| serde_json::from_slice(&answer.body).ok()).flatten()
}

/// `words` as they are asked for in an address.
fn quoted(words: &str) -> String {
    words.bytes().fold(String::new(), |mut whole, byte| {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => whole.push(char::from(byte)),
            _ => whole.push_str(&format!("%{byte:02X}")),
        }
        whole
    })
}

/// A place a search found: its name as shown ("City, Region, Country"), and where it is.
pub fn search(written: &str, zh: bool) -> Result<WeatherPlace, SearchWhy> {
    // "City, X": the city, among those whose region or country holds X.
    let (name, within) = match written.split_once([',', '，']) {
        Some((name, within)) => (name.trim(), within.trim().to_lowercase()),
        None => (written.trim(), String::new()),
    };
    if name.is_empty() {
        return Err(SearchWhy::Nothing);
    }
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}&count=10&language={}&format=json",
        quoted(name),
        if zh { "zh" } else { "en" }
    );
    let json = get_json(&url).ok_or(SearchWhy::Unreached)?;
    let found = json["results"].as_array().cloned().unwrap_or_default();
    let text = |one: &serde_json::Value, key: &str| one[key].as_str().unwrap_or("").to_string();
    let one = found
        .iter()
        .find(|one| within.is_empty() || ["admin1", "country", "country_code"].iter().any(|key| text(one, key).to_lowercase().contains(&within)))
        .ok_or(SearchWhy::NotFound)?;
    let mut shown = vec![text(one, "name")];
    for key in ["admin1", "country"] {
        let part = text(one, key);
        if !part.is_empty() && !shown.contains(&part) {
            shown.push(part);
        }
    }
    Ok(WeatherPlace { name: shown.join(if zh { "，" } else { ", " }), latitude: one["latitude"].as_f64().ok_or(SearchWhy::NotFound)?, longitude: one["longitude"].as_f64().ok_or(SearchWhy::NotFound)? })
}

/// Why a city written was not found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchWhy {
    Nothing,
    Unreached,
    NotFound,
}

impl SearchWhy {
    pub fn said(self, zh: bool) -> &'static str {
        let (z, e) = match self {
            SearchWhy::Nothing => ("请输入城市名", "Write a city's name"),
            SearchWhy::Unreached => ("无法连接 Open-Meteo", "Open-Meteo could not be reached"),
            SearchWhy::NotFound => ("没有找到这个城市", "No such city was found"),
        };
        if zh { z } else { e }
    }
}

/// Where Windows' location service says this PC is, and what that place is called, where it says (none where the
/// service is off or finds nothing within a while).
#[cfg(windows)]
fn located() -> Option<(f64, f64, Option<String>)> {
    use windows::Devices::Geolocation::{Geolocator, PositionAccuracy};
    let locator = Geolocator::new().ok()?;
    let _ = locator.SetDesiredAccuracy(PositionAccuracy::Default);
    let position = completed(locator.GetGeopositionAsync().ok()?, Duration::from_secs(20))?;
    let point = position.Coordinate().ok()?.Point().ok()?.Position().ok()?;
    Some((point.Latitude, point.Longitude, named_at(point)))
}

#[cfg(not(windows))]
fn located() -> Option<(f64, f64, Option<String>)> {
    None
}

/// What the place at `point` is called (its town, else its district), as Windows' maps service says, where it does.
#[cfg(windows)]
fn named_at(point: windows::Devices::Geolocation::BasicGeoposition) -> Option<String> {
    use windows::Devices::Geolocation::Geopoint;
    use windows::Services::Maps::{MapLocationFinder, MapLocationFinderStatus};
    let at = Geopoint::Create(point).ok()?;
    let found = completed(MapLocationFinder::FindLocationsAtAsync(&at).ok()?, Duration::from_secs(8))?;
    if found.Status().ok()? != MapLocationFinderStatus::Success {
        return None;
    }
    let address = found.Locations().ok()?.GetAt(0).ok()?.Address().ok()?;
    [address.Town().ok(), address.District().ok(), address.Region().ok()].into_iter().flatten().map(|name| name.to_string()).find(|name| !name.trim().is_empty())
}

/// What `operation` gives, where it completes within `within`: else it is cancelled, and none.
#[cfg(windows)]
fn completed<T: windows::core::RuntimeType + 'static>(operation: windows_future::IAsyncOperation<T>, within: Duration) -> Option<T> {
    use windows_future::AsyncStatus;
    let until = std::time::Instant::now() + within;
    loop {
        match operation.Status().ok()? {
            AsyncStatus::Completed => return operation.GetResults().ok(),
            AsyncStatus::Started if std::time::Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            AsyncStatus::Started => {
                let _ = operation.Cancel();
                return None;
            }
            _ => return None,
        }
    }
}

/// What the thread follows of the settings: whether the module is on, the city chosen (none: Windows' location), and
/// whether temperatures are in °F.
#[derive(Clone, PartialEq, Debug, Default)]
struct Wanted {
    on: bool,
    place: Option<WeatherPlace>,
    fahrenheit: bool,
}

struct Followed {
    wanted: Wanted,
    /// Changed since the thread last looked (or asked to read again: the PC woke).
    changed: bool,
}

static FOLLOWED: Mutex<Followed> = Mutex::new(Followed { wanted: Wanted { on: false, place: None, fahrenheit: false }, changed: false });
static TOLD: Condvar = Condvar::new();
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// What the module shows, as a test or the studio has it.
#[cfg(any(test, feature = "studio"))]
pub fn pretend(shown: Shown) {
    *SHOWN.lock().unwrap() = Some(shown);
}

/// A week as North York had it (to draw the module with).
#[cfg(any(test, feature = "studio"))]
pub fn made_up(zh: bool) -> Forecast {
    let sky = [Sky::Overcast, Sky::Rain, Sky::Rain, Sky::Overcast, Sky::Clear, Sky::Snow, Sky::Partly];
    let lows = [2, 2, 1, 0, 1, -1, 1];
    let highs = [11, 12, 12, 6, 6, 6, 9];
    let rains = [0, 90, 95, 0, 0, 30, 10];
    let days = (0..7).map(|at| Day { weekday: ((5 + at) % 7) as u8, sky: sky[at], low: lows[at], high: highs[at], rain: rains[at] }).collect();
    let mut hours: Vec<Hour> = (0..24).map(|at| Hour { kind: if at == 0 { HourKind::Now } else { HourKind::Hour }, at: (((13 + at) % 24) as u8, 0), temp: 8 - (at as i32 / 3), sky: if at < 8 { Sky::Overcast } else { Sky::Partly }, day: (13 + at) % 24 < 17 }).collect();
    hours.insert(4, Hour { kind: HourKind::Sunset, at: (16, 40), temp: 7, sky: Sky::Overcast, day: false });
    Forecast { place: if zh { "北约克".into() } else { "North York".into() }, automatic: true, read_at: 0, temp: 8, sky: Sky::Overcast, day: true, hours, days, fahrenheit: false }
}

/// What the module shows now.
pub fn shown() -> Shown {
    SHOWN.lock().unwrap().clone().unwrap_or_else(|| Shown { forecast: kept(), why: Some(Why::Reading) })
}

/// Whether module "weather" of the workbench is on, and its °F item, in the stored preferences `view`.
fn wanted_of(settings: &Settings) -> Wanted {
    let on = crate::ui::prefs::module_on_in(&settings.view, "workbench", "weather");
    let fahrenheit = crate::ui::prefs::item_on_in(&settings.view, "workbench", "weather", "fahrenheit");
    Wanted { on, place: settings.weather_place.clone(), fahrenheit }
}

/// Follows `settings`: the thread told where what it follows changed.
pub fn follow_settings(settings: &Settings) {
    let wanted = wanted_of(settings);
    let mut followed = FOLLOWED.lock().unwrap();
    if followed.wanted != wanted {
        followed.wanted = wanted;
        followed.changed = true;
        TOLD.notify_all();
    }
}

fn file() -> std::path::PathBuf {
    crate::settings::local_dir().join("weather.json")
}

/// The forecast last read, as kept.
fn kept() -> Option<Forecast> {
    serde_json::from_slice(&std::fs::read(file()).ok()?).ok()
}

fn keep(forecast: &Forecast) {
    let path = file();
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, serde_json::to_vec(forecast).unwrap_or_default()));
    if let Err(error) = written {
        crate::journal::note(format!("weather: the forecast not kept ({error})"));
    }
}

fn unix(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// Reads the forecast on a thread of its own, `told` after each change to what is shown.
pub fn start(told: impl Fn() + Send + 'static) {
    let _ = std::thread::Builder::new().name("glance: weather".into()).spawn(move || {
        let publish = |shown: Shown| {
            let mut held = SHOWN.lock().unwrap();
            if held.as_ref() != Some(&shown) {
                *held = Some(shown);
                drop(held);
                told();
            }
        };
        let mut last = kept();
        let mut next = last.as_ref().map_or(SystemTime::now(), |forecast| UNIX_EPOCH + Duration::from_secs(forecast.read_at.max(0) as u64) + EVERY);
        let mut located_at: Option<(SystemTime, (f64, f64, Option<String>))> = None;
        let mut read_for: Option<Wanted> = None;
        loop {
            let wanted = {
                let mut followed = FOLLOWED.lock().unwrap();
                // Waiting for what is due, or for a change (looked at each minute: a PC woken from sleep finds its
                // reading due by the clock).
                while !followed.changed && (!followed.wanted.on || SystemTime::now() < next) {
                    followed = TOLD.wait_timeout(followed, Duration::from_secs(60)).unwrap().0;
                }
                followed.changed = false;
                followed.wanted.clone()
            };
            if !wanted.on {
                continue;
            }
            // (Changed place or unit: what is kept is not for it.)
            let same = |forecast: &Forecast| forecast.fahrenheit == wanted.fahrenheit && (forecast.automatic == wanted.place.is_none()) && wanted.place.as_ref().is_none_or(|place| place.name == forecast.place);
            if read_for.as_ref().is_some_and(|read| *read != wanted) || last.as_ref().is_some_and(|forecast| !same(forecast)) {
                last = None;
            }
            read_for = Some(wanted.clone());
            publish(Shown { forecast: last.clone(), why: Some(Why::Reading) });

            let now = SystemTime::now();
            let place = match &wanted.place {
                Some(place) => Some((place.latitude, place.longitude, place.name.clone(), false)),
                None => {
                    if located_at.as_ref().is_none_or(|(at, _)| now.duration_since(*at).unwrap_or_default() > LOCATED_FOR) {
                        located_at = located().map(|found| (now, found));
                    }
                    located_at.as_ref().map(|(_, (latitude, longitude, name))| (*latitude, *longitude, name.clone().unwrap_or_default(), true))
                }
            };
            let Some((latitude, longitude, name, automatic)) = place else {
                publish(Shown { forecast: last.clone(), why: Some(Why::NoPlace) });
                next = now + RETRY;
                continue;
            };
            let read = get_json(&forecast_url(latitude, longitude, wanted.fahrenheit)).and_then(|json| parse(&json, &name, automatic, wanted.fahrenheit, unix(SystemTime::now())));
            match read {
                Some(forecast) => {
                    keep(&forecast);
                    last = Some(forecast);
                    publish(Shown { forecast: last.clone(), why: None });
                    next = SystemTime::now() + EVERY;
                }
                None => {
                    publish(Shown { forecast: last.clone(), why: Some(Why::Unread) });
                    next = SystemTime::now() + RETRY;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer as Open-Meteo gives one (cut to two days, the hours from 13:00 of the first).
    fn answer() -> serde_json::Value {
        let hours: Vec<String> = (0..48).map(|h| format!("2026-12-0{}T{:02}:00", 5 + h / 24, h % 24)).collect();
        serde_json::json!({
            "current": { "time": "2026-12-05T13:45", "temperature_2m": 7.6, "weather_code": 3, "is_day": 1 },
            "hourly": {
                "time": hours,
                "temperature_2m": (0..48).map(|h| h as f64 / 4.0).collect::<Vec<f64>>(),
                "weather_code": (0..48).map(|h| if h < 20 { 3 } else { 61 }).collect::<Vec<u8>>(),
                "is_day": (0..48).map(|h| u8::from((7..17).contains(&(h % 24)))).collect::<Vec<u8>>(),
            },
            "daily": {
                "time": ["2026-12-05", "2026-12-06"],
                "weather_code": [3, 63],
                "temperature_2m_min": [2.2, -1.4],
                "temperature_2m_max": [6.8, 12.0],
                "precipitation_probability_max": [10, 90],
                "sunrise": ["2026-12-05T07:30", "2026-12-06T07:31"],
                "sunset": ["2026-12-05T16:40", "2026-12-06T16:40"],
            }
        })
    }

    #[test]
    fn codes_read_as_skies() {
        for (code, sky) in [(0, Sky::Clear), (2, Sky::Partly), (3, Sky::Overcast), (45, Sky::Fog), (51, Sky::Drizzle), (61, Sky::Rain), (81, Sky::Rain), (71, Sky::Snow), (95, Sky::Storm)] {
            assert_eq!(sky_of(code), sky, "{code}");
        }
    }

    #[test]
    fn an_answer_reads_as_shown() {
        let forecast = parse(&answer(), "North York", true, false, 1).unwrap();
        assert_eq!((forecast.temp, forecast.sky, forecast.day), (8, Sky::Overcast, true));
        // From the hour now, the sunset put after 16:00, the morning's sunrise after 07:00; today's rising passed.
        assert_eq!(forecast.hours[0].kind, HourKind::Now);
        assert_eq!(forecast.hours[0].at, (13, 0));
        let suns: Vec<(HourKind, (u8, u8))> = forecast.hours.iter().filter(|hour| matches!(hour.kind, HourKind::Sunrise | HourKind::Sunset)).map(|hour| (hour.kind, hour.at)).collect();
        assert_eq!(suns, vec![(HourKind::Sunset, (16, 40)), (HourKind::Sunrise, (7, 31))]);
        let sunset = forecast.hours.iter().position(|hour| hour.kind == HourKind::Sunset).unwrap();
        assert_eq!(forecast.hours[sunset - 1].at, (16, 0));
        assert_eq!(forecast.hours.len(), HOURS + 2);
        // The days: Saturday first (2026-12-05), today's span taking in the temperature now.
        assert_eq!(forecast.days.len(), 2);
        assert_eq!(forecast.days[0], Day { weekday: 5, sky: Sky::Overcast, low: 2, high: 8, rain: 10 });
        assert_eq!(forecast.days[1], Day { weekday: 6, sky: Sky::Rain, low: -1, high: 12, rain: 90 });
    }

    #[test]
    fn no_answer_no_forecast() {
        assert!(parse(&serde_json::json!({}), "x", true, false, 0).is_none());
        let mut cut = answer();
        cut["daily"]["time"] = serde_json::json!([]);
        assert!(parse(&cut, "x", true, false, 0).is_none());
    }

    #[test]
    fn the_address_rounds_the_place() {
        let url = forecast_url(43.761_234, -79.411_987, true);
        assert!(url.contains("latitude=43.76&longitude=-79.41"), "{url}");
        assert!(url.ends_with("&temperature_unit=fahrenheit"));
        assert!(!forecast_url(1.0, 2.0, false).contains("fahrenheit"));
    }
}
