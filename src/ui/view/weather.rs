//! The weather's lane (see `crate::weather`), laid out as iPhone's Weather: the place, the temperature now large under
//! it, the sky and today's highest and lowest; then (all of it shown) the hours from now in a row, the sun's rising and
//! setting among them, and the days of the week, each its lowest and highest on one scale across the week, coloured by
//! how warm, today's with a dot at the temperature now. Small, today alone. A widget's shapes: today alone, as much of
//! it as there is room for.

use super::*;
use crate::weather::{Day, Forecast, Hour, HourKind, Shown, Sky, Why};

/// The place's line, the temperature now, and the line under it (DIPs).
const PLACE: f32 = 22.0;
const NOW: f32 = 62.0;
const UNDER: f32 = 22.0;
/// The gap between the parts, and round what is in a card.
const GAP: f32 = 10.0;
const CARD_PAD: f32 = 10.0;
/// The hours' row: a cell across, and its lines (the time, the sky, the temperature).
const HOUR_CELL: f32 = 50.0;
const HOUR_TALL: f32 = 18.0 + 30.0 + 18.0;
/// A day's row, and the room taken by its weekday, its sky, and each of its temperatures.
const DAY_ROW: f32 = 34.0;
const WEEKDAY: f32 = 52.0;
const SKY: f32 = 44.0;
const DEGREES: f32 = 38.0;
/// The bar a day's span is drawn on (high).
const BAR: f32 = 5.0;
/// A line saying why there is no forecast (and what to do).
const SAID: f32 = 56.0;

/// What the lane shows: the forecast (or why there is none), whether all of it (else today alone), and in Chinese.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct WeatherLane {
    pub shown: Shown,
    pub full: bool,
    pub zh: bool,
}

/// The lane: its head (an aside saying when what is shown was read, where it is not new), and the weather.
pub(super) fn weather_lane(full: bool, lang: Lang) -> Vec<Block> {
    let shown = crate::weather::shown();
    let zh = lang == Lang::Zh;
    let aside = match (&shown.forecast, shown.why) {
        (Some(forecast), Some(Why::Unread | Why::NoPlace)) => read_at(forecast, zh),
        _ => String::new(),
    };
    vec![head(lang.pick("天气", "Weather"), String::new(), aside, false), Block::Weather(Box::new(WeatherLane { shown, full, zh }))]
}

/// "Updated 13:40".
fn read_at(forecast: &Forecast, zh: bool) -> String {
    let at = text::Local::at(forecast.read_at.max(0) as u64 * 1000);
    let clock = format!("{:02}:{:02}", at.hour, at.minute);
    if zh { format!("更新于 {clock}") } else { format!("Updated {clock}") }
}

/// What a widget's shape of the lane holds: the forecast (or why there is none), in Chinese or not.
pub(super) fn bench(lang: Lang) -> Bench {
    Bench::Weather(Box::new(WeatherLane { shown: crate::weather::shown(), full: false, zh: lang == Lang::Zh }))
}

pub(super) fn height(lane: &WeatherLane) -> f32 {
    let Some(forecast) = &lane.shown.forecast else { return SAID };
    let top = PLACE + NOW + UNDER;
    if !lane.full {
        return top;
    }
    top + GAP + HOUR_TALL + 2.0 * CARD_PAD + GAP + forecast.days.len() as f32 * DAY_ROW + 2.0 * CARD_PAD
}

/// The icon of `sky`, by day or not, and its colour: the sun yellow, what falls blue, the rest as text.
fn icon_of(sky: Sky, day: bool, theme: &Theme) -> (Icon, Color) {
    let (sun, rain) = (Color::hex(0xf7c948, 1.0), Color::hex(0x5ab0f5, 1.0));
    match sky {
        Sky::Clear if day => (Icon::Sun, sun),
        Sky::Clear => (Icon::Moon, theme.text),
        Sky::Partly if day => (Icon::CloudSun, theme.text),
        Sky::Partly => (Icon::CloudMoon, theme.text),
        Sky::Overcast => (Icon::Cloud, theme.text),
        Sky::Fog => (Icon::CloudFog, theme.text),
        Sky::Drizzle => (Icon::CloudDrizzle, rain),
        Sky::Rain => (Icon::CloudRain, rain),
        Sky::Snow => (Icon::CloudSnow, rain),
        Sky::Storm => (Icon::CloudLightning, rain),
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

fn celsius(temp: i32, fahrenheit: bool) -> f32 {
    if fahrenheit { (temp as f32 - 32.0) * 5.0 / 9.0 } else { temp as f32 }
}

/// What the cell of an hour says over its sky, and under it.
fn hour_words(hour: &Hour, zh: bool) -> (String, String) {
    let clock = format!("{:02}:{:02}", hour.at.0, hour.at.1);
    let degrees = format!("{}°", hour.temp);
    match hour.kind {
        HourKind::Now => ((if zh { "现在" } else { "Now" }).into(), degrees),
        HourKind::Hour => (if zh { format!("{}时", hour.at.0) } else { format!("{:02}", hour.at.0) }, degrees),
        HourKind::Sunrise => (clock, (if zh { "日出" } else { "Sunrise" }).into()),
        HourKind::Sunset => (clock, (if zh { "日落" } else { "Sunset" }).into()),
    }
}

fn weekday_name(day: &Day, today: bool, zh: bool) -> &'static str {
    const ZH: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    const EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    match (today, zh) {
        (true, true) => "今天",
        (true, false) => "Today",
        (false, true) => ZH[day.weekday as usize % 7],
        (false, false) => EN[day.weekday as usize % 7],
    }
}

/// The line saying why there is no forecast, in the middle of (`x`, `y`, `w`, `h`): pressed where no place is known
/// (the settings opened to choose a city).
fn paint_said(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), why: Option<Why>, zh: bool, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let said = match why {
        Some(Why::NoPlace) => if zh { "无法获取位置，点此选择城市" } else { "Location unknown. Choose a city" },
        Some(Why::Unread) => if zh { "无法连接天气服务" } else { "The weather could not be read" },
        _ => if zh { "正在获取天气…" } else { "Reading the weather…" },
    };
    let pressed = why == Some(Why::NoPlace);
    if pressed {
        if scene.hover == Some(Hit::Weather) {
            frame.fill_rounded(theme.hover, x, y + 4.0, w, h - 8.0, theme.control_radius);
        }
        hits.push((x, y, w, h, Hit::Weather));
    }
    let font = theme.small;
    centred(frame, said, font, if pressed { theme.text2 } else { theme.text3 }, x, frame.line_in(font, y, h), w);
}

/// The place, the temperature now and the line under it, in the middle of `x`..`x + w` from `y` down.
fn paint_top(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), forecast: &Forecast, zh: bool) {
    let theme = scene.theme;
    let place = if forecast.place.is_empty() { if zh { "我的位置" } else { "My Location" } } else { forecast.place.as_str() };
    let place = fitted(frame, place, theme.title, w - 20.0);
    // (Found by Windows: a pin before it, as iPhone's arrow.)
    let pin = if forecast.automatic { 16.0 } else { 0.0 };
    let wide = frame.measure(&place, theme.title) + pin;
    let left = x + (w - wide).max(0.0) / 2.0;
    if forecast.automatic {
        frame.icon(Icon::MapPin, Point { x: left + 6.0, y: y + PLACE / 2.0 }, 12.0, theme.text2);
    }
    frame.text(&place, theme.title, theme.text, left + pin, frame.line_in(theme.title, y, PLACE), wide - pin + 1.0, Align::Start);
    let big = Font { size: 52.0, weight: 250.0, ..theme.figure };
    let degrees = format!("{}°", forecast.temp);
    // (The degree sign hangs past the middle, as iPhone's: the figure alone is centred.)
    let figure_w = frame.measure(&forecast.temp.to_string(), big);
    frame.text(&degrees, big, theme.text, x + (w - figure_w) / 2.0, y + PLACE + (NOW - big.size * 1.2) / 2.0, w, Align::Start);
    let today = &forecast.days[0];
    let under = if zh {
        format!("{}  最高 {}° 最低 {}°", forecast.sky.name(true), today.high, today.low)
    } else {
        format!("{}  H:{}° L:{}°", forecast.sky.name(false), today.high, today.low)
    };
    centred(frame, &under, theme.small, theme.text2, x, frame.line_in(theme.small, y + PLACE + NOW, UNDER), w);
}

/// A card's ground behind what it holds.
fn card(frame: &dyn Canvas, theme: &Theme, (x, y, w, h): (f32, f32, f32, f32)) {
    let ground = if theme.dark { Color::hex(0xffffff, 0.06) } else { Color::hex(0x000000, 0.04) };
    frame.fill_rounded(ground, x, y, w, h, theme.control_radius.max(10.0));
}

/// The hours' row in a card from (`x`, `y`), `w` across: as many hours as fit.
fn paint_hours(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), forecast: &Forecast, zh: bool) {
    let theme = scene.theme;
    card(frame, theme, (x, y, w, HOUR_TALL + 2.0 * CARD_PAD));
    let inner = w - 2.0 * CARD_PAD;
    let fits = ((inner / HOUR_CELL).floor() as usize).clamp(1, forecast.hours.len());
    let cell = inner / fits as f32;
    let top = y + CARD_PAD;
    for (at, hour) in forecast.hours.iter().take(fits).enumerate() {
        let left = x + CARD_PAD + at as f32 * cell;
        let (over, under) = hour_words(hour, zh);
        let lead = if hour.kind == HourKind::Now { theme.text } else { theme.text2 };
        centred(frame, &over, theme.small, lead, left, frame.line_in(theme.small, top, 18.0), cell);
        let (icon, colour) = match hour.kind {
            HourKind::Sunrise => (Icon::Sunrise, Color::hex(0xf7c948, 1.0)),
            HourKind::Sunset => (Icon::Sunset, Color::hex(0xf7c948, 1.0)),
            _ => icon_of(hour.sky, hour.day, theme),
        };
        frame.icon(icon, Point { x: left + cell / 2.0, y: top + 18.0 + 15.0 }, 20.0, colour);
        centred(frame, &under, theme.body, theme.text, left, frame.line_in(theme.body, top + 48.0, 18.0), cell);
    }
}

/// The days' rows in a card from (`x`, `y`), `w` across.
fn paint_days(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), forecast: &Forecast, zh: bool) {
    let theme = scene.theme;
    let tall = forecast.days.len() as f32 * DAY_ROW + 2.0 * CARD_PAD;
    card(frame, theme, (x, y, w, tall));
    let week = forecast.days.iter().fold((i32::MAX, i32::MIN), |(low, high), day| (low.min(day.low), high.max(day.high)));
    let (left, right) = (x + CARD_PAD + 4.0, x + w - CARD_PAD - 4.0);
    // (Narrow, the weekday and the sky keep their room, the bar gives way.)
    let bar_left = left + WEEKDAY + SKY + DEGREES + 6.0;
    let bar_right = right - DEGREES - 6.0;
    let rain = Color::hex(0x5ab0f5, 1.0);
    for (at, day) in forecast.days.iter().enumerate() {
        let top = y + CARD_PAD + at as f32 * DAY_ROW;
        if at > 0 {
            frame.fill(theme.rule, left, top, right - left, 1.0);
        }
        let middle = top + DAY_ROW / 2.0;
        let today = at == 0;
        frame.text(weekday_name(day, today, zh), theme.body, theme.text, left, frame.line_top(theme.body, middle), WEEKDAY, Align::Start);
        let (icon, colour) = icon_of(day.sky, true, theme);
        let telling = day.sky.wet() && day.rain >= 30;
        let icon_y = if telling { middle - 5.0 } else { middle };
        frame.icon(icon, Point { x: left + WEEKDAY + 12.0, y: icon_y }, 18.0, colour);
        if telling {
            let small = Font { size: theme.small.size - 1.0, ..theme.small };
            centred(frame, &format!("{}%", day.rain), small, rain, left + WEEKDAY - 8.0, middle + 4.0, 40.0);
        }
        frame.text(&format!("{}°", day.low), theme.body, theme.text3, left + WEEKDAY + SKY, frame.line_top(theme.body, middle), DEGREES, Align::End);
        frame.text(&format!("{}°", day.high), theme.body, theme.text, bar_right + 6.0, frame.line_top(theme.body, middle), DEGREES, Align::End);
        if bar_right - bar_left >= 20.0 {
            let now = today.then_some(forecast.temp);
            paint_bar(frame, theme, (bar_left, middle - BAR / 2.0, bar_right - bar_left), (day.low, day.high), week, now, forecast.fahrenheit);
        }
    }
}

/// A day's bar: the week's track, and on it the day's span from its lowest to its highest, coloured from one's warmth
/// to the other's; `now`, a dot at the temperature now.
fn paint_bar(frame: &dyn Canvas, theme: &Theme, (x, y, w): (f32, f32, f32), (low, high): (i32, i32), week: (i32, i32), now: Option<i32>, fahrenheit: bool) {
    frame.fill_rounded(theme.track, x, y, w, BAR, BAR / 2.0);
    let (from, to) = if week.1 <= week.0 { (0.0, 1.0) } else { (along(low, week), along(high, week)) };
    let (start, end) = (x + from * w, (x + to * w).max(x + from * w + BAR));
    let (cold, warm) = (warmth(celsius(low, fahrenheit)), warmth(celsius(high, fahrenheit)));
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

pub(super) fn paint(frame: &dyn Canvas, scene: &Scene, (x, y, w): (f32, f32, f32), lane: &WeatherLane, hits: &mut Vec<HitBox>) {
    let Some(forecast) = &lane.shown.forecast else {
        paint_said(frame, scene, (x, y, w, SAID), lane.shown.why, lane.zh, hits);
        return;
    };
    paint_top(frame, scene, (x, y, w), forecast, lane.zh);
    if !lane.full {
        return;
    }
    let mut top = y + PLACE + NOW + UNDER + GAP;
    paint_hours(frame, scene, (x, top, w), forecast, lane.zh);
    top += HOUR_TALL + 2.0 * CARD_PAD + GAP;
    paint_days(frame, scene, (x, top, w), forecast, lane.zh);
}

/// A widget's shape of the lane, in all of (`x`, `y`, `w`, `h`): today as the lane's top where that fits, else the sky
/// and the temperature now in a row (and the place after them, where there is room).
pub(super) fn paint_bench(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), lane: &WeatherLane, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let Some(forecast) = &lane.shown.forecast else {
        paint_said(frame, scene, (x, y, w, h), lane.shown.why, lane.zh, hits);
        return;
    };
    let top = PLACE + NOW + UNDER;
    if h >= top && w >= 150.0 {
        paint_top(frame, scene, (x, y + (h - top) / 2.0, w), forecast, lane.zh);
        return;
    }
    let big = Font { size: theme.figure.size.min(h * 0.6).min(w / 3.0).max(12.0), ..theme.figure };
    let degrees = format!("{}°", forecast.temp);
    let icon = (big.size * 1.15).min(h * 0.8);
    let figure_w = frame.measure(&degrees, big);
    let place_w = if w >= icon + figure_w + 100.0 { frame.measure(&forecast.place, theme.small).min(w - icon - figure_w - 28.0) } else { 0.0 };
    let wide = icon + 8.0 + figure_w + if place_w > 0.0 { 12.0 + place_w } else { 0.0 };
    let left = x + (w - wide).max(0.0) / 2.0;
    let (shape, colour) = icon_of(forecast.sky, forecast.day, theme);
    frame.icon(shape, Point { x: left + icon / 2.0, y: y + h / 2.0 }, icon, colour);
    frame.text(&degrees, big, theme.text, left + icon + 8.0, y + (h - big.size * 1.2) / 2.0, figure_w + 1.0, Align::Start);
    if place_w > 0.0 {
        let place = fitted(frame, &forecast.place, theme.small, place_w);
        frame.text(&place, theme.small, theme.text2, left + icon + 8.0 + figure_w + 12.0, frame.line_in(theme.small, y, h), place_w + 1.0, Align::Start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_falls_on_the_weeks_scale() {
        assert_eq!(along(2, (2, 12)), 0.0);
        assert_eq!(along(12, (2, 12)), 1.0);
        assert_eq!(along(7, (2, 12)), 0.5);
        // A week all one temperature, or one past it: on the bar still.
        assert_eq!(along(5, (5, 5)), 0.5);
        assert_eq!(along(-30, (-1, 6)), 0.0);
    }

    #[test]
    fn warmth_runs_cold_to_hot() {
        let (cold, mild, hot) = (warmth(-20.0), warmth(10.0), warmth(45.0));
        assert!(cold.b > cold.r && hot.r > hot.b);
        assert_eq!(mild, Color::hex(0x8ed6a0, 1.0));
        assert!((celsius(50, true) - 10.0).abs() < 1e-4);
    }

    #[test]
    fn hours_say_what_they_are() {
        let hour = |kind, at| Hour { kind, at, temp: 7, sky: Sky::Overcast, day: true };
        assert_eq!(hour_words(&hour(HourKind::Now, (13, 0)), true), ("现在".into(), "7°".into()));
        assert_eq!(hour_words(&hour(HourKind::Hour, (14, 0)), false), ("14".into(), "7°".into()));
        assert_eq!(hour_words(&hour(HourKind::Sunset, (16, 40)), false), ("16:40".into(), "Sunset".into()));
    }
}
