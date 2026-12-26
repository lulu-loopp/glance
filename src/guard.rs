//! The hardware looked at a step at a time, each written down before it is begun and struck out once it is over: where
//! the PC froze in one and was held off by its button (some boards' firmware uses the bus a sensor is on, and a
//! transfer that meets one of its own may stop the whole machine), the next start finds the step still written down,
//! does without it from then on, and tells the user, who may have it tried again (see `try_again`). Without this,
//! every start froze the PC the same way, and no report could be sent from it.
//!
//! A step left written down is not yet a frozen PC: the sensors may have been ended in it, or Windows shut down. It is
//! one where Windows says so itself: its log, after the system's start (Kernel-General's event 12) the step was begun
//! in, has the next one followed by Kernel-Power's event 41, "the system has rebooted without cleanly shutting down
//! first". The start is known by when it was logged, and what follows by its place in the log: the last entries before
//! the power went are lost, their numbers given again to those of the next start (seen on a VM whose power was cut),
//! and the clock may be set anew as a PC starts. Where the log cannot be read, what is written down stays till it can.
//!
//! Kept in `HKLM\SOFTWARE\Glance`, which only an administrator writes (it says what the elevated sensors do), each
//! change on the disk before the hardware is touched. Each process writes its steps under names of its own: another
//! user's Glance, or another started beside it, leaves those of one still running alone. Without those rights nothing
//! is written, and what is done without is done without all the same.

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::ui::text::Lang;

/// A part of the hardware looked at, each on its own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, serde::Serialize, serde::Deserialize)]
pub enum Step {
    /// PawnIO, the driver most others are read through, installed.
    Driver,
    Cpu,
    Board,
    Memory,
    Fans,
    /// A GPU looked for through its maker's library.
    Gpus,
    /// OpenRGB run with an administrator's rights, which looks at the memory's bus itself: for `PROVEN_AFTER`.
    Lights,
    /// All of them read again and again: for `PROVEN_AFTER` since the last was opened.
    Readings,
}

/// Those read that can be done without, each by itself.
const PARTS: [Step; 5] = [Step::Cpu, Step::Board, Step::Memory, Step::Fans, Step::Gpus];
const ALL: [Step; 8] = [Step::Driver, Step::Cpu, Step::Board, Step::Memory, Step::Fans, Step::Gpus, Step::Lights, Step::Readings];

/// How long (in time awake) the readings go on before they are taken to do the PC no harm.
pub const PROVEN_AFTER: Duration = Duration::from_secs(60);

impl Step {
    /// The name it is kept by.
    fn key(self) -> &'static str {
        match self {
            Step::Driver => "Driver",
            Step::Cpu => "Cpu",
            Step::Board => "Board",
            Step::Memory => "Memory",
            Step::Fans => "Fans",
            Step::Gpus => "Gpus",
            Step::Lights => "Lights",
            Step::Readings => "Readings",
        }
    }

    fn of_key(key: &str) -> Option<Step> {
        ALL.into_iter().find(|step| step.key() == key)
    }

    /// What is done without where it is stopped, as the user is told.
    fn name(self, lang: Lang) -> &'static str {
        match self {
            Step::Cpu => lang.pick("CPU 温度与功耗", "CPU temperature and power"),
            Step::Board => lang.pick("主板温度与风扇", "motherboard temperatures and fans"),
            Step::Memory => lang.pick("内存条温度", "memory module temperatures"),
            Step::Fans => lang.pick("笔记本风扇", "laptop fans"),
            Step::Gpus => lang.pick("显卡温度与功耗", "graphics card temperature and power"),
            Step::Lights => lang.pick("内存灯光控制", "memory lighting"),
            Step::Driver | Step::Readings => lang.pick("硬件传感器", "hardware sensors"),
        }
    }

    /// Whether it lasts only as long as what it looks at takes: the PC went down in it, not merely while it went on.
    fn brief(self) -> bool {
        !matches!(self, Step::Lights | Step::Readings)
    }
}

/// `steps` as the user is told of them, all that are read in a few words.
pub fn named(steps: &[Step], lang: Lang) -> String {
    let mut names = Vec::new();
    let all = PARTS.iter().all(|part| steps.contains(part));
    if all {
        names.push(lang.pick("温度、功耗与风扇转速", "temperatures, power and fan speeds"));
    }
    names.extend(steps.iter().filter(|step| !all || !PARTS.contains(step)).map(|step| step.name(lang)));
    names.join(lang.pick("、", ", "))
}

/// What a report says of a part not looked at for this.
pub const STOPPED: &str = "not looked at: the PC stopped responding as it last was";

/// What is done without for a PC that went down with `steps` under way: those that last only as long as what they look
/// at takes, where there are any (each that part, or with the driver every part it reads), else all that was going on.
fn stopped_by(steps: &BTreeSet<Step>) -> BTreeSet<Step> {
    let brief = steps.iter().any(|step| step.brief());
    let mut stopped = BTreeSet::new();
    for step in steps.iter().filter(|step| step.brief() || !brief) {
        match step {
            Step::Driver | Step::Readings => stopped.extend(PARTS),
            part => _ = stopped.insert(*part),
        }
    }
    stopped
}

/// What became of the PC since its start logged at `start`, by its `log` (oldest first): whether it went down before
/// its next one, none where there is none since.
fn went_down(log: &[Logged], start: u64) -> Option<bool> {
    let starts = |event: &Logged| match event {
        Logged::Started(at) => Some(*at),
        Logged::NotShutDown => None,
    };
    // (That start gone from the log, or not in it as it was: the next is the first logged later.)
    let next = match log.iter().position(|event| starts(event) == Some(start)) {
        Some(its) => its + 1 + log[its + 1..].iter().position(|event| starts(event).is_some())?,
        None => log.iter().position(|event| starts(event).is_some_and(|at| at > start))?,
    };
    Some(log.get(next + 1) == Some(&Logged::NotShutDown))
}

/// The system's start this is, by its `log`: 0 where it is no longer in it (every start since is then after it).
fn this_start(log: &[Logged]) -> u64 {
    log.iter().rev().find_map(|event| match event {
        Logged::Started(at) => Some(*at),
        Logged::NotShutDown => None,
    }).unwrap_or(0)
}

/// What Windows' log says of the system's starts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Logged {
    /// Kernel-General's event 12: the system started, and when that was logged.
    Started(u64),
    /// Kernel-Power's event 41: it had not been shut down.
    NotShutDown,
}

/// A step written down.
#[derive(Clone, PartialEq, Debug)]
struct Begun {
    /// The name it is written under: the step's, and whose it is.
    name: String,
    step: Step,
    /// The system's start it was begun in (see `this_start`).
    at: u64,
    /// Whether the process that wrote it runs still (of this start of the system).
    running: bool,
}

/// Where the steps are kept.
trait Kept: Send {
    fn begun(&self) -> Vec<Begun>;
    /// `step` of this process written down as begun in the system's start `start`, on the disk as this returns.
    fn write(&mut self, step: Step, start: u64);
    /// `step` of this process struck out.
    fn strike(&mut self, step: Step);
    /// Those written under `names` struck out.
    fn strike_all(&mut self, names: &[String]);
    fn stopped(&self) -> BTreeSet<Step>;
    /// Whether what is stopped is yet to be told to the user.
    fn untold(&self) -> bool;
    /// `steps` done without from now on, told or not: whether that is on the disk.
    fn stop(&mut self, steps: &BTreeSet<Step>, untold: bool) -> bool;
}

/// The steps, as kept, and those done without.
struct Guard<K> {
    kept: K,
    /// The system's start this is (none: the log cannot be read, and nothing is written down, as nothing could be told
    /// from it).
    start: Option<u64>,
    stopped: BTreeSet<Step>,
    /// Whether the user is yet to be told of them.
    untold: bool,
    /// Those of this process under way.
    ours: BTreeSet<Step>,
}

impl<K: Kept> Guard<K> {
    /// What is kept read, and the steps left begun settled: those the PC went down in done without from now on, by
    /// Windows' `log` (none: it cannot be read now). Also those found so.
    fn open(mut kept: K, log: Option<Vec<Logged>>) -> (Self, BTreeSet<Step>) {
        // (By the start they were begun in: each time the PC went down is of its own.)
        let mut found = std::collections::BTreeMap::<u64, BTreeSet<Step>>::new();
        let mut over = Vec::new();
        for begun in kept.begun() {
            let Some(log) = &log else { break };
            match went_down(log, begun.at) {
                Some(true) => _ = found.entry(begun.at).or_default().insert(begun.step),
                None if begun.running => continue,
                Some(false) | None => {}
            }
            over.push(begun.name);
        }
        // (Read after what is begun: another Glance starting now strikes out only what it has kept as stopped.)
        let mut stopped = kept.stopped();
        let mut untold = !stopped.is_empty() && kept.untold();
        let mut settled = true;
        if !found.is_empty() {
            found.values().for_each(|steps| stopped.extend(stopped_by(steps)));
            untold = true;
            settled = kept.stop(&stopped, true);
        }
        // (Not kept as stopped, they are left for the next start to find.)
        if settled {
            kept.strike_all(&over);
        }
        (Guard { kept, start: log.as_deref().map(this_start), stopped, untold, ours: BTreeSet::new() }, found.into_values().flatten().collect())
    }

    fn may(&self, step: Step) -> bool {
        match step {
            Step::Driver => !PARTS.iter().all(|part| self.stopped.contains(part)),
            step => !self.stopped.contains(&step),
        }
    }

    fn begin(&mut self, step: Step) -> bool {
        if !self.may(step) {
            return false;
        }
        if let Some(start) = self.start.filter(|_| self.ours.insert(step)) {
            self.kept.write(step, start);
        }
        true
    }

    fn end(&mut self, step: Step) {
        if self.ours.remove(&step) && self.start.is_some() {
            self.kept.strike(step);
        }
    }

    fn told(&mut self) {
        if std::mem::take(&mut self.untold) {
            self.kept.stop(&self.stopped, false);
        }
    }

    fn try_again(&mut self) {
        self.stopped.clear();
        self.untold = false;
        self.kept.stop(&self.stopped, false);
    }
}

/// What is kept in the registry (see the module's words).
struct Registry {
    begun: Option<registry::Key>,
    stopped: Option<registry::Key>,
    /// Whose this process's steps are, after each's name.
    own: String,
}

/// The value that says what is stopped is yet to be told.
const UNTOLD: &str = "Untold";

/// Whose a step is: the process `pid` begun at `began`.
fn whose(pid: u32, began: u64) -> String {
    format!(":{pid}:{began}")
}

impl Registry {
    fn open(elevated: bool) -> Registry {
        let open = |path| if elevated { registry::Key::made(path) } else { registry::Key::read(path) };
        let pid = std::process::id();
        Registry { begun: open(registry::BEGUN), stopped: open(registry::STOPPED), own: whose(pid, registry::began(pid).unwrap_or_default()) }
    }

    fn put(&self, name: &str, number: Option<u64>) {
        if let Some(key) = &self.begun {
            key.put(name, number);
            key.on_the_disk();
        }
    }
}

impl Kept for Registry {
    fn begun(&self) -> Vec<Begun> {
        let read = |(name, at): (String, u64)| {
            let mut parts = name.split(':');
            let step = Step::of_key(parts.next()?)?;
            let whose = parts.next().and_then(|pid| pid.parse().ok()).zip(parts.next().and_then(|began| began.parse::<u64>().ok()));
            Some(Begun { step, at, running: whose.is_some_and(|(pid, began)| registry::began(pid) == Some(began)), name })
        };
        self.begun.as_ref().map(registry::Key::numbers).unwrap_or_default().into_iter().filter_map(read).collect()
    }

    fn write(&mut self, step: Step, start: u64) {
        self.put(&format!("{}{}", step.key(), self.own), Some(start));
    }

    fn strike(&mut self, step: Step) {
        self.put(&format!("{}{}", step.key(), self.own), None);
    }

    fn strike_all(&mut self, names: &[String]) {
        if let Some(key) = self.begun.as_ref().filter(|_| !names.is_empty()) {
            names.iter().for_each(|name| _ = key.put(name, None));
            key.on_the_disk();
        }
    }

    fn stopped(&self) -> BTreeSet<Step> {
        self.stopped.as_ref().map(registry::Key::numbers).unwrap_or_default().into_iter().filter_map(|(name, _)| Step::of_key(&name)).collect()
    }

    fn untold(&self) -> bool {
        self.stopped.as_ref().map(registry::Key::numbers).unwrap_or_default().iter().any(|(name, _)| name == UNTOLD)
    }

    fn stop(&mut self, steps: &BTreeSet<Step>, untold: bool) -> bool {
        let Some(key) = &self.stopped else { return false };
        let put = ALL.into_iter().map(|step| key.put(step.key(), steps.contains(&step).then_some(1))).fold(true, |all, put| all && put);
        key.put(UNTOLD, untold.then_some(1)) && put && key.on_the_disk()
    }
}

mod registry {
    use windows::core::{w, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, FILETIME};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumValueW, RegFlushKey, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_QWORD,
    };
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

    pub const BEGUN: PCWSTR = w!(r"SOFTWARE\Glance\Begun");
    pub const STOPPED: PCWSTR = w!(r"SOFTWARE\Glance\Stopped");

    /// When the process `pid` began, while it runs.
    pub fn began(pid: u32) -> Option<u64> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid).ok()?;
            let (mut began, mut unused) = (FILETIME::default(), [FILETIME::default(); 3]);
            let [ended, kernel, user] = &mut unused;
            let told = GetProcessTimes(process, &mut began, ended, kernel, user).is_ok() && WaitForSingleObject(process, 0) == windows::Win32::Foundation::WAIT_TIMEOUT;
            let _ = CloseHandle(process);
            told.then_some((began.dwHighDateTime as u64) << 32 | began.dwLowDateTime as u64)
        }
    }

    /// A key of numbers by name.
    pub struct Key(HKEY);

    // (A handle to a key is any thread's.)
    unsafe impl Send for Key {}

    impl Key {
        /// Open to be written too, made where it is not there: none without an administrator's rights.
        pub fn made(path: PCWSTR) -> Option<Key> {
            let mut key = HKEY::default();
            let made = unsafe { RegCreateKeyExW(HKEY_LOCAL_MACHINE, path, None, None, REG_OPTION_NON_VOLATILE, KEY_READ | KEY_WRITE, None, &mut key, None) };
            made.is_ok().then_some(Key(key))
        }

        /// Open to be read alone.
        pub fn read(path: PCWSTR) -> Option<Key> {
            let mut key = HKEY::default();
            unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path, None, KEY_READ, &mut key) }.is_ok().then_some(Key(key))
        }

        pub fn numbers(&self) -> Vec<(String, u64)> {
            let mut found = Vec::new();
            for index in 0.. {
                let mut name = [0u16; 64];
                let (mut length, mut kind, mut data, mut size) = (name.len() as u32, 0u32, [0u8; 8], 8u32);
                let read = unsafe { RegEnumValueW(self.0, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)) };
                match read {
                    ERROR_SUCCESS if kind == REG_QWORD.0 => found.push((String::from_utf16_lossy(&name[..length as usize]), u64::from_le_bytes(data))),
                    // (Not one of ours: too long, or of another kind.)
                    ERROR_SUCCESS | ERROR_MORE_DATA => {}
                    _ => break,
                }
            }
            found
        }

        /// `number` kept as `name`, or none: whether it is so now.
        pub fn put(&self, name: &str, number: Option<u64>) -> bool {
            let name = HSTRING::from(name);
            match number {
                Some(number) => unsafe { RegSetValueExW(self.0, &name, None, REG_QWORD, Some(&number.to_le_bytes())) }.is_ok(),
                None => matches!(unsafe { RegDeleteValueW(self.0, &name) }, ERROR_SUCCESS | ERROR_FILE_NOT_FOUND),
            }
        }

        pub fn on_the_disk(&self) -> bool {
            unsafe { RegFlushKey(self.0) }.is_ok()
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

static GUARD: OnceLock<Mutex<Guard<Registry>>> = OnceLock::new();

/// This process's guard, what it finds left begun settled as it is first asked for. None in tests, which keep nothing
/// of the user's.
fn guard() -> Option<&'static Mutex<Guard<Registry>>> {
    if cfg!(test) {
        return None;
    }
    Some(GUARD.get_or_init(|| {
        let kept = Registry::open(crate::elevation::is_elevated());
        let (guard, found) = Guard::open(kept, crate::history::starts_logged());
        if !found.is_empty() {
            let keys = |steps: &BTreeSet<Step>| steps.iter().map(|step| step.key()).collect::<Vec<_>>().join(", ");
            crate::journal::note(format!("sensors: the PC went down without shutting down in {}; done without from now on: {}", keys(&found), keys(&guard.stopped)));
        }
        Mutex::new(guard)
    }))
}

/// Whether `step` may be done, or is to be done without.
pub fn may(step: Step) -> bool {
    guard().is_none_or(|guard| guard.lock().unwrap().may(step))
}

/// `step` begun: written down till `end` (once, though begun again before). Whether it may be done.
pub fn begin(step: Step) -> bool {
    guard().is_none_or(|guard| guard.lock().unwrap().begin(step))
}

/// `step` over, the PC none the worse.
pub fn end(step: Step) {
    if let Some(guard) = guard() {
        guard.lock().unwrap().end(step);
    }
}

/// What `look` finds, written down as `step` meanwhile; none where that is to be done without.
pub fn look<T>(step: Step, look: impl FnOnce() -> T) -> Option<T> {
    begin(step).then(|| {
        let found = look();
        end(step);
        found
    })
}

/// This process ending of itself, whatever it had under way: nothing of it is left written down.
pub fn leave() {
    // (Where it never looked at anything, nothing is.)
    if let Some(guard) = GUARD.get() {
        let mut guard = guard.lock().unwrap();
        for step in ALL {
            guard.end(step);
        }
    }
}

/// The parts done without, and whether the user is yet to be told (see `told`).
pub fn stopped() -> (Vec<Step>, bool) {
    guard().map_or_else(Default::default, |guard| {
        let guard = guard.lock().unwrap();
        (guard.stopped.iter().copied().collect(), guard.untold)
    })
}

/// The user told of what is done without.
pub fn told() {
    if let Some(guard) = guard() {
        guard.lock().unwrap().told();
    }
}

/// None done without any more, the user having asked: each tried again, and guarded as before.
pub fn try_again() {
    if let Some(guard) = guard() {
        guard.lock().unwrap().try_again();
        crate::journal::note("sensors: what was done without is tried again, as the user asked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use Logged::{NotShutDown, Started};

    /// The first start, and it with the PC gone down before the next, or shut down.
    const FIRST: &[Logged] = &[Started(1)];
    const WENT_DOWN: &[Logged] = &[Started(1), Started(2), NotShutDown];
    const SHUT_DOWN: &[Logged] = &[Started(1), Started(2)];

    #[derive(Default)]
    struct Disk {
        begun: Vec<Begun>,
        stopped: BTreeSet<Step>,
        untold: bool,
        /// Whether nothing more can be kept as stopped.
        full: bool,
    }

    /// `Disk` as the process named so has it.
    #[derive(Clone)]
    struct As(&'static str, Arc<Mutex<Disk>>);

    impl Kept for As {
        fn begun(&self) -> Vec<Begun> {
            self.1.lock().unwrap().begun.clone()
        }
        fn write(&mut self, step: Step, start: u64) {
            self.1.lock().unwrap().begun.push(Begun { name: format!("{}:{}", step.key(), self.0), step, at: start, running: true });
        }
        fn strike(&mut self, step: Step) {
            self.strike_all(&[format!("{}:{}", step.key(), self.0)]);
        }
        fn strike_all(&mut self, names: &[String]) {
            self.1.lock().unwrap().begun.retain(|begun| !names.contains(&begun.name));
        }
        fn stopped(&self) -> BTreeSet<Step> {
            self.1.lock().unwrap().stopped.clone()
        }
        fn untold(&self) -> bool {
            self.1.lock().unwrap().untold
        }
        fn stop(&mut self, steps: &BTreeSet<Step>, untold: bool) -> bool {
            let mut disk = self.1.lock().unwrap();
            if disk.full {
                return false;
            }
            (disk.stopped, disk.untold) = (steps.clone(), untold);
            true
        }
    }

    type Disks = Arc<Mutex<Disk>>;

    /// A process `name` begun on `disk`, the log being `log` (none: it cannot be read), and what it found.
    fn begun(name: &'static str, disk: &Disks, log: Option<&[Logged]>) -> (Guard<As>, Vec<Step>) {
        let (guard, found) = Guard::open(As(name, disk.clone()), log.map(<[Logged]>::to_vec));
        (guard, found.into_iter().collect())
    }

    /// The one before ended, whatever it had under way.
    fn start(disk: &Disks, log: &[Logged]) -> Guard<As> {
        disk.lock().unwrap().begun.iter_mut().for_each(|begun| begun.running = false);
        begun("one", disk, Some(log)).0
    }

    /// The PC frozen in a step and held off: the next start does without that step alone, and the ones after it too,
    /// till the user has it tried again. The user is told once.
    #[test]
    fn a_step_the_pc_froze_in_is_done_without_till_tried_again() {
        let disk = Disks::default();
        let mut first = start(&disk, FIRST);
        assert!(first.begin(Step::Cpu));
        first.end(Step::Cpu);
        assert!(first.begin(Step::Memory));
        let mut second = start(&disk, WENT_DOWN);
        assert_eq!((second.begin(Step::Memory), second.begin(Step::Cpu), second.untold), (false, true, true));
        second.end(Step::Cpu);
        // (Ended before it told anyone: the next does.)
        let mut third = start(&disk, FIRST);
        assert!(third.untold);
        third.told();
        let mut fourth = start(&disk, &[Started(1), Started(2), NotShutDown, Started(3)]);
        assert_eq!((fourth.untold, fourth.begin(Step::Memory)), (false, false));
        fourth.try_again();
        assert!(fourth.begin(Step::Memory));
        fourth.end(Step::Memory);
        assert!(start(&disk, FIRST).begin(Step::Memory));
    }

    /// Frozen in the readings alone, or with the driver: every part is done without, and the driver not installed.
    /// Frozen as a part was looked at while the others were read, that part alone. With the lights' program going, it
    /// too.
    #[test]
    fn what_is_done_without_is_what_was_under_way() {
        let stopped = |steps: &[Step]| {
            let disk = Disks::default();
            let mut first = start(&disk, FIRST);
            steps.iter().for_each(|step| _ = first.begin(*step));
            let next = start(&disk, WENT_DOWN);
            let driver = next.may(Step::Driver);
            (next.stopped.into_iter().collect::<Vec<_>>(), driver)
        };
        assert_eq!(stopped(&[Step::Readings]), (PARTS.to_vec(), false));
        assert_eq!(stopped(&[Step::Driver]), (PARTS.to_vec(), false));
        assert_eq!(stopped(&[Step::Memory, Step::Readings]), (vec![Step::Memory], true));
        assert_eq!(stopped(&[Step::Board, Step::Gpus]), (vec![Step::Board, Step::Gpus], true));
        assert_eq!(stopped(&[Step::Lights]), (vec![Step::Lights], true));
        assert_eq!(stopped(&[Step::Lights, Step::Readings]), (PARTS.into_iter().chain([Step::Lights]).collect(), false));
    }

    /// The sensors ended in a step, or Windows shut down in it, stops nothing: only a PC that went down does, at the
    /// first start since, whatever later ones did.
    #[test]
    fn only_a_pc_that_went_down_stops_a_step() {
        for (log, down) in [
            (FIRST, None),
            (SHUT_DOWN, Some(false)),
            (WENT_DOWN, Some(true)),
            (&[Started(1), Started(2), NotShutDown, Started(3)], Some(true)),
            (&[Started(1), Started(2), Started(3), NotShutDown], Some(false)),
            // (The first itself after one that went down, its clock set back since, or gone from the log.)
            (&[Started(9), Started(1), NotShutDown], None),
            (&[Started(1), NotShutDown, Started(0), NotShutDown], Some(true)),
            (&[Started(2), NotShutDown], Some(true)),
            (&[], None),
        ] {
            assert_eq!(went_down(log, 1), down, "{log:?}");
        }
        assert_eq!((this_start(WENT_DOWN), this_start(&[])), (2, 0));
        let disk = Disks::default();
        assert!(start(&disk, FIRST).begin(Step::Board));
        assert!(start(&disk, FIRST).begin(Step::Board));
        assert!(start(&disk, SHUT_DOWN).begin(Step::Board));
    }

    /// The PC gone down twice before either could be settled (the log not read between): each time is taken by itself,
    /// the readings' not for the part's.
    #[test]
    fn each_time_the_pc_went_down_is_taken_by_itself() {
        let disk = Disks::default();
        let written = |step, at| Begun { name: format!("{at}"), step, at, running: false };
        disk.lock().unwrap().begun = vec![written(Step::Memory, 7), written(Step::Readings, 9)];
        let (guard, _) = Guard::open(As("one", disk.clone()), Some(vec![Started(7), Started(9), NotShutDown, Started(11), NotShutDown]));
        assert!(PARTS.iter().all(|part| !guard.may(*part)));
    }

    /// Another Glance begun while one looks at a part leaves what that one wrote down: the PC gone down in it, the
    /// part is done without all the same.
    #[test]
    fn another_glance_leaves_what_one_running_wrote_down() {
        let disk = Disks::default();
        assert!(start(&disk, FIRST).begin(Step::Memory));
        let (mut other, found) = begun("other", &disk, Some(FIRST));
        assert!(found.is_empty() && other.begin(Step::Cpu));
        other.end(Step::Cpu);
        assert!(!start(&disk, WENT_DOWN).begin(Step::Memory));
    }

    /// What was left written down is kept while the log cannot be read, or what it stops cannot be kept: the next
    /// start that can finds it.
    #[test]
    fn what_cannot_be_settled_is_left_for_the_next_start() {
        let disk = Disks::default();
        assert!(start(&disk, FIRST).begin(Step::Board));
        assert_eq!(begun("two", &disk, None).1, []);
        disk.lock().unwrap().full = true;
        let (two, found) = begun("two", &disk, Some(WENT_DOWN));
        assert!(found == [Step::Board] && !two.may(Step::Board));
        disk.lock().unwrap().full = false;
        assert!(!start(&disk, &[Started(1), Started(2), NotShutDown, Started(3)]).may(Step::Board));
        assert!(disk.lock().unwrap().begun.is_empty());
    }

    /// Where Windows' log cannot be read as it begins nothing is written down: nothing could be told from it.
    #[test]
    fn nothing_is_written_down_without_the_log() {
        let disk = Disks::default();
        assert!(Guard::open(As("one", disk.clone()), None).0.begin(Step::Board));
        assert!(disk.lock().unwrap().begun.is_empty());
    }

    /// Each step is kept by a name of its own, and said in both languages.
    #[test]
    fn each_step_is_named() {
        for step in ALL {
            assert_eq!(Step::of_key(step.key()), Some(step));
        }
        assert_eq!(named(&[Step::Cpu, Step::Memory], Lang::Zh), "CPU 温度与功耗、内存条温度");
        assert_eq!(named(&[Step::Cpu, Step::Memory], Lang::En), "CPU temperature and power, memory module temperatures");
        assert_eq!(named(&[&PARTS[..], &[Step::Lights]].concat(), Lang::Zh), "温度、功耗与风扇转速、内存灯光控制");
    }

    /// This process is known to run, by when it began, and no other of its number.
    #[test]
    fn a_process_that_runs_is_known_by_when_it_began() {
        let pid = std::process::id();
        assert!(registry::began(pid).is_some_and(|began| began > 0 && whose(pid, began) == whose(pid, registry::began(pid).unwrap())));
        assert_eq!(registry::began(0), None);
    }
}
