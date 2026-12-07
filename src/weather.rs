//! The weather (the time module's "weather" item, beside the clock): where this PC is (Windows' location service, else
//! the city the user chose in the settings), and Open-Meteo's forecast there (open-meteo.com: free, no key), read on a
//! thread of its own every half hour, at once as the place changes, and five minutes after a reading failed. The last
//! forecast read is kept on disk, shown at once as Glance starts (and while the PC is offline, with when it was read).
//! Its temperatures are kept in tenths of a degree Celsius, each shown in the unit where it is shown (see `degrees`).
//!
//! Nothing is located nor read while no time module shows it. Open-Meteo is asked for the forecast (and Windows' own
//! location service where this PC is, OpenStreetMap's Nominatim what that place is called), the place sent rounded to
//! two decimals (about a kilometre); Photon is asked for the cities whose names match what is written in the settings'
//! search (see `search`).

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

/// A cell of the hours' row: what it is, its day at the place (see `todo::Day::number`) and time there (hour, minute),
/// the temperature then (tenths of a °C) and the sky (by day or not).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Hour {
    pub kind: HourKind,
    pub date: i64,
    pub at: (u8, u8),
    pub temp: i32,
    pub sky: Sky,
    pub day: bool,
}

/// A day of the week's rows: its date at the place (see `todo::Day::number`), its sky, its lowest and highest (tenths of
/// a °C), and its chance of rain or snow (percent).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Day {
    pub date: i64,
    pub sky: Sky,
    pub low: i32,
    pub high: i32,
    pub rain: u8,
}

impl Day {
    /// Its weekday, Monday 0 to Sunday 6.
    pub fn weekday(&self) -> u8 {
        Date::from_number(self.date).weekday() as u8
    }
}

/// The forecast as it is shown: where (its name, whether that place was found by Windows, else chosen, and where it
/// was read for, in hundredths of a degree as it was asked), when it was read (Unix seconds) and how far the place's
/// time was from UTC then (seconds east), the temperature (tenths of a °C) and the sky then, the hours from then, the
/// days from that day.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Forecast {
    pub place: String,
    pub automatic: bool,
    pub at: (i32, i32),
    pub read_at: i64,
    pub offset: i32,
    pub temp: i32,
    pub sky: Sky,
    pub day: bool,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
}

impl Forecast {
    /// Whether it can be shown: an hour and a day at least, the days in their order (what is kept may be anything).
    fn usable(&self) -> bool {
        !self.hours.is_empty() && !self.days.is_empty() && self.days.windows(2).all(|two| two[0].date < two[1].date)
    }

    /// The day it is at the place at `now` (Unix seconds), as its days are numbered.
    pub fn today(&self, now: i64) -> i64 {
        (now + i64::from(self.offset)).div_euclid(86_400)
    }

    /// It as it is shown at `now` (Unix seconds): its days from the one it is at the place (those gone by left out),
    /// its hours from the one it is there (those gone by left out, the sun's risings and settings passed too), the
    /// hour it is said to be now. Read a while ago (offline), less of it is left: maybe none.
    pub fn from_now(&self, now: i64) -> Forecast {
        let today = self.today(now);
        let minute = (now + i64::from(self.offset)).div_euclid(60);
        let hours = self
            .hours
            .iter()
            .filter_map(|hour| {
                let from = hour.date * 1440 + i64::from(hour.at.0) * 60 + i64::from(hour.at.1);
                match hour.kind {
                    HourKind::Now | HourKind::Hour => (from + 60 > minute).then(|| Hour { kind: if from <= minute { HourKind::Now } else { HourKind::Hour }, ..hour.clone() }),
                    HourKind::Sunrise | HourKind::Sunset => (from >= minute).then(|| hour.clone()),
                }
            })
            .collect();
        let days = self.days.iter().filter(|day| day.date >= today).cloned().collect();
        Forecast { hours, days, ..self.clone() }
    }
}

/// (`latitude`, `longitude`) as a forecast is asked for them, in hundredths of a degree (about a kilometre).
pub fn hundredths(latitude: f64, longitude: f64) -> (i32, i32) {
    ((latitude * 100.0).round() as i32, (longitude * 100.0).round() as i32)
}

/// Now, as Unix seconds.
pub fn now() -> i64 {
    unix(SystemTime::now())
}

/// A temperature kept (tenths of a °C) as it is shown, whole degrees, in °F or °C.
pub fn degrees(tenths: i32, fahrenheit: bool) -> i32 {
    let celsius = tenths as f64 / 10.0;
    (if fahrenheit { celsius * 9.0 / 5.0 + 32.0 } else { celsius }).round() as i32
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

/// Open-Meteo's answer `json` as it is shown, for `place` (asked for at `at`, see `hundredths`): the hours from the one
/// now, the sun's rising and setting put among them at their minute (those within the hours shown), the days from today.
pub fn parse(json: &serde_json::Value, place: &str, automatic: bool, at: (i32, i32), read_at: i64) -> Option<Forecast> {
    let round = |value: &serde_json::Value| value.as_f64().map(|v| (v * 10.0).round() as i32);
    let current = &json["current"];
    let now_time = current["time"].as_str()?;
    let temp = round(&current["temperature_2m"])?;
    let sky = sky_of(current["weather_code"].as_u64()? as u8);
    let day = current["is_day"].as_u64().unwrap_or(1) == 1;
    let offset = i32::try_from(json["utc_offset_seconds"].as_i64()?).ok()?;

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
                date: date_of(time)?.number(),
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
            date: date.number(),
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
        let date = date_of(&time)?.number();
        hours.insert(after + 1, (time, Hour { kind, date, at, temp: hour_at.temp, sky: hour_at.sky, day: kind == HourKind::Sunrise }));
    }

    let forecast = Forecast { place: place.to_string(), automatic, at, read_at, offset, temp, sky, day, hours: hours.into_iter().map(|(_, hour)| hour).collect(), days };
    forecast.usable().then_some(forecast)
}

/// Open-Meteo's forecast's address for the place `at` (see `hundredths`), its temperatures in °C.
fn forecast_url(at: (i32, i32)) -> String {
    let (latitude, longitude) = (f64::from(at.0) / 100.0, f64::from(at.1) / 100.0);
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={latitude:.2}&longitude={longitude:.2}\
         &current=temperature_2m,weather_code,is_day\
         &hourly=temperature_2m,weather_code,is_day\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset\
         &timezone=auto&forecast_days=7"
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

/// A place a search found: its name, where it lies (its city or county, its province or state, and its country where
/// that is not this PC's region), and where it is.
#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    pub name: String,
    pub within: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// A place one of the two gazetteers found, how much of a place it is (see `rank`): 0 a city, a county or a region, 1 a
/// town, 2 less (a village, a hamlet, a place no one counted), which gazetteer found it, and its province or state as
/// that one has it.
struct Candidate {
    found: Found,
    rank: u8,
    by: Gazetteer,
    region: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Gazetteer {
    GeoNames,
    Osm,
}

/// The places whose names match `written`, in the language of the interface (Chinese or not): Open-Meteo's (GeoNames:
/// cities the world over by their names in many languages, "多伦多" Toronto) and Photon's (OpenStreetMap: China's
/// cities, counties and districts by their full names, "长沙县", "苏州市", which GeoNames does not know) asked together,
/// put together, a place both found once. The places named as written first among those as much of a place, the larger
/// places first; at most `FOUND_MOST`. Each found by one of them while the other could not be reached.
pub fn search(written: &str, zh: bool) -> Result<Vec<Found>, SearchWhy> {
    let written = written.trim();
    if written.is_empty() {
        return Err(SearchWhy::Nothing);
    }
    let home = crate::ui::calendar::region();
    let (geonames, osm) = std::thread::scope(|scope| {
        let osm = scope.spawn(|| photon(written, zh, home.as_deref()));
        (open_meteo(written, zh, home.as_deref()), osm.join().ok().flatten())
    });
    // (Nothing found while one of them was not reached: it may have had it.)
    let missed = geonames.is_none() || osm.is_none();
    let found = merged(geonames.unwrap_or_default().into_iter().chain(osm.unwrap_or_default()).collect(), written);
    match (found.is_empty(), missed) {
        (false, _) => Ok(found),
        (true, true) => Err(SearchWhy::Unreached),
        (true, false) => Err(SearchWhy::NotFound),
    }
}

/// The most places a search lists.
const FOUND_MOST: usize = 8;

/// `candidates` (Open-Meteo's first, then Photon's, each in its own order) as they are listed for `written`: by how
/// much of a place each is, those named as written first among those as much, then in the order they came; a place
/// found by both (the same name but for its suffix, within `SAME_PLACE` of the other, in the same province or state
/// where both say one) listed once, where it came first. (Two places one gazetteer found are two: Kansas City in
/// Missouri and in Kansas, near as they are.)
fn merged(mut candidates: Vec<Candidate>, written: &str) -> Vec<Found> {
    let asked = bare(written);
    candidates.sort_by_key(|candidate| (candidate.rank, bare(&candidate.found.name) != asked, candidate.found.name.trim() != written.trim()));
    // (Each listed with the kind it is known to be: its own, or, its name saying none, that of the first found twice
    // with it.)
    let mut listed: Vec<(Found, Option<&str>, Gazetteer, String)> = Vec::new();
    for Candidate { found, by, region, .. } in candidates {
        // (One place: one name, near, of one kind, or of a kind one gazetteer leaves unsaid: 苏州 and 苏州市, not 长沙市
        // and 长沙县 beside it, nor both of those as one 长沙.)
        let room = listed.len() < FOUND_MOST;
        let twice = listed.iter_mut().find(|(kept, known, kept_by, kept_region)| {
            let one_kind = match (*known, kind(&found.name)) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            let one_region = kept_region.trim().is_empty() || region.trim().is_empty() || bare(kept_region) == bare(&region);
            *kept_by != by && one_region && bare(&kept.name) == bare(&found.name) && one_kind && apart((kept.latitude, kept.longitude), (found.latitude, found.longitude)) < SAME_PLACE
        });
        match twice {
            Some((_, known, _, _)) => *known = known.or(kind(&found.name)),
            None if room => {
                let known = kind(&found.name);
                listed.push((found, known, by, region));
            }
            None => {}
        }
    }
    listed.into_iter().map(|(found, ..)| found).collect()
}

/// How near two places of one name are to be one (km): a city's middle as each gazetteer has it.
const SAME_PLACE: f64 = 30.0;

/// How far apart two points are on the Earth (km).
fn apart((lat_a, lon_a): (f64, f64), (lat_b, lon_b): (f64, f64)) -> f64 {
    let (a, b) = (lat_a.to_radians(), lat_b.to_radians());
    let (d_lat, d_lon) = (b - a, (lon_b - lon_a).to_radians());
    let h = (d_lat / 2.0).sin().powi(2) + a.cos() * b.cos() * (d_lon / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().asin()
}

/// A place's name without the word naming what kind of place it is in Chinese (苏州市 苏州, 长沙县 长沙, 浦东新区 浦东), and
/// in lower case: what two gazetteers' names of one place have in common, and what is written for it.
fn bare(name: &str) -> String {
    let name = name.trim();
    kind(name).map_or(name, |kind| &name[..name.len() - kind.len()]).to_lowercase()
}

/// The word naming what kind of place `name` is in Chinese, where it ends in one (and is more than that).
fn kind(name: &str) -> Option<&'static str> {
    const KINDS: [&str; 12] = ["特别行政区", "自治州", "自治县", "自治区", "地区", "新区", "市", "县", "区", "镇", "乡", "省"];
    let name = name.trim();
    KINDS.into_iter().find(|kind| name.len() > kind.len() && name.ends_with(kind))
}

/// Where a place lies, as its gazetteer has it: the first two of `parts` (smaller to larger) that are not its own name
/// nor said already, and its country where that is not this PC's region `home` (by `code`, two letters).
fn within(name: &str, parts: &[&str], country: &str, code: &str, home: Option<&str>) -> String {
    let mut said: Vec<&str> = Vec::new();
    for part in parts.iter().map(|part| part.trim()).filter(|part| !part.is_empty() && *part != name.trim()) {
        if !said.contains(&part) && said.len() < 2 {
            said.push(part);
        }
    }
    if !country.trim().is_empty() && !home.is_some_and(|home| home.eq_ignore_ascii_case(code)) {
        said.push(country.trim());
    }
    said.join(" · ")
}

/// Open-Meteo's places for `written` (none: it could not be reached, or answered what is not an answer). Asked for by
/// the name before a comma alone ("Toronto, Ont"), what follows each the start of its province, its state, its
/// country or that country's code: Open-Meteo takes names whole.
fn open_meteo(written: &str, zh: bool, home: Option<&str>) -> Option<Vec<Candidate>> {
    let mut parts = written.split([',', '，']).map(str::trim).filter(|part| !part.is_empty());
    let name = parts.next().unwrap_or(written);
    let qualifiers: Vec<String> = parts.map(str::to_lowercase).collect();
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=10&language={}&format=json", quoted(name), if zh { "zh" } else { "en" });
    let json = get_json(&url)?;
    let text = |one: &serde_json::Value, key: &str| one[key].as_str().unwrap_or("").to_string();
    // (No places at all: none listed.)
    let none = Vec::new();
    let results = match &json["results"] {
        serde_json::Value::Null => &none,
        results => results.as_array()?,
    };
    let qualified = |one: &serde_json::Value| qualifiers.iter().all(|qualifier| ["admin1", "admin2", "country", "country_code"].iter().any(|key| text(one, key).to_lowercase().starts_with(qualifier.as_str())));
    Some(
        results
            .iter()
            .filter(|one| qualified(one))
            .filter_map(|one| {
                let name = text(one, "name");
                let (latitude, longitude) = (one["latitude"].as_f64()?, one["longitude"].as_f64()?);
                let people = one["population"].as_u64().unwrap_or(0);
                // (GeoNames' kinds of place: a capital and the seats of provinces and prefectures; the seats of counties
                // and townships; the rest.)
                let rank = match one["feature_code"].as_str().unwrap_or("") {
                    "PPLC" | "PPLA" | "PPLA2" | "ADM1" | "ADM2" | "ADM3" => 0,
                    _ if people >= 100_000 => 0,
                    "PPLA3" | "PPLA4" => 1,
                    _ if people >= 10_000 => 1,
                    _ => 2,
                };
                let within = within(&name, &[&text(one, "admin2"), &text(one, "admin1")], &text(one, "country"), &text(one, "country_code"), home);
                (!name.is_empty()).then_some(Candidate { found: Found { name, within, latitude, longitude }, rank, by: Gazetteer::GeoNames, region: text(one, "admin1") })
            })
            .collect(),
    )
}

/// The kinds of place Photon is asked for (OpenStreetMap's `place` tags): cities, towns, counties, municipalities and
/// regions (a Chinese prefecture as 大理白族自治州), not its stations, schools, roads or villages of the same name.
const PLACES: [&str; 5] = ["city", "town", "county", "municipality", "region"];

/// Photon's places for `written` (none: it could not be reached), named as they are where they are (in English for an
/// interface that is not in Chinese).
fn photon(written: &str, zh: bool, home: Option<&str>) -> Option<Vec<Candidate>> {
    let tags: String = PLACES.iter().map(|place| format!("&osm_tag=place:{place}")).collect();
    let url = format!("https://photon.komoot.io/api/?q={}&limit=10{tags}{}", quoted(written), if zh { "" } else { "&lang=en" });
    let json = get_json(&url)?;
    Some(
        json["features"]
            .as_array()?
            .iter()
            .filter_map(|one| {
                let about = &one["properties"];
                let text = |key: &str| about[key].as_str().unwrap_or("").to_string();
                let name = text("name");
                let at = one["geometry"]["coordinates"].as_array()?;
                let (longitude, latitude) = (at.first()?.as_f64()?, at.get(1)?.as_f64()?);
                let town = text("osm_value") == "town";
                let rank = if town { 1 } else { 0 };
                // (A town lies in its city or county, and its province; a city, a county or a region in its province
                // alone, not in the district its middle falls in, which OpenStreetMap gives as its city.)
                let city = Some(text("city")).filter(|city| !city.is_empty()).unwrap_or_else(|| text("county"));
                let parts = if town { vec![city, text("state")] } else { vec![text("state")] };
                let within = within(&name, &parts.iter().map(String::as_str).collect::<Vec<_>>(), &text("country"), &text("countrycode"), home);
                (!name.is_empty()).then_some(Candidate { found: Found { name, within, latitude, longitude }, rank, by: Gazetteer::Osm, region: text("state") })
            })
            .collect(),
    )
}

/// Why nothing was found for what was written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchWhy {
    Nothing,
    Unreached,
    NotFound,
}

impl SearchWhy {
    pub fn said(self, zh: bool) -> &'static str {
        let (z, e) = match self {
            SearchWhy::Nothing => ("请输入城市名", "Type a city's name"),
            SearchWhy::Unreached => ("无法连接城市搜索服务", "City search could not be reached"),
            SearchWhy::NotFound => ("未找到该城市", "No such city was found"),
        };
        if zh { z } else { e }
    }
}

/// Where Windows' location service says this PC is (none where the service is off or finds nothing within a while).
#[cfg(windows)]
fn located() -> Option<(f64, f64)> {
    use windows::Devices::Geolocation::{Geolocator, PositionAccuracy};
    let locator = Geolocator::new().ok()?;
    let _ = locator.SetDesiredAccuracy(PositionAccuracy::Default);
    let position = completed(locator.GetGeopositionAsync().ok()?, Duration::from_secs(20))?;
    let point = position.Coordinate().ok()?.Point().ok()?.Position().ok()?;
    Some((point.Latitude, point.Longitude))
}

#[cfg(not(windows))]
fn located() -> Option<(f64, f64)> {
    None
}

/// What the place at (`latitude`, `longitude`) is called, as an address names it (see `address_named`), in Chinese or
/// not (`zh`), as OpenStreetMap's Nominatim says (Windows' own maps service names nothing for a program without a key
/// of Microsoft's). Asked as Windows finds the PC anew (an hour apart at least, as Nominatim asks of its users).
fn named_at(latitude: f64, longitude: f64, zh: bool) -> Option<String> {
    let url = format!("https://nominatim.openstreetmap.org/reverse?format=jsonv2&zoom=14&lat={latitude:.2}&lon={longitude:.2}&accept-language={}", if zh { "zh" } else { "en" });
    address_named(&get_json(&url)?["address"])
}

/// A place named as an address names it, from Nominatim's `address`: its city and the part of the city it is in
/// ("长沙市岳麓区", "North York, Toronto"), the city alone where it is in none, none where it is in no city, town or
/// county. (In China the districts of a prefecture's city are given as cities, the prefecture as their region.)
fn address_named(address: &serde_json::Value) -> Option<String> {
    let part = |keys: &[&str]| keys.iter().filter_map(|key| address[*key].as_str()).map(str::trim).find(|name| !name.is_empty()).map(str::to_string);
    let china = address["country_code"].as_str() == Some("cn");
    let city = if china { part(&["region", "city", "town", "county"]) } else { part(&["city", "town", "village", "municipality", "county"]) }?;
    let within = part(&["city_district", "district", "borough", "suburb", "city"]).filter(|within| *within != city);
    Some(match within {
        // (Written as one in Chinese, the larger first, as Chinese addresses are; else the smaller first.)
        Some(within) if is_han(&city) && is_han(&within) => format!("{city}{within}"),
        Some(within) => format!("{within}, {city}"),
        None => city,
    })
}

/// Whether `name` is written in Chinese characters.
fn is_han(name: &str) -> bool {
    name.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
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

/// What the thread follows of the settings: whether a time module shows the weather, and the city chosen (none:
/// Windows' location).
#[derive(Clone, PartialEq, Debug, Default)]
struct Wanted {
    on: bool,
    place: Option<WeatherPlace>,
    /// Whether the place found is named in Chinese (as the interface is).
    zh: bool,
}

struct Followed {
    wanted: Wanted,
    /// Changed since the thread last looked (or asked to read again: the PC woke).
    changed: bool,
}

static FOLLOWED: Mutex<Followed> = Mutex::new(Followed { wanted: Wanted { on: false, place: None, zh: false }, changed: false });
static TOLD: Condvar = Condvar::new();
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// What the module shows, as a test or the studio has it.
#[cfg(any(test, feature = "studio"))]
pub fn pretend(shown: Shown) {
    *SHOWN.lock().unwrap() = Some(shown);
}

/// A week as North York had it (to draw the module with), read just now: 13:00 there now, whenever it is here.
#[cfg(any(test, feature = "studio"))]
pub fn made_up(zh: bool) -> Forecast {
    let read_at = now();
    // (The place's time put at 13:00 and some minutes.)
    let offset = (13 * 3600 - read_at.rem_euclid(3600 * 24)) as i32 + read_at.rem_euclid(3600) as i32;
    let today = (read_at + i64::from(offset)).div_euclid(86_400);
    let sky = [Sky::Overcast, Sky::Rain, Sky::Rain, Sky::Overcast, Sky::Clear, Sky::Snow, Sky::Partly];
    let lows = [20, 22, 10, 4, 10, -12, 8];
    let highs = [112, 118, 121, 60, 63, 57, 90];
    let rains = [0, 90, 95, 0, 0, 30, 10];
    let days = (0..7).map(|at| Day { date: today + at as i64, sky: sky[at], low: lows[at], high: highs[at], rain: rains[at] }).collect();
    let mut hours: Vec<Hour> = (0..24).map(|at| Hour { kind: if at == 0 { HourKind::Now } else { HourKind::Hour }, date: today + (13 + at as i64) / 24, at: (((13 + at) % 24) as u8, 0), temp: 82 - (at as i32 * 4), sky: if at < 8 { Sky::Overcast } else { Sky::Partly }, day: (13 + at) % 24 < 17 }).collect();
    hours.insert(4, Hour { kind: HourKind::Sunset, date: today, at: (16, 40), temp: 70, sky: Sky::Overcast, day: false });
    Forecast { place: if zh { "北约克".into() } else { "North York".into() }, automatic: true, at: hundredths(43.76, -79.41), read_at, offset, temp: 82, sky: Sky::Overcast, day: true, hours, days }
}

/// What the module shows now (nothing read as Glance starts, till the thread has looked at what is kept).
pub fn shown() -> Shown {
    SHOWN.lock().unwrap().clone().unwrap_or(Shown { forecast: None, why: Some(Why::Reading) })
}

/// Whether a time module shows the weather in the stored preferences `view` (the workbench's, the readings'), or a
/// widget showing a time lane alone (merged into it or not: shown there whatever the panel's switch of the module says),
/// and the city chosen.
fn wanted_of(settings: &Settings) -> Wanted {
    use crate::settings::Part;
    use crate::ui::prefs::{item_on_in, module_on_in};
    let alone = |lanes: Part| settings.widgets.iter().any(|widget| widget.shows_alone(lanes, "time"));
    let on = [("workbench", Part::Workbench), ("modules", Part::Monitor)].into_iter().any(|(list, lanes)| (module_on_in(&settings.view, list, "time") || alone(lanes)) && item_on_in(&settings.view, list, "time", "weather"));
    let zh = crate::ui::text::Lang::resolve(crate::ui::prefs::Prefs::resolve(&settings.view, &[]).language) == crate::ui::text::Lang::Zh;
    Wanted { on, place: settings.weather_place.clone(), zh }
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

/// The forecast last read, as kept (none where what is kept cannot be shown).
fn kept() -> Option<Forecast> {
    serde_json::from_slice::<Forecast>(&std::fs::read(file()).ok()?).ok().filter(Forecast::usable)
}

/// Keeps `forecast`, the one kept before replaced only once it is written whole.
fn keep(forecast: &Forecast) {
    let path = file();
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) else { return };
    let written = serde_json::to_vec(forecast).map_err(std::io::Error::other).and_then(|bytes| std::fs::create_dir_all(folder).and_then(|()| crate::elevation::write_in_place(folder, name, &bytes)));
    if let Err(error) = written {
        crate::journal::note(format!("weather: the forecast not kept ({error})"));
    }
}

/// Whether `forecast` is of the place `wanted` (the one Windows finds, or the city chosen, where it is). Its name in
/// another language, it is.
fn of_place(forecast: &Forecast, wanted: &Wanted) -> bool {
    match &wanted.place {
        None => forecast.automatic,
        Some(place) => !forecast.automatic && forecast.at == hundredths(place.latitude, place.longitude),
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
        // What is kept shown at once, where it is of the place wanted now.
        let mut last = kept().filter(|forecast| of_place(forecast, &FOLLOWED.lock().unwrap().wanted));
        publish(Shown { forecast: last.clone(), why: Some(Why::Reading) });
        let mut next = last.as_ref().map_or(SystemTime::now(), |forecast| UNIX_EPOCH + Duration::from_secs(forecast.read_at.max(0) as u64) + EVERY);
        let mut located_at: Option<(SystemTime, (f64, f64))> = None;
        // What the place last found is called, and where and in which language it was asked (none where it could not
        // be named: asked again as the PC is found anew).
        let mut named: Option<((f64, f64, bool), Option<String>)> = None;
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
            // Whether what was wanted as this reading began is still: else nothing more is asked for it (the place
            // not sent where the weather was turned off or a city chosen meanwhile), nor shown or kept of it.
            let still = || FOLLOWED.lock().unwrap().wanted == wanted;
            // (Changed place: what is kept is not for it.)
            if read_for.as_ref().is_some_and(|read| read.place != wanted.place) || last.as_ref().is_some_and(|forecast| !of_place(forecast, &wanted)) {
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
                        // (Found anew: a place that could not be named is asked again.)
                        if named.as_ref().is_some_and(|(_, name)| name.is_none()) {
                            named = None;
                        }
                    }
                    // (Windows may take a while to find it: what is wanted looked at again before the place is sent.)
                    if !still() {
                        continue;
                    }
                    located_at.map(|(_, (latitude, longitude))| {
                        let asked = (latitude, longitude, wanted.zh);
                        if named.as_ref().is_none_or(|(was, _)| *was != asked) {
                            named = Some((asked, named_at(latitude, longitude, wanted.zh)));
                        }
                        (latitude, longitude, named.as_ref().and_then(|(_, name)| name.clone()).unwrap_or_default(), true)
                    })
                }
            };
            let Some((latitude, longitude, name, automatic)) = place else {
                publish(Shown { forecast: last.clone(), why: Some(Why::NoPlace) });
                next = now + RETRY;
                continue;
            };
            if !still() {
                continue;
            }
            let at = hundredths(latitude, longitude);
            let read = get_json(&forecast_url(at)).and_then(|json| parse(&json, &name, automatic, at, unix(SystemTime::now())));
            if !still() {
                continue;
            }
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

    /// A place found named as its address names it: its city and the part of it, in Chinese as one, else the smaller
    /// first; a Chinese prefecture's city by its region (its districts are given as cities); a city in no part of one alone.
    #[test]
    fn a_place_found_is_named_as_its_address() {
        use serde_json::json;
        let changsha = json!({ "suburb": "银盆岭街道", "city": "岳麓区", "municipality": "湘江新区", "district": "岳麓区", "region": "长沙市", "state": "湖南省", "country": "中国", "country_code": "cn" });
        assert_eq!(address_named(&changsha).as_deref(), Some("长沙市岳麓区"));
        let toronto = json!({ "neighbourhood": "Avondale", "suburb": "North York", "ward": "Willowdale", "city_district": "North York", "city": "Toronto", "state": "Ontario", "country": "Canada", "country_code": "ca" });
        assert_eq!(address_named(&toronto).as_deref(), Some("North York, Toronto"));
        let shanghai = json!({ "quarter": "江阴社区", "suburb": "南京东路街道", "city": "上海市", "state": "上海市", "country": "中国", "country_code": "cn" });
        assert_eq!(address_named(&shanghai).as_deref(), Some("上海市南京东路街道"));
        assert_eq!(address_named(&json!({ "town": "Banff", "state": "Alberta", "country_code": "ca" })).as_deref(), Some("Banff"));
        assert_eq!(address_named(&json!({ "state": "Nunavut", "country_code": "ca" })), None);
    }

    /// An answer as Open-Meteo gives one (cut to two days, the hours from 13:00 of the first).
    fn answer() -> serde_json::Value {
        let hours: Vec<String> = (0..48).map(|h| format!("2026-12-0{}T{:02}:00", 5 + h / 24, h % 24)).collect();
        serde_json::json!({
            "utc_offset_seconds": -18000,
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
        let forecast = parse(&answer(), "North York", true, (4376, -7941), 1).unwrap();
        assert_eq!((forecast.offset, forecast.at), (-18000, (4376, -7941)));
        assert_eq!((forecast.temp, forecast.sky, forecast.day), (76, Sky::Overcast, true));
        // From the hour now, the sunset put after 16:00, the morning's sunrise after 07:00; today's rising passed.
        assert_eq!(forecast.hours[0].kind, HourKind::Now);
        assert_eq!(forecast.hours[0].at, (13, 0));
        let suns: Vec<(HourKind, (u8, u8))> = forecast.hours.iter().filter(|hour| matches!(hour.kind, HourKind::Sunrise | HourKind::Sunset)).map(|hour| (hour.kind, hour.at)).collect();
        assert_eq!(suns, vec![(HourKind::Sunset, (16, 40)), (HourKind::Sunrise, (7, 31))]);
        let sunset = forecast.hours.iter().position(|hour| hour.kind == HourKind::Sunset).unwrap();
        assert_eq!(forecast.hours[sunset - 1].at, (16, 0));
        assert_eq!(forecast.hours.len(), HOURS + 2);
        // The days: Saturday first (2026-12-05), today's span taking in the temperature now.
        let saturday = Date { year: 2026, month: 12, day: 5 }.number();
        assert_eq!(forecast.days.len(), 2);
        assert_eq!(forecast.days[0], Day { date: saturday, sky: Sky::Overcast, low: 22, high: 76, rain: 10 });
        assert_eq!(forecast.days[1], Day { date: saturday + 1, sky: Sky::Rain, low: -14, high: 120, rain: 90 });
        assert_eq!((forecast.days[0].weekday(), forecast.days[1].weekday()), (5, 6));
        // (The hours past midnight of the next day.)
        assert_eq!(forecast.hours.last().map(|hour| (hour.date, hour.at)), Some((saturday + 1, (12, 0))));
    }

    #[test]
    fn no_answer_no_forecast() {
        assert!(parse(&serde_json::json!({}), "x", true, (0, 0), 0).is_none());
        let mut cut = answer();
        cut["daily"]["time"] = serde_json::json!([]);
        assert!(parse(&cut, "x", true, (0, 0), 0).is_none());
        // (Not saying how far its time is from UTC: not one.)
        let mut cut = answer();
        cut["utc_offset_seconds"] = serde_json::Value::Null;
        assert!(parse(&cut, "x", true, (0, 0), 0).is_none());
    }

    #[test]
    fn the_address_rounds_the_place() {
        let url = forecast_url(hundredths(43.761_234, -79.411_987));
        assert!(url.contains("latitude=43.76&longitude=-79.41"), "{url}");
        assert!(!url.contains("fahrenheit"));
    }

    #[test]
    fn names_compare_bare() {
        assert_eq!(bare("苏州市"), bare("苏州"));
        assert_eq!(bare("长沙县"), "长沙");
        assert_eq!(bare("浦东新区"), "浦东");
        assert_eq!(bare("大理白族自治州"), "大理白族");
        assert_eq!(bare("Toronto"), "toronto");
        // (A name that is all suffix kept whole.)
        assert_eq!(bare("市"), "市");
    }

    #[test]
    fn found_places_listed_larger_first_once() {
        let place = |name: &str, within: &str, (latitude, longitude): (f64, f64), rank, by| Candidate { found: Found { name: name.into(), within: within.into(), latitude, longitude }, rank, by, region: String::new() };
        use Gazetteer::{GeoNames, Osm};
        // 大理: GeoNames' village in Sichuan, OpenStreetMap's prefecture, city and town in Yunnan.
        let listed = merged(vec![place("大理", "泸州市 · 四川", (28.9, 105.4), 2, GeoNames), place("大理白族自治州", "云南省", (25.6, 100.2), 0, Osm), place("大理市", "大理白族自治州 · 云南省", (25.6, 100.3), 0, Osm), place("大理镇", "大理市 · 云南省", (25.7, 100.1), 1, Osm)], "大理");
        let names: Vec<&str> = listed.iter().map(|found| found.name.as_str()).collect();
        assert_eq!(names, ["大理市", "大理白族自治州", "大理镇", "大理"]);
        // 苏州: found by both, listed once (GeoNames' first), another 苏州 far off kept.
        let listed = merged(vec![place("苏州", "苏州市 · 江苏", (31.30, 120.62), 0, GeoNames), place("苏州市", "江苏省", (31.32, 120.58), 0, Osm), place("苏州", "南平市 · 福建省", (27.0, 118.1), 1, Osm)], "苏州");
        let names: Vec<(&str, &str)> = listed.iter().map(|found| (found.name.as_str(), found.within.as_str())).collect();
        assert_eq!(names, [("苏州", "苏州市 · 江苏"), ("苏州", "南平市 · 福建省")]);
        // 长沙: the county beside the city listed too, first where it is what was written.
        let both = || vec![place("长沙市", "湖南省", (28.2, 112.9), 0, Osm), place("长沙县", "长沙市 · 湖南省", (28.25, 113.08), 0, Osm)];
        let names = |listed: Vec<Found>| listed.into_iter().map(|found| found.name).collect::<Vec<_>>();
        assert_eq!(names(merged(both(), "长沙")), ["长沙市", "长沙县"]);
        assert_eq!(names(merged(both(), "长沙县")), ["长沙县", "长沙市"]);
        // (A 长沙 saying no kind is one of them, not both.)
        let mut three = both();
        three.insert(0, place("长沙", "湖南", (28.2, 112.95), 0, GeoNames));
        assert_eq!(names(merged(three, "长沙")), ["长沙", "长沙县"]);
        assert!(merged((0..20).map(|at| place(&format!("P{at}"), "", (at as f64, 0.0), 0, GeoNames)).collect(), "P").len() == FOUND_MOST);
    }

    /// Two places of one name one gazetteer found, near as they are, are two, and so are two the gazetteers found in
    /// different states. One both found in one state is one.
    #[test]
    fn places_of_one_name_in_two_states_are_two() {
        let place = |region: &str, (latitude, longitude): (f64, f64), by| Candidate { found: Found { name: "Kansas City".into(), within: region.into(), latitude, longitude }, rank: 0, by, region: region.into() };
        use Gazetteer::{GeoNames, Osm};
        let (missouri, kansas) = ((39.10, -94.58), (39.11, -94.63));
        assert_eq!(merged(vec![place("Missouri", missouri, GeoNames), place("Kansas", kansas, GeoNames)], "Kansas City").len(), 2);
        assert_eq!(merged(vec![place("Missouri", missouri, GeoNames), place("Kansas", kansas, Osm)], "Kansas City").len(), 2);
        let listed = merged(vec![place("Missouri", missouri, GeoNames), place("Kansas", kansas, GeoNames), place("Missouri", (39.09, -94.57), Osm), place("Kansas", (39.12, -94.62), Osm)], "Kansas City");
        assert_eq!(listed.iter().map(|found| found.within.as_str()).collect::<Vec<_>>(), ["Missouri", "Kansas"]);
    }

    /// A forecast read a while ago shows from the day and the hour it is at its place now: those gone by left out, the
    /// hour it is now said to be now, today's row the day it is (not the first read).
    #[test]
    fn a_forecast_shows_from_now_at_its_place() {
        let forecast = parse(&answer(), "North York", true, (4376, -7941), 0).unwrap();
        let saturday = Date { year: 2026, month: 12, day: 5 }.number();
        // (Unix seconds of a time at the place, five hours behind UTC.)
        let at = |day: i64, hour: i64, minute: i64| (day * 1440 + hour * 60 + minute) * 60 + 5 * 3600;
        let fresh = forecast.from_now(at(saturday, 13, 50));
        assert_eq!(fresh.hours, forecast.hours);
        assert_eq!(fresh.today(at(saturday, 13, 50)), saturday);
        // Past midnight: Sunday the first day, its hour now the cell of 00:00, the sunset of Saturday gone.
        let later = forecast.from_now(at(saturday + 1, 0, 20));
        assert_eq!(later.days.iter().map(|day| day.date).collect::<Vec<_>>(), [saturday + 1]);
        assert_eq!((later.hours[0].kind, later.hours[0].date, later.hours[0].at), (HourKind::Now, saturday + 1, (0, 0)));
        assert!(later.hours.iter().all(|hour| hour.kind != HourKind::Sunset) && later.hours.iter().any(|hour| hour.kind == HourKind::Sunrise));
        // Days later: nothing of it left to show.
        let gone = forecast.from_now(at(saturday + 3, 9, 0));
        assert!(gone.hours.is_empty() && gone.days.is_empty());
    }

    /// What is kept is shown only where it can be, and only for the place wanted: a city chosen by where it is, not by
    /// its name.
    #[test]
    fn what_is_kept_is_shown_where_it_can_be() {
        let forecast = parse(&answer(), "Portland", false, hundredths(45.52, -122.68), 0).unwrap();
        assert!(forecast.usable());
        assert!(!Forecast { days: Vec::new(), ..forecast.clone() }.usable());
        assert!(!Forecast { hours: Vec::new(), ..forecast.clone() }.usable());
        let mut backwards = forecast.clone();
        backwards.days.reverse();
        assert!(!backwards.usable());
        let city = |latitude, longitude| Wanted { on: true, place: Some(WeatherPlace { name: "Portland".into(), within: String::new(), latitude, longitude }), zh: false };
        assert!(of_place(&forecast, &city(45.52, -122.68)));
        assert!(!of_place(&forecast, &city(43.66, -70.26)));
        assert!(!of_place(&forecast, &Wanted { on: true, place: None, zh: false }));
        assert!(of_place(&Forecast { automatic: true, ..forecast }, &Wanted { on: true, place: None, zh: false }));
    }

    /// The weather is read for a widget showing the time lane alone (merged into another or not), the time module
    /// off in both lists, where its weather item is on.
    #[test]
    fn a_widget_showing_the_time_alone_wants_the_weather() {
        use crate::settings::{Part, PanelLayout, WidgetAt};
        let mut settings = Settings::default();
        settings.view = serde_json::json!({ "workbench": [{ "id": "time", "on": false }], "modules": [{ "id": "time", "on": false }] });
        assert!(!wanted_of(&settings).on);
        let widget: WidgetAt = serde_json::from_value(serde_json::json!({ "at": [0, 0], "layout": { "form": "full-1", "scale": 1.0, "extra": [0.0, 0.0] } })).unwrap();
        let time = PanelLayout { form: "only:time|corner".into(), scale: 1.0, extra: (0.0, 0.0), lanes: Part::Workbench, ai_source: None };
        settings.widgets = vec![WidgetAt { layout: time.clone(), ..widget.clone() }];
        assert!(wanted_of(&settings).on);
        settings.widgets = vec![WidgetAt { parts: Some(vec![widget.layout.clone(), time]), ..widget }];
        assert!(wanted_of(&settings).on);
        // (Its weather item off: not wanted.)
        settings.view = serde_json::json!({ "workbench": [{ "id": "time", "on": false, "items": { "weather": false } }], "modules": [{ "id": "time", "on": false }] });
        assert!(!wanted_of(&settings).on);
    }

    #[test]
    fn where_a_place_lies() {
        assert_eq!(within("昆山市", &["苏州市", "江苏省"], "中国", "CN", Some("CN")), "苏州市 · 江苏省");
        assert_eq!(within("长沙县", &["长沙县", "湖南省"], "中国", "CN", Some("CA")), "湖南省 · 中国");
        assert_eq!(within("Toronto", &["", "Ontario"], "Canada", "ca", Some("CA")), "Ontario");
    }

    #[test]
    fn degrees_shown_in_either_unit() {
        // (Rounded from the tenths kept, not from a whole °C: 12.4 °C is 54.3 °F.)
        assert_eq!((degrees(124, false), degrees(124, true)), (12, 54));
        assert_eq!((degrees(-14, false), degrees(-14, true)), (-1, 29));
        assert_eq!((degrees(-15, false), degrees(0, true)), (-2, 32));
    }
}
