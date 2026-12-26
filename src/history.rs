//! The readings of the last day, kept on disk as they are taken: what the PC ran at before it stopped (a crash, a
//! restart nobody asked for, the power gone) is there to look at once it runs again, and the charts go on from it as
//! Glance starts.
//!
//! The file holds a slot for each second of a day, a reading written into the slot of the second it was taken in
//! (its time, modulo a day): what is written last day's same second over, each slot saying itself what second it holds,
//! so no other part of the file has to be right for one to be read, and a slot torn by the PC stopping as it was written
//! fails its check and is passed over. Readings are written as they come and the file flushed to the disk every few
//! seconds: what was read in the last of them may be lost with the power, not more.

use crate::reading::{CpuLimit, CpuSensors, GpuLimit, GpuSample, MemorySample, Sample, StaticInfo, SystemSample};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const FILE: &str = "history.bin";
/// What the file begins with, its layout's version.
const BEGINS: &[u8] = b"glance history 1\n";
/// The room before the first slot.
const HEAD: u64 = 32;
/// A slot for each second of a day.
pub const SECONDS: u32 = 86_400;
/// How many readings each slot holds (see `Field`).
pub const FIELDS: usize = 19;
/// A slot's bytes: its second, its interval, two limits, the readings, a check.
const SLOT: usize = 4 + 2 + 1 + 1 + FIELDS * 4 + 4;
/// How long a reading written may wait for the disk.
const FLUSHED_WITHIN: Duration = Duration::from_secs(5);

/// The readings kept of each second, by their place in a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    CpuTemp,
    CpuPower,
    CpuGhz,
    CpuLoad,
    GpuTemp,
    GpuHotSpot,
    GpuMemoryTemp,
    GpuPower,
    GpuMhz,
    GpuLoad,
    GpuFan,
    CpuFan,
    MemoryLoad,
    BoardTemp,
    DriveTemp,
    /// Bytes a second, received and sent (the panel's network chart goes on from them).
    NetDown,
    NetUp,
    /// Bytes a second, read and written (its disk chart's).
    DiskRead,
    DiskWrite,
}

/// What held a processor back in a second, as far as it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// Nothing: it ran as fast as it was asked to.
    Free,
    Power,
    Thermal,
    /// The current (or voltage) it may draw.
    Current,
    /// Its board, for its power supply or its heat, without saying which.
    Hardware,
}

impl Limit {
    pub(crate) fn byte(limit: Option<Limit>) -> u8 {
        match limit {
            None => 0,
            Some(Limit::Free) => 1,
            Some(Limit::Power) => 2,
            Some(Limit::Thermal) => 3,
            Some(Limit::Current) => 4,
            Some(Limit::Hardware) => 5,
        }
    }

    pub(crate) fn of_byte(byte: u8) -> Option<Limit> {
        match byte {
            1 => Some(Limit::Free),
            2 => Some(Limit::Power),
            3 => Some(Limit::Thermal),
            4 => Some(Limit::Current),
            5 => Some(Limit::Hardware),
            _ => None,
        }
    }
}

impl From<CpuLimit> for Limit {
    fn from(limit: CpuLimit) -> Limit {
        match limit {
            CpuLimit::Free => Limit::Free,
            CpuLimit::Power => Limit::Power,
            CpuLimit::Thermal => Limit::Thermal,
            CpuLimit::Current => Limit::Current,
            CpuLimit::Hardware => Limit::Hardware,
        }
    }
}

impl From<GpuLimit> for Limit {
    fn from(limit: GpuLimit) -> Limit {
        match limit {
            GpuLimit::Free => Limit::Free,
            GpuLimit::Power => Limit::Power,
            GpuLimit::Thermal => Limit::Thermal,
            GpuLimit::Hardware => Limit::Hardware,
        }
    }
}

/// One second's readings: what was not read is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct Second {
    /// Seconds since the Unix epoch.
    pub at: u32,
    /// How far apart readings were being taken (milliseconds): the next may be that much later, not missing.
    pub interval_ms: u16,
    pub cpu_limit: Option<Limit>,
    pub gpu_limit: Option<Limit>,
    pub values: [Option<f32>; FIELDS],
}

/// The GPU whose readings are kept (by its number among the GPUs): the first that is not integrated, else the first.
pub fn card_of(info: &StaticInfo) -> usize {
    info.gpus.iter().position(|gpu| !gpu.integrated).unwrap_or(0)
}

impl Field {
    /// Every one, in the order of a slot.
    pub const ALL: [Field; FIELDS] = [Field::CpuTemp, Field::CpuPower, Field::CpuGhz, Field::CpuLoad, Field::GpuTemp, Field::GpuHotSpot, Field::GpuMemoryTemp, Field::GpuPower, Field::GpuMhz, Field::GpuLoad, Field::GpuFan, Field::CpuFan, Field::MemoryLoad, Field::BoardTemp, Field::DriveTemp, Field::NetDown, Field::NetUp, Field::DiskRead, Field::DiskWrite];

    /// Its name where it is kept or asked for (the settings keep the history's lines by it; the agent's series are named
    /// alike, the card's with its number): never changed once given.
    pub fn key(self) -> &'static str {
        match self {
            Field::CpuTemp => "cpu.celsius",
            Field::CpuPower => "cpu.watts",
            Field::CpuGhz => "cpu.ghz",
            Field::CpuLoad => "cpu.percent",
            Field::GpuTemp => "gpu.celsius",
            Field::GpuHotSpot => "gpu.hot_spot_celsius",
            Field::GpuMemoryTemp => "gpu.memory_celsius",
            Field::GpuPower => "gpu.watts",
            Field::GpuMhz => "gpu.mhz",
            Field::GpuLoad => "gpu.percent",
            Field::GpuFan => "gpu.fan_rpm",
            Field::CpuFan => "cpu.fan_rpm",
            Field::MemoryLoad => "memory.percent",
            Field::BoardTemp => "board.celsius",
            Field::DriveTemp => "drive.celsius",
            Field::NetDown => "network.down_bytes_per_s",
            Field::NetUp => "network.up_bytes_per_s",
            Field::DiskRead => "disk.read_bytes_per_s",
            Field::DiskWrite => "disk.write_bytes_per_s",
        }
    }

    /// The one named `key`, if any is.
    pub fn of_key(key: &str) -> Option<Field> {
        Field::ALL.into_iter().find(|field| field.key() == key)
    }
}

impl Second {
    /// What is kept of `sample`, taken `interval` after the one before, of the PC `info` tells of: its CPU's, its
    /// first card's not built into the CPU (or its only card's), its CPU fan's (the first fan, where none is named
    /// for the CPU), its warmest board sensor's and drive's.
    pub fn of(sample: &Sample, info: &StaticInfo, interval: Duration) -> Second {
        let card = card_of(info);
        let gpu = sample.gpus.get(card).filter(|gpu| !gpu.asleep);
        let board = sample.board.as_ref();
        let fans = board.map_or(&[][..], |board| &board.fans[..]);
        let cpu_fan = fans.iter().find(|(name, _)| name.to_ascii_uppercase().contains("CPU")).or(fans.first()).map(|(_, rpm)| *rpm);
        let warmest = |temps: &mut dyn Iterator<Item = f32>| temps.fold(None, |most: Option<f32>, t| Some(most.map_or(t, |most| most.max(t))));
        let mut values = [None; FIELDS];
        let mut put = |field: Field, value: Option<f32>| values[field as usize] = value.filter(|value| value.is_finite());
        put(Field::CpuTemp, sample.cpu_sensors.as_ref().and_then(|cpu| cpu.temp));
        put(Field::CpuPower, sample.cpu_sensors.as_ref().and_then(|cpu| cpu.power));
        put(Field::CpuGhz, sample.ghz);
        put(Field::CpuLoad, sample.cpu);
        put(Field::GpuTemp, gpu.and_then(|gpu| gpu.temp));
        put(Field::GpuHotSpot, gpu.and_then(|gpu| gpu.hot_spot));
        put(Field::GpuMemoryTemp, gpu.and_then(|gpu| gpu.memory_temp));
        put(Field::GpuPower, gpu.and_then(|gpu| gpu.power));
        put(Field::GpuMhz, gpu.and_then(|gpu| gpu.clock_mhz));
        put(Field::GpuLoad, sample.gpus.get(card).and_then(|gpu| gpu.usage));
        put(Field::GpuFan, gpu.and_then(|gpu| gpu.fan_rpm).map(|rpm| rpm as f32));
        put(Field::CpuFan, cpu_fan);
        put(Field::MemoryLoad, (info.mem_total > 0).then(|| sample.memory.used as f32 / info.mem_total as f32 * 100.0));
        put(Field::BoardTemp, board.and_then(|board| warmest(&mut board.temps.iter().map(|(_, t)| *t))));
        put(Field::DriveTemp, warmest(&mut sample.drive_temps.iter().map(|drive| drive.celsius)));
        put(Field::NetDown, sample.net_down.map(|rate| rate as f32));
        put(Field::NetUp, sample.net_up.map(|rate| rate as f32));
        put(Field::DiskRead, sample.disk_read.map(|rate| rate as f32));
        put(Field::DiskWrite, sample.disk_write.map(|rate| rate as f32));
        Second {
            at: (sample.t / 1000) as u32,
            interval_ms: interval.as_millis().min(u16::MAX as u128) as u16,
            cpu_limit: sample.cpu_sensors.as_ref().and_then(|cpu| cpu.limit).map(Limit::from),
            gpu_limit: gpu.and_then(|gpu| gpu.limit).map(Limit::from),
            values,
        }
    }

    pub fn get(&self, field: Field) -> Option<f32> {
        self.values[field as usize]
    }

    fn encoded(&self) -> [u8; SLOT] {
        let mut slot = [0u8; SLOT];
        slot[0..4].copy_from_slice(&self.at.to_le_bytes());
        slot[4..6].copy_from_slice(&self.interval_ms.to_le_bytes());
        slot[6] = Limit::byte(self.cpu_limit);
        slot[7] = Limit::byte(self.gpu_limit);
        for (at, value) in self.values.iter().enumerate() {
            slot[8 + at * 4..12 + at * 4].copy_from_slice(&value.unwrap_or(f32::NAN).to_le_bytes());
        }
        let check = checked(&slot[..SLOT - 4]);
        slot[SLOT - 4..].copy_from_slice(&check.to_le_bytes());
        slot
    }

    /// The second a slot holds: none where it was never written, or its check fails.
    fn decoded(slot: &[u8]) -> Option<Second> {
        let at = u32::from_le_bytes(slot[0..4].try_into().unwrap());
        if at == 0 || u32::from_le_bytes(slot[SLOT - 4..].try_into().unwrap()) != checked(&slot[..SLOT - 4]) {
            return None;
        }
        let mut values = [None; FIELDS];
        for (at, value) in values.iter_mut().enumerate() {
            *value = Some(f32::from_le_bytes(slot[8 + at * 4..12 + at * 4].try_into().unwrap())).filter(|value| !value.is_nan());
        }
        Some(Second { at, interval_ms: u16::from_le_bytes(slot[4..6].try_into().unwrap()), cpu_limit: Limit::of_byte(slot[6]), gpu_limit: Limit::of_byte(slot[7]), values })
    }
}

/// FNV-1a.
fn checked(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |hash, byte| (hash ^ *byte as u32).wrapping_mul(0x0100_0193))
}

fn offset(at: u32) -> u64 {
    HEAD + (at % SECONDS) as u64 * SLOT as u64
}

/// The file, opened to be written: begun anew where it is not one of this layout's.
fn opened(dir: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(FILE))?;
    let mut head = vec![0u8; BEGINS.len()];
    let ours = file.read_exact(&mut head).is_ok() && head == BEGINS && file.metadata()?.len() == HEAD + SECONDS as u64 * SLOT as u64;
    if !ours {
        file.set_len(0)?;
        file.set_len(HEAD + SECONDS as u64 * SLOT as u64)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(BEGINS)?;
        file.sync_all()?;
    }
    Ok(file)
}

/// Writes each second sent, flushing the file within `FLUSHED_WITHIN` of a write, till nothing more can be sent.
fn keep(mut file: File, seconds: Receiver<Second>) {
    let mut unflushed: Option<Instant> = None;
    loop {
        let wait = unflushed.map_or(Duration::from_secs(3600), |since| FLUSHED_WITHIN.saturating_sub(since.elapsed()));
        match seconds.recv_timeout(wait) {
            Ok(second) => {
                let written = file.seek(SeekFrom::Start(offset(second.at))).and_then(|_| file.write_all(&second.encoded()));
                if written.is_ok() && unflushed.is_none() {
                    unflushed = Some(Instant::now());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let _ = file.sync_data();
                return;
            }
        }
        if unflushed.is_some_and(|since| since.elapsed() >= FLUSHED_WITHIN) {
            let _ = file.sync_data();
            unflushed = None;
        }
    }
}

/// Where each second taken is sent to be written; none where the file could not be opened.
static KEPT: LazyLock<Mutex<Option<Sender<Second>>>> = LazyLock::new(|| {
    let file = match opened(&crate::settings::local_dir()) {
        Ok(file) => file,
        Err(error) => {
            crate::journal::note(format!("history: the readings kept could not be opened: {error}"));
            return Mutex::new(None);
        }
    };
    let (send, seconds) = mpsc::channel();
    std::thread::Builder::new().name("glance: readings kept".into()).spawn(move || keep(file, seconds)).expect("a thread started");
    Mutex::new(Some(send))
});

/// `sample` kept, taken `interval` after the one before, of the PC `info` tells of.
pub fn sampled(sample: &Sample, info: &StaticInfo, interval: Duration) {
    if let Some(kept) = KEPT.lock().unwrap().as_ref() {
        let _ = kept.send(Second::of(sample, info, interval));
    }
}

/// A sample of what `second` kept, of the PC `info` tells of, for the panel's charts to go on from as Glance starts:
/// none (`second` none) a sample of nothing read at `at_ms`, where the charts' lines break (between what was kept before
/// Glance last stopped and what it reads now).
pub fn sample_of(second: Option<&Second>, at_ms: u64, info: &StaticInfo) -> Sample {
    let get = |field: Field| second.and_then(|second| second.get(field));
    let card = info.gpus.iter().position(|gpu| !gpu.integrated).unwrap_or(0);
    let gpus = (0..info.gpus.len())
        .map(|at| match at == card {
            true => GpuSample {
                usage: get(Field::GpuLoad),
                temp: get(Field::GpuTemp),
                hot_spot: get(Field::GpuHotSpot),
                memory_temp: get(Field::GpuMemoryTemp),
                clock_mhz: get(Field::GpuMhz),
                fan_rpm: get(Field::GpuFan).map(|rpm| rpm as u32),
                power: get(Field::GpuPower),
                limit: None,
                ..GpuSample::default()
            },
            false => GpuSample::default(),
        })
        .collect();
    let rate = |field: Field| get(field).map(f64::from);
    Sample {
        t: second.map_or(at_ms, |second| second.at as u64 * 1000),
        cpu: get(Field::CpuLoad),
        cpu_utility: None,
        threads: Vec::new(),
        ghz: get(Field::CpuGhz),
        kinds_ghz: Vec::new(),
        threads_ghz: Vec::new(),
        // (Nothing used: none read, as the memory's chart takes it.)
        memory: MemorySample { used: get(Field::MemoryLoad).map_or(0, |load| (load as f64 / 100.0 * info.mem_total as f64) as u64), committed: 0, commit_limit: 0, cached: 0 },
        gpus,
        net_down: rate(Field::NetDown),
        net_up: rate(Field::NetUp),
        net_total_down: 0,
        net_total_up: 0,
        network: None,
        ping_ms: None,
        ping_loss: None,
        disk_read: rate(Field::DiskRead),
        disk_write: rate(Field::DiskWrite),
        drive_rates: Vec::new(),
        disk_active: None,
        volumes: Vec::new(),
        processes: Vec::new(),
        processes_t: 0,
        system: SystemSample { uptime_s: 0, processes: 0, threads: 0, handles: 0 },
        battery: None,
        cpu_sensors: second.map(|_| CpuSensors { temp: get(Field::CpuTemp), power: get(Field::CpuPower), ..CpuSensors::default() }),
        board: None,
        drive_temps: Vec::new(),
        dimm_temps: Vec::new(),
        mic_muted: None,
        game: None,
        wsl: None,
        docker: None,
        ports: None,
        devices: Vec::new(),
    }
}

/// The samples the panel's charts go on from as Glance starts, `now_ms` it being now: what was kept in the `span`
/// before, then a sample of nothing (the line breaks there), and the last second kept; none, where nothing was kept
/// that recently.
pub fn restored(info: &StaticInfo, span: Duration, now_ms: u64) -> (Vec<Sample>, Option<Second>) {
    let now = (now_ms / 1000) as u32;
    let seconds = read(now.saturating_sub(span.as_secs() as u32), now + 1);
    let Some(last) = seconds.last().cloned() else { return (Vec::new(), None) };
    let broken = last.at as u64 * 1000 + last.interval_ms.max(1000) as u64;
    let samples = seconds.iter().map(|second| sample_of(Some(second), 0, info)).chain(std::iter::once(sample_of(None, broken.min(now_ms), info))).collect();
    (samples, Some(last))
}

/// A stop without shutting down before this start, as Windows logged it, that the panel's charts mark: the second after
/// the last kept before it (ms since the Unix epoch, where the mark is), the restart logged, the hardware errors logged
/// about it and that last second kept.
#[derive(Clone, Debug)]
pub struct Stopped {
    pub at_ms: u64,
    pub restart: Restart,
    pub errors: Vec<HardwareError>,
    pub last: Second,
}

/// That stop, where there is one (see `look_for_a_stop`).
static STOPPED: std::sync::Mutex<Option<Stopped>> = std::sync::Mutex::new(None);

#[cfg(test)]
thread_local! {
    /// In a test, the stop it made up (see `pretend_stopped`), seen by its thread alone: none other's charts mark it.
    static PRETENDED: std::cell::RefCell<Option<Stopped>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn pretend_stopped(stopped: Option<Stopped>) {
    PRETENDED.with(|pretended| *pretended.borrow_mut() = stopped);
}

pub fn stopped() -> Option<Stopped> {
    #[cfg(test)]
    return PRETENDED.with(|pretended| pretended.borrow().clone());
    #[cfg(not(test))]
    STOPPED.lock().unwrap().clone()
}

/// Where its mark is, alone (ms since the Unix epoch): asked of every chart as it is drawn.
pub fn stopped_at() -> Option<u64> {
    #[cfg(test)]
    return PRETENDED.with(|pretended| pretended.borrow().as_ref().map(|stopped| stopped.at_ms));
    #[cfg(not(test))]
    STOPPED.lock().unwrap().as_ref().map(|stopped| stopped.at_ms)
}

/// Whether Windows logged a stop without shutting down after `last`, the last second kept before this start: if so,
/// it is kept (see `stopped`), with the hardware errors logged within ten minutes of it. Asked on a thread of its own
/// as Glance starts.
pub fn look_for_a_stop(last: Second) {
    std::thread::Builder::new()
        .name("glance: a stop looked for".into())
        .spawn(move || {
            let (restarts, errors) = told_by_windows(Duration::from_secs(3600));
            let after = last.at as u64 * 1000;
            let Some(restart) = restarts.into_iter().find(|restart| restart.logged > after) else { return };
            const AROUND: u64 = 600_000;
            let errors = errors.into_iter().filter(|error| error.logged + AROUND >= after && error.logged <= restart.logged + AROUND).collect();
            // (Drawn with the next sample, a second away.)
            *STOPPED.lock().unwrap() = Some(Stopped { at_ms: after + 1000, restart, errors, last });
        })
        .expect("a thread started");
}

/// The seconds kept from `from` till before `to` (seconds since the Unix epoch), in order: none of more than a day ago.
pub fn read(from: u32, to: u32) -> Vec<Second> {
    read_in(&crate::settings::local_dir(), from, to)
}

fn read_in(dir: &Path, from: u32, to: u32) -> Vec<Second> {
    let Ok(mut file) = File::open(dir.join(FILE)) else { return Vec::new() };
    let mut head = vec![0u8; BEGINS.len()];
    if file.read_exact(&mut head).is_err() || head != BEGINS {
        return Vec::new();
    }
    let from = from.max(to.saturating_sub(SECONDS));
    let mut seconds = Vec::new();
    // The slots from `from`'s to `to`'s, in at most two runs (the second where the day turns over in the file).
    let mut at = from;
    while at < to {
        let run = (to - at).min(SECONDS - at % SECONDS);
        let mut bytes = vec![0u8; run as usize * SLOT];
        if file.seek(SeekFrom::Start(offset(at))).and_then(|_| file.read_exact(&mut bytes)).is_err() {
            break;
        }
        seconds.extend(bytes.chunks_exact(SLOT).filter_map(Second::decoded).filter(|second| (from..to).contains(&second.at)));
        at += run;
    }
    seconds.sort_by_key(|second| second.at);
    seconds
}

/// A start of the PC after it stopped without shutting down, as Windows logs it (Kernel-Power's event 41, written as
/// it starts again): the power gone, the PC reset, held off by its button, or stopped by a bug check (a blue screen).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restart {
    /// When Windows logged it, starting again (milliseconds since the Unix epoch): the PC stopped before that.
    pub logged: u64,
    /// The bug check that stopped it, where one did (none: the PC stopped with no blue screen).
    pub bug_check: Option<u32>,
}

/// A hardware error Windows logged (WHEA-Logger's events).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareError {
    /// Milliseconds since the Unix epoch.
    pub logged: u64,
    pub part: Part,
    /// Whether it stopped the PC (logged as it started again), not corrected.
    pub fatal: bool,
}

/// What part of the PC a hardware error was of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Processor,
    Memory,
    Pcie,
    Other,
}

/// The part and whether it was fatal, of WHEA-Logger's event `id` (as Microsoft lists them: 18 a fatal machine check,
/// 19 a corrected one, 17 a corrected PCI Express error, 46 and 47 memory's, 20 a fatal one of another source, 1 of a
/// source not known).
fn hardware_error(id: u32) -> Option<(Part, bool)> {
    Some(match id {
        18 => (Part::Processor, true),
        19 => (Part::Processor, false),
        17 => (Part::Pcie, false),
        46 => (Part::Memory, true),
        47 => (Part::Memory, false),
        20 => (Part::Other, true),
        1 => (Part::Other, false),
        _ => return None,
    })
}

/// How far around a stop the hardware errors Windows logged are told with it (seconds).
pub const ERRORS_AROUND: u32 = 600;

/// A start after a stop, as History and the agent tell it: when Windows logged it (seconds since the Unix epoch), the last second
/// kept before it (none: Glance did not run then), the first after, its bug check, the hardware errors logged about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub logged: u32,
    pub last: Option<u32>,
    pub back: Option<u32>,
    pub bug_check: Option<u32>,
    pub errors: Vec<HardwareError>,
}

/// The stops `restarts` tell of (oldest first), each with the seconds kept about it (`seconds`, in order) and the
/// `errors` logged near it: the last second kept before each is after the start before it.
pub fn stops_of(seconds: &[Second], restarts: &[Restart], errors: &[HardwareError]) -> Vec<Stop> {
    let mut stops = Vec::new();
    let mut since = 0u32;
    for restart in restarts {
        let logged = (restart.logged / 1000) as u32;
        let before = seconds.partition_point(|second| second.at < logged);
        let last = before.checked_sub(1).map(|at| seconds[at].at).filter(|at| *at >= since);
        let back = seconds.get(before).map(|second| second.at);
        let from = last.unwrap_or(logged).saturating_sub(ERRORS_AROUND);
        let near = errors.iter().filter(|error| ((error.logged / 1000) as u32) >= from && ((error.logged / 1000) as u32) <= logged + ERRORS_AROUND).cloned().collect();
        stops.push(Stop { logged, last, back, bug_check: restart.bug_check, errors: near });
        since = logged;
    }
    stops
}

/// The starts after a stop and the hardware errors Windows logged in the last `within`, oldest first.
pub fn told_by_windows(within: Duration) -> (Vec<Restart>, Vec<HardwareError>) {
    let query = format!(
        "*[System[((Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) or Provider[@Name='Microsoft-Windows-WHEA-Logger']) and TimeCreated[timediff(@SystemTime) <= {}]]]",
        within.as_millis()
    );
    let (mut restarts, mut errors) = (Vec::new(), Vec::new());
    for (provider_power, id, logged, bug_check) in logged_events(&query) {
        if provider_power {
            restarts.push(Restart { logged, bug_check: bug_check.filter(|code| *code != 0) });
        } else if let Some((part, fatal)) = hardware_error(id) {
            errors.push(HardwareError { logged, part, fatal });
        }
    }
    (restarts, errors)
}

/// The number of the System log's last entry (none: it cannot be read).
pub fn last_logged() -> Option<u64> {
    use windows::Win32::System::EventLog::{
        EvtClose, EvtCreateRenderContext, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender, EvtRenderContextValues, EvtRenderEventValues, EvtVarTypeUInt64, EVT_HANDLE, EVT_VARIANT,
    };
    unsafe {
        let results = EvtQuery(None, windows::core::w!("System"), windows::core::w!("*"), EvtQueryChannelPath.0 | EvtQueryReverseDirection.0).ok()?;
        let (mut event, mut returned) = ([0isize; 1], 0u32);
        if EvtNext(results, &mut event, ANSWERED_WITHIN_MS, 0, &mut returned).is_err() || returned != 1 {
            let _ = EvtClose(results);
            return None;
        }
        let event = EVT_HANDLE(event[0]);
        let number = EvtCreateRenderContext(Some(&[windows::core::w!("Event/System/EventRecordID")]), EvtRenderContextValues.0).ok().and_then(|context| {
            let mut buffer = [0u64; 16];
            let (mut used, mut count) = (0u32, 0u32);
            let rendered = EvtRender(Some(context), event, EvtRenderEventValues.0, size_of_val(&buffer) as u32, Some(buffer.as_mut_ptr().cast()), &mut used, &mut count);
            let _ = EvtClose(context);
            let value = &*buffer.as_ptr().cast::<EVT_VARIANT>();
            (rendered.is_ok() && count == 1 && value.Type == EvtVarTypeUInt64.0 as u32).then(|| value.Anonymous.UInt64Val)
        });
        let _ = EvtClose(event);
        // (After it: closing what was asked closes what it gave.)
        let _ = EvtClose(results);
        number
    }
}

/// The system's starts logged after the entry `last`, oldest first, and whether each followed a stop that was no
/// shutting down (see `guard`). None where the log cannot be read.
pub fn starts_since(last: u64) -> Option<Vec<crate::guard::Logged>> {
    use crate::guard::Logged;
    let query = format!("*[System[((Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) or (Provider[@Name='Microsoft-Windows-Kernel-General'] and EventID=12)) and EventRecordID > {last}]]");
    Some(all_logged(&query, true)?.into_iter().map(|(power, ..)| if power { Logged::NotShutDown } else { Logged::Started }).collect())
}

/// The System log's events `query` finds: whether each is Kernel-Power's, its ID, when it was logged (milliseconds
/// since the Unix epoch), and its bug check code, where it has one.
fn logged_events(query: &str) -> Vec<LoggedEvent> {
    all_logged(query, false).unwrap_or_default()
}

type LoggedEvent = (bool, u32, u64, Option<u32>);

/// How long the log is waited on for its next entries.
const ANSWERED_WITHIN_MS: u32 = 5000;

/// The same, none where the log could not be read to its end, or (`whole`) one of them could not be.
fn all_logged(query: &str, whole: bool) -> Option<Vec<LoggedEvent>> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::EventLog::{
        EvtClose, EvtCreateRenderContext, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryForwardDirection, EvtRender, EvtRenderContextValues, EvtRenderEventValues,
        EvtVarTypeFileTime, EvtVarTypeString, EvtVarTypeUInt16, EvtVarTypeUInt32, EVT_HANDLE, EVT_VARIANT,
    };
    struct Handle(EVT_HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            let _ = unsafe { EvtClose(self.0) };
        }
    }
    let query = HSTRING::from(query);
    let Ok(results) = (unsafe { EvtQuery(None, windows::core::w!("System"), &query, EvtQueryChannelPath.0 | EvtQueryForwardDirection.0) }) else { return None };
    let results = Handle(results);
    let paths = [
        windows::core::w!("Event/System/Provider/@Name"),
        windows::core::w!("Event/System/EventID"),
        windows::core::w!("Event/System/TimeCreated/@SystemTime"),
        windows::core::w!("Event/EventData/Data[@Name='BugcheckCode']"),
    ];
    let Ok(context) = (unsafe { EvtCreateRenderContext(Some(&paths), EvtRenderContextValues.0) }) else { return None };
    let context = Handle(context);
    let mut found = Vec::new();
    loop {
        let mut events = [0isize; 16];
        let mut returned = 0u32;
        if let Err(error) = unsafe { EvtNext(results.0, &mut events, ANSWERED_WITHIN_MS, 0, &mut returned) } {
            if error.code() == windows::Win32::Foundation::ERROR_NO_MORE_ITEMS.to_hresult() {
                break;
            }
            return None;
        }
        for event in &events[..returned as usize] {
            let event = Handle(EVT_HANDLE(*event));
            // The values, and the strings they point to, rendered into one buffer.
            let mut buffer = vec![0u64; 512];
            let (mut used, mut count) = (0u32, 0u32);
            if unsafe { EvtRender(Some(context.0), event.0, EvtRenderEventValues.0, (buffer.len() * 8) as u32, Some(buffer.as_mut_ptr().cast()), &mut used, &mut count) }.is_err() || count < 4 {
                if whole {
                    return None;
                }
                continue;
            }
            let values = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<EVT_VARIANT>(), 4) };
            let provider = (values[0].Type == EvtVarTypeString.0 as u32).then(|| unsafe { PCWSTR(values[0].Anonymous.StringVal.0).to_string().unwrap_or_default() });
            let number = |value: &EVT_VARIANT| match value.Type {
                t if t == EvtVarTypeUInt16.0 as u32 => Some(unsafe { value.Anonymous.UInt16Val } as u32),
                t if t == EvtVarTypeUInt32.0 as u32 => Some(unsafe { value.Anonymous.UInt32Val }),
                _ => None,
            };
            let (Some(provider), Some(id)) = (provider, number(&values[1])) else {
                if whole {
                    return None;
                }
                continue;
            };
            if values[2].Type != EvtVarTypeFileTime.0 as u32 {
                if whole {
                    return None;
                }
                continue;
            }
            // FILETIME: 100 ns since 1601.
            let logged = (unsafe { values[2].Anonymous.FileTimeVal } / 10_000).saturating_sub(11_644_473_600_000);
            found.push((provider == "Microsoft-Windows-Kernel-Power", id, logged, number(&values[3])));
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn second(at: u32, temp: f32) -> Second {
        let mut values = [None; FIELDS];
        values[Field::CpuTemp as usize] = Some(temp);
        values[Field::GpuPower as usize] = Some(312.5);
        Second { at, interval_ms: 1000, cpu_limit: None, gpu_limit: Some(Limit::Power), values }
    }

    fn written(dir: &Path, seconds: Vec<Second>) {
        let file = opened(dir).unwrap();
        let (send, receive) = mpsc::channel();
        for second in seconds {
            send.send(second).unwrap();
        }
        drop(send);
        keep(file, receive);
    }

    /// A folder of its own for the test `name`, empty.
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = crate::test_path(&format!("history-test-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A second kept is a sample of what it kept, its card the PC's first not built into the CPU, and the sample after
    /// the last breaks every chart's line.
    #[test]
    fn a_second_kept_is_a_sample_for_the_charts_and_the_last_is_followed_by_a_break() {
        let mut info = crate::ui::view::tests::info();
        info.mem_total = 32 << 30;
        let card = info.gpus.iter().position(|gpu| !gpu.integrated).unwrap_or(0);
        let mut kept = second(1_765_000_000, 71.0);
        kept.values[Field::MemoryLoad as usize] = Some(50.0);
        kept.values[Field::NetDown as usize] = Some(2.0e6);
        let sample = sample_of(Some(&kept), 0, &info);
        assert_eq!(sample.t, 1_765_000_000_000);
        assert_eq!(sample.cpu_sensors.as_ref().and_then(|cpu| cpu.temp), Some(71.0));
        assert_eq!(sample.gpus.len(), info.gpus.len());
        assert_eq!(sample.gpus[card].power, Some(312.5));
        assert_eq!(sample.memory.used, 16 << 30);
        assert_eq!(sample.net_down, Some(2.0e6));
        let gap = sample_of(None, 5, &info);
        assert_eq!((gap.t, gap.cpu, gap.memory.used, gap.net_down, gap.cpu_sensors.is_none()), (5, None, 0, None, true));
        assert!(gap.gpus.iter().all(|gpu| gpu.power.is_none() && gpu.usage.is_none()));
    }

    /// Each reading has a key of its own, read back as itself, in the order of a slot.
    #[test]
    fn each_field_is_named_once() {
        for (at, field) in Field::ALL.into_iter().enumerate() {
            assert_eq!(field as usize, at);
            assert_eq!(Field::of_key(field.key()), Some(field));
        }
    }

    #[test]
    fn hardware_errors_are_told_by_their_part() {
        assert_eq!(hardware_error(18), Some((Part::Processor, true)));
        assert_eq!(hardware_error(19), Some((Part::Processor, false)));
        assert_eq!(hardware_error(47), Some((Part::Memory, false)));
        assert_eq!(hardware_error(17), Some((Part::Pcie, false)));
        assert_eq!(hardware_error(41), None);
    }

    /// The System log asked: what it has of the last week read without failing (none, on a PC that never stopped).
    #[test]
    fn the_system_log_is_read() {
        let (restarts, errors) = told_by_windows(Duration::from_secs(7 * 86_400));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        assert!(restarts.iter().map(|r| r.logged).chain(errors.iter().map(|e| e.logged)).all(|logged| logged <= now && logged + 8 * 86_400_000 > now));
        println!("{restarts:?} {errors:?}");
    }

    /// The log's last entry has a number, and no start of the system comes after it, though some do in all of the log.
    #[test]
    fn the_logs_last_entry_is_numbered() {
        let last = last_logged().expect("the System log is read");
        assert!(last > 0 && starts_since(last).is_some_and(|starts| starts.is_empty()));
        assert!(starts_since(0).is_some_and(|starts| starts.contains(&crate::guard::Logged::Started)));
    }

    #[test]
    fn the_seconds_written_are_read_back_in_order() {
        let dir = folder("order");
        let day = 1_765_000_000u32;
        written(dir.as_path(), vec![second(day + 2, 70.0), second(day, 60.0), second(day + 5, 90.0)]);
        let read = read_in(dir.as_path(), day, day + 10);
        assert_eq!(read, [second(day, 60.0), second(day + 2, 70.0), second(day + 5, 90.0)]);
        assert_eq!(read[0].get(Field::GpuPower), Some(312.5));
        assert_eq!(read[0].get(Field::CpuFan), None);
        assert_eq!(read_in(dir.as_path(), day + 1, day + 5), [second(day + 2, 70.0)]);
    }

    #[test]
    fn a_day_later_a_second_takes_its_slot_and_a_day_read_turns_over_in_the_file() {
        let dir = folder("day");
        let day = SECONDS * 20_000;
        // The last seconds of a day's slots and the first of the next: read as one run of time.
        written(dir.as_path(), vec![second(day - 2, 1.0), second(day - 1, 2.0), second(day, 3.0), second(day + 1, 4.0)]);
        assert_eq!(read_in(dir.as_path(), day - 2, day + 2).iter().map(|s| s.get(Field::CpuTemp).unwrap()).collect::<Vec<_>>(), [1.0, 2.0, 3.0, 4.0]);
        // A day on, the same second's slot holds the later reading: the earlier is gone.
        written(dir.as_path(), vec![second(day + SECONDS, 9.0)]);
        assert_eq!(read_in(dir.as_path(), day - 2, day + 2).len(), 3);
        assert_eq!(read_in(dir.as_path(), day + 1, day + SECONDS + 1).iter().map(|s| s.at).collect::<Vec<_>>(), [day + 1, day + SECONDS]);
    }

    #[test]
    fn a_torn_slot_is_passed_over_and_a_file_not_ours_begun_anew() {
        let dir = folder("torn");
        let day = 1_765_000_000u32;
        written(dir.as_path(), vec![second(day, 60.0), second(day + 1, 61.0)]);
        // Half the second slot written over, as the power went.
        let mut file = OpenOptions::new().write(true).open(dir.as_path().join(FILE)).unwrap();
        file.seek(SeekFrom::Start(offset(day + 1) + 10)).unwrap();
        file.write_all(&[0xAB; 20]).unwrap();
        drop(file);
        assert_eq!(read_in(dir.as_path(), day, day + 2), [second(day, 60.0)]);
        std::fs::write(dir.as_path().join(FILE), b"something else").unwrap();
        assert!(read_in(dir.as_path(), day, day + 2).is_empty());
        written(dir.as_path(), vec![second(day + 3, 50.0)]);
        assert_eq!(read_in(dir.as_path(), day, day + 5), [second(day + 3, 50.0)]);
    }
}
