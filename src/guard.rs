//! The hardware looked at a step at a time, each written down before it is begun and struck out once it is over: where
//! the PC froze in one and was held off by its button (some boards' firmware uses the bus a sensor is on, and a
//! transfer that meets one of its own may stop the whole machine), the next start finds the step still written down,
//! does without it from then on, and tells the user, who may have it tried again (see `try_again`). Without this,
//! every start froze the PC the same way, and no report could be sent from it.
//!
//! A step left written down is not yet a frozen PC: the sensors may have been ended in it, or Windows shut down. It is
//! one where Windows says so itself: its log, after the last entry there was as the step began, has the system's next
//! start (Kernel-General's event 12) followed by Kernel-Power's event 41, "the system has rebooted without cleanly
//! shutting down first". Entries are followed by their numbers, not their times: a PC's clock may be set anew as it
//! starts.
//!
//! Kept in `HKLM\SOFTWARE\Glance`, which only an administrator writes (it says what the elevated sensors do), each
//! change on the disk before the hardware is touched. Without those rights nothing is written, and nothing that needs
//! them is reached either.

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::ui::text::Lang;

/// A part of the hardware looked at, each on its own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, serde::Serialize, serde::Deserialize)]
pub enum Step {
    /// PawnIO, the driver the others but the last are read through, installed.
    Driver,
    Cpu,
    Board,
    Memory,
    Fans,
    /// The GPUs' makers' libraries.
    Gpus,
    /// All of them read again and again, for the first `PROVEN_AFTER`.
    Readings,
}

/// Those that can be done without, each by itself.
const PARTS: [Step; 5] = [Step::Cpu, Step::Board, Step::Memory, Step::Fans, Step::Gpus];
const ALL: [Step; 7] = [Step::Driver, Step::Cpu, Step::Board, Step::Memory, Step::Fans, Step::Gpus, Step::Readings];

/// How long the readings go on before they are taken to do the PC no harm.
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
            Step::Driver | Step::Readings => lang.pick("硬件传感器", "hardware sensors"),
        }
    }
}

/// `steps` as the user is told of them, all of them in a few words.
pub fn named(steps: &[Step], lang: Lang) -> String {
    if PARTS.iter().all(|part| steps.contains(part)) {
        return lang.pick("温度、功耗与风扇转速", "temperatures, power and fan speeds").to_string();
    }
    steps.iter().map(|step| step.name(lang)).collect::<Vec<_>>().join(lang.pick("、", ", "))
}

/// What a report says of a part not looked at for this.
pub const STOPPED: &str = "not looked at: the PC stopped responding as it last was";

/// What is done without for a PC that froze in `step`: that part, or all of them where it froze with the driver
/// itself or somewhere in the readings, which are of every part.
fn stopped_by(step: Step) -> Vec<Step> {
    match step {
        Step::Driver | Step::Readings => PARTS.to_vec(),
        part => vec![part],
    }
}

/// Whether the start after what was logged before `events` (Windows' log since, oldest first: each a start of the
/// system, or its word that the one before ended without shutting down) followed a PC that went down.
fn went_down(events: &[Logged]) -> bool {
    let mut after = events.iter().skip_while(|event| **event != Logged::Started);
    after.next().is_some() && after.next() == Some(&Logged::NotShutDown)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Logged {
    /// Kernel-General's event 12: the system started.
    Started,
    /// Kernel-Power's event 41: it had not been shut down.
    NotShutDown,
}

/// Where the steps are kept.
trait Kept: Send {
    /// The steps written down as begun, each with the number of the log's last entry then.
    fn begun(&self) -> Vec<(Step, u64)>;
    /// `step` written down as begun after the log's entry `last` (none: struck out), on the disk as this returns.
    fn write(&mut self, step: Step, last: Option<u64>);
    fn stopped(&self) -> BTreeSet<Step>;
    fn stop(&mut self, steps: &BTreeSet<Step>);
}

/// The steps, as kept, and those done without.
struct Guard<K> {
    kept: K,
    /// The number of the log's last entry as this process began (none: the log cannot be read, and nothing is written
    /// down, as nothing could be told from it).
    last: Option<u64>,
    stopped: BTreeSet<Step>,
    /// Those found as this process began to have stopped the PC.
    found: Vec<Step>,
}

impl<K: Kept> Guard<K> {
    /// What is kept read, and the steps left begun settled: those the PC went down in done without from now on, by
    /// what `since` tells was logged after an entry.
    fn open(mut kept: K, last: Option<u64>, since: impl Fn(u64) -> Vec<Logged>) -> Self {
        let mut stopped = kept.stopped();
        let mut found = Vec::new();
        for (step, at) in kept.begun() {
            if went_down(&since(at)) {
                found.push(step);
                stopped.extend(stopped_by(step));
            }
        }
        if !found.is_empty() {
            kept.stop(&stopped);
        }
        for (step, _) in kept.begun() {
            kept.write(step, None);
        }
        Guard { kept, last, stopped, found }
    }

    fn begin(&mut self, step: Step) -> bool {
        if self.stopped.contains(&step) || (step == Step::Driver && self.stopped.len() == PARTS.len()) {
            return false;
        }
        if self.last.is_some() {
            self.kept.write(step, self.last);
        }
        true
    }

    fn end(&mut self, step: Step) {
        if self.last.is_some() {
            self.kept.write(step, None);
        }
    }

    fn try_again(&mut self) {
        self.stopped.clear();
        self.kept.stop(&self.stopped);
    }
}

/// What is kept in the registry (see the module's words).
struct Registry {
    begun: Option<registry::Key>,
    stopped: Option<registry::Key>,
}

impl Kept for Registry {
    fn begun(&self) -> Vec<(Step, u64)> {
        self.begun.as_ref().map(registry::Key::numbers).unwrap_or_default().into_iter().filter_map(|(name, at)| Some((Step::of_key(&name)?, at))).collect()
    }

    fn write(&mut self, step: Step, last: Option<u64>) {
        if let Some(key) = &self.begun {
            key.put(step.key(), last);
            key.on_the_disk();
        }
    }

    fn stopped(&self) -> BTreeSet<Step> {
        self.stopped.as_ref().map(registry::Key::numbers).unwrap_or_default().into_iter().filter_map(|(name, _)| Step::of_key(&name)).collect()
    }

    fn stop(&mut self, steps: &BTreeSet<Step>) {
        if let Some(key) = &self.stopped {
            for step in ALL {
                key.put(step.key(), steps.contains(&step).then_some(1));
            }
            key.on_the_disk();
        }
    }
}

mod registry {
    use windows::core::{w, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumValueW, RegFlushKey, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_QWORD,
    };

    pub const BEGUN: PCWSTR = w!(r"SOFTWARE\Glance\Begun");
    pub const STOPPED: PCWSTR = w!(r"SOFTWARE\Glance\Stopped");

    /// A key of numbers by name, open to be read and written.
    pub struct Key(HKEY);

    // (A handle to a key is any thread's.)
    unsafe impl Send for Key {}

    impl Key {
        /// None without an administrator's rights.
        pub fn open(path: PCWSTR) -> Option<Key> {
            let mut key = HKEY::default();
            let made = unsafe { RegCreateKeyExW(HKEY_LOCAL_MACHINE, path, None, None, REG_OPTION_NON_VOLATILE, KEY_READ | KEY_WRITE, None, &mut key, None) };
            made.is_ok().then_some(Key(key))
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
                    ERROR_SUCCESS | windows::Win32::Foundation::ERROR_MORE_DATA => {}
                    WIN32_ERROR(_) => break,
                }
            }
            found
        }

        pub fn put(&self, name: &str, number: Option<u64>) {
            let name = HSTRING::from(name);
            let _ = match number {
                Some(number) => unsafe { RegSetValueExW(self.0, &name, None, REG_QWORD, Some(&number.to_le_bytes())) },
                None => unsafe { RegDeleteValueW(self.0, &name) },
            };
        }

        pub fn on_the_disk(&self) {
            let _ = unsafe { RegFlushKey(self.0) };
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

static GUARD: OnceLock<Mutex<Guard<Registry>>> = OnceLock::new();

/// This process's guard, what it finds left begun settled as it is first asked for. None without an administrator's
/// rights, and none in tests, which keep nothing of the user's.
fn guard() -> Option<&'static Mutex<Guard<Registry>>> {
    if cfg!(test) || !crate::elevation::is_elevated() {
        return None;
    }
    Some(GUARD.get_or_init(|| {
        let kept = Registry { begun: registry::Key::open(registry::BEGUN), stopped: registry::Key::open(registry::STOPPED) };
        let guard = Guard::open(kept, crate::history::last_logged(), crate::history::starts_since);
        if !guard.found.is_empty() {
            let left: Vec<&str> = guard.found.iter().map(|step| step.key()).collect();
            let without: Vec<&str> = guard.stopped.iter().map(|step| step.key()).collect();
            crate::journal::note(format!("sensors: the PC went down without shutting down in {}; done without from now on: {}", left.join(", "), without.join(", ")));
        }
        Mutex::new(guard)
    }))
}

/// `step` begun: written down till `end`. Whether it may be, or is to be done without.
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

/// The parts done without, and whether the PC was found to have gone down in one as this process began.
pub fn stopped() -> (Vec<Step>, bool) {
    guard().map_or_else(Default::default, |guard| {
        let guard = guard.lock().unwrap();
        (guard.stopped.iter().copied().collect(), !guard.found.is_empty())
    })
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

    #[derive(Default)]
    struct Disk {
        begun: std::collections::BTreeMap<Step, u64>,
        stopped: BTreeSet<Step>,
    }

    impl Kept for Arc<Mutex<Disk>> {
        fn begun(&self) -> Vec<(Step, u64)> {
            self.lock().unwrap().begun.iter().map(|(step, at)| (*step, *at)).collect()
        }
        fn write(&mut self, step: Step, last: Option<u64>) {
            let mut disk = self.lock().unwrap();
            match last {
                Some(last) => _ = disk.begun.insert(step, last),
                None => _ = disk.begun.remove(&step),
            }
        }
        fn stopped(&self) -> BTreeSet<Step> {
            self.lock().unwrap().stopped.clone()
        }
        fn stop(&mut self, steps: &BTreeSet<Step>) {
            self.lock().unwrap().stopped = steps.clone();
        }
    }

    /// A start on `disk`, `events` logged since the last.
    fn start(disk: &Arc<Mutex<Disk>>, events: &'static [Logged]) -> Guard<Arc<Mutex<Disk>>> {
        Guard::open(disk.clone(), Some(7), |_| events.to_vec())
    }

    /// The PC frozen in a step and held off: the next start does without that step alone, and the ones after it too,
    /// till the user has it tried again.
    #[test]
    fn a_step_the_pc_froze_in_is_done_without_till_tried_again() {
        let disk = Arc::<Mutex<Disk>>::default();
        let mut first = start(&disk, &[]);
        assert!(first.begin(Step::Cpu));
        first.end(Step::Cpu);
        assert!(first.begin(Step::Memory));
        drop(first);
        let mut second = start(&disk, &[Started, NotShutDown]);
        assert_eq!((second.found.clone(), second.begin(Step::Memory), second.begin(Step::Cpu)), (vec![Step::Memory], false, true));
        second.end(Step::Cpu);
        drop(second);
        let mut third = start(&disk, &[Started]);
        assert_eq!((third.found.is_empty(), third.begin(Step::Memory)), (true, false));
        third.try_again();
        assert!(third.begin(Step::Memory));
        third.end(Step::Memory);
        assert!(start(&disk, &[]).begin(Step::Memory));
    }

    /// Frozen somewhere in the readings, or with the driver: every part is done without, and the driver not installed.
    #[test]
    fn frozen_with_no_part_to_name_all_are_done_without() {
        for step in [Step::Readings, Step::Driver] {
            let disk = Arc::<Mutex<Disk>>::default();
            assert!(start(&disk, &[]).begin(step));
            let mut next = start(&disk, &[Started, NotShutDown]);
            assert!(PARTS.into_iter().chain([Step::Driver]).all(|part| !next.begin(part)));
        }
    }

    /// The sensors ended in a step, or Windows shut down in it, stops nothing: only a PC that went down does, at the
    /// first start since, whatever later ones did.
    #[test]
    fn only_a_pc_that_went_down_stops_a_step() {
        for (events, down) in [
            (&[][..], false),
            (&[Started], false),
            (&[Started, NotShutDown], true),
            (&[Started, NotShutDown, Started], true),
            (&[Started, Started, NotShutDown], false),
            (&[NotShutDown, Started], false),
        ] {
            assert_eq!(went_down(events), down, "{events:?}");
        }
        let disk = Arc::<Mutex<Disk>>::default();
        assert!(start(&disk, &[]).begin(Step::Board));
        assert!(start(&disk, &[]).begin(Step::Board));
        assert!(start(&disk, &[Started]).begin(Step::Board));
    }

    /// Where Windows' log cannot be read nothing is written down: nothing could be told from it.
    #[test]
    fn nothing_is_written_down_without_the_log() {
        let disk = Arc::<Mutex<Disk>>::default();
        assert!(Guard::open(disk.clone(), None, |_| Vec::new()).begin(Step::Board));
        assert!(disk.lock().unwrap().begun.is_empty());
    }

    /// Each step is kept by a name of its own, and said in both languages.
    #[test]
    fn each_step_is_named() {
        for step in ALL {
            assert_eq!(Step::of_key(step.key()), Some(step));
        }
        assert_eq!(named(&[Step::Cpu, Step::Memory], Lang::Zh), "CPU 温度与功耗、内存条温度");
        assert_eq!(named(&PARTS, Lang::Zh), "温度、功耗与风扇转速");
        assert_eq!(named(&[Step::Cpu, Step::Memory], Lang::En), "CPU temperature and power, memory module temperatures");
    }
}
