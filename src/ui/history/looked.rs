//! What the history's page shows of a PC for the range looked at (see `Looked`): made of what that PC kept, on the PC it
//! is of, alike for this PC and for a paired PC (which makes it of its own and sends it, see `pcs::history`), so that
//! the page draws either the same way. What is sent is what the page draws (the chart's columns, not the seconds in
//! them): as much for a day as for ten minutes, a chart's width of it.

use serde::{Deserialize, Serialize};

use crate::busiest::{Moment, Program, PERIOD, PROGRAMS};
use crate::history::{Field, HardwareError, Limit, Part, Second, Stop, FIELDS, SECONDS};

/// What is asked of a PC's history: the range (seconds since the Unix epoch, from, till before), how many seconds a
/// column of the chart holds, the day's strip's first second and how many seconds each of its points holds, the
/// readings whose lines are laid over the chart (drawn on the strip too), and the busiest programs: of the five
/// seconds of the second `picked` (else the latest in the range), or `over` the range.
#[derive(Clone, Debug, PartialEq)]
pub struct LookAsk {
    pub from: u32,
    pub till: u32,
    pub bucket_s: u32,
    pub day_from: u32,
    pub strip_s: u32,
    pub lines: Vec<Field>,
    pub picked: Option<u32>,
    pub over: bool,
}

/// The most columns a chart is asked in, and points a day's strip (a screen's width each).
pub const MOST_COLUMNS: u32 = 4096;

impl LookAsk {
    /// How many columns its range is drawn in.
    pub fn columns(&self) -> usize {
        ((self.till.max(self.from + 1) - 1) / self.bucket_s - self.from / self.bucket_s + 1) as usize
    }

    /// Whether it is one a PC may be asked: a range within a day, in at most `MOST_COLUMNS` columns, a strip of a day in
    /// as many points, each reading chosen once, the second picked within the range.
    pub fn sound(&self) -> bool {
        let lines_once = self.lines.iter().enumerate().all(|(at, field)| !self.lines[..at].contains(field));
        self.from < self.till
            && self.till - self.from <= SECONDS
            && self.bucket_s >= 1
            && self.columns() <= MOST_COLUMNS as usize
            && self.strip_s >= 1
            && SECONDS / self.strip_s <= MOST_COLUMNS
            && lines_once
            && self.picked.is_none_or(|picked| (self.from..self.till).contains(&picked))
    }
}

/// A reading's least, most and sum over the range, and how many seconds read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stat {
    pub least: f32,
    pub most: f32,
    pub sum: f64,
    pub count: u32,
}

/// A column of the chart, of one reading: its mean, the latest second in it that read it, and how far apart the
/// readings were being taken then (ms: two columns further apart than that are not joined).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    pub mean: f32,
    pub latest: u32,
    pub interval_ms: u16,
}

/// What a range holds: each reading's `Stat`, each column of each reading, each column's strongest limit of the CPU and
/// of the card, and for each how long each limit held it back, and whether its limits were read at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// The first column's number, counted from 1970 in columns.
    pub first: u32,
    pub stats: [Option<Stat>; FIELDS],
    pub columns: Vec<Vec<Option<Column>>>,
    pub limits: [Vec<Option<Limit>>; 2],
    /// The CPU's and the card's: each limit that held it back, the strongest first, with how many seconds it did.
    pub held: [Vec<(Limit, u32)>; 2],
    pub read: [bool; 2],
}

impl Summary {
    /// Of the seconds `shown` (in order, within the range `ask` asks), in its columns, the second kept `before` them
    /// (where there is one) holding its part back for as much of the range as it stands for.
    pub fn of(before: Option<&Second>, shown: &[Second], ask: &LookAsk) -> Summary {
        let (from, bucket_s) = (ask.from, ask.bucket_s);
        let first = from / bucket_s;
        let buckets = ask.columns();
        let mut stats = [None; FIELDS];
        let mut sums = vec![vec![(0.0f64, 0u32, 0u32, 0u16); buckets]; FIELDS];
        let mut limits = [vec![None; buckets], vec![None; buckets]];
        let mut lasted = [[0f32; 5], [0f32; 5]];
        let mut read = [false; 2];
        // How long of the range a second stands for (s): as long as readings were being taken apart, a second at least
        // (one is kept a second, however often they were taken), from its second, no further than the `next` reading,
        // nor out of the range. However the readings were taken, a limit holds no longer than the range is.
        let stood = |second: &Second, next: Option<&Second>| {
            let begins = (second.at as u64 * 1000).max(from as u64 * 1000);
            let next = next.map_or(u64::MAX, |next| next.at as u64 * 1000);
            let ends = (second.at as u64 * 1000 + second.interval_ms.max(1000) as u64).min(next).min(ask.till as u64 * 1000);
            ends.saturating_sub(begins) as f32 / 1000.0
        };
        // (The second before the range, read before it began, as long as it stands for within it: its limits alone.)
        if let Some(before) = before.filter(|before| before.at < from) {
            let stood = stood(before, shown.first());
            for (lane, limit) in [before.cpu_limit, before.gpu_limit].into_iter().enumerate() {
                let Some(limit) = limit.filter(|_| stood > 0.0) else { continue };
                read[lane] = true;
                lasted[lane][strength(limit) as usize] += stood;
            }
        }
        for (n, second) in shown.iter().enumerate() {
            let bucket = ((second.at / bucket_s - first) as usize).min(buckets - 1);
            let stood = stood(second, shown.get(n + 1));
            for field in Field::ALL {
                let Some(value) = second.get(field) else { continue };
                let stat: &mut Option<Stat> = &mut stats[field as usize];
                *stat = Some(match *stat {
                    Some(s) => Stat { least: s.least.min(value), most: s.most.max(value), sum: s.sum + value as f64, count: s.count + 1 },
                    None => Stat { least: value, most: value, sum: value as f64, count: 1 },
                });
                let sum = &mut sums[field as usize][bucket];
                *sum = (sum.0 + value as f64, sum.1 + 1, second.at, second.interval_ms);
            }
            for (lane, limit) in [second.cpu_limit, second.gpu_limit].into_iter().enumerate() {
                let Some(limit) = limit else { continue };
                read[lane] = true;
                lasted[lane][strength(limit) as usize] += stood;
                let strongest = &mut limits[lane][bucket];
                if strongest.is_none_or(|was| strength(limit) > strength(was)) {
                    *strongest = Some(limit);
                }
            }
        }
        let held = lasted.map(|lasted| {
            [Limit::Thermal, Limit::Current, Limit::Power, Limit::Hardware].into_iter().filter_map(|limit| Some((limit, lasted[strength(limit) as usize].round() as u32)).filter(|(_, seconds)| *seconds > 0)).collect()
        });
        let columns = sums
            .into_iter()
            .map(|column| column.into_iter().map(|(sum, n, latest, interval_ms)| (n > 0).then(|| Column { mean: (sum / n as f64) as f32, latest, interval_ms })).collect())
            .collect();
        Summary { first, stats, columns, limits, held, read }
    }
}

/// Which limit a column shows where several held it back: heat, then current, then power, then the board's.
pub fn strength(limit: Limit) -> u8 {
    match limit {
        Limit::Thermal => 4,
        Limit::Current => 3,
        Limit::Power => 2,
        Limit::Hardware => 1,
        Limit::Free => 0,
    }
}

/// The day drawn small on the strip: one reading's mean in each point of whole seconds (counted from 1970, as the
/// chart's columns are), from the point `first`, and its least and most.
#[derive(Clone, Debug, PartialEq)]
pub struct DayLine {
    pub field: Field,
    pub first: u32,
    pub bucket_s: u32,
    pub means: Vec<Option<f32>>,
    pub least: f32,
    pub most: f32,
}

impl DayLine {
    /// Of the day from `from` (a day of `seconds`: none after it, a PC's clock ahead of the one it is drawn for).
    pub fn of(seconds: &[Second], field: Field, from: u32, bucket_s: u32) -> DayLine {
        let first = from / bucket_s;
        let mut sums: Vec<(f32, u32)> = Vec::new();
        let day = &seconds[seconds.partition_point(|second| second.at < from)..seconds.partition_point(|second| second.at < from.saturating_add(SECONDS))];
        for second in day {
            let Some(value) = second.get(field) else { continue };
            let at = (second.at / bucket_s - first) as usize;
            if sums.len() <= at {
                sums.resize(at + 1, (0.0, 0));
            }
            sums[at].0 += value;
            sums[at].1 += 1;
        }
        let means: Vec<Option<f32>> = sums.iter().map(|(sum, count)| (*count > 0).then(|| sum / *count as f32)).collect();
        DayLine::with(field, first, bucket_s, means)
    }

    /// Of the points `means`, its least and most found.
    fn with(field: Field, first: u32, bucket_s: u32, means: Vec<Option<f32>>) -> DayLine {
        let least = means.iter().flatten().copied().fold(f32::INFINITY, f32::min);
        let most = means.iter().flatten().copied().fold(f32::NEG_INFINITY, f32::max);
        DayLine { field, first, bucket_s, means, least, most }
    }
}

/// The hardware errors Windows logged about a stop, as its card tells them: how many, the parts they were of (in the
/// order each was first logged), and whether any was fatal. Of all it logged, where a paired PC sent only some of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ErrorsTold {
    pub count: usize,
    pub parts: Vec<Part>,
    pub fatal: bool,
}

impl ErrorsTold {
    /// Of `errors`.
    pub fn of(errors: &[HardwareError]) -> ErrorsTold {
        let mut parts = Vec::new();
        for error in errors {
            if !parts.contains(&error.part) {
                parts.push(error.part);
            }
        }
        ErrorsTold { count: errors.len(), parts, fatal: errors.iter().any(|error| error.fatal) }
    }
}

/// What the page shows of a PC for what `ask` asks: whether anything was kept, the readings kept over the day and
/// whether each part's limits were, what the range holds (see `Summary`), its last second, the stops (each with the
/// last second kept before it and its errors as told), the day drawn on the strip, and the busiest programs told (see `LookAsk`), with the
/// five seconds they are of and whether any were kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Looked {
    pub ask: LookAsk,
    pub any: bool,
    pub kept: Vec<Field>,
    pub lanes: [bool; 2],
    pub summary: Summary,
    pub last: Option<Second>,
    pub stops: Vec<(Stop, Option<Second>, ErrorsTold)>,
    pub strip: Vec<DayLine>,
    pub moments: bool,
    pub moment: Option<u32>,
    pub programs: Vec<Program>,
}

/// What `ask` is shown of the `seconds` and the `moments` kept (in order, the day's) and the `stops` found of them.
pub fn look(seconds: &[Second], moments: &[Moment], stops: &[Stop], ask: &LookAsk) -> Looked {
    let kept: Vec<Field> = Field::ALL.into_iter().filter(|field| seconds.iter().any(|second| second.get(*field).is_some())).collect();
    let lanes = [seconds.iter().any(|second| second.cpu_limit.is_some()), seconds.iter().any(|second| second.gpu_limit.is_some())];
    let shown = &seconds[seconds.partition_point(|second| second.at < ask.from)..seconds.partition_point(|second| second.at < ask.till)];
    let at_second = |at: u32| seconds.binary_search_by_key(&at, |second| second.at).ok().map(|at| seconds[at].clone());
    // (On the strip the lines laid over the chart, else the processor's use.)
    let mut drawn: Vec<Field> = ask.lines.iter().copied().filter(|field| kept.contains(field)).collect();
    if drawn.is_empty() {
        drawn.extend(kept.contains(&Field::CpuLoad).then_some(Field::CpuLoad).or(kept.first().copied()));
    }
    let strip = drawn.into_iter().map(|field| DayLine::of(seconds, field, ask.day_from, ask.strip_s)).collect();
    // The busiest programs: of the five seconds picked where they are in the range (else the latest kept in it), or
    // over the range.
    let in_range = &moments[moments.partition_point(|moment| moment.at + PERIOD <= ask.from)..moments.partition_point(|moment| moment.at < ask.till)];
    let told = match ask.picked {
        Some(picked) => in_range.iter().find(|moment| moment.at == picked / PERIOD * PERIOD),
        None => in_range.last(),
    };
    let programs = if ask.over { crate::busiest::over(in_range) } else { told.map(|moment| moment.programs.clone()).unwrap_or_default() };
    Looked {
        ask: ask.clone(),
        any: !seconds.is_empty(),
        kept,
        lanes,
        summary: Summary::of(seconds[..seconds.partition_point(|second| second.at < ask.from)].last(), shown, ask),
        last: shown.last().cloned(),
        stops: stops.iter().map(|stop| (stop.clone(), stop.last.and_then(at_second), ErrorsTold::of(&stop.errors))).collect(),
        strip,
        moments: !moments.is_empty(),
        moment: if ask.over { None } else { told.map(|moment| moment.at) },
        programs,
    }
}

impl Looked {
    /// The readings at the second `at` as the chart draws them: its column's (else the nearest before it with any),
    /// each reading's mean there, at the latest second in it, the column's strongest limits. None where none is.
    pub fn at(&self, at: u32) -> Option<Second> {
        let summary = &self.summary;
        let column = (at / self.ask.bucket_s).checked_sub(summary.first)? as usize;
        let column = (0..=column.min(self.ask.columns() - 1)).rev().find(|column| summary.columns.iter().any(|cells| cells[*column].is_some()))?;
        let cells: Vec<Option<Column>> = summary.columns.iter().map(|cells| cells[column]).collect();
        let latest = cells.iter().flatten().max_by_key(|cell| cell.latest)?;
        let mut values = [None; FIELDS];
        for (value, cell) in values.iter_mut().zip(&cells) {
            *value = cell.map(|cell| cell.mean);
        }
        Some(Second { at: latest.latest, interval_ms: latest.interval_ms, cpu_limit: summary.limits[0][column], gpu_limit: summary.limits[1][column], values })
    }
}

// ---- As it goes to the PC asking ----

/// The most a stop tells of hardware errors, and the most stops (a day's restarts).
const MOST_ERRORS: usize = 64;
const MOST_STOPS: usize = 64;
/// The most a program's name may be (characters).
const MOST_NAME: usize = 64;

/// A second as it goes: its readings by their keys (a newer Glance's readings an older one does not know passed over).
#[derive(Serialize, Deserialize)]
struct SentSecond {
    at: u32,
    interval_ms: u16,
    cpu_limit: u8,
    gpu_limit: u8,
    values: Vec<(String, f32)>,
}

impl SentSecond {
    fn of(second: &Second) -> SentSecond {
        let values = Field::ALL.into_iter().filter_map(|field| Some((field.key().to_string(), second.get(field)?))).collect();
        SentSecond { at: second.at, interval_ms: second.interval_ms, cpu_limit: Limit::byte(second.cpu_limit), gpu_limit: Limit::byte(second.gpu_limit), values }
    }

    /// The second it tells: its readings this Glance knows (a newer one's passed over), each a number; its limits
    /// (one this Glance does not know, of a newer one's, taken as not read). None where a reading is no number.
    fn second(self) -> Option<Second> {
        let mut values = [None; FIELDS];
        for (key, value) in self.values {
            if let Some(field) = Field::of_key(&key) {
                values[field as usize] = Some(value.is_finite().then_some(value)?);
            }
        }
        Some(Second { at: self.at, interval_ms: self.interval_ms, cpu_limit: Limit::of_byte(self.cpu_limit), gpu_limit: Limit::of_byte(self.gpu_limit), values })
    }
}

#[derive(Serialize, Deserialize)]
struct SentStop {
    logged: u32,
    last: Option<u32>,
    back: Option<u32>,
    bug_check: Option<u32>,
    /// Each error: when it was logged (ms), its part (0 processor, 1 memory, 2 PCI Express, 3 other), whether fatal.
    errors: Vec<(u64, u8, bool)>,
    /// All the errors logged, where more were than are sent: how many, their parts (as `errors` has them), whether any
    /// was fatal. A Glance before 0.5.6 sends none (what it sent is all that is told).
    #[serde(default)]
    told: Option<(u32, Vec<u8>, bool)>,
    second: Option<SentSecond>,
}

/// A reading's columns as they go: the reading's key, its stat (least, most, sum, count), and each column (none where
/// nothing read it), its latest second told from the column's first.
#[derive(Serialize, Deserialize)]
struct SentReading {
    key: String,
    stat: (f32, f32, f64, u32),
    columns: Vec<Option<(f32, u32, u16)>>,
}

#[derive(Serialize, Deserialize)]
struct SentProgram {
    name: String,
    cpu: f32,
    mem: f32,
    io: f32,
    gpu: Option<f32>,
}

/// What is sent of a `Looked` (its ask is the one it answers: not sent back).
#[derive(Serialize, Deserialize)]
struct Sent {
    any: bool,
    kept: Vec<String>,
    lanes: [bool; 2],
    first: u32,
    readings: Vec<SentReading>,
    limits: [Vec<u8>; 2],
    held: [Vec<(u8, u32)>; 2],
    read: [bool; 2],
    last: Option<SentSecond>,
    stops: Vec<SentStop>,
    /// Each line on the strip: its reading's key, its first point and its points.
    strip: Vec<(String, u32, Vec<Option<f32>>)>,
    moments: bool,
    moment: Option<u32>,
    programs: Vec<SentProgram>,
}

/// The errors of a stop that are sent, where there are more than `MOST_ERRORS`: each fatal one, then the corrected
/// ones as far as there is room, in order.
fn kept_errors(errors: &[HardwareError]) -> Vec<HardwareError> {
    let room = MOST_ERRORS.saturating_sub(errors.iter().filter(|error| error.fatal).count());
    let mut corrected = 0;
    errors
        .iter()
        .filter(|error| {
            corrected += usize::from(!error.fatal);
            error.fatal || corrected <= room
        })
        .take(MOST_ERRORS)
        .cloned()
        .collect()
}

fn part_byte(part: Part) -> u8 {
    match part {
        Part::Processor => 0,
        Part::Memory => 1,
        Part::Pcie => 2,
        Part::Other => 3,
    }
}

fn part_of(byte: u8) -> Option<Part> {
    Some(match byte {
        0 => Part::Processor,
        1 => Part::Memory,
        2 => Part::Pcie,
        3 => Part::Other,
        _ => return None,
    })
}

/// `looked` as it goes to the PC that asked: JSON.
pub fn sent(looked: &Looked) -> Vec<u8> {
    let summary = &looked.summary;
    let bucket_s = looked.ask.bucket_s;
    let readings = Field::ALL
        .into_iter()
        .filter_map(|field| {
            let stat = summary.stats[field as usize]?;
            let columns = summary.columns[field as usize]
                .iter()
                .enumerate()
                .map(|(at, cell)| cell.map(|cell| (cell.mean, cell.latest - (summary.first + at as u32) * bucket_s, cell.interval_ms)))
                .collect();
            Some(SentReading { key: field.key().to_string(), stat: (stat.least, stat.most, stat.sum, stat.count), columns })
        })
        .collect();
    let sent = Sent {
        any: looked.any,
        kept: looked.kept.iter().map(|field| field.key().to_string()).collect(),
        lanes: looked.lanes,
        first: summary.first,
        readings,
        limits: summary.limits.clone().map(|limits| limits.into_iter().map(Limit::byte).collect()),
        held: summary.held.clone().map(|held| held.into_iter().map(|(limit, seconds)| (Limit::byte(Some(limit)), seconds)).collect()),
        read: summary.read,
        last: looked.last.as_ref().map(SentSecond::of),
        // (The latest, where there are more than are sent.)
        stops: looked.stops[looked.stops.len().saturating_sub(MOST_STOPS)..]
            .iter()
            .map(|(stop, second, told)| SentStop {
                logged: stop.logged,
                last: stop.last,
                back: stop.back,
                bug_check: stop.bug_check,
                errors: kept_errors(&stop.errors).into_iter().map(|error| (error.logged, part_byte(error.part), error.fatal)).collect(),
                told: Some((u32::try_from(told.count).unwrap_or(u32::MAX), told.parts.iter().copied().map(part_byte).collect(), told.fatal)),
                second: second.as_ref().map(SentSecond::of),
            })
            .collect(),
        strip: looked.strip.iter().map(|line| (line.field.key().to_string(), line.first, line.means.clone())).collect(),
        moments: looked.moments,
        moment: looked.moment,
        programs: looked.programs.iter().map(|program| SentProgram { name: program.name.clone(), cpu: program.cpu, mem: program.mem, io: program.io, gpu: program.gpu }).collect(),
    };
    serde_json::to_vec(&sent).expect("what is looked at is written")
}

/// What a paired PC sent for `ask` (see `sent`), as the page shows it, where it is sound: what it tells is of that ask's
/// range and columns, its numbers are numbers, and it is no larger than what was asked holds. None where any of it is
/// not.
pub fn received(json: &[u8], ask: &LookAsk) -> Option<Looked> {
    let sent: Sent = serde_json::from_slice(json).ok()?;
    let columns = ask.columns();
    let first = ask.from / ask.bucket_s;
    let finite = |value: f32| value.is_finite().then_some(value);
    if sent.first != first || sent.limits.iter().any(|limits| limits.len() != columns) || sent.stops.len() > MOST_STOPS || sent.programs.len() > PROGRAMS {
        return None;
    }
    let mut stats = [None; FIELDS];
    let mut cells: Vec<Vec<Option<Column>>> = vec![vec![None; columns]; FIELDS];
    for reading in sent.readings {
        // (A reading this Glance does not know, of a newer one's: passed over.)
        let Some(field) = Field::of_key(&reading.key) else { continue };
        let (least, most, sum, count) = reading.stat;
        if stats[field as usize].is_some() || reading.columns.len() != columns || !sum.is_finite() || count == 0 {
            return None;
        }
        stats[field as usize] = Some(Stat { least: finite(least)?, most: finite(most)?, sum, count });
        for (at, cell) in reading.columns.into_iter().enumerate() {
            let Some((mean, latest, interval_ms)) = cell else { continue };
            // (Its latest second within its column.)
            if latest >= ask.bucket_s {
                return None;
            }
            cells[field as usize][at] = Some(Column { mean: finite(mean)?, latest: (first + at as u32) * ask.bucket_s + latest, interval_ms });
        }
    }
    let [cpu_limits, gpu_limits] = sent.limits.map(|limits| limits.into_iter().map(Limit::of_byte).collect::<Vec<_>>());
    // (Each limit once a part, held back no longer than the range is: as many as there are limits.)
    let mut held = [Vec::new(), Vec::new()];
    for (lane, told) in held.iter_mut().zip(sent.held) {
        for (byte, seconds) in told {
            let Some(limit) = Limit::of_byte(byte) else { continue };
            if lane.len() >= 4 || lane.iter().any(|(was, _)| *was == limit) || seconds > ask.till - ask.from {
                return None;
            }
            lane.push((limit, seconds));
        }
    }
    let summary = Summary { first, stats, columns: cells, limits: [cpu_limits, gpu_limits], held, read: sent.read };
    // The times it tells: of the day asked about, as the PC asking counts it (with as much again either side for
    // clocks that are not set alike).
    let of_the_day = |at: u32| (ask.day_from.saturating_sub(SECONDS)..ask.day_from.saturating_add(2 * SECONDS)).contains(&at);
    let mut stops = Vec::new();
    for stop in sent.stops {
        let in_order = stop.last.is_none_or(|last| last <= stop.logged) && stop.back.is_none_or(|back| back >= stop.logged);
        if !of_the_day(stop.logged) || !stop.last.into_iter().chain(stop.back).all(of_the_day) || !in_order {
            return None;
        }
        let errors = stop.errors.into_iter().take(MOST_ERRORS).map(|(logged, part, fatal)| Some(HardwareError { logged, part: part_of(part)?, fatal })).collect::<Option<Vec<_>>>()?;
        // (All it logged: the errors sent, and as many more as it says were left out. All sent, it is what they tell.
        // Some left out, it is at least what those sent tell, each part once, with no more parts, nor a fatal one, than
        // the errors left out could be of.)
        let sent_told = ErrorsTold::of(&errors);
        let told = match stop.told {
            None => sent_told,
            Some((count, parts, fatal)) => {
                let told = ErrorsTold { count: count as usize, parts: parts.into_iter().map(part_of).collect::<Option<Vec<_>>>()?, fatal };
                let left_out = told.count.checked_sub(errors.len())?;
                let once = told.parts.iter().enumerate().all(|(at, part)| !told.parts[..at].contains(part));
                let more_parts = told.parts.iter().filter(|part| !sent_told.parts.contains(part)).count();
                let fatal_left_out = usize::from(told.fatal && !sent_told.fatal);
                let sound = if left_out == 0 {
                    told == sent_told
                } else {
                    once && sent_told.parts.iter().all(|part| told.parts.contains(part)) && (told.fatal || !sent_told.fatal) && more_parts.max(fatal_left_out) <= left_out
                };
                if !sound {
                    return None;
                }
                told
            }
        };
        let second = match stop.second {
            Some(second) => Some(second.second()?),
            None => None,
        };
        stops.push((Stop { logged: stop.logged, last: stop.last, back: stop.back, bug_check: stop.bug_check, errors }, second, told));
    }
    let points = (SECONDS / ask.strip_s + 2) as usize;
    let mut strip = Vec::new();
    for (key, first, means) in sent.strip {
        // (A reading of a newer Glance's: passed over, as on the chart.)
        let Some(field) = Field::of_key(&key) else { continue };
        if first != ask.day_from / ask.strip_s || means.len() > points || means.iter().flatten().any(|mean| !mean.is_finite()) || strip.iter().any(|line: &DayLine| line.field == field) {
            return None;
        }
        strip.push(DayLine::with(field, first, ask.strip_s, means));
    }
    let mut programs = Vec::new();
    for program in sent.programs {
        if program.name.chars().count() > MOST_NAME || [program.cpu, program.mem, program.io].into_iter().chain(program.gpu).any(|value| !value.is_finite()) {
            return None;
        }
        programs.push(Program { name: program.name, cpu: program.cpu, mem: program.mem, io: program.io, gpu: program.gpu });
    }
    // The five seconds the programs are of: none over the range; else in the range, the second picked's where one was.
    let moment = match (sent.moment, ask.over) {
        (None, _) => None,
        (Some(_), true) => return None,
        (Some(moment), false) => {
            let picked = ask.picked.is_none_or(|picked| moment == picked / PERIOD * PERIOD);
            if !moment.is_multiple_of(PERIOD) || moment.saturating_add(PERIOD) <= ask.from || moment >= ask.till || !picked {
                return None;
            }
            Some(moment)
        }
    };
    let last = match sent.last {
        Some(last) => Some(last.second()?).filter(|last| (ask.from..ask.till).contains(&last.at)),
        None => None,
    };
    Some(Looked {
        ask: ask.clone(),
        any: sent.any,
        kept: sent.kept.iter().filter_map(|key| Field::of_key(key)).collect(),
        lanes: sent.lanes,
        summary,
        last,
        stops,
        strip,
        moments: sent.moments,
        moment,
        programs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn second(at: u32) -> Second {
        let mut values = [None; FIELDS];
        values[Field::CpuTemp as usize] = Some(40.0 + (at % 13) as f32);
        values[Field::CpuLoad as usize] = Some((at % 97) as f32);
        if at.is_multiple_of(3) {
            values[Field::GpuTemp as usize] = Some(55.5);
        }
        Second { at, interval_ms: if at.is_multiple_of(50) { 2000 } else { 1000 }, cpu_limit: Some(if at.is_multiple_of(7) { Limit::Thermal } else { Limit::Free }), gpu_limit: None, values }
    }

    fn asked(from: u32, till: u32, bucket_s: u32) -> LookAsk {
        LookAsk { from, till, bucket_s, day_from: till - SECONDS, strip_s: 240, lines: vec![Field::CpuTemp, Field::GpuTemp], picked: None, over: false }
    }

    fn kept() -> (Vec<Second>, Vec<Moment>, Vec<Stop>) {
        let now = 1_800_000_000;
        // (A gap of ten minutes where the PC stopped.)
        let seconds: Vec<Second> = (now - 7200..now).filter(|at| !(now - 4000..now - 3400).contains(at)).map(second).collect();
        let program = |name: &str, cpu: f32| Program { name: name.into(), cpu, mem: 1e8, io: 2e6, gpu: Some(3.5) };
        let moments = (now - 7200..now).step_by(PERIOD as usize).map(|at| Moment { at, programs: vec![program("python", 61.0), program("cargo", (at % 20) as f32)] }).collect();
        let errors = vec![HardwareError { logged: (now as u64 - 3500) * 1000, part: Part::Memory, fatal: false }];
        let stops = vec![Stop { logged: now - 3400, last: Some(now - 4001), back: Some(now - 3400), bug_check: Some(0x9F), errors }];
        (seconds, moments, stops)
    }

    /// What a PC sends for an ask is read back as what it made of it: the page draws a paired PC's as it would its own.
    #[test]
    fn what_is_sent_is_read_as_it_was_made() {
        let (seconds, moments, stops) = kept();
        let now = 1_800_000_000;
        for ask in [asked(now - 600, now, 1), asked(now - 7200, now, 9), LookAsk { picked: Some(now - 4100), ..asked(now - 4200, now - 3000, 2) }, LookAsk { over: true, lines: Vec::new(), ..asked(now - 900, now, 2) }] {
            assert!(ask.sound(), "{ask:?}");
            let looked = look(&seconds, &moments, &stops, &ask);
            let read = received(&sent(&looked), &ask).unwrap_or_else(|| panic!("not read: {ask:?}"));
            assert_eq!(read, looked);
        }
    }

    /// Under the pointer the chart's own column is told: at one second a column, the second itself; in a gap, the last
    /// column before it that read anything.
    #[test]
    fn the_second_under_the_pointer_is_its_column() {
        let (seconds, moments, stops) = kept();
        let now = 1_800_000_000;
        let looked = look(&seconds, &moments, &stops, &asked(now - 600, now, 1));
        let at = now - 300;
        assert_eq!(looked.at(at).as_ref(), seconds.iter().find(|second| second.at == at));
        let looked = look(&seconds, &moments, &stops, &asked(now - 4200, now - 3000, 1));
        assert_eq!(looked.at(now - 3600).map(|second| second.at), Some(now - 4001));
        assert_eq!(looked.last.as_ref().map(|second| second.at), Some(now - 3001));
        assert_eq!(looked.stops[0].1.as_ref().map(|second| second.at), Some(now - 4001));
    }

    /// The programs told: of the five seconds picked, the latest in the range, or over it.
    #[test]
    fn the_busiest_programs_are_those_asked_for() {
        let (seconds, moments, stops) = kept();
        let now = 1_800_000_000;
        let picked = look(&seconds, &moments, &stops, &LookAsk { picked: Some(now - 597), ..asked(now - 600, now, 1) });
        assert_eq!((picked.moment, picked.programs.len()), (Some(now - 600), 2));
        let latest = look(&seconds, &moments, &stops, &asked(now - 600, now, 1));
        assert_eq!(latest.moment, Some(now - PERIOD));
        let over = look(&seconds, &moments, &stops, &LookAsk { over: true, ..asked(now - 600, now, 1) });
        assert_eq!(over.moment, None);
        assert_eq!(over.programs[0].name, "python");
    }

    /// What does not fit the ask, or is no number, is not read; a reading of a newer Glance is passed over.
    #[test]
    fn what_does_not_fit_the_ask_is_not_read() {
        let (seconds, moments, stops) = kept();
        let now = 1_800_000_000;
        let ask = asked(now - 600, now, 1);
        let json = sent(&look(&seconds, &moments, &stops, &ask));
        assert!(received(&json, &asked(now - 600, now, 2)).is_none(), "other columns");
        assert!(received(&json, &asked(now - 601, now - 1, 1)).is_none(), "another range");
        let text = String::from_utf8(json.clone()).unwrap();
        let newer = text.replacen("\"readings\":[", "\"readings\":[{\"key\":\"npu.percent\",\"stat\":[1.0,2.0,3.0,2],\"columns\":[]},", 1);
        assert_eq!(received(newer.as_bytes(), &ask), received(&json, &ask));
        let mut sent: serde_json::Value = serde_json::from_slice(&json).unwrap();
        sent["readings"][0]["columns"][3] = serde_json::json!([1.0, 5, 1000]);
        assert!(received(sent.to_string().as_bytes(), &ask).is_none(), "a latest second past its column");
        let mut sent: serde_json::Value = serde_json::from_slice(&json).unwrap();
        sent["programs"] = serde_json::json!((0..11).map(|n| serde_json::json!({ "name": format!("p{n}"), "cpu": 1.0, "mem": 1.0, "io": 1.0, "gpu": null })).collect::<Vec<_>>());
        assert!(received(sent.to_string().as_bytes(), &ask).is_none(), "more programs than are kept");
    }

    /// What a PC sent is not read where its times are not of the day asked about, its strip starts elsewhere, its
    /// programs are of another moment or way than asked, or a part's limits are more than there are; a strip line of a
    /// reading this Glance does not know is passed over.
    #[test]
    fn what_is_told_of_other_times_is_not_read() {
        let (seconds, moments, stops) = kept();
        let now = 1_800_000_000;
        let ask = LookAsk { picked: Some(now - 4100), ..asked(now - 4200, now - 3000, 2) };
        let json = sent(&look(&seconds, &moments, &stops, &ask));
        let changed = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut sent: serde_json::Value = serde_json::from_slice(&json).unwrap();
            change(&mut sent);
            received(sent.to_string().as_bytes(), &ask)
        };
        assert!(changed(&|_| {}).is_some());
        assert!(changed(&|sent| sent["stops"][0]["last"] = serde_json::json!(5)).is_none(), "a stop years ago");
        assert!(changed(&|sent| sent["stops"][0]["logged"] = serde_json::json!(u32::MAX)).is_none());
        assert!(changed(&|sent| sent["stops"][0]["back"] = serde_json::json!(now - 9000)).is_none(), "back before it stopped");
        assert!(changed(&|sent| sent["strip"][0][1] = serde_json::json!(1)).is_none(), "the strip elsewhere");
        assert!(changed(&|sent| sent["moment"] = serde_json::json!(now - 4000)).is_none(), "programs of another moment");
        assert!(changed(&|sent| sent["held"][0] = serde_json::json!([[2, 1], [3, 1], [4, 1], [5, 1], [2, 1]])).is_none(), "more limits than there are");
        let newer = changed(&|sent| sent["strip"].as_array_mut().unwrap().push(serde_json::json!(["npu.percent", (now - SECONDS) / 240, [1.0]]))).expect("read");
        assert_eq!(newer.strip.len(), 2, "the strip line of a newer Glance's reading passed over");
        let over = LookAsk { over: true, picked: None, ..ask.clone() };
        let mut sent: serde_json::Value = serde_json::from_slice(&sent(&look(&seconds, &moments, &stops, &over))).unwrap();
        sent["moment"] = serde_json::json!(now - 4100);
        assert!(received(sent.to_string().as_bytes(), &over).is_none(), "a moment's programs for the range's");
    }

    /// Where a day had more stops than are sent, the latest are; of a stop's errors, each fatal one.
    #[test]
    fn the_latest_stops_and_the_fatal_errors_are_sent() {
        let (seconds, moments, _) = kept();
        let now = 1_800_000_000;
        let error = |at: u64, fatal: bool| HardwareError { logged: at * 1000, part: Part::Processor, fatal };
        let stops: Vec<Stop> = (0..70u32)
            .map(|n| {
                let logged = now - 7000 + n * 90;
                let errors = (0..70u64).map(|e| error(logged as u64 - 100 + e, n == 69 && e == 69)).collect();
                Stop { logged, last: Some(logged - 10), back: Some(logged), bug_check: None, errors }
            })
            .collect();
        let ask = asked(now - 600, now, 1);
        let read = received(&sent(&look(&seconds, &moments, &stops, &ask)), &ask).expect("read");
        assert_eq!(read.stops.len(), MOST_STOPS);
        assert_eq!(read.stops.last().unwrap().0.logged, stops.last().unwrap().logged);
        let errors = &read.stops.last().unwrap().0.errors;
        assert_eq!(errors.len(), MOST_ERRORS);
        assert!(errors.iter().any(|error| error.fatal));
    }

    /// Where more errors were logged about a stop than are sent, all of them are told: how many, of which parts, and
    /// whether one was fatal. A Glance before 0.5.6, which tells nothing of them but those sent, is read as before, and
    /// a tally that does not cover what was sent is not read.
    #[test]
    fn all_the_errors_of_a_stop_are_told() {
        let (seconds, moments, _) = kept();
        let now = 1_800_000_000;
        let logged = now - 300;
        let errors: Vec<HardwareError> = (0..70u64).map(|e| HardwareError { logged: (logged as u64 - 100 + e) * 1000, part: if e < 66 { Part::Processor } else { Part::Pcie }, fatal: false }).collect();
        let stops = [Stop { logged, last: Some(logged - 10), back: Some(logged), bug_check: None, errors }];
        let ask = asked(now - 600, now, 1);
        let json = sent(&look(&seconds, &moments, &stops, &ask));
        let read = received(&json, &ask).expect("read");
        assert_eq!(read.stops[0].0.errors.len(), MOST_ERRORS);
        assert_eq!(read.stops[0].2, ErrorsTold { count: 70, parts: vec![Part::Processor, Part::Pcie], fatal: false });
        let changed = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut sent: serde_json::Value = serde_json::from_slice(&json).unwrap();
            change(&mut sent);
            received(sent.to_string().as_bytes(), &ask)
        };
        let older = changed(&|sent| drop(sent["stops"][0].as_object_mut().unwrap().remove("told"))).expect("an older Glance's read");
        assert_eq!(older.stops[0].2, ErrorsTold { count: MOST_ERRORS, parts: vec![Part::Processor], fatal: false });
        assert!(changed(&|sent| sent["stops"][0]["told"][0] = serde_json::json!(3)).is_none(), "fewer than were sent");
        assert!(changed(&|sent| sent["stops"][0]["told"][1] = serde_json::json!([2])).is_none(), "not of the parts sent");
        assert!(changed(&|sent| sent["stops"][0]["told"][1] = serde_json::json!([0, 2, 0])).is_none(), "a part twice");
        assert!(changed(&|sent| sent["stops"][0]["told"][1] = serde_json::json!([0, 9])).is_none(), "no part");
        assert!(changed(&|sent| sent["stops"][0]["told"] = serde_json::json!([65, [0, 2, 1, 3], false])).is_none(), "more parts than errors left out");
        assert!(changed(&|sent| sent["stops"][0]["told"] = serde_json::json!([65, [0, 2], true])).is_some(), "a fatal one among those left out");
        // (All of them sent: what they tell, and nothing else.)
        let one = [Stop { errors: vec![HardwareError { logged: (logged as u64 - 100) * 1000, part: Part::Processor, fatal: false }], ..stops[0].clone() }];
        let json = sent(&look(&seconds, &moments, &one, &ask));
        assert_eq!(received(&json, &ask).expect("read").stops[0].2, ErrorsTold { count: 1, parts: vec![Part::Processor], fatal: false });
        let mut wrong: serde_json::Value = serde_json::from_slice(&json).unwrap();
        wrong["stops"][0]["told"] = serde_json::json!([1, [0, 1], true]);
        assert!(received(wrong.to_string().as_bytes(), &ask).is_none(), "more than the one error sent tells");
    }

    /// A limit holds no longer than the range: each reading stands for as long as readings were taken apart, cut at the
    /// range's end and at the next reading (readings two seconds apart over eleven seconds hold it eleven, not twelve).
    #[test]
    fn a_limit_holds_no_longer_than_the_range() {
        let now = 1_800_000_000;
        let limited = |at: u32, interval_ms: u16| Second { at, interval_ms, cpu_limit: None, gpu_limit: Some(Limit::Power), values: [Some(50.0); FIELDS] };
        let ask = asked(now, now + 11, 1);
        let seconds: Vec<Second> = (0..6).map(|n| limited(now + 2 * n, 2000)).collect();
        let looked = look(&seconds, &[], &[], &ask);
        assert_eq!(looked.summary.held[1], vec![(Limit::Power, 11)]);
        assert_eq!(received(&sent(&looked), &ask).expect("read").summary.held[1], vec![(Limit::Power, 11)]);
        // (Taken three seconds apart, then each second: each stands till the next.)
        let seconds = vec![limited(now, 3000), limited(now + 1, 1000), limited(now + 2, 1000)];
        assert_eq!(look(&seconds, &[], &[], &asked(now, now + 3, 1)).summary.held[1], vec![(Limit::Power, 3)]);
        // (Taken each half second, kept a second each: each stands for its second.)
        let seconds: Vec<Second> = (0..60).map(|n| limited(now + n, 500)).collect();
        assert_eq!(look(&seconds, &[], &[], &asked(now, now + 60, 1)).summary.held[1], vec![(Limit::Power, 60)]);
        // (Two seconds apart from 100, the range from 101: the reading at 100 stands for 101 too, though it is not of
        // the range's columns.)
        let seconds: Vec<Second> = (0..6).map(|n| limited(now + 100 + 2 * n, 2000)).collect();
        let looked = look(&seconds, &[], &[], &asked(now + 101, now + 111, 1));
        assert_eq!(looked.summary.held[1], vec![(Limit::Power, 10)]);
        assert_eq!(looked.summary.stats[Field::GpuTemp as usize].map(|stat| stat.count), Some(5), "the reading before not in the range's numbers");
    }

    #[test]
    fn an_ask_is_sound_within_a_day_and_its_columns() {
        let now = 1_800_000_000;
        assert!(asked(now - SECONDS, now, 22).sound());
        assert!(!asked(now - SECONDS - 1, now, 22).sound(), "more than a day");
        assert!(!asked(now - SECONDS, now, 20).sound(), "more columns than a screen");
        assert!(!LookAsk { picked: Some(now), ..asked(now - 600, now, 1) }.sound(), "picked past the range");
        assert!(!LookAsk { lines: vec![Field::CpuTemp, Field::CpuTemp], ..asked(now - 600, now, 1) }.sound());
        assert!(!LookAsk { strip_s: 1, ..asked(now - 600, now, 1) }.sound());
    }
}
