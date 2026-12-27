//! The busiest programs of each five seconds of the last day, kept on disk beside the readings (see `history`) while
//! History records: what ran as a reading rose is there to look at on the history's page, and after the PC stopped.
//!
//! Each list of programs read (see `metrics::ProcessTable`) stands for the time since the one before: the five seconds
//! a list was read in are told by the lists read in them, each weighed by the time it stands for, a program missing
//! from a list (not among the busiest of any measure then) taken as having used no processor, disk or graphics then.
//! As the next five seconds' first list comes, the last five seconds' busiest are written, as many as `PROGRAMS`: the
//! busiest by processor first, then by graphics, disk and memory, each once, the rest by processor again.
//!
//! The file is laid out as `history`'s is: a slot for each five seconds of a day, written over a day later, each slot
//! saying itself what five seconds it holds and checked, flushed within a few seconds of a write.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::history::SECONDS;
use crate::reading::{ProcessSample, Sample};

const FILE: &str = "programs.bin";
/// What the file begins with: changed with its layout, a file of another begun anew.
const BEGINS: &[u8] = b"glance programs 1\n";
const HEAD: u64 = 32;
/// How long a slot's time is, seconds, and how many slots a day holds.
pub const PERIOD: u32 = 5;
const SLOTS: u32 = SECONDS / PERIOD;
/// The programs a slot holds at most, and the bytes of a name (UTF-8, cut at a character's end).
pub const PROGRAMS: usize = 10;
const NAME: usize = 40;
const PROGRAM: usize = NAME + 4 * 4;
/// Its time's first second, how many programs, three bytes unused, the programs, its check.
const SLOT: usize = 4 + 1 + 3 + PROGRAMS * PROGRAM + 4;
const FLUSHED_WITHIN: Duration = Duration::from_secs(5);
/// The longest a list is weighed as standing for: one read after a pause (Glance stopped, the PC asleep) stands for
/// no more than this before it.
const STANDS_FOR_AT_MOST: u64 = 30_000;

/// A program as busy as it was on average over a time.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub name: String,
    /// Percent of the whole machine.
    pub cpu: f32,
    /// Bytes.
    pub mem: f32,
    /// Bytes read and written a second.
    pub io: f32,
    /// Percent of its busiest graphics engine, where that was read.
    pub gpu: Option<f32>,
}

/// The busiest programs of the five seconds from `at` (seconds since the Unix epoch, a multiple of `PERIOD`).
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    pub at: u32,
    pub programs: Vec<Program>,
}

impl Moment {
    fn encoded(&self) -> Vec<u8> {
        let mut slot = vec![0u8; SLOT];
        slot[0..4].copy_from_slice(&self.at.to_le_bytes());
        slot[4] = self.programs.len().min(PROGRAMS) as u8;
        for (at, program) in self.programs.iter().take(PROGRAMS).enumerate() {
            let place = &mut slot[8 + at * PROGRAM..8 + (at + 1) * PROGRAM];
            let name = cut(&program.name, NAME);
            place[..name.len()].copy_from_slice(name.as_bytes());
            for (k, value) in [program.cpu, program.mem, program.io, program.gpu.unwrap_or(f32::NAN)].into_iter().enumerate() {
                place[NAME + k * 4..NAME + k * 4 + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        let check = checked(&slot[..SLOT - 4]);
        slot[SLOT - 4..].copy_from_slice(&check.to_le_bytes());
        slot
    }

    fn decoded(slot: &[u8]) -> Option<Moment> {
        if u32::from_le_bytes(slot[SLOT - 4..].try_into().unwrap()) != checked(&slot[..SLOT - 4]) {
            return None;
        }
        let at = u32::from_le_bytes(slot[0..4].try_into().unwrap());
        // (A slot never written: all of it nought, its check too.)
        if at == 0 || slot[4] as usize > PROGRAMS {
            return None;
        }
        let programs = (0..slot[4] as usize)
            .map(|at| {
                let place = &slot[8 + at * PROGRAM..8 + (at + 1) * PROGRAM];
                let name = &place[..NAME];
                let name = String::from_utf8_lossy(&name[..name.iter().position(|byte| *byte == 0).unwrap_or(NAME)]).into_owned();
                let value = |k: usize| f32::from_le_bytes(place[NAME + k * 4..NAME + k * 4 + 4].try_into().unwrap());
                Program { name, cpu: value(0), mem: value(1), io: value(2), gpu: Some(value(3)).filter(|gpu| !gpu.is_nan()) }
            })
            .collect();
        Some(Moment { at, programs })
    }
}

/// As much of `name` as fits `bytes`, cut where a character ends.
fn cut(name: &str, bytes: usize) -> &str {
    let mut end = name.len().min(bytes);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// FNV-1a.
fn checked(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |hash, byte| (hash ^ *byte as u32).wrapping_mul(0x0100_0193))
}

fn offset(at: u32) -> u64 {
    HEAD + ((at / PERIOD) % SLOTS) as u64 * SLOT as u64
}

/// The file, opened to be written: begun anew where it is not one of this layout's. One that cannot be read now is left
/// as it is: what it holds is not known.
fn opened(dir: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(FILE))?;
    let mut head = vec![0u8; BEGINS.len()];
    let whole = HEAD + SLOTS as u64 * SLOT as u64;
    let begun = match file.read_exact(&mut head) {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => false,
        Err(error) => return Err(error),
    };
    let ours = begun && head == BEGINS && file.metadata()?.len() == whole;
    if !ours {
        file.set_len(0)?;
        file.set_len(whole)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(BEGINS)?;
        file.sync_all()?;
    }
    Ok(file)
}

/// Writes each moment sent, flushing the file within `FLUSHED_WITHIN` of a write, till nothing more can be sent.
fn keep(mut file: File, moments: Receiver<Moment>) {
    let mut unflushed: Option<Instant> = None;
    loop {
        let wait = unflushed.map_or(Duration::from_secs(3600), |since| FLUSHED_WITHIN.saturating_sub(since.elapsed()));
        match moments.recv_timeout(wait) {
            Ok(moment) => {
                let written = file.seek(SeekFrom::Start(offset(moment.at))).and_then(|_| file.write_all(&moment.encoded()));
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

/// Keeps what is sent (see `keep`) once the file can be opened, tried with each sent: one sent before that is not kept.
fn opened_then_keep(moments: Receiver<Moment>) {
    let mut said = false;
    let file = loop {
        match opened(&crate::settings::local_dir()) {
            Ok(file) => break file,
            Err(error) if !said => {
                crate::journal::note(format!("busiest: the programs kept cannot be opened yet: {error}"));
                said = true;
            }
            Err(_) => {}
        }
        if moments.recv().is_err() {
            return;
        }
    };
    keep(file, moments);
}

/// Where each five seconds' busiest are sent to be written.
static KEPT: LazyLock<Mutex<Option<Sender<Moment>>>> = LazyLock::new(|| {
    let (send, moments) = mpsc::channel();
    std::thread::Builder::new().name("glance: programs kept".into()).spawn(move || opened_then_keep(moments)).expect("a thread started");
    Mutex::new(Some(send))
});

/// What a program used over the lists of a slot's time so far, each value times the milliseconds its list stands for.
#[derive(Default)]
struct Used {
    cpu: f64,
    io: f64,
    gpu: f64,
    gpu_for: f64,
    mem: f64,
    mem_for: f64,
}

/// The lists of the five seconds being gathered: which (their first second), when the last list taken was read
/// (milliseconds since the Unix epoch), what each program used, and how long the lists stand for together.
#[derive(Default)]
pub struct Gathering {
    slot: u32,
    last_t: u64,
    used: HashMap<String, Used>,
    stands_for: f64,
    /// A process of each program gathered (see `ProcessSample::pid`).
    pids: HashMap<String, u32>,
}

impl Gathering {
    /// The list of `programs` read at `t` (milliseconds since the Unix epoch) taken, where it was read afresh: what the
    /// five seconds before gathered, where this one is of the next, given back.
    pub fn take(&mut self, programs: &[ProcessSample], t: u64) -> Option<Moment> {
        if t == 0 || t <= self.last_t {
            return None;
        }
        // (The first list read stands for a second: there is none before it to tell.)
        let stands_for = if self.last_t == 0 { 1000 } else { (t - self.last_t).min(STANDS_FOR_AT_MOST) } as f64;
        self.last_t = t;
        let slot = (t / 1000) as u32 / PERIOD * PERIOD;
        let done = (slot != self.slot).then(|| self.finished()).flatten();
        self.slot = slot;
        for program in programs {
            self.pids.insert(program.name.clone(), program.pid);
            let used = self.used.entry(program.name.clone()).or_default();
            used.cpu += program.cpu as f64 * stands_for;
            used.io += program.io * stands_for;
            used.mem += program.mem as f64 * stands_for;
            used.mem_for += stands_for;
            if let Some(gpu) = program.gpu {
                used.gpu += gpu as f64 * stands_for;
                used.gpu_for += stands_for;
            }
        }
        self.stands_for += stands_for;
        done
    }

    /// The busiest of what was gathered, and the gathering begun again.
    fn finished(&mut self) -> Option<Moment> {
        let used = std::mem::take(&mut self.used);
        let stands_for = std::mem::take(&mut self.stands_for);
        let pids = std::mem::take(&mut self.pids);
        if used.is_empty() || stands_for <= 0.0 {
            return None;
        }
        let programs: Vec<Program> = used
            .into_iter()
            .map(|(name, used)| Program {
                name,
                cpu: (used.cpu / stands_for) as f32,
                mem: (used.mem / used.mem_for.max(1.0)) as f32,
                io: (used.io / stands_for) as f32,
                gpu: (used.gpu_for > 0.0).then(|| (used.gpu / stands_for) as f32),
            })
            .collect();
        let programs = busiest(programs);
        learn(&programs, &pids);
        Some(Moment { at: self.slot, programs })
    }
}

/// The file where each program among the busiest is on the disk, by its name (see `path_of`).
const PATHS: &str = "program-paths.json";

/// Where each program among the busiest is on the disk, by its name, as it was found while it ran: read from the file
/// the first time asked.
static PATHS_KNOWN: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| {
    let read = std::fs::read(crate::settings::local_dir().join(PATHS)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Mutex::new(read.unwrap_or_default())
});

/// Where the program `name` among the busiest is on the disk, as it was found while it ran (none: not found, a
/// system process): its picture is drawn beside it, also after it has ended.
pub fn path_of(name: &str) -> Option<String> {
    PATHS_KNOWN.lock().unwrap().get(name).cloned()
}

/// Where each of `programs` not yet known is on the disk, read from its process in `pids` (not opened: see
/// `ports::path_of`), kept, and the file written anew where any was found.
fn learn(programs: &[Program], pids: &HashMap<String, u32>) {
    let mut known = PATHS_KNOWN.lock().unwrap();
    let mut found = false;
    for program in programs {
        if !known.contains_key(&program.name) {
            if let Some(path) = pids.get(&program.name).and_then(|pid| crate::ports::path_of(*pid)) {
                known.insert(program.name.clone(), path);
                found = true;
            }
        }
        // (Its picture asked for as it is among the busiest, not first as the table shows it: made by then, it does not
        // come in after the row.)
        if let Some(path) = known.get(&program.name) {
            let _ = crate::station::thumbs::icon(std::path::Path::new(path), crate::ui::view::APP_PIXELS);
        }
    }
    if found {
        // (Written whole beside it, then put in its place: a file cut short as the PC stopped is never read.)
        let dir = crate::settings::local_dir();
        let Ok(bytes) = serde_json::to_vec(&*known) else { return };
        let fresh = dir.join(format!("{PATHS}.new"));
        if std::fs::write(&fresh, bytes).is_ok() {
            let _ = std::fs::rename(&fresh, dir.join(PATHS));
        }
    }
}

/// The `PROGRAMS` busiest of `programs`: the six busiest by processor, the two by graphics, the one by disk and the one
/// by memory, each once, the rest by processor again, in order of processor.
pub fn busiest(mut programs: Vec<Program>) -> Vec<Program> {
    let by_cpu = |a: &Program, b: &Program| b.cpu.total_cmp(&a.cpu).then_with(|| a.name.cmp(&b.name));
    let mut chosen: Vec<Program> = Vec::new();
    let choose = |programs: &mut Vec<Program>, order: &dyn Fn(&Program, &Program) -> std::cmp::Ordering, count: usize, chosen: &mut Vec<Program>| {
        programs.sort_by(order);
        let take = count.min(programs.len());
        chosen.extend(programs.drain(..take));
    };
    choose(&mut programs, &by_cpu, 6, &mut chosen);
    choose(&mut programs, &|a, b| b.gpu.unwrap_or(-1.0).total_cmp(&a.gpu.unwrap_or(-1.0)), 2, &mut chosen);
    choose(&mut programs, &|a, b| b.io.total_cmp(&a.io), 1, &mut chosen);
    choose(&mut programs, &|a, b| b.mem.total_cmp(&a.mem), 1, &mut chosen);
    let left = PROGRAMS.saturating_sub(chosen.len());
    choose(&mut programs, &by_cpu, left, &mut chosen);
    chosen.truncate(PROGRAMS);
    chosen.sort_by(by_cpu);
    chosen
}

static GATHERING: LazyLock<Mutex<Gathering>> = LazyLock::new(|| Mutex::new(Gathering::default()));

/// `sample`'s programs taken in, the five seconds before written once they are over.
pub fn sampled(sample: &Sample) {
    let Some(moment) = GATHERING.lock().unwrap().take(&sample.processes, sample.processes_t) else { return };
    if let Some(kept) = KEPT.lock().unwrap().as_ref() {
        let _ = kept.send(moment);
    }
}

/// The five seconds' busiest kept from `from` till before `to` (seconds since the Unix epoch), in order: none of more
/// than a day ago.
pub fn read(from: u32, to: u32) -> Vec<Moment> {
    read_in(&crate::settings::local_dir(), from, to)
}

fn read_in(dir: &Path, from: u32, to: u32) -> Vec<Moment> {
    let Ok(mut file) = File::open(dir.join(FILE)) else { return Vec::new() };
    let mut head = vec![0u8; BEGINS.len()];
    if file.read_exact(&mut head).is_err() || head != BEGINS {
        return Vec::new();
    }
    let from = from.max(to.saturating_sub(SECONDS)) / PERIOD * PERIOD;
    let mut moments = Vec::new();
    // The slots from `from`'s to `to`'s, in at most two runs (the second where the day turns over in the file).
    let mut at = from;
    while at < to {
        let run = ((to - at).div_ceil(PERIOD)).min(SLOTS - (at / PERIOD) % SLOTS);
        let mut bytes = vec![0u8; run as usize * SLOT];
        if file.seek(SeekFrom::Start(offset(at))).and_then(|_| file.read_exact(&mut bytes)).is_err() {
            break;
        }
        moments.extend(bytes.chunks_exact(SLOT).filter_map(Moment::decoded).filter(|moment| (from..to).contains(&moment.at)));
        at += run * PERIOD;
    }
    moments.sort_by_key(|moment| moment.at);
    moments
}

/// What each program used on average over `moments` (each five seconds alike, a program not among one's busiest taken
/// as having used no processor, disk or graphics then, its memory the mean of where it was), the `PROGRAMS` busiest.
pub fn over(moments: &[Moment]) -> Vec<Program> {
    if moments.is_empty() {
        return Vec::new();
    }
    let mut used: HashMap<&str, Used> = HashMap::new();
    for moment in moments {
        for program in &moment.programs {
            let used = used.entry(&program.name).or_default();
            used.cpu += program.cpu as f64;
            used.io += program.io as f64;
            used.mem += program.mem as f64;
            used.mem_for += 1.0;
            if let Some(gpu) = program.gpu {
                used.gpu += gpu as f64;
                used.gpu_for += 1.0;
            }
        }
    }
    let count = moments.len() as f64;
    busiest(
        used.into_iter()
            .map(|(name, used)| Program {
                name: name.to_string(),
                cpu: (used.cpu / count) as f32,
                mem: (used.mem / used.mem_for.max(1.0)) as f32,
                io: (used.io / count) as f32,
                gpu: (used.gpu_for > 0.0).then(|| (used.gpu / count) as f32),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str, cpu: f32) -> Program {
        Program { name: name.into(), cpu, mem: 1e8, io: 0.0, gpu: None }
    }

    #[test]
    fn a_slot_is_written_and_read_back() {
        let moment = Moment { at: 1_800_000_005, programs: vec![Program { name: "一个很长的程序名字一个很长的程序名字.exe".into(), cpu: 12.5, mem: 3e9, io: 1e6, gpu: Some(40.0) }, program("b", 1.0)] };
        let back = Moment::decoded(&moment.encoded()).unwrap();
        assert_eq!(back.at, moment.at);
        assert_eq!(back.programs[1], moment.programs[1]);
        // (A name too long cut where a character ends.)
        assert!(back.programs[0].name.len() <= NAME && moment.programs[0].name.starts_with(&back.programs[0].name));
        assert_eq!(back.programs[0].gpu, Some(40.0));
        let mut torn = moment.encoded();
        torn[10] ^= 1;
        assert_eq!(Moment::decoded(&torn), None);
        assert_eq!(Moment::decoded(&[0u8; SLOT]), None);
    }

    #[test]
    fn a_day_is_kept_and_read_in_order() {
        let dir = crate::test_path("busiest");
        let _ = std::fs::remove_dir_all(&dir);
        let mut file = opened(&dir).unwrap();
        let start = 1_800_000_000 / PERIOD * PERIOD;
        for at in (start..start + SECONDS + 60).step_by(PERIOD as usize * 700) {
            file.seek(SeekFrom::Start(offset(at))).unwrap();
            file.write_all(&Moment { at, programs: vec![program("a", 1.0)] }.encoded()).unwrap();
        }
        let end = start + SECONDS + 60;
        let read = read_in(&dir, 0, end);
        assert!(!read.is_empty());
        assert!(read.windows(2).all(|pair| pair[0].at < pair[1].at));
        assert!(read.iter().all(|moment| moment.at + SECONDS >= end));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lists_of_five_seconds_are_weighed_by_what_they_stand_for() {
        let list = |cpu: f32| vec![ProcessSample { name: "a".into(), pid: 0, cpu, mem: 100, io: 0.0, gpu: None }];
        let mut gathering = Gathering::default();
        assert_eq!(gathering.take(&list(10.0), 1_800_000_000_000), None);
        // (The same list again, not read afresh: not taken twice.)
        assert_eq!(gathering.take(&list(10.0), 1_800_000_000_000), None);
        assert_eq!(gathering.take(&list(50.0), 1_800_000_004_000), None);
        let done = gathering.take(&list(0.0), 1_800_000_005_000).unwrap();
        assert_eq!(done.at, 1_800_000_000);
        // (Ten for a second, fifty for four.)
        assert!((done.programs[0].cpu - 42.0).abs() < 1e-3);
    }

    #[test]
    fn each_measures_busiest_is_kept() {
        let mut programs: Vec<Program> = (0..20).map(|at| program(&format!("p{at:02}"), 20.0 - at as f32)).collect();
        programs[15].gpu = Some(90.0);
        programs[16].io = 5e7;
        programs[17].mem = 9e9;
        let kept = busiest(programs);
        assert_eq!(kept.len(), PROGRAMS);
        for name in ["p00", "p05", "p15", "p16", "p17"] {
            assert!(kept.iter().any(|program| program.name == name), "{name}");
        }
        assert!(kept.windows(2).all(|pair| pair[0].cpu >= pair[1].cpu));
    }

    /// A file whose beginning another program keeps from being read is not begun anew: what it holds is there after.
    #[test]
    fn the_programs_held_by_another_program_is_left_as_it_is() {
        let dir = crate::test_path("the_programs_held");
        let mut file = opened(&dir).unwrap();
        file.seek(SeekFrom::Start(HEAD)).unwrap();
        file.write_all(b"kept").unwrap();
        let held = File::open(dir.join(FILE)).unwrap();
        held.lock().unwrap();
        let again = opened(&dir);
        held.unlock().unwrap();
        assert!(again.is_err());
        assert!(std::fs::read(dir.join(FILE)).unwrap()[HEAD as usize..].starts_with(b"kept"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
