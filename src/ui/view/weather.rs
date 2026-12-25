//! The weather (see `crate::weather`), an item of the time module: beside the clock, the sky and the temperature now
//! (see `Chip`); its card, as the pointer rests on that or presses it (see `ui::hover_card`), laid out as iPhone's
//! Weather: the place, the temperature now large under it, the sky and today's highest and lowest, the hours from now in
//! a row (the sun's rising and setting among them), and the days of the week, each its lowest and highest on one scale
//! across the week, coloured by how warm, today's with a dot at the temperature now. A time widget made taller tells
//! the hours and then the days under its lane too (see `Block::Forecast`): a widget made larger never shows less.
//!
//! Its temperatures are kept in tenths of a °C (see `crate::weather::degrees`), shown in °F where the time module's
//! "fahrenheit" item is on.

use super::*;
use crate::weather::{degrees, Day, Forecast, Hour, HourKind, Shown, Sky, Why};

/// The place's line, the temperature now, and the line under it (DIPs).
const PLACE: f32 = 22.0;
const NOW: f32 = 62.0;
const UNDER: f32 = 22.0;
/// The gap between the parts, and round what is in a card.
const GAP: f32 = 10.0;
const CARD_PAD: f32 = 10.0;
/// The days' card over its first row and under its last: a row's own room round its words is most of it, so as much
/// is left there as round the hours' words.
const DAYS_EDGE: f32 = 2.0;
/// The hours' row: a cell across, and its lines (the time, the sky, the temperature).
const HOUR_CELL: f32 = 50.0;
const HOUR_TALL: f32 = 18.0 + 30.0 + 18.0;
/// A day's row, and the room taken by its weekday, its sky, and each of its temperatures.
const DAY_ROW: f32 = 40.0;
/// A day's sky, and how far under it its chance of rain is said.
const SKY_ICON: f32 = 18.0;
const RAIN_GAP: f32 = 1.0;
const WEEKDAY: f32 = 52.0;
const SKY: f32 = 44.0;
const DEGREES: f32 = 38.0;
/// The bar a day's span is drawn on (high).
const BAR: f32 = 5.0;
/// The card's lines saying why there is no forecast, or why the one shown is not new (each).
const SAID: f32 = 22.0;
/// The chip beside the clock: its icon, and the room round what it shows (DIPs).
const CHIP_ICON: f32 = 24.0;
const CHIP_PAD: f32 = 8.0;

/// The weather as the time module shows it beside the clock: the sky (by day or not) and the temperature now in the
/// unit shown, else (none read) the mark of what is missing, a place (`no_place`) or the forecast; and whether what it
/// shows is not new (a red dot: why, on its card).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Chip {
    pub now: Option<(Sky, bool, i32)>,
    pub no_place: bool,
    pub problem: bool,
}

/// The chip the time module shows as `prefs` have it: none where its "weather" item is off, or nothing is read yet.
pub(super) fn chip(prefs: &Prefs) -> Option<Chip> {
    if !prefs.shows("time", "weather") {
        return None;
    }
    let shown = crate::weather::shown();
    let problem = matches!(shown.why, Some(Why::Unread | Why::NoPlace));
    match (&shown.forecast, shown.why) {
        (Some(forecast), _) => Some(Chip { now: Some((forecast.sky, forecast.day, degrees(forecast.temp, prefs.shows("time", "fahrenheit")))), no_place: false, problem }),
        (None, Some(Why::NoPlace)) => Some(Chip { now: None, no_place: true, problem }),
        (None, Some(Why::Unread)) => Some(Chip { now: None, no_place: false, problem }),
        (None, _) => None,
    }
}

/// Whether a press on the chip is for choosing a city: no place known, and no forecast to show.
pub fn wants_place() -> bool {
    let shown = crate::weather::shown();
    shown.forecast.is_none() && shown.why == Some(Why::NoPlace)
}

/// The font of the chip's temperature, beside a clock drawn in `figure`.
fn chip_font(theme: &Theme, figure: Font) -> Font {
    Font { size: (figure.size * 0.6).max(theme.body.size), ..figure }
}

/// How wide the chip is beside a clock drawn in `figure`.
pub(super) fn chip_width(frame: &dyn Canvas, theme: &Theme, chip: &Chip, figure: Font) -> f32 {
    let icon = CHIP_ICON.min(figure.size * 0.7);
    let words = chip.now.map_or(0.0, |(_, _, temp)| 6.0 + frame.measure(&format!("{temp}°"), chip_font(theme, figure)));
    2.0 * CHIP_PAD + icon + words
}

/// The chip, its right edge at `right`, its middle at `middle`, beside a clock drawn in `figure`: lit while the pointer
/// is on it, a red dot at its top right where what it shows is not new. Where its left edge is.
pub(super) fn paint_chip(frame: &dyn Canvas, scene: &Scene, (right, middle): (f32, f32), chip: &Chip, figure: Font, hits: &mut Vec<HitBox>) -> f32 {
    let theme = scene.theme;
    let wide = chip_width(frame, theme, chip, figure);
    let icon = CHIP_ICON.min(figure.size * 0.7);
    let tall = (icon + 2.0 * 6.0).max(MEDIA_ROW);
    let (left, top) = (right - wide, middle - tall / 2.0);
    // (Lit while its card is up too.)
    let lit = if crate::ui::hover_card::showing() == Some(Hit::Weather) { 1.0 } else { scene.lit(Hit::Weather) };
    if lit > 0.0 {
        frame.fill_rounded(theme.hover.alpha(lit), left, top, wide, tall, theme.control_radius.min(tall / 2.0));
    }
    let sky = match chip.now {
        Some((sky, day, _)) => icon_of(sky, day, theme),
        None if chip.no_place => ((Icon::MapPin, theme.text2), None),
        None => ((Icon::Cloud, theme.text2), None),
    };
    frame.key("time.weather");
    draw_sky(frame, sky, Point { x: left + CHIP_PAD + icon / 2.0, y: middle }, icon);
    if let Some((_, _, temp)) = chip.now {
        let font = chip_font(theme, figure);
        let words = format!("{temp}°");
        frame.text(&words, font, theme.text, left + CHIP_PAD + icon + 6.0, middle - font.size * 0.6, wide, Align::Start);
    }
    if chip.problem {
        frame.fill_circle(theme.signal, Point { x: left + CHIP_PAD + icon - 1.0, y: top + 6.0 }, 3.5);
    }
    frame.key("");
    hits.push((left, top, wide, tall, Hit::Weather));
    left
}

/// What the weather's card tells (see `ui::hover_card`), in the time module's unit as `scene.prefs` have it: the
/// forecast, with why it is not new under it; else why there is none.
pub fn card(scene: &Scene) -> Option<Lane> {
    let shown = crate::weather::shown();
    if shown.forecast.is_none() && !matches!(shown.why, Some(Why::Unread | Why::NoPlace)) {
        return None;
    }
    let lane = WeatherLane::now(shown, scene.lang == Lang::Zh, scene.prefs.shows("time", "fahrenheit"));
    Some(Lane { id: "weather".into(), blocks: vec![Block::Weather(Box::new(lane))], ink: scene.theme.ink("time") })
}

/// The forecast a time widget made taller tells under its lane (see `Block::Forecast`), where the time module shows the
/// weather and one is read.
pub(super) fn forecast(prefs: &Prefs, lang: Lang) -> Option<WeatherLane> {
    if !prefs.shows("time", "weather") {
        return None;
    }
    let shown = crate::weather::shown();
    shown.forecast.is_some().then(|| WeatherLane::now(shown, lang == Lang::Zh, prefs.shows("time", "fahrenheit")))
}

/// What the card (or a widget's lane) shows: the forecast (or why there is none) as it is now (see `Forecast::from_now`),
/// the day it is at its place (see `Forecast::today`), whether all of it (else the place and now alone), in Chinese or
/// not, in °F or not.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct WeatherLane {
    pub shown: Shown,
    pub today: i64,
    pub full: bool,
    pub zh: bool,
    pub fahrenheit: bool,
}

impl WeatherLane {
    /// `shown` as it is shown now, all of it.
    fn now(shown: Shown, zh: bool, fahrenheit: bool) -> WeatherLane {
        let now = crate::weather::now();
        let today = shown.forecast.as_ref().map_or(0, |forecast| forecast.today(now));
        let forecast = shown.forecast.map(|forecast| forecast.from_now(now));
        WeatherLane { shown: Shown { forecast, ..shown }, today, full: true, zh, fahrenheit }
    }
}

/// When `forecast` was read: "13:40" where it was today, else with its day ("12月5日 13:40", "Dec 5, 13:40").
fn read_at(forecast: &Forecast, zh: bool) -> String {
    let (at, now) = (text::Local::at(forecast.read_at.max(0) as u64 * 1000), text::Local::at(crate::weather::now().max(0) as u64 * 1000));
    let clock = format!("{:02}:{:02}", at.hour, at.minute);
    if (at.year, at.month, at.day) == (now.year, now.month, now.day) {
        return clock;
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if zh { format!("{}月{}日 {clock}", at.month, at.day) } else { format!("{} {}, {clock}", MONTHS[(at.month as usize + 11) % 12], at.day) }
}

/// The lines saying why there is no forecast, or why the one shown is not new.
fn said(lane: &WeatherLane) -> Vec<String> {
    let zh = lane.zh;
    match (&lane.shown.forecast, lane.shown.why) {
        (Some(forecast), Some(Why::Unread)) => vec![if zh { format!("无法连接天气服务，显示 {} 读取的数据", read_at(forecast, zh)) } else { format!("The weather could not be read. Shown as read at {}", read_at(forecast, zh)) }],
        (Some(forecast), Some(Why::NoPlace)) => vec![if zh { format!("未获取到位置，显示 {} 读取的数据", read_at(forecast, zh)) } else { format!("Location unknown. Shown as read at {}", read_at(forecast, zh)) }],
        (None, Some(Why::NoPlace)) => vec![(if zh { "未获取到位置" } else { "Location unknown" }).into(), (if zh { "单击选择城市" } else { "Click to choose a city" }).into()],
        (None, Some(Why::Unread)) => vec![(if zh { "无法连接天气服务" } else { "The weather could not be read" }).into()],
        _ => Vec::new(),
    }
}

/// The hours' card, and the days', each with its gap above it: none where none is left to show (read long ago).
pub(super) fn hours_tall(forecast: &Forecast) -> f32 {
    if forecast.hours.is_empty() { 0.0 } else { GAP + HOUR_TALL + 2.0 * CARD_PAD }
}

fn days_tall(forecast: &Forecast) -> f32 {
    if forecast.days.is_empty() { 0.0 } else { GAP + forecast.days.len() as f32 * DAY_ROW + 2.0 * DAYS_EDGE }
}

pub(super) fn height(lane: &WeatherLane) -> f32 {
    let lines = said(lane).len() as f32 * SAID;
    let Some(forecast) = &lane.shown.forecast else { return lines };
    let top = PLACE + NOW + UNDER;
    if !lane.full {
        return top;
    }
    top + hours_tall(forecast) + days_tall(forecast) + if lines > 0.0 { GAP + lines } else { 0.0 }
}

/// How tall the forecast a time widget tells under its lane is, with all of it (see `Block::told_height`).
pub(super) fn told(lane: &WeatherLane) -> f32 {
    lane.shown.forecast.as_ref().map_or(0.0, |forecast| hours_tall(forecast) + days_tall(forecast))
}

/// The sun's yellow and the moon's on a dark ground (the moon's paler), the deeper amber both are on a light one (a
/// pale yellow does not show on it), and the blue of what falls.
const SUN: u32 = 0xf7c948;
const MOON: u32 = 0xf3d77e;
const AMBER: u32 = 0xd18f00;
const FALLS: u32 = 0x5ab0f5;

/// The sun's colour and the moon's, on `theme`'s ground.
fn lights_of(theme: &Theme) -> (Color, Color) {
    if theme.dark {
        (Color::hex(SUN, 1.0), Color::hex(MOON, 1.0))
    } else {
        (Color::hex(AMBER, 1.0), Color::hex(AMBER, 1.0))
    }
}

/// How `sky` is drawn, by day or not: its icon and colour, and where it is partly cloudy, the cloud drawn over it. The
/// sun and the moon yellow (wherever they show, behind a cloud too), what falls blue, clouds and fog grey.
fn icon_of(sky: Sky, day: bool, theme: &Theme) -> ((Icon, Color), Option<(Icon, Color)>) {
    let ((sun, moon), falls, cloud) = (lights_of(theme), Color::hex(FALLS, 1.0), theme.text2);
    let alone = |icon: Icon, colour: Color| ((icon, colour), None);
    match sky {
        Sky::Clear if day => alone(Icon::Sun, sun),
        Sky::Clear => alone(Icon::Moon, moon),
        Sky::Partly if day => ((Icon::SunBehind, sun), Some((Icon::CloudBefore, cloud))),
        Sky::Partly => ((Icon::MoonBehind, moon), Some((Icon::CloudBefore, cloud))),
        Sky::Overcast => alone(Icon::Cloud, cloud),
        Sky::Fog => alone(Icon::CloudFog, cloud),
        Sky::Drizzle => alone(Icon::CloudDrizzle, falls),
        Sky::Rain => alone(Icon::CloudRain, falls),
        Sky::Snow => alone(Icon::CloudSnow, falls),
        Sky::Storm => alone(Icon::CloudLightning, falls),
    }
}

/// Draws a sky as `icon_of` has it, `size` across about `centre`: what is behind first.
fn draw_sky(frame: &dyn Canvas, ((icon, colour), over): ((Icon, Color), Option<(Icon, Color)>), centre: Point, size: f32) {
    frame.icon(icon, centre, size, colour);
    if let Some((icon, colour)) = over {
        frame.icon(icon, centre, size, colour);
    }
}

/// Where on a bar of the week's lowest `week.0` to highest `week.1` a temperature falls (0 to 1); the middle where the
/// week is all one temperature.
pub(super) fn along(temp: i32, week: (i32, i32)) -> f32 {
    if week.1 <= week.0 {
        return 0.5;
    }
    ((temp - week.0) as f32 / (week.1 - week.0) as f32).clamp(0.0, 1.0)
}

/// The colour of a temperature (°C): blue cold, green mild, yellow warm, orange and red hot.
pub(super) fn warmth(celsius: f32) -> Color {
    const STOPS: [(f32, u32); 6] = [(-10.0, 0x4f8ef7), (0.0, 0x63c6ea), (10.0, 0x8ed6a0), (20.0, 0xf5d45a), (30.0, 0xf39a3d), (40.0, 0xe8553d)];
    let at = STOPS.iter().position(|(stop, _)| celsius < *stop).unwrap_or(STOPS.len());
    if at == 0 {
        return Color::hex(STOPS[0].1, 1.0);
    }
    if at == STOPS.len() {
        return Color::hex(STOPS[STOPS.len() - 1].1, 1.0);
    }
    let ((from, a), (to, b)) = (STOPS[at - 1], STOPS[at]);
    let t = (celsius - from) / (to - from);
    let (a, b) = (Color::hex(a, 1.0), Color::hex(b, 1.0));
    Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: 1.0 }
}

/// What the cell of an hour says over its sky, and under it.
fn hour_words(hour: &Hour, zh: bool, fahrenheit: bool) -> (String, String) {
    let clock = format!("{:02}:{:02}", hour.at.0, hour.at.1);
    let shown = format!("{}°", degrees(hour.temp, fahrenheit));
    match hour.kind {
        HourKind::Now => ((if zh { "现在" } else { "Now" }).into(), shown),
        HourKind::Hour => (if zh { format!("{}时", hour.at.0) } else { format!("{:02}", hour.at.0) }, shown),
        HourKind::Sunrise => (clock, (if zh { "日出" } else { "Sunrise" }).into()),
        HourKind::Sunset => (clock, (if zh { "日落" } else { "Sunset" }).into()),
    }
}

fn weekday_name(day: &Day, today: bool, zh: bool) -> &'static str {
    let weekday = day.weekday() as usize % 7;
    const ZH: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    const EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    match (today, zh) {
        (true, true) => "今天",
        (true, false) => "Today",
        (false, true) => ZH[weekday],
        (false, false) => EN[weekday],
    }
}

/// The place, the temperature now and the line under it, in the middle of `x`..`x + w` from `y` down.
fn paint_top(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), forecast: &Forecast, lane: &WeatherLane) {
    let (theme, zh, fahrenheit) = (scene.theme, lane.zh, lane.fahrenheit);
    // (Found by Windows: called so, and where that is, where it was named.)
    let mine = if zh { "我的位置" } else { "My Location" };
    let place = match (forecast.automatic, forecast.place.is_empty()) {
        (true, true) => mine.to_string(),
        (true, false) => format!("{mine} · {}", forecast.place),
        (false, _) => forecast.place.clone(),
    };
    let place = fitted(frame, &place, theme.title, w - 20.0);
    // (Found by Windows: a pin before it, as iPhone's arrow.)
    let pin = if forecast.automatic { 16.0 } else { 0.0 };
    let wide = frame.measure(&place, theme.title) + pin;
    let left = x + (w - wide).max(0.0) / 2.0;
    if forecast.automatic {
        frame.icon(Icon::MapPin, Point { x: left + 6.0, y: y + PLACE / 2.0 }, 12.0, theme.text2);
    }
    frame.text(&place, theme.title, theme.text, left + pin, frame.line_in(theme.title, y, PLACE), wide - pin + 1.0, Align::Start);
    // (As heavy as the panel's own large figures, in every skin.)
    let big = Font { size: 52.0, ..theme.figure };
    let now = degrees(forecast.temp, fahrenheit);
    // (Centred with its degree sign, as the place and the line under it are: a figure alone centred, its sign hanging
    // past, sits right of them, the more so with a minus before it.)
    let said = format!("{now}°");
    let figure_w = frame.measure(&said, big);
    frame.text(&said, big, theme.text, x + (w - figure_w) / 2.0, y + PLACE + (NOW - big.size * 1.2) / 2.0, w, Align::Start);
    // (Today's highest and lowest, where the forecast still has today.)
    let sky = forecast.sky.name(zh);
    let under = match forecast.days.iter().find(|day| day.date == lane.today) {
        Some(today) => {
            let (high, low) = (degrees(today.high, fahrenheit), degrees(today.low, fahrenheit));
            if zh { format!("{sky}  最高 {high}° 最低 {low}°") } else { format!("{sky}  H:{high}° L:{low}°") }
        }
        None => sky.to_string(),
    };
    centred(frame, &under, theme.small, theme.text2, x, frame.line_in(theme.small, y + PLACE + NOW, UNDER), w);
}

/// A card's ground behind what it holds.
fn ground(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): (f32, f32, f32, f32)) {
    let colour = if theme.dark { Color::hex(0xffffff, 0.06) } else { Color::hex(0x000000, 0.04) };
    frame.fill_rounded(colour, x, y, w, h, theme.control_radius.max(10.0));
}

/// The hours' row in a card from (`x`, `y`), `w` across: as many hours as fit.
fn paint_hours(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), forecast: &Forecast, lane: &WeatherLane) {
    let theme = scene.theme;
    if forecast.hours.is_empty() {
        return;
    }
    ground(frame, theme, (x, y, w, HOUR_TALL + 2.0 * CARD_PAD));
    let inner = w - 2.0 * CARD_PAD;
    let fits = ((inner / HOUR_CELL).floor() as usize).clamp(1, forecast.hours.len());
    let cell = inner / fits as f32;
    let top = y + CARD_PAD;
    for (at, hour) in forecast.hours.iter().take(fits).enumerate() {
        let left = x + CARD_PAD + at as f32 * cell;
        let (over, under) = hour_words(hour, lane.zh, lane.fahrenheit);
        let lead = if hour.kind == HourKind::Now { theme.text } else { theme.text2 };
        centred(frame, &over, theme.small, lead, left, frame.line_in(theme.small, top, 18.0), cell);
        let sky = match hour.kind {
            HourKind::Sunrise => ((Icon::Sunrise, lights_of(theme).0), None),
            HourKind::Sunset => ((Icon::Sunset, lights_of(theme).0), None),
            _ => icon_of(hour.sky, hour.day, theme),
        };
        draw_sky(frame, sky, Point { x: left + cell / 2.0, y: top + 18.0 + 15.0 }, 20.0);
        centred(frame, &under, theme.body, theme.text, left, frame.line_in(theme.body, top + 48.0, 18.0), cell);
    }
}

/// The days' rows in a card from (`x`, `y`), `w` across.
fn paint_days(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), forecast: &Forecast, lane: &WeatherLane) {
    let (theme, fahrenheit) = (scene.theme, lane.fahrenheit);
    if forecast.days.is_empty() {
        return;
    }
    let tall = forecast.days.len() as f32 * DAY_ROW + 2.0 * DAYS_EDGE;
    ground(frame, theme, (x, y, w, tall));
    let week = forecast.days.iter().fold((i32::MAX, i32::MIN), |(low, high), day| (low.min(day.low), high.max(day.high)));
    let (left, right) = (x + CARD_PAD + 4.0, x + w - CARD_PAD - 4.0);
    // (Narrow, the weekday and the sky keep their room, the bar gives way.)
    let bar_left = left + WEEKDAY + SKY + DEGREES + 6.0;
    let bar_right = right - DEGREES - 6.0;
    let rain = Color::hex(FALLS, 1.0);
    for (at, day) in forecast.days.iter().enumerate() {
        let top = y + DAYS_EDGE + at as f32 * DAY_ROW;
        if at > 0 {
            frame.fill(theme.rule, left, top, right - left, 1.0);
        }
        let middle = top + DAY_ROW / 2.0;
        let today = day.date == lane.today;
        frame.text(weekday_name(day, today, lane.zh), theme.body, theme.text, left, frame.line_top(theme.body, middle), WEEKDAY, Align::Start);
        let sky = icon_of(day.sky, true, theme);
        let telling = day.sky.wet() && day.rain >= 30;
        // (The chance of rain under its sky: the two together centred in the row, as much room above as below.)
        let small = Font { size: theme.small.size - 1.0, ..theme.small };
        let chance_h = small.size * 1.2;
        let stack_top = middle - (SKY_ICON + RAIN_GAP + chance_h) / 2.0;
        let icon_y = if telling { stack_top + SKY_ICON / 2.0 } else { middle };
        draw_sky(frame, sky, Point { x: left + WEEKDAY + 12.0, y: icon_y }, SKY_ICON);
        if telling {
            centred(frame, &format!("{}%", day.rain), small, rain, left + WEEKDAY - 8.0, stack_top + SKY_ICON + RAIN_GAP, 40.0);
        }
        frame.text(&format!("{}°", degrees(day.low, fahrenheit)), theme.body, theme.text3, left + WEEKDAY + SKY, frame.line_top(theme.body, middle), DEGREES, Align::End);
        frame.text(&format!("{}°", degrees(day.high, fahrenheit)), theme.body, theme.text, bar_right + 6.0, frame.line_top(theme.body, middle), DEGREES, Align::End);
        if bar_right - bar_left >= 20.0 {
            let now = today.then_some(forecast.temp);
            paint_bar(frame, theme, (bar_left, middle - BAR / 2.0, bar_right - bar_left), (day.low, day.high), week, now);
        }
    }
}

/// A day's bar: the week's track, and on it the day's span from its lowest to its highest (tenths of a °C), coloured
/// from one's warmth to the other's; `now`, a dot at the temperature now.
fn paint_bar(frame: &dyn Canvas, theme: &Theme, (x, y, w): (f32, f32, f32), (low, high): (i32, i32), week: (i32, i32), now: Option<i32>) {
    frame.fill_rounded(theme.track, x, y, w, BAR, BAR / 2.0);
    let (from, to) = if week.1 <= week.0 { (0.0, 1.0) } else { (along(low, week), along(high, week)) };
    let (start, end) = (x + from * w, (x + to * w).max(x + from * w + BAR));
    let (cold, warm) = (warmth(low as f32 / 10.0), warmth(high as f32 / 10.0));
    // Its ends round, and between them slices, each its share of the way from one colour to the other.
    let r = BAR / 2.0;
    frame.fill_circle(cold, Point { x: start + r, y: y + r }, r);
    frame.fill_circle(warm, Point { x: end - r, y: y + r }, r);
    let (inner_from, inner_to) = (start + r, end - r);
    let slices = 16;
    let step = (inner_to - inner_from) / slices as f32;
    for slice in 0..slices {
        let t = (slice as f32 + 0.5) / slices as f32;
        let colour = Color { r: cold.r + (warm.r - cold.r) * t, g: cold.g + (warm.g - cold.g) * t, b: cold.b + (warm.b - cold.b) * t, a: 1.0 };
        // (Each a touch wider than its share: no seams.)
        frame.fill(colour, inner_from + slice as f32 * step, y, step + 0.5, BAR);
    }
    if let Some(now) = now {
        let at = x + along(now, week) * w;
        let ring = if theme.dark { Color::hex(0x000000, 0.5) } else { Color::hex(0xffffff, 0.9) };
        frame.fill_circle(ring, Point { x: at, y: y + r }, r + 2.0);
        frame.fill_circle(if theme.dark { Color::hex(0xffffff, 1.0) } else { theme.text }, Point { x: at, y: y + r }, r);
    }
}

/// The lines saying why, one under another from `y`, in the middle of `x`..`x + w`: the first as a title where there
/// is no forecast (what is missing), the rest small.
fn paint_said(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), lines: &[String], titled: bool) {
    let theme = scene.theme;
    for (at, line) in lines.iter().enumerate() {
        let (font, colour) = if titled && at == 0 { (theme.title, theme.text) } else { (theme.small, theme.text2) };
        let top = y + at as f32 * SAID;
        let line = fitted(frame, line, font, w);
        centred(frame, &line, font, colour, x, frame.line_in(font, top, SAID), w);
    }
}

/// The card's (see `card`).
pub(super) fn paint(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), lane: &WeatherLane, _hits: &mut Vec<HitBox>) {
    let lines = said(lane);
    let Some(forecast) = &lane.shown.forecast else {
        paint_said(frame, scene, (x, y, w), &lines, true);
        return;
    };
    paint_top(frame, scene, (x, y, w), forecast, lane);
    if !lane.full {
        return;
    }
    let mut top = y + PLACE + NOW + UNDER;
    paint_hours(frame, scene, (x, top + GAP, w), forecast, lane);
    top += hours_tall(forecast);
    paint_days(frame, scene, (x, top + GAP, w), forecast, lane);
    top += days_tall(forecast);
    if !lines.is_empty() {
        paint_said(frame, scene, (x, top + GAP, w), &lines, false);
    }
}

/// The forecast a time widget made taller tells under its lane, in `room` from (`x`, `y`), `w` across: the hours where
/// they fit, then the days where they fit too.
pub(super) fn paint_told(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), room: f32, lane: &WeatherLane) {
    let Some(forecast) = &lane.shown.forecast else { return };
    if room + 0.5 < hours_tall(forecast) {
        return;
    }
    paint_hours(frame, scene, (x, y + GAP, w), forecast, lane);
    if room + 0.5 >= hours_tall(forecast) + days_tall(forecast) {
        paint_days(frame, scene, (x, y + hours_tall(forecast) + GAP, w), forecast, lane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_falls_on_the_weeks_scale() {
        assert_eq!(along(20, (20, 120)), 0.0);
        assert_eq!(along(120, (20, 120)), 1.0);
        assert_eq!(along(70, (20, 120)), 0.5);
        // A week all one temperature, or one past it: on the bar still.
        assert_eq!(along(50, (50, 50)), 0.5);
        assert_eq!(along(-300, (-10, 60)), 0.0);
    }

    #[test]
    fn warmth_runs_cold_to_hot() {
        let (cold, mild, hot) = (warmth(-20.0), warmth(10.0), warmth(45.0));
        assert!(cold.b > cold.r && hot.r > hot.b);
        assert_eq!(mild, Color::hex(0x8ed6a0, 1.0));
    }

    #[test]
    fn hours_say_what_they_are() {
        let hour = |kind, at| Hour { kind, date: 0, at, temp: 72, sky: Sky::Overcast, day: true };
        assert_eq!(hour_words(&hour(HourKind::Now, (13, 0)), true, false), ("现在".into(), "7°".into()));
        assert_eq!(hour_words(&hour(HourKind::Hour, (14, 0)), false, true), ("14".into(), "45°".into()));
        assert_eq!(hour_words(&hour(HourKind::Sunset, (16, 40)), false, false), ("16:40".into(), "Sunset".into()));
    }

    #[test]
    fn the_card_says_why_it_is_not_new() {
        let forecast = crate::weather::made_up(true);
        let lane = |forecast: Option<Forecast>, why| WeatherLane::now(Shown { forecast, why }, true, false);
        assert!(said(&lane(Some(forecast.clone()), None)).is_empty());
        assert_eq!(said(&lane(Some(forecast.clone()), Some(Why::Unread))).len(), 1);
        assert_eq!(said(&lane(None, Some(Why::NoPlace))), ["未获取到位置", "单击选择城市"]);
        // (Its lines taken in by its height.)
        assert_eq!(height(&lane(Some(forecast.clone()), Some(Why::Unread))), height(&lane(Some(forecast), None)) + GAP + SAID);
    }
}
