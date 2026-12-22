//! The power each graphics card draws, as its maker's driver reports it:
//! NVIDIA's through NVML, AMD's through ADL, Intel's through its control
//! library (IGCL), each shipped with the driver. Windows' own adapter data
//! gives power only as a share of an unstated maximum. NVIDIA's and AMD's
//! integrated graphics are left out: what they draw is part of the CPU
//! package's power, shown with the CPU. Intel's library also says how warm
//! its graphics are, their clock and their fan, which Windows' adapter data
//! does not have for them.
//!
//! Glance may run elevated, so the libraries are loaded from System32 only,
//! where the drivers put them and no ordinary program can.
//!
//! A library is opened, and a card found through it, only once every card of
//! its maker is awake, as Windows says just before it (see `GpuPower::reader`):
//! a laptop's discrete GPU sleeps while nothing draws on it, and finding it
//! through its maker's library starts it up (NVML's finding a card does, as
//! NVIDIA documents), as asking it what it is or where it sits may, which IGCL
//! and NVAPI do of each card as they look for another. Nor is a card found
//! asked anything once it sleeps: each of its readings' calls is made only as
//! it is said awake just before (see `GpuPower::more`).

use std::ffi::c_void;

use crate::reading::GpuLimit;

use windows::core::{s, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HEAP_ZERO_MEMORY};

/// Where a card sits on the PCI bus: bus, device and function numbers.
pub type PciAddress = (u32, u32, u32);

/// How one card's power is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reader {
    Nvidia(usize),
    Amd(usize),
    Intel(usize),
}

/// What a card's maker's library says of it besides its power.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct More {
    pub temp: Option<f32>,
    /// The warmest point of the chip, where the library says it apart.
    pub hot_spot: Option<f32>,
    /// How warm its memory is (°C): its warmest chip's, where its maker's library tells it (see `Nvapi::memory_temp`).
    pub memory_temp: Option<f32>,
    pub clock_mhz: Option<f32>,
    pub fan_rpm: Option<u32>,
    /// How busy the card is (%), as its driver counts it: the share of the time any of its work was running, whatever
    /// the work. Windows' counters of each engine may miss some (a user's RTX 3090 running a model drew 347 W with
    /// every engine they listed idle), its driver counts all of it.
    pub busy: Option<f32>,
}

impl Reader {
    /// Where a card's power comes from, for a report.
    pub fn describe(self) -> &'static str {
        match self {
            Reader::Nvidia(_) => "NVML",
            Reader::Amd(_) => "ADL",
            Reader::Intel(_) => "IGCL",
        }
    }
}

/// The vendors' libraries: each none till a card of its maker is first looked up (see `reader`), then whether the
/// machine has it. Made, used and dropped on the libraries' own thread alone (see `gpu_libraries`): their handles are
/// not to be sent to another.
pub struct GpuPower {
    nvml: Option<Option<Nvml>>,
    nvapi: Option<Option<Nvapi>>,
    adl: Option<Option<Adl>>,
    igcl: Option<Option<Igcl>>,
}

/// The makers' PCI vendor ids (Intel's is `INTEL_VENDOR`).
const NVIDIA_VENDOR: u32 = 0x10DE;
const AMD_PCI_VENDOR: u32 = 0x1002;

/// The library `library`, opened by `open` the first time it is asked for.
fn opened<T>(library: &mut Option<Option<T>>, open: fn() -> Option<T>) -> Option<&mut T> {
    library.get_or_insert_with(open).as_mut()
}

impl GpuPower {
    /// None of the libraries opened yet: each is as a card of its maker is first looked up.
    pub fn new() -> Self {
        GpuPower { nvml: None, nvapi: None, adl: None, igcl: None }
    }

    fn nvml(&self) -> Option<&Nvml> {
        self.nvml.as_ref()?.as_ref()
    }

    /// Each process's use of the card since it was last asked (%), as its driver counts it, where its maker's library
    /// tells it (NVIDIA's), asked only as `awake` says the card is just before.
    pub fn processes(&self, reader: Reader, awake: &mut dyn FnMut() -> bool) -> Option<Vec<(u32, f32)>> {
        match reader {
            Reader::Nvidia(index) => self.nvml()?.processes(index, awake, std::time::Instant::now()),
            Reader::Amd(_) | Reader::Intel(_) => None,
        }
    }

    fn nvapi(&self) -> Option<&Nvapi> {
        self.nvapi.as_ref()?.as_ref()
    }

    fn adl(&self) -> Option<&Adl> {
        self.adl.as_ref()?.as_ref()
    }

    fn igcl(&self) -> Option<&Igcl> {
        self.igcl.as_ref()?.as_ref()
    }

    /// How to read the discrete card made by `vendor` (its PCI vendor id) at `address`, whether its maker's library
    /// says (none: not looked up yet, a card of its maker asleep): that library opened first, if it is not yet, and
    /// the card found through it by where it sits (no other card is found meanwhile, though IGCL's and NVAPI's
    /// looking asks the others what they are or where they sit). Each library is asked only as `awake` says every
    /// card of its maker is, just before it (see the module's note): NVIDIA's card is looked up through NVML and then
    /// NVAPI, and NVML's opening and finding may take long enough for another of NVIDIA's cards to have gone to sleep
    /// meanwhile. One asleep by then, the card is looked up again from NVAPI's step when this is next asked, what NVML
    /// found of it kept (and NVML not asked of it again).
    pub fn reader(&mut self, vendor: u32, address: PciAddress, awake: &mut dyn FnMut() -> bool) -> Option<Option<Reader>> {
        match vendor {
            NVIDIA_VENDOR => {
                if !awake() {
                    return None;
                }
                let Some(index) = opened(&mut self.nvml, Nvml::open).and_then(|nvml| nvml.device(address)) else { return Some(None) };
                // (And its hot spot, if NVAPI tells it: see `more`.)
                if !awake() {
                    return None;
                }
                if let Some(nvapi) = opened(&mut self.nvapi, Nvapi::open) {
                    nvapi.find(address);
                }
                Some(Some(Reader::Nvidia(index)))
            }
            AMD_PCI_VENDOR => awake().then(|| opened(&mut self.adl, Adl::open).and_then(|adl| adl.adapter(address)).map(Reader::Amd)),
            INTEL_VENDOR => awake().then(|| opened(&mut self.igcl, Igcl::open).and_then(|igcl| igcl.device(address)).map(Reader::Intel)),
            _ => Some(None),
        }
    }

    /// What else the card's maker's library says of it now: Intel's, all
    /// that Windows does not have of its graphics; NVIDIA's and AMD's, the
    /// warmest point of the chip, on the cards that say it, and whether its
    /// fans stand still (AMD's, their speed). Each's, how warm the card's
    /// memory is, where it tells it. Each call into a library is
    /// made only as `awake` says the card is just before it (a call before
    /// it may have taken long), as with each of its readings (see `read`
    /// and `limit`): what is not asked is unread.
    pub fn more(&self, reader: Reader, awake: &mut dyn FnMut() -> bool) -> Option<More> {
        match reader {
            Reader::Intel(index) => self.igcl()?.more(index, awake),
            Reader::Nvidia(index) => {
                let nvml = self.nvml()?;
                let at = nvml.devices.get(index)?.0;
                // Its fans standing still: none turning, not unread (Windows' adapter data has no word for that).
                let fan_rpm = nvml.fans_still(index, awake).filter(|still| *still).map(|_| 0);
                let nvapi = self.nvapi();
                let hot_spot = nvapi.and_then(|nvapi| nvapi.hot_spot(at, awake));
                Some(More { hot_spot, memory_temp: nvapi.and_then(|nvapi| nvapi.memory_temp(at, awake)), fan_rpm, clock_mhz: nvml.clock(index, awake), busy: nvml.busy(index, awake), ..More::default() })
            }
            Reader::Amd(index) => self.adl()?.more(index, awake),
        }
    }

    /// What Intel's library found, for a report: each of its graphics looked up, where it sits, and what it reads
    /// of it, where `awake` says the graphics at that place are just before they are asked (found awake, they may
    /// have gone to sleep since, a laptop's Arc card while the rest of the hardware was looked at).
    pub fn describe_intel(&self, awake: impl Fn(PciAddress) -> bool) -> Option<String> {
        let igcl = self.igcl()?;
        let of = |(index, device): (usize, &IntelDevice)| format!("{:?}: {}", device.at, igcl.told(index, &mut || awake(device.at)));
        Some(igcl.devices.iter().enumerate().map(of).collect::<Vec<_>>().join("; "))
    }

    /// Whether it is Intel's graphics built into the CPU (whose power the CPU may count apart: see
    /// `CpuSensors::graphics_power`).
    pub fn intel_integrated(&self, reader: Reader) -> bool {
        match reader {
            Reader::Intel(index) => self.igcl().and_then(|igcl| igcl.devices.get(index)).is_some_and(|device| device.integrated),
            Reader::Nvidia(_) | Reader::Amd(_) => false,
        }
    }

    /// The card's power now, in watts, asked only as `awake` says the card is just before.
    pub fn read(&self, reader: Reader, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        match reader {
            Reader::Nvidia(index) => self.nvml()?.power(index, awake),
            Reader::Amd(index) => self.adl()?.power(index, awake),
            Reader::Intel(index) => self.igcl()?.power(index, awake),
        }
    }

    /// What holds the card's clock back now, where its driver says (only
    /// NVIDIA's does), asked only as `awake` says the card is just before.
    pub fn limit(&self, reader: Reader, awake: &mut dyn FnMut() -> bool) -> Option<GpuLimit> {
        match reader {
            Reader::Nvidia(index) => self.nvml()?.limit(index, awake),
            Reader::Amd(_) | Reader::Intel(_) => None,
        }
    }
}

/// How busy a card was (%) between two readings of its clock and of the time any of its engines was busy (each in
/// seconds), `before` and `now`: none where its clock did not move on, or its count went back.
fn busy_between(before: (f64, f64), now: (f64, f64)) -> Option<f32> {
    let (seconds, active) = (now.0 - before.0, now.1 - before.1);
    (seconds > 0.0 && active >= 0.0).then(|| (active / seconds * 100.0).min(100.0) as f32)
}

/// A function the library exports, as `F`.
unsafe fn export<F>(library: HMODULE, name: PCSTR) -> Option<F> {
    let address = unsafe { GetProcAddress(library, name) }?;
    Some(unsafe { std::mem::transmute_copy(&address) })
}

fn system_library(name: PCWSTR) -> Option<HMODULE> {
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()
}

// ---- NVIDIA: NVML (nvml.h) ----

const NVML_SUCCESS: i32 = 0;
/// Nothing sampled since the time asked from (`nvmlReturn_t`).
const NVML_ERROR_NOT_FOUND: i32 = 6;
/// Room given for fewer than there are; how many there are told.
const NVML_ERROR_INSUFFICIENT_SIZE: i32 = 7;
/// The graphics engine's clock, among NVML's kinds of clock (`nvmlClockType_t`).
const NVML_CLOCK_GRAPHICS: u32 = 0;

// The reasons NVML gives for a clock below the most it may run at
// (nvmlClocksEventReason*): the power limit, the GPU's own temperature and
// the board's slowdown (for heat or for its power supply, said apart by
// the two after it where the driver can).
const SW_POWER_CAP: u64 = 0x4;
const HW_SLOWDOWN: u64 = 0x8;
const SW_THERMAL_SLOWDOWN: u64 = 0x20;
const HW_THERMAL_SLOWDOWN: u64 = 0x40;
const HW_POWER_BRAKE_SLOWDOWN: u64 = 0x80;

/// What holds a clock back, from NVML's reasons; heat before power where
/// both do (the hotter card is the one to look at).
fn limit_of(reasons: u64) -> GpuLimit {
    if reasons & (SW_THERMAL_SLOWDOWN | HW_THERMAL_SLOWDOWN) != 0 {
        GpuLimit::Thermal
    } else if reasons & (SW_POWER_CAP | HW_POWER_BRAKE_SLOWDOWN) != 0 {
        GpuLimit::Power
    } else if reasons & HW_SLOWDOWN != 0 {
        GpuLimit::Hardware
    } else {
        GpuLimit::Free
    }
}

type NvmlDevice = *mut c_void;

/// nvmlUtilization_t: how busy the card was (%), and its memory.
#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

/// nvmlProcessUtilizationSample_t: a process's use of a card over one of NVIDIA's samples (%): of its SMs (the work of
/// graphics and of compute alike), of its memory, of its video encoder and of its decoder, and when it was taken (µs).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct NvmlProcessSample {
    pid: u32,
    time_stamp: u64,
    sm: u32,
    memory: u32,
    encoder: u32,
    decoder: u32,
}

/// Each process's use of a card over `samples` (%): of the engine it used most in each (its SMs, its encoder or its
/// decoder, as Windows counts a process's use by its busiest engine), its samples averaged.
fn by_process(samples: &[NvmlProcessSample]) -> Vec<(u32, f32)> {
    let mut each: Vec<(u32, f32, u32)> = Vec::new();
    for sample in samples {
        let used = sample.sm.max(sample.encoder).max(sample.decoder).min(100) as f32;
        match each.iter_mut().find(|(pid, ..)| *pid == sample.pid) {
            Some((_, total, count)) => {
                *total += used;
                *count += 1;
            }
            None => each.push((sample.pid, used, 1)),
        }
    }
    each.into_iter().map(|(pid, total, count)| (pid, total / count as f32)).collect()
}

/// How many times more a card's processes' samples are asked for, where more were taken between the asks than there
/// was room for.
const PROCESSES_ASKED_AGAIN: usize = 4;

/// What was last read of each process's use of a card (see `Nvml::processes`): the latest of its samples' time stamps
/// (NVIDIA's, µs), the time between two of the card's samples as their time stamps show it (the least seen), and each
/// process's use they told, with when they were read.
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    latest: u64,
    period: Option<u64>,
    told: Vec<(u32, f32)>,
    read: Option<std::time::Instant>,
}

impl Seen {
    /// `samples`, read `now`, taken in: each process's use they tell (see `by_process`).
    fn took(&mut self, samples: &[NvmlProcessSample], now: std::time::Instant) -> Vec<(u32, f32)> {
        let mut stamps: Vec<u64> = samples.iter().map(|sample| sample.time_stamp).collect();
        stamps.sort_unstable();
        stamps.dedup();
        // (The latest read before these is the sample before the first of them.)
        let before = (self.latest != 0).then_some(self.latest);
        let stamps: Vec<u64> = before.into_iter().chain(stamps).collect();
        let between = stamps.windows(2).map(|two| two[1].saturating_sub(two[0])).filter(|between| *between > 0);
        self.period = between.chain(self.period).min();
        self.latest = stamps.last().copied().unwrap_or(self.latest);
        self.told = by_process(samples);
        self.read = Some(now);
        self.told.clone()
    }

    /// Each process's use `now`, no sample of the card having been taken since those last read: as they told it, till
    /// the card's next sample was due after them (its period after they were read), and none from then on (a sample
    /// taken then listed no process, none using the card). A process busy all the while is not told idle between two of
    /// NVIDIA's samples, asked more often than they are taken. None is told where no period is known.
    fn standing(&self, now: std::time::Instant) -> Vec<(u32, f32)> {
        match (self.read, self.period) {
            (Some(read), Some(period)) if now < read + std::time::Duration::from_micros(period) => self.told.clone(),
            _ => Vec::new(),
        }
    }
}

struct Nvml {
    library: HMODULE,
    /// Finds a card by where it sits (and starts it up, as every way NVML has of finding one does).
    by_bus_id: unsafe extern "C" fn(*const u8, *mut NvmlDevice) -> i32,
    power_usage: unsafe extern "C" fn(NvmlDevice, *mut u32) -> i32,
    /// The reasons the clock is held back; absent from drivers before NVML
    /// had them.
    clock_reasons: Option<unsafe extern "C" fn(NvmlDevice, *mut u64) -> i32>,
    /// How many fans a card has, and each one's speed (a share of its most); absent from drivers before NVML had
    /// them.
    fans: Option<(unsafe extern "C" fn(NvmlDevice, *mut u32) -> i32, unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> i32)>,
    /// A clock of a card now (MHz), by its kind (`NVML_CLOCK_GRAPHICS`, the graphics engine's).
    clock: Option<unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> i32>,
    /// How busy a card has been of late, and its memory.
    utilization: Option<unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> i32>,
    /// Each process's use of a card over the samples taken since a time (NVIDIA's, µs), and what was last read of
    /// those of each card, by its index (see `processes`).
    process_utilization: Option<unsafe extern "C" fn(NvmlDevice, *mut NvmlProcessSample, *mut u32, u64) -> i32>,
    processes_seen: std::cell::RefCell<std::collections::HashMap<usize, Seen>>,
    shutdown: unsafe extern "C" fn() -> i32,
    /// The cards found, by where each sits.
    devices: Vec<(PciAddress, NvmlDevice)>,
}

impl Nvml {
    fn open() -> Option<Self> {
        let library = system_library(windows::core::w!("nvml.dll"))?;
        let opened = unsafe { Self::start(library) };
        if opened.is_none() {
            let _ = unsafe { FreeLibrary(library) };
        }
        opened
    }

    unsafe fn start(library: HMODULE) -> Option<Self> {
        let init: unsafe extern "C" fn() -> i32 = unsafe { export(library, s!("nvmlInit_v2")) }?;
        let shutdown: unsafe extern "C" fn() -> i32 = unsafe { export(library, s!("nvmlShutdown")) }?;
        let by_bus_id = unsafe { export(library, s!("nvmlDeviceGetHandleByPciBusId_v2")) }?;
        let power_usage = unsafe { export(library, s!("nvmlDeviceGetPowerUsage")) }?;
        // Named "throttle" reasons before driver 535 ("clocks event" since).
        let clock_reasons = unsafe { export(library, s!("nvmlDeviceGetCurrentClocksEventReasons")) }
            .or_else(|| unsafe { export(library, s!("nvmlDeviceGetCurrentClocksThrottleReasons")) });
        let fans = unsafe { export(library, s!("nvmlDeviceGetNumFans")) }.zip(unsafe { export(library, s!("nvmlDeviceGetFanSpeed_v2")) });
        let clock = unsafe { export(library, s!("nvmlDeviceGetClockInfo")) };
        let utilization = unsafe { export(library, s!("nvmlDeviceGetUtilizationRates")) };
        let process_utilization = unsafe { export(library, s!("nvmlDeviceGetProcessUtilization")) };
        // (Which starts no card up, as NVIDIA documents it: each is, as it is found.)
        if unsafe { init() } != NVML_SUCCESS {
            return None;
        }
        Some(Nvml { library, by_bus_id, power_usage, clock_reasons, fans, clock, utilization, process_utilization, processes_seen: Default::default(), shutdown, devices: Vec::new() })
    }

    /// The card at `at`, by its index among those found: found the first time it is asked for.
    fn device(&mut self, at: PciAddress) -> Option<usize> {
        if let Some(index) = self.devices.iter().position(|(known, _)| *known == at) {
            return Some(index);
        }
        // Its bus id as NVML takes one, bus:device.function in hex (in the first PCI domain, as Windows' own
        // account of where an adapter sits has it).
        let bus_id = format!("{:x}:{:x}.{:x}\0", at.0, at.1, at.2);
        let mut device = std::ptr::null_mut();
        (unsafe { (self.by_bus_id)(bus_id.as_ptr(), &mut device) } == NVML_SUCCESS).then(|| {
            self.devices.push((at, device));
            self.devices.len() - 1
        })
    }

    /// Each process's use of the card over the samples NVIDIA took of it since it was last asked (%: see `by_process`),
    /// asked `now`: a process not listed used none of it. None taken since, what was last read stands as long as no
    /// sample was due meanwhile (see `Seen::standing`). Windows' counters may miss a process's use of a card altogether
    /// (a user's RTX 3090 running models, no screen on it, every program at 0 % while the card was busy), its driver
    /// does not.
    fn processes(&self, index: usize, awake: &mut dyn FnMut() -> bool, now: std::time::Instant) -> Option<Vec<(u32, f32)>> {
        let utilization = self.process_utilization?;
        let device = self.devices.get(index)?.1;
        let mut seen = self.processes_seen.borrow_mut();
        let seen = seen.entry(index).or_default();
        let since = seen.latest;
        let mut asked = |samples: &mut Vec<NvmlProcessSample>| -> Option<i32> {
            if !awake() {
                return None;
            }
            let mut count = samples.len() as u32;
            let read = unsafe { utilization(device, if samples.is_empty() { std::ptr::null_mut() } else { samples.as_mut_ptr() }, &mut count, since) };
            samples.resize(count as usize, NvmlProcessSample::default());
            Some(read)
        };
        // How many there are, then as many (with room for those sampled between the asks): asked again from the same
        // time, with room for as many as there are then, while more were sampled meanwhile than there was room for.
        let mut samples = Vec::new();
        for _ in 0..=PROCESSES_ASKED_AGAIN {
            let room = !samples.is_empty();
            match asked(&mut samples)? {
                NVML_ERROR_NOT_FOUND => return Some(seen.standing(now)),
                NVML_SUCCESS if room => return Some(seen.took(&samples, now)),
                NVML_SUCCESS | NVML_ERROR_INSUFFICIENT_SIZE => samples.resize(samples.len() + 8, NvmlProcessSample::default()),
                _ => return None,
            }
        }
        None
    }

    fn power(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let device = self.devices.get(index)?.1;
        if !awake() {
            return None;
        }
        let mut milliwatts = 0u32;
        let read = unsafe { (self.power_usage)(device, &mut milliwatts) };
        (read == NVML_SUCCESS).then(|| milliwatts as f32 / 1000.0)
    }

    /// Whether the card's fans are all standing still (as a card's do while it is cool, at rest), where it says it
    /// has fans, and none where it has none, or does not say, or is not said awake just before one is asked of.
    fn fans_still(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<bool> {
        let (count, speed) = self.fans?;
        let device = self.devices.get(index)?.1;
        let mut fans = 0u32;
        if !awake() || unsafe { count(device, &mut fans) } != NVML_SUCCESS || fans == 0 {
            return None;
        }
        let mut still = true;
        for fan in 0..fans {
            let mut share = 0u32;
            if !awake() || unsafe { speed(device, fan, &mut share) } != NVML_SUCCESS {
                return None;
            }
            still &= share == 0;
        }
        Some(still)
    }

    /// The clock of the card's graphics engine now (MHz), as the card itself has it (nvidia-smi's): Windows' account of
    /// its first engine's, from the driver, stood at 330 MHz on a laptop's RTX 5070 Ti running at 2.4 GHz.
    fn clock(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let (clock_of, device) = (self.clock?, self.devices.get(index)?.1);
        if !awake() {
            return None;
        }
        let mut mhz = 0u32;
        (unsafe { clock_of(device, NVML_CLOCK_GRAPHICS, &mut mhz) } == NVML_SUCCESS).then_some(mhz as f32)
    }

    /// How busy the card has been of late (%): the share of the last moments (a sixth of a second to a second, as
    /// NVIDIA documents it) in which any of its kernels ran, nvidia-smi's "GPU-Util".
    fn busy(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let (utilization, device) = (self.utilization?, self.devices.get(index)?.1);
        if !awake() {
            return None;
        }
        let mut read = NvmlUtilization { gpu: 0, memory: 0 };
        (unsafe { utilization(device, &mut read) } == NVML_SUCCESS).then_some(read.gpu.min(100) as f32)
    }

    fn limit(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<GpuLimit> {
        let (reasons_of, device) = (self.clock_reasons?, self.devices.get(index)?.1);
        if !awake() {
            return None;
        }
        let mut reasons = 0u64;
        let read = unsafe { reasons_of(device, &mut reasons) };
        (read == NVML_SUCCESS).then(|| limit_of(reasons))
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            let _ = FreeLibrary(self.library);
        }
    }
}

// ---- NVIDIA: NVAPI, for what NVML does not have ----
//
// The warmest point of a card's chip is not in NVML, nor in what NVIDIA
// documents of NVAPI: it is asked for as other monitors ask for it, by the
// call that reads all of the card's thermal sensors, of which the second is
// that point on the cards before the RTX 50 series. From that series on the
// driver no longer tells it there (the second sensor is the chip's
// temperature again: seen on an RTX 5070 Ti, driver 617.14): on those cards
// (Blackwell's) it is read from the register the chip keeps it in, through
// NVAPI's register reads, as LACT reads it (MIT, lact-daemon's nvapi.rs),
// which only an administrator may do (glance-sensors is one). Read so on an
// RTX 5080 (driver 617.14), it was HWiNFO's hot spot to the tenth of a degree
// (30.0 °C, its chip at 27). Later architectures, whose register is not
// known, are not asked.
//
// How warm a card's memory is NVIDIA tells nowhere either: it too is read
// from registers as LACT reads it (read_vram_temps), on the cards whose
// memory is GDDR6X or GDDR7 (as NVAPI's call naming a card's memory says),
// whose memory controllers keep each chip's temperature. Each of up to nine
// of the chip's memory partitions has a status word saying which of its four
// words hold a chip's temperature (two pairs, of which the first word that
// holds one is that pair's chip), each word the chip's in its third byte and,
// where the memory is laid out on both sides of the board (clamshell, told by
// a bit of its own), the chip behind it in its fourth. Of them all, the
// warmest is its memory's temperature, as other monitors give one.

const NVAPI_OK: i32 = 0;
/// The architecture whose cards keep their hot spot in a register of their own (the RTX 50 series', Blackwell).
const NV_ARCHITECTURE_BLACKWELL: u32 = 0x1B0;
/// Which of the thermal sensors the hot spot is (before Blackwell), and what a sensor with nothing to say reads.
const NV_HOT_SPOT: usize = 1;
const NV_NOTHING: i32 = 255 * 256;
/// Where a Blackwell chip keeps its hot spot (the warmest of its sensors), in its low 16 bits, in 1/256 °C.
const NV_BLACKWELL_HOT_SPOT_REGISTER: u32 = 0x00AD_0AA0;
/// A register read: of 32 bits, of the chip's global space.
const NV_REGISTER_READ_32_GLOBAL: u16 = 1 | 4 | 16;
/// The kinds of memory whose chips' temperatures its registers keep (NV_GPU_RAM_TYPE's GDDR6X and GDDR7).
const NV_RAM_GDDR6X: u32 = 15;
const NV_RAM_GDDR7: u32 = 16;
/// Where the memory partitions' words are (each partition's `NV_GDDR_PARTITION` past the one before): the words
/// holding its chips' temperatures, and the status saying which of them do; and the word whose bit 22 says the
/// memory is on both sides of the board.
const NV_GDDR_DATA: u32 = 0x0090_24C0;
const NV_GDDR_STATUS: u32 = 0x0090_24D0;
const NV_GDDR_PARTITION: u32 = 0x4000;
const NV_GDDR_PARTITIONS: u32 = 9;
const NV_GDDR_CLAMSHELL: u32 = 0x0090_0200;
/// A partition's two pairs of words, each word where it is in the partition and the bit of its status saying it
/// holds a chip's temperature.
const NV_GDDR_PAIRS: [[(u32, u32); 2]; 2] = [[(0x0, 24), (0x8, 26)], [(0x4, 25), (0xC, 27)]];
/// What a register the chip has nothing in reads, in its high half.
const NV_POISON: u32 = 0xBADF_0000;

/// One register read or written by NVAPI's register call.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvRegisterOp {
    flags: u16,
    status: u16,
    offset: u32,
    write_mask: u64,
    value: u64,
}

/// What NVAPI's register call is given: up to 256 reads or writes (only reads are ever asked here).
#[repr(C)]
struct NvRegisterOps {
    version: u32,
    count: u32,
    ops: [NvRegisterOp; 256],
}

#[repr(C)]
struct NvThermalSensors {
    version: u32,
    mask: u32,
    reserved: [i32; 8],
    /// In 1/256 °C.
    temperatures: [i32; 32],
}

#[repr(C)]
struct NvArchitecture {
    version: u32,
    architecture: u32,
    implementation: u32,
    revision: u32,
}

/// What NVAPI is asked of a card: its handle, and where to put the answer.
type NvCardQuery<T> = unsafe extern "C" fn(*mut c_void, *mut T) -> i32;

struct Nvapi {
    sensors: NvCardQuery<NvThermalSensors>,
    /// The register call, where the driver has it.
    registers: Option<NvCardQuery<NvRegisterOps>>,
    bus: NvCardQuery<u32>,
    slot: NvCardQuery<u32>,
    architecture: NvCardQuery<NvArchitecture>,
    /// Every card NVAPI has.
    cards: Vec<*mut c_void>,
    /// What kind of memory a card has (NV_GPU_RAM_TYPE), where the driver has the call.
    ram_type: Option<NvCardQuery<u32>>,
    /// The cards found that tell their hot spot or their memory's temperature.
    devices: Vec<NvCard>,
}

/// A card that tells its hot spot or its memory's temperature: where it sits, its handle, where it tells its hot spot
/// (if it does), and whether its memory tells its temperature.
#[derive(Clone, Copy, PartialEq, Debug)]
struct NvCard {
    at: PciAddress,
    handle: *mut c_void,
    hot_spot: Option<HotSpotFrom>,
    memory: bool,
}

/// Where a card tells its hot spot.
#[derive(Clone, Copy, PartialEq, Debug)]
enum HotSpotFrom {
    /// Its second thermal sensor (the cards before Blackwell).
    Sensor,
    /// Its register of it (Blackwell's).
    Register,
}

/// Where a card of `architecture` tells its hot spot, if it is known to (and, for a register, the driver can read one).
fn hot_spot_from(architecture: u32, registers: bool) -> Option<HotSpotFrom> {
    match architecture {
        a if a < NV_ARCHITECTURE_BLACKWELL => Some(HotSpotFrom::Sensor),
        NV_ARCHITECTURE_BLACKWELL if registers => Some(HotSpotFrom::Register),
        _ => None,
    }
}

/// A Blackwell hot spot register's word in °C, where it says one (none read, or not a temperature: nothing).
fn blackwell_hot_spot(raw: u64) -> Option<f32> {
    let celsius = (raw & 0xFFFF) as f32 / 256.0;
    (celsius > 0.0 && celsius < 255.0).then_some(celsius)
}

/// The registers a call of `read` reads at once: of 32 bits each, at most 256 (each one's word, where it was read;
/// nothing, where the call was refused).
type ReadRegisters<'a> = dyn FnMut(&[u32]) -> Option<Vec<Option<u32>>> + 'a;

/// The warmest of a card's memory chips (°C) whose memory controllers keep their temperatures (see the notes above),
/// its registers read through `read`: first whether its memory is on both sides and each partition's status, then
/// the words its statuses say hold a chip's temperature. None told, nothing.
fn gddr_warmest(read: &mut ReadRegisters) -> Option<f32> {
    let status_of = |partition: u32| NV_GDDR_STATUS + partition * NV_GDDR_PARTITION;
    let first: Vec<u32> = std::iter::once(NV_GDDR_CLAMSHELL).chain((0..NV_GDDR_PARTITIONS).map(status_of)).collect();
    let first = read(&first)?;
    let clamshell = first[0].is_some_and(|word| word >> 22 & 1 == 1);
    // Each partition's words holding a chip's temperature, by its status (one with nothing in it, none).
    let held = |status: u32| move |&&(_, bit): &&(u32, u32)| status >> bit & 1 == 1;
    let statuses: Vec<(u32, u32)> = (0..NV_GDDR_PARTITIONS).zip(&first[1..]).filter_map(|(partition, status)| Some((partition, (*status)?))).filter(|(_, status)| status & 0xFFFF_0000 != NV_POISON).collect();
    let words: Vec<u32> = statuses
        .iter()
        .flat_map(|&(partition, status)| NV_GDDR_PAIRS.iter().flatten().filter(held(status)).map(move |(slot, _)| NV_GDDR_DATA + partition * NV_GDDR_PARTITION + slot))
        .collect();
    if words.is_empty() {
        return None;
    }
    let read_words = read(&words)?;
    let word_at = |offset: u32| words.iter().position(|&at| at == offset).and_then(|index| read_words[index]);
    let celsius = |raw: u32| 2.0 * raw.min(0x50) as f32 - 40.0;
    let told = |byte: u32| byte != 0 && byte != 0xFF;
    let mut chips = Vec::new();
    for &(partition, status) in &statuses {
        for pair in NV_GDDR_PAIRS {
            // (The pair's chip: in the first of its words that holds a temperature.)
            let word = pair
                .iter()
                .filter(held(status))
                .filter_map(|(slot, _)| word_at(NV_GDDR_DATA + partition * NV_GDDR_PARTITION + slot))
                .find(|&word| word != 0 && word != u32::MAX && word & 0xFFFF_0000 != NV_POISON && told(word >> 16 & 0xFF));
            if let Some(word) = word {
                chips.push(celsius(word >> 16 & 0xFF));
                let behind = word >> 24 & 0xFF;
                if clamshell && told(behind) {
                    chips.push(celsius(behind));
                }
            }
        }
    }
    chips.into_iter().reduce(f32::max)
}

impl Nvapi {
    fn open() -> Option<Self> {
        let library = system_library(windows::core::w!("nvapi64.dll"))?;
        let opened = unsafe { Self::start(library) };
        if opened.is_none() {
            let _ = unsafe { FreeLibrary(library) };
        }
        opened
    }

    unsafe fn start(library: HMODULE) -> Option<Self> {
        // Every function is had from the one the library exports, by a number of its own.
        let query: unsafe extern "C" fn(u32) -> *const c_void = unsafe { export(library, s!("nvapi_QueryInterface")) }?;
        unsafe fn had<F>(query: unsafe extern "C" fn(u32) -> *const c_void, number: u32) -> Option<F> {
            let address = unsafe { query(number) };
            (!address.is_null()).then(|| unsafe { std::mem::transmute_copy(&address) })
        }
        let initialize: unsafe extern "C" fn() -> i32 = unsafe { had(query, 0x0150_E828) }?;
        let enumerate: unsafe extern "C" fn(*mut [*mut c_void; 64], *mut u32) -> i32 = unsafe { had(query, 0xE5AC_921F) }?;
        let bus = unsafe { had(query, 0x1BE0_B8E5) }?;
        let slot = unsafe { had(query, 0x2A0A_350F) }?;
        let architecture = unsafe { had(query, 0xD826_5D24) }?;
        let sensors = unsafe { had(query, 0x65FE_3AAD) }?;
        let registers = unsafe { had(query, 0x2EB3_C140) };
        let ram_type = unsafe { had(query, 0x57F7_CAAC) };
        if unsafe { initialize() } != NVAPI_OK {
            return None;
        }
        let (mut cards, mut count) = ([std::ptr::null_mut(); 64], 0u32);
        let listed = unsafe { enumerate(&mut cards, &mut count) } == NVAPI_OK;
        let cards = if listed { cards.into_iter().take(count as usize).collect() } else { Vec::new() };
        Some(Nvapi { sensors, registers, bus, slot, architecture, ram_type, cards, devices: Vec::new() })
    }

    /// Finds the card at `at`, kept if it is one that tells its hot spot or its memory's temperature: the cards asked
    /// where each sits till it is found, and that one alone what it is and, where the driver reads registers, what
    /// memory it has.
    fn find(&mut self, at: PciAddress) {
        for &card in &self.cards {
            let (mut on_bus, mut in_slot) = (0u32, 0u32);
            let placed = unsafe { (self.bus)(card, &mut on_bus) == NVAPI_OK && (self.slot)(card, &mut in_slot) == NVAPI_OK };
            if !placed || (on_bus, in_slot, 0) != at {
                continue;
            }
            let mut about = NvArchitecture { version: size_of::<NvArchitecture>() as u32 | 2 << 16, architecture: 0, implementation: 0, revision: 0 };
            let known = unsafe { (self.architecture)(card, &mut about) } == NVAPI_OK;
            let hot_spot = known.then(|| hot_spot_from(about.architecture, self.registers.is_some())).flatten();
            let memory = self.registers.is_some()
                && self.ram_type.is_some_and(|ram_type| {
                    let mut kind = 0u32;
                    (unsafe { ram_type(card, &mut kind) }) == NVAPI_OK && [NV_RAM_GDDR6X, NV_RAM_GDDR7].contains(&kind)
                });
            if hot_spot.is_some() || memory {
                self.devices.push(NvCard { at, handle: card, hot_spot, memory });
            }
            return;
        }
    }

    /// The registers at `offsets` of the card `card`, read in one call, where the driver reads registers (see
    /// `ReadRegisters`).
    fn read_registers(&self, card: *mut c_void, offsets: &[u32]) -> Option<Vec<Option<u32>>> {
        let registers = self.registers?;
        // (On the heap: the call's answer is 6 KB.)
        let mut ops = Box::new(NvRegisterOps { version: size_of::<NvRegisterOps>() as u32 | 1 << 16, count: offsets.len() as u32, ops: [NvRegisterOp::default(); 256] });
        for (op, &offset) in ops.ops.iter_mut().zip(offsets) {
            *op = NvRegisterOp { flags: NV_REGISTER_READ_32_GLOBAL, offset, ..NvRegisterOp::default() };
        }
        if unsafe { registers(card, &mut *ops) } != NVAPI_OK {
            return None;
        }
        Some(ops.ops[..offsets.len()].iter().map(|op| (op.status == 0).then_some(op.value as u32)).collect())
    }

    /// How warm the memory of the card at `at` is (°C): its warmest chip's, if it is one whose memory tells it (see
    /// `gddr_warmest`), each of its reads asked only as `awake` says it is just before.
    fn memory_temp(&self, at: PciAddress, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let card = self.devices.iter().find(|card| card.at == at && card.memory)?.handle;
        gddr_warmest(&mut |offsets| if awake() { self.read_registers(card, offsets) } else { None })
    }

    /// The warmest point of the chip of the card at `at` (°C), if it is one that tells it, asked only as `awake` says
    /// it is just before.
    fn hot_spot(&self, at: PciAddress, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let &NvCard { handle: card, hot_spot: from, .. } = self.devices.iter().find(|card| card.at == at)?;
        let from = from?;
        if !awake() {
            return None;
        }
        match from {
            HotSpotFrom::Sensor => {
                let mut read = NvThermalSensors { version: size_of::<NvThermalSensors>() as u32 | 2 << 16, mask: 1 << NV_HOT_SPOT, reserved: [0; 8], temperatures: [0; 32] };
                let told = unsafe { (self.sensors)(card, &mut read) } == NVAPI_OK;
                let raw = read.temperatures[NV_HOT_SPOT];
                (told && raw > 0 && raw < NV_NOTHING).then(|| raw as f32 / 256.0)
            }
            HotSpotFrom::Register => blackwell_hot_spot(self.read_registers(card, &[NV_BLACKWELL_HOT_SPOT_REGISTER])?[0]? as u64),
        }
    }
}

// (The library is left loaded: it has no call to close what `initialize` opened that every driver has.)

// ---- AMD: ADL (adl_sdk.h, adl_structures.h, adl_defines.h) ----

const ADL_OK: i32 = 0;
const ADL_MAX_PATH: usize = 256;
const ADL_ASIC_DISCRETE: i32 = 1 << 0;
const ADL_PMLOG_MAX_SENSORS: usize = 256;
/// The whole board's power, on newer cards; the chip's alone, on the rest.
const PMLOG_BOARD_POWER: usize = 73;
const PMLOG_ASIC_POWER: usize = 23;
const PMLOG_TEMPERATURE_HOTSPOT: usize = 27;
/// Its memory's temperature (°C).
const PMLOG_TEMPERATURE_MEM: usize = 9;
const PMLOG_FAN_RPM: usize = 14;
const PMLOG_INFO_ACTIVITY_GFX: usize = 19;
/// AMD's PCI vendor id 1002h, as ADL writes it: the hex digits read as a
/// decimal number (AMD's sample compares with 1002; ADL also lists other
/// makers' cards, an NVIDIA one as 10).
const AMD_VENDOR: i32 = 1002;

/// AdapterInfo, as Windows builds lay it out.
#[repr(C)]
struct AdapterInfo {
    size: i32,
    adapter_index: i32,
    udid: [u8; ADL_MAX_PATH],
    bus_number: i32,
    device_number: i32,
    function_number: i32,
    vendor_id: i32,
    adapter_name: [u8; ADL_MAX_PATH],
    display_name: [u8; ADL_MAX_PATH],
    present: i32,
    exist: i32,
    driver_path: [u8; ADL_MAX_PATH],
    driver_path_ext: [u8; ADL_MAX_PATH],
    pnp_string: [u8; ADL_MAX_PATH],
    os_display_index: i32,
}

/// ADLPMLogDataOutput.
#[repr(C)]
struct PmLogData {
    size: i32,
    /// Each sensor: whether it is supported, and its value.
    sensors: [(i32, i32); ADL_PMLOG_MAX_SENSORS],
}

type AdlContext = *mut c_void;

struct Adl {
    library: HMODULE,
    context: AdlContext,
    query: unsafe extern "C" fn(AdlContext, i32, *mut PmLogData) -> i32,
    destroy: unsafe extern "C" fn(AdlContext) -> i32,
    asic: unsafe extern "C" fn(AdlContext, i32, *mut i32, *mut i32) -> i32,
    /// Every AMD adapter ADL lists, by where it sits, with ADL's index for it.
    listed: Vec<(PciAddress, i32)>,
    /// The discrete cards found, likewise.
    adapters: Vec<(PciAddress, i32)>,
}

/// What ADL allocates with: memory it is given and never frees here (the
/// calls made return nothing allocated).
unsafe extern "system" fn adl_allocate(size: i32) -> *mut c_void {
    unsafe { HeapAlloc(GetProcessHeap().unwrap_or_default(), HEAP_ZERO_MEMORY, size.max(0) as usize) }
}

impl Adl {
    fn open() -> Option<Self> {
        let library = system_library(windows::core::w!("atiadlxx.dll"))?;
        let opened = unsafe { Self::start(library) };
        if opened.is_none() {
            let _ = unsafe { FreeLibrary(library) };
        }
        opened
    }

    unsafe fn start(library: HMODULE) -> Option<Self> {
        type Allocate = unsafe extern "system" fn(i32) -> *mut c_void;
        let create: unsafe extern "C" fn(Allocate, i32, *mut AdlContext) -> i32 = unsafe { export(library, s!("ADL2_Main_Control_Create")) }?;
        let destroy: unsafe extern "C" fn(AdlContext) -> i32 = unsafe { export(library, s!("ADL2_Main_Control_Destroy")) }?;
        let count: unsafe extern "C" fn(AdlContext, *mut i32) -> i32 = unsafe { export(library, s!("ADL2_Adapter_NumberOfAdapters_Get")) }?;
        let infos: unsafe extern "C" fn(AdlContext, *mut AdapterInfo, i32) -> i32 = unsafe { export(library, s!("ADL2_Adapter_AdapterInfo_Get")) }?;
        let asic = unsafe { export(library, s!("ADL2_Adapter_ASICFamilyType_Get")) }?;
        let query = unsafe { export(library, s!("ADL2_New_QueryPMLogData_Get")) }?;
        let mut context = std::ptr::null_mut();
        // Only the adapters that are there.
        if unsafe { create(adl_allocate, 1, &mut context) } != ADL_OK {
            return None;
        }
        let mut listed = Vec::new();
        let mut n = 0;
        if unsafe { count(context, &mut n) } == ADL_OK && n > 0 {
            let mut list: Vec<AdapterInfo> = (0..n).map(|_| unsafe { std::mem::zeroed() }).collect();
            let bytes = (list.len() * size_of::<AdapterInfo>()) as i32;
            if unsafe { infos(context, list.as_mut_ptr(), bytes) } == ADL_OK {
                for info in &list {
                    let address = (info.bus_number as u32, info.device_number as u32, info.function_number as u32);
                    // ADL lists a card once for each of its outputs.
                    if info.vendor_id == AMD_VENDOR && !listed.iter().any(|(at, _)| *at == address) {
                        listed.push((address, info.adapter_index));
                    }
                }
            }
        }
        Some(Adl { library, context, query, destroy, asic, listed, adapters: Vec::new() })
    }

    /// The discrete card at `at`, by its index among those found: found (and asked what it is) the first time it is
    /// asked for. None for graphics built into the CPU.
    fn adapter(&mut self, at: PciAddress) -> Option<usize> {
        if let Some(index) = self.adapters.iter().position(|(known, _)| *known == at) {
            return Some(index);
        }
        let &(_, adapter) = self.listed.iter().find(|(known, _)| *known == at)?;
        let (mut types, mut valid) = (0, 0);
        let read = unsafe { (self.asic)(self.context, adapter, &mut types, &mut valid) };
        (read == ADL_OK && valid & ADL_ASIC_DISCRETE != 0 && types & ADL_ASIC_DISCRETE != 0).then(|| {
            self.adapters.push((at, adapter));
            self.adapters.len() - 1
        })
    }

    fn power(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let adapter = self.adapters.get(index)?.1;
        if !awake() {
            return None;
        }
        let mut data = PmLogData { size: size_of::<PmLogData>() as i32, sensors: [(0, 0); ADL_PMLOG_MAX_SENSORS] };
        if unsafe { (self.query)(self.context, adapter, &mut data) } != ADL_OK {
            return None;
        }
        [PMLOG_BOARD_POWER, PMLOG_ASIC_POWER]
            .into_iter()
            .map(|sensor| data.sensors[sensor])
            .find(|(supported, _)| *supported != 0)
            .map(|(_, watts)| watts as f32)
    }

    /// What its driver logs of the card now: the warmest point of its chip and its memory's temperature (°C), its
    /// fans' speed (RPM: 0, its fans standing still, as a card's do while it is cool, at rest, not unread), and how
    /// busy its graphics engine is (%), each where it logs it.
    fn more(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<More> {
        let adapter = self.adapters.get(index)?.1;
        if !awake() {
            return None;
        }
        let mut data = PmLogData { size: size_of::<PmLogData>() as i32, sensors: [(0, 0); ADL_PMLOG_MAX_SENSORS] };
        if unsafe { (self.query)(self.context, adapter, &mut data) } != ADL_OK {
            return None;
        }
        let (supported, celsius) = data.sensors[PMLOG_TEMPERATURE_HOTSPOT];
        let hot_spot = (supported != 0 && celsius > 0).then_some(celsius as f32);
        let (supported, celsius) = data.sensors[PMLOG_TEMPERATURE_MEM];
        let memory_temp = (supported != 0 && celsius > 0).then_some(celsius as f32);
        let (supported, rpm) = data.sensors[PMLOG_FAN_RPM];
        let fan_rpm = (supported != 0 && rpm >= 0).then_some(rpm as u32);
        let (supported, share) = data.sensors[PMLOG_INFO_ACTIVITY_GFX];
        let busy = (supported != 0 && (0..=100).contains(&share)).then_some(share as f32);
        Some(More { hot_spot, memory_temp, fan_rpm, busy, ..More::default() })
    }
}

impl Drop for Adl {
    fn drop(&mut self) {
        unsafe {
            (self.destroy)(self.context);
            let _ = FreeLibrary(self.library);
        }
    }
}

// ---- Intel: IGCL (igcl_api.h) ----

const CTL_SUCCESS: u32 = 0;
/// The version of the library this is written for: 1.1.
const CTL_VERSION: u32 = 1 << 16 | 1;
const INTEL_VENDOR: u32 = 0x8086;
type CtlHandle = *mut c_void;

#[repr(C)]
struct CtlInitArgs {
    size: u32,
    version: u8,
    app_version: u32,
    flags: u32,
    supported_version: u32,
    application: [u32; 4],
}

/// `CtlAdapterProperties::graphics_adapter_properties`: the graphics are built into the CPU.
const CTL_ADAPTER_PROPERTIES_FLAG_INTEGRATED: u32 = 1;

#[repr(C)]
struct CtlAdapterProperties {
    size: u32,
    version: u8,
    device_id: *mut c_void,
    device_id_size: u32,
    device_type: i32,
    supported: u32,
    driver_version: u64,
    firmware_version: [u64; 3],
    pci_vendor_id: u32,
    pci_device_id: u32,
    rev_id: u32,
    eus_per_sub_slice: u32,
    sub_slices_per_slice: u32,
    slices: u32,
    name: [u8; 100],
    graphics_adapter_properties: u32,
    frequency: u32,
    pci_subsys_id: u16,
    pci_subsys_vendor_id: u16,
    bdf: [u8; 3],
    xe_cores: u32,
    reserved: [u8; 108],
}

/// A value the library tells, of some type and in some unit.
#[repr(C)]
#[derive(Clone, Copy)]
struct CtlItem {
    supported: bool,
    units: i32,
    kind: i32,
    /// A union of every type a value may have, the widest of them 8 bytes.
    value: u64,
}

impl CtlItem {
    /// The value as a number, whatever type it is told in; none where the library does not tell it.
    fn number(&self) -> Option<f64> {
        if !self.supported {
            return None;
        }
        let bytes = self.value.to_ne_bytes();
        Some(match self.kind {
            0 => bytes[0] as i8 as f64,
            1 => bytes[0] as f64,
            2 => i16::from_ne_bytes([bytes[0], bytes[1]]) as f64,
            3 => u16::from_ne_bytes([bytes[0], bytes[1]]) as f64,
            4 => i32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
            5 => u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
            6 => self.value as i64 as f64,
            7 => self.value as f64,
            8 => f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
            9 => f64::from_ne_bytes(bytes),
            _ => return None,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CtlPsu {
    supported: bool,
    kind: i32,
    energy: CtlItem,
    voltage: CtlItem,
}

/// ctl_power_telemetry_t, as the header has it at version 1.
#[repr(C)]
struct CtlTelemetry {
    size: u32,
    version: u8,
    time_stamp: CtlItem,
    gpu_energy: CtlItem,
    gpu_voltage: CtlItem,
    gpu_clock: CtlItem,
    gpu_temperature: CtlItem,
    global_activity: CtlItem,
    render_activity: CtlItem,
    media_activity: CtlItem,
    gpu_limited: [bool; 5],
    vram_energy: CtlItem,
    vram_voltage: CtlItem,
    vram_clock: CtlItem,
    vram_effective_clock: CtlItem,
    vram_read: CtlItem,
    vram_written: CtlItem,
    vram_temperature: CtlItem,
    vram_limited: [bool; 5],
    card_energy: CtlItem,
    psu: [CtlPsu; 5],
    fans: [CtlItem; 5],
    gpu_vr_temperature: CtlItem,
    vram_vr_temperature: CtlItem,
    sa_vr_temperature: CtlItem,
    gpu_effective_clock: CtlItem,
    gpu_over_voltage: CtlItem,
    gpu_power_percent: CtlItem,
    gpu_temperature_percent: CtlItem,
    vram_read_bandwidth: CtlItem,
    vram_write_bandwidth: CtlItem,
}

struct IntelDevice {
    at: PciAddress,
    /// Built into the CPU (not a card of its own).
    integrated: bool,
    handle: CtlHandle,
    /// The energy counter as last read, and when (the library's own clock, seconds): the power is what was
    /// drawn between two readings.
    last: std::cell::Cell<Option<(f64, f64)>>,
    /// The counter of the time any of its engines was busy (seconds) as last read, and when: how busy it was is the
    /// rise of the one over the other's between two readings.
    active: std::cell::Cell<Option<(f64, f64)>>,
}

struct Igcl {
    library: HMODULE,
    api: CtlHandle,
    close: unsafe extern "C" fn(CtlHandle) -> u32,
    telemetry: unsafe extern "C" fn(CtlHandle, *mut CtlTelemetry) -> u32,
    properties: unsafe extern "C" fn(CtlHandle, *mut CtlAdapterProperties) -> u32,
    /// Every device the library has.
    handles: Vec<CtlHandle>,
    /// Intel's graphics found, by where each sits.
    devices: Vec<IntelDevice>,
}

impl Igcl {
    fn open() -> Option<Self> {
        let library = system_library(windows::core::w!("ControlLib.dll"))?;
        let opened = unsafe { Self::start(library) };
        if opened.is_none() {
            let _ = unsafe { FreeLibrary(library) };
        }
        opened
    }

    unsafe fn start(library: HMODULE) -> Option<Self> {
        let init: unsafe extern "C" fn(*mut CtlInitArgs, *mut CtlHandle) -> u32 = unsafe { export(library, s!("ctlInit")) }?;
        let close: unsafe extern "C" fn(CtlHandle) -> u32 = unsafe { export(library, s!("ctlClose")) }?;
        let enumerate: unsafe extern "C" fn(CtlHandle, *mut u32, *mut CtlHandle) -> u32 = unsafe { export(library, s!("ctlEnumerateDevices")) }?;
        let properties = unsafe { export(library, s!("ctlGetDeviceProperties")) }?;
        let telemetry = unsafe { export(library, s!("ctlPowerTelemetryGet")) }?;
        let mut args = CtlInitArgs { size: size_of::<CtlInitArgs>() as u32, version: 0, app_version: CTL_VERSION, flags: 0, supported_version: 0, application: [0; 4] };
        let mut api: CtlHandle = std::ptr::null_mut();
        if unsafe { init(&mut args, &mut api) } != CTL_SUCCESS || api.is_null() {
            return None;
        }
        let mut found = Igcl { library, api, close, telemetry, properties, handles: Vec::new(), devices: Vec::new() };
        let mut count = 0u32;
        if unsafe { enumerate(api, &mut count, std::ptr::null_mut()) } != CTL_SUCCESS || count == 0 {
            return Some(found);
        }
        let mut handles = vec![std::ptr::null_mut(); count as usize];
        if unsafe { enumerate(api, &mut count, handles.as_mut_ptr()) } == CTL_SUCCESS {
            found.handles = handles.into_iter().take(count as usize).collect();
        }
        Some(found)
    }

    /// Intel's graphics at `at`, by its index among those found: the devices asked what each is till it is found,
    /// the first time it is asked for.
    fn device(&mut self, at: PciAddress) -> Option<usize> {
        if let Some(index) = self.devices.iter().position(|device| device.at == at) {
            return Some(index);
        }
        for &handle in &self.handles {
            // (The adapter's own identifier, as Windows has it, is asked for with the rest: 8 bytes for it.)
            let mut luid = [0u8; 8];
            let mut about: CtlAdapterProperties = unsafe { std::mem::zeroed() };
            about.size = size_of::<CtlAdapterProperties>() as u32;
            about.version = 2;
            about.device_id = luid.as_mut_ptr().cast();
            about.device_id_size = luid.len() as u32;
            let told = unsafe { (self.properties)(handle, &mut about) } == CTL_SUCCESS && about.pci_vendor_id == INTEL_VENDOR;
            if told && (about.bdf[0] as u32, about.bdf[1] as u32, about.bdf[2] as u32) == at {
                let integrated = about.graphics_adapter_properties & CTL_ADAPTER_PROPERTIES_FLAG_INTEGRATED != 0;
                self.devices.push(IntelDevice { at, integrated, handle, last: std::cell::Cell::new(None), active: std::cell::Cell::new(None) });
                return Some(self.devices.len() - 1);
            }
        }
        None
    }

    /// What the library reads of the graphics now, asked only as `awake` says they are just before.
    fn read(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<CtlTelemetry> {
        if !awake() {
            return None;
        }
        self.telemetry_of(index)
    }

    /// What the library reads of the graphics now (whoever asks has said they are awake just before).
    fn telemetry_of(&self, index: usize) -> Option<CtlTelemetry> {
        let mut read: CtlTelemetry = unsafe { std::mem::zeroed() };
        read.size = size_of::<CtlTelemetry>() as u32;
        read.version = 1;
        (unsafe { (self.telemetry)(self.devices.get(index)?.handle, &mut read) } == CTL_SUCCESS).then_some(read)
    }

    /// The watts drawn since it was last asked: the energy counter's rise over the time between.
    fn power(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<f32> {
        let read = self.read(index, awake)?;
        let now = (read.time_stamp.number()?, read.gpu_energy.number()?);
        let before = self.devices[index].last.replace(Some(now))?;
        let (seconds, joules) = (now.0 - before.0, now.1 - before.1);
        (seconds > 0.0 && joules >= 0.0).then(|| (joules / seconds) as f32)
    }

    fn more(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> Option<More> {
        let read = self.read(index, awake)?;
        let active = read.time_stamp.number().zip(read.global_activity.number());
        let busy = active.and_then(|now| busy_between(self.devices[index].active.replace(Some(now))?, now));
        Some(More {
            // (The temperature it gives is its warmest sensor's: no other to tell apart from it.)
            hot_spot: None,
            temp: read.gpu_temperature.number().filter(|celsius| *celsius > 0.0).map(|celsius| celsius as f32),
            memory_temp: read.vram_temperature.number().filter(|celsius| *celsius > 0.0).map(|celsius| celsius as f32),
            clock_mhz: read.gpu_clock.number().filter(|mhz| *mhz > 0.0).map(|mhz| mhz as f32),
            // (The fastest of the fans it reads; one it reads standing still is 0, not unread: a card's fans stop
            // while it is idle.)
            fan_rpm: read.fans.iter().filter_map(CtlItem::number).filter(|rpm| *rpm >= 0.0).fold(None, |fastest: Option<f64>, rpm| Some(fastest.map_or(rpm, |fastest| fastest.max(rpm)))).map(|rpm| rpm as u32),
            busy,
        })
    }

    /// Which of its readings the library gives for a device, for a report, asked only as `awake` says it is just
    /// before.
    fn told(&self, index: usize, awake: &mut dyn FnMut() -> bool) -> String {
        if !awake() {
            return "asleep, not asked".into();
        }
        let Some(read) = self.telemetry_of(index) else { return "telemetry not read".into() };
        let has = |item: &CtlItem| if item.supported { "yes" } else { "no" };
        format!(
            "temperature {}, memory temperature {}, clock {}, energy {}, fans {}",
            has(&read.gpu_temperature),
            has(&read.vram_temperature),
            has(&read.gpu_clock),
            has(&read.gpu_energy),
            read.fans.iter().filter(|fan| fan.supported).count()
        )
    }
}

impl Drop for Igcl {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.api);
            let _ = FreeLibrary(self.library);
        }
    }
}

#[cfg(test)]
mod tests {
    /// Made, it has opened none of the libraries: each waits for a card of its maker found awake.
    #[test]
    fn opens_no_library_till_a_card_is_looked_up() {
        let power = super::GpuPower::new();
        assert!(power.nvml.is_none() && power.nvapi.is_none() && power.adl.is_none() && power.igcl.is_none());
    }

    /// A process's use of the card in each of NVIDIA's samples is that of the engine it used most (its SMs, its
    /// encoder, its decoder: not its memory, which is no engine), its samples averaged.
    #[test]
    fn a_process_uses_a_card_as_its_busiest_engine_averaged() {
        let sample = |pid, sm, memory, encoder, decoder| super::NvmlProcessSample { pid, time_stamp: 1, sm, memory, encoder, decoder };
        let mut each = super::by_process(&[sample(7, 40, 90, 10, 0), sample(9, 98, 31, 0, 0), sample(7, 0, 0, 0, 60), sample(4, 0, 50, 0, 0)]);
        each.sort_by_key(|(pid, _)| *pid);
        assert_eq!(each, vec![(4, 0.0), (7, 50.0), (9, 98.0)]);
    }

    /// The NVIDIA card at the PCI address in GLANCE_TEST_NVIDIA_AT ("bus:device.function", hex, as nvidia-smi says
    /// it), busy with a CUDA program of another process meanwhile: that process is told busy through NVML, as Windows'
    /// counters may not tell it (`cargo test --lib -- --ignored nvml_tells_each_process`).
    #[test]
    #[ignore]
    fn nvml_tells_each_process_s_use() {
        let at = std::env::var("GLANCE_TEST_NVIDIA_AT").expect("GLANCE_TEST_NVIDIA_AT");
        let parts: Vec<u32> = at.split([':', '.']).map(|part| u32::from_str_radix(part, 16).expect("hex")).collect();
        let mut power = super::GpuPower::new();
        let reader = power.reader(0x10DE, (parts[0], parts[1], parts[2]), &mut || true).flatten().expect("found through NVML");
        std::thread::sleep(std::time::Duration::from_secs(1));
        let _ = power.processes(reader, &mut || true);
        std::thread::sleep(std::time::Duration::from_secs(1));
        let processes = power.processes(reader, &mut || true).expect("told");
        println!("{processes:?}");
        assert!(processes.iter().any(|(pid, used)| *pid != std::process::id() && *used > 50.0), "{processes:?}");
    }

    use super::*;
    use std::cell::{Cell, RefCell};

    thread_local! {
        /// What the libraries standing in for the makers' below were asked, in order.
        static ASKED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
        /// Whether the Arc card standing in for one below has gone to sleep.
        static ARC_ASLEEP: Cell<bool> = const { Cell::new(false) };
        /// Whether the NVIDIA card standing in for one below has gone to sleep.
        static NVIDIA_ASLEEP: Cell<bool> = const { Cell::new(false) };
    }

    fn asked(what: &'static str) {
        ASKED.with_borrow_mut(|asked| asked.push(what));
    }

    /// What was asked since this was last taken.
    fn taken() -> Vec<&'static str> {
        ASKED.with_borrow_mut(std::mem::take)
    }

    // NVML and NVAPI as they stand for NVIDIA's below: one card, on bus 2, of an architecture that tells its hot spot.
    unsafe extern "C" fn nvml_by_bus_id(_: *const u8, device: *mut NvmlDevice) -> i32 {
        asked("NVML: found");
        unsafe { *device = 1 as NvmlDevice };
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_power(_: NvmlDevice, _: *mut u32) -> i32 {
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_shutdown() -> i32 {
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvapi_bus(_: *mut c_void, bus: *mut u32) -> i32 {
        asked("NVAPI: where");
        unsafe { *bus = 2 };
        NVAPI_OK
    }
    unsafe extern "C" fn nvapi_slot(_: *mut c_void, slot: *mut u32) -> i32 {
        unsafe { *slot = 0 };
        NVAPI_OK
    }
    unsafe extern "C" fn nvapi_architecture(_: *mut c_void, about: *mut NvArchitecture) -> i32 {
        asked("NVAPI: what");
        unsafe { (*about).architecture = 0x190 };
        NVAPI_OK
    }
    unsafe extern "C" fn nvapi_sensors(_: *mut c_void, _: *mut NvThermalSensors) -> i32 {
        NVAPI_OK
    }

    // NVAPI as it stands for an RTX 50 card: Blackwell, its hot spot register read as an RTX 5080's was (30 °C), any
    // other register refused.
    unsafe extern "C" fn nvapi_blackwell(_: *mut c_void, about: *mut NvArchitecture) -> i32 {
        unsafe { (*about).architecture = 0x1B0 };
        NVAPI_OK
    }
    unsafe extern "C" fn nvapi_registers(_: *mut c_void, ops: *mut NvRegisterOps) -> i32 {
        let ops = unsafe { &mut *ops };
        asked("NVAPI: register");
        let only = &mut ops.ops[0];
        if ops.count != 1 || only.flags != NV_REGISTER_READ_32_GLOBAL || only.offset != NV_BLACKWELL_HOT_SPOT_REGISTER {
            return -1;
        }
        only.value = 0x4000_1E00;
        NVAPI_OK
    }

    /// An RTX 50 card is found as one that tells its hot spot where the driver reads registers, and its hot spot is
    /// read from its register alone (its sensors not asked): where the driver has no register call, it is not found so.
    #[test]
    fn reads_a_blackwell_cards_hot_spot_from_its_register() {
        let at = (2, 0, 0);
        let with = |registers| Nvapi { sensors: nvapi_sensors_asked, registers, bus: nvapi_bus, slot: nvapi_slot, architecture: nvapi_blackwell, ram_type: None, cards: vec![std::ptr::dangling_mut::<c_void>()], devices: Vec::new() };
        let mut nvapi = with(Some(nvapi_registers));
        nvapi.find(at);
        assert_eq!(nvapi.devices.iter().map(|card| (card.at, card.hot_spot, card.memory)).collect::<Vec<_>>(), [(at, Some(HotSpotFrom::Register), false)]);
        taken();
        assert_eq!(nvapi.hot_spot(at, &mut || true), Some(30.0));
        assert_eq!(taken(), ["NVAPI: register"]);
        assert_eq!(nvapi.hot_spot(at, &mut || false), None);
        assert!(taken().is_empty());
        let mut without = with(None);
        without.find(at);
        assert!(without.devices.is_empty());
    }

    /// A card's memory's temperature is its warmest chip's, of every partition's chips its status says are told: of
    /// each pair of words, the first holding a temperature (one with nothing in it, of the chip's poison or all ones,
    /// passed over for the next), the chip behind each where the memory is on both sides of the board, none behind it
    /// where it is not. A partition whose status is poison, or unread, has none. Its registers are read in two calls,
    /// the second only of the words its statuses say hold one.
    #[test]
    fn reads_the_warmest_memory_chip_from_its_registers() {
        let partition = |n: u32| n * NV_GDDR_PARTITION;
        // (A word with chip `front`'s byte and the one behind's.)
        let word = |front: u32, behind: u32| front << 16 | behind << 24;
        let registers = |clamshell: bool| {
            let mut map = std::collections::HashMap::new();
            map.insert(NV_GDDR_CLAMSHELL, u32::from(clamshell) << 22);
            // Partition A: both pairs' first words (45 °C and 54 °C), the one behind the first 56 °C.
            map.insert(NV_GDDR_STATUS + partition(0), 1 << 24 | 1 << 25);
            map.insert(NV_GDDR_DATA + partition(0), word(0x2D, 0x30));
            map.insert(NV_GDDR_DATA + partition(0) + 0x4, word(0x2F, 0xFF));
            // Partition B: poison (whose bits would say its second pair's words are told), its words not read (though
            // they say 120 °C).
            map.insert(NV_GDDR_STATUS + partition(1), NV_POISON);
            map.insert(NV_GDDR_DATA + partition(1) + 0x4, word(0x50, 0));
            // Partition C: its first pair's first word poison, its second 60 °C, its second pair's first word all ones.
            map.insert(NV_GDDR_STATUS + partition(2), 1 << 24 | 1 << 26 | 1 << 25);
            map.insert(NV_GDDR_DATA + partition(2), NV_POISON | 0x2A);
            map.insert(NV_GDDR_DATA + partition(2) + 0x8, word(0x32, 0));
            map.insert(NV_GDDR_DATA + partition(2) + 0x4, u32::MAX);
            map
        };
        let read_from = |map: &std::collections::HashMap<u32, u32>, calls: &mut Vec<Vec<u32>>, offsets: &[u32]| {
            calls.push(offsets.to_vec());
            Some(offsets.iter().map(|offset| map.get(offset).copied()).collect::<Vec<_>>())
        };
        for clamshell in [false, true] {
            let map = registers(clamshell);
            let mut calls = Vec::new();
            assert_eq!(gddr_warmest(&mut |offsets| read_from(&map, &mut calls, offsets)), Some(60.0));
            assert_eq!(calls.len(), 2);
            let mut words = calls[1].clone();
            words.sort();
            let mut asked = vec![NV_GDDR_DATA, NV_GDDR_DATA + 0x4, NV_GDDR_DATA + partition(2), NV_GDDR_DATA + partition(2) + 0x4, NV_GDDR_DATA + partition(2) + 0x8];
            asked.sort();
            assert_eq!(words, asked);
        }
        // The chip behind warmest: told only where the memory is on both sides.
        let mut map = registers(false);
        map.insert(NV_GDDR_DATA + partition(0), word(0x2D, 0x40));
        assert_eq!(gddr_warmest(&mut |offsets| read_from(&map, &mut Vec::new(), offsets)), Some(60.0));
        map.insert(NV_GDDR_CLAMSHELL, 1 << 22);
        assert_eq!(gddr_warmest(&mut |offsets| read_from(&map, &mut Vec::new(), offsets)), Some(88.0));
        // (Its byte held at 0x50: 120 °C at most.)
        map.insert(NV_GDDR_DATA + partition(0) + 0x4, word(0x7F, 0));
        assert_eq!(gddr_warmest(&mut |offsets| read_from(&map, &mut Vec::new(), offsets)), Some(120.0));
        // No partition telling one: one call, nothing. A call refused: nothing.
        let mut calls = Vec::new();
        let none = std::collections::HashMap::from([(NV_GDDR_STATUS, 0)]);
        assert_eq!(gddr_warmest(&mut |offsets| read_from(&none, &mut calls, offsets)), None);
        assert_eq!(calls.len(), 1);
        assert_eq!(gddr_warmest(&mut |_| None), None);
    }

    // NVAPI as it stands for a card whose memory is GDDR7 (an RTX 5080's), and for one whose is GDDR6.
    unsafe extern "C" fn nvapi_gddr7(_: *mut c_void, kind: *mut u32) -> i32 {
        asked("NVAPI: memory");
        unsafe { *kind = NV_RAM_GDDR7 };
        NVAPI_OK
    }
    unsafe extern "C" fn nvapi_gddr6(_: *mut c_void, kind: *mut u32) -> i32 {
        asked("NVAPI: memory");
        unsafe { *kind = 14 };
        NVAPI_OK
    }

    /// A card is found as one whose memory tells its temperature where its memory is GDDR6X or GDDR7 and the driver
    /// reads registers (an older one, whose hot spot is its sensor's, so too): not where its memory is another kind,
    /// nor where the driver has no register call (its memory not asked then). Found so, asleep, it is asked nothing.
    #[test]
    fn finds_a_cards_memory_temperature_where_its_memory_keeps_it() {
        let at = (2, 0, 0);
        let with = |registers, ram_type| Nvapi { sensors: nvapi_sensors_asked, registers, bus: nvapi_bus, slot: nvapi_slot, architecture: nvapi_architecture, ram_type, cards: vec![std::ptr::dangling_mut::<c_void>()], devices: Vec::new() };
        let found = |mut nvapi: Nvapi| {
            nvapi.find(at);
            nvapi.devices.iter().map(|card| (card.hot_spot, card.memory)).collect::<Vec<_>>()
        };
        taken();
        assert_eq!(found(with(Some(nvapi_registers), Some(nvapi_gddr7))), [(Some(HotSpotFrom::Sensor), true)]);
        assert_eq!(found(with(Some(nvapi_registers), Some(nvapi_gddr6))), [(Some(HotSpotFrom::Sensor), false)]);
        assert_eq!(taken(), ["NVAPI: where", "NVAPI: what", "NVAPI: memory", "NVAPI: where", "NVAPI: what", "NVAPI: memory"]);
        assert_eq!(found(with(None, Some(nvapi_gddr7))), [(Some(HotSpotFrom::Sensor), false)]);
        assert_eq!(found(with(Some(nvapi_registers), None)), [(Some(HotSpotFrom::Sensor), false)]);
        assert_eq!(taken(), ["NVAPI: where", "NVAPI: what", "NVAPI: where", "NVAPI: what"]);
        let mut gddr7 = with(Some(nvapi_registers), Some(nvapi_gddr7));
        gddr7.find(at);
        taken();
        assert_eq!(gddr7.memory_temp(at, &mut || false), None);
        assert!(taken().is_empty());
        // (Its registers refused but the hot spot's, as `nvapi_registers` stands: none read.)
        assert_eq!(gddr7.memory_temp(at, &mut || true), None);
        assert_eq!(taken(), ["NVAPI: register"]);
    }

    // NVML and NVAPI as they stand for NVIDIA's card being read below: each call takes long enough for the card to go
    // to sleep, and it has a fan.
    unsafe extern "C" fn nvml_power_meanwhile(_: NvmlDevice, _: *mut u32) -> i32 {
        asked("NVML: power");
        NVIDIA_ASLEEP.set(true);
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_fans_meanwhile(_: NvmlDevice, fans: *mut u32) -> i32 {
        asked("NVML: fans");
        NVIDIA_ASLEEP.set(true);
        unsafe { *fans = 1 };
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_fan_speed(_: NvmlDevice, _: u32, _: *mut u32) -> i32 {
        asked("NVML: fan speed");
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_clock(_: NvmlDevice, _: u32, mhz: *mut u32) -> i32 {
        asked("NVML: clock");
        unsafe { *mhz = 2422 };
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_busy(_: NvmlDevice, read: *mut NvmlUtilization) -> i32 {
        asked("NVML: busy");
        unsafe { (*read).gpu = 97 };
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvml_reasons(_: NvmlDevice, _: *mut u64) -> i32 {
        asked("NVML: reasons");
        NVML_SUCCESS
    }
    /// A process busy on the card in two of NVIDIA's samples a fifth of a second apart (1 s and 1.2 s, µs), and none
    /// sampled since the latest of them.
    unsafe extern "C" fn nvml_processes_busy(_: NvmlDevice, samples: *mut NvmlProcessSample, count: *mut u32, since: u64) -> i32 {
        if since >= 1_200_000 {
            return NVML_ERROR_NOT_FOUND;
        }
        let list = [NvmlProcessSample { pid: 7, time_stamp: 1_000_000, sm: 90, ..Default::default() }, NvmlProcessSample { pid: 7, time_stamp: 1_200_000, sm: 90, ..Default::default() }];
        unsafe {
            if samples.is_null() || (*count as usize) < list.len() {
                *count = list.len() as u32;
                return NVML_ERROR_INSUFFICIENT_SIZE;
            }
            std::ptr::copy_nonoverlapping(list.as_ptr(), samples, list.len());
            *count = list.len() as u32;
        }
        NVML_SUCCESS
    }
    /// Twenty samples of as many processes, but for room for twelve more than were told as it was asked how many there
    /// are: more sampled between the asks than there was room for, told how many there are then.
    unsafe extern "C" fn nvml_processes_growing(_: NvmlDevice, samples: *mut NvmlProcessSample, count: *mut u32, _: u64) -> i32 {
        let there = if samples.is_null() { 8 } else { 20 };
        unsafe {
            if samples.is_null() || *count < there {
                *count = there;
                return NVML_ERROR_INSUFFICIENT_SIZE;
            }
            for at in 0..there {
                *samples.add(at as usize) = NvmlProcessSample { pid: 100 + at, time_stamp: 10 + u64::from(at), sm: 50, ..Default::default() };
            }
            *count = there;
        }
        NVML_SUCCESS
    }
    fn nvml_of_processes(process_utilization: unsafe extern "C" fn(NvmlDevice, *mut NvmlProcessSample, *mut u32, u64) -> i32) -> Nvml {
        Nvml {
            library: HMODULE::default(),
            by_bus_id: nvml_by_bus_id,
            power_usage: nvml_power,
            clock_reasons: None,
            fans: None,
            clock: None,
            utilization: None,
            process_utilization: Some(process_utilization),
            processes_seen: Default::default(),
            shutdown: nvml_shutdown,
            devices: vec![((2, 0, 0), 1 as NvmlDevice)],
        }
    }

    /// A process busy all the while is told busy between two of NVIDIA's samples, asked more often than they are
    /// taken (NVML telling none taken since it was last asked): till the next sample was due after the last read (the
    /// time between two of them after it), and none from then on, a sample since listing it no longer.
    #[test]
    fn a_busy_process_stays_busy_between_nvidias_samples() {
        let nvml = nvml_of_processes(nvml_processes_busy);
        let read = std::time::Instant::now();
        let after = |milliseconds| read + std::time::Duration::from_millis(milliseconds);
        assert_eq!(nvml.processes(0, &mut || true, read), Some(vec![(7, 90.0)]));
        assert_eq!(nvml.processes(0, &mut || true, after(100)), Some(vec![(7, 90.0)]));
        assert_eq!(nvml.processes(0, &mut || true, after(199)), Some(vec![(7, 90.0)]));
        assert_eq!(nvml.processes(0, &mut || true, after(200)), Some(Vec::new()));
        let _ = taken();
        std::mem::forget(nvml);
    }

    /// More processes sampled between the asks than there was room for, they are asked for again from the same time,
    /// with room for as many as there are then: none is lost.
    #[test]
    fn samples_taken_between_the_asks_are_asked_for_again() {
        let nvml = nvml_of_processes(nvml_processes_growing);
        let told = nvml.processes(0, &mut || true, std::time::Instant::now()).expect("told");
        assert_eq!(told.len(), 20);
        assert!(told.iter().all(|(pid, used)| (100..120).contains(pid) && *used == 50.0), "{told:?}");
        let _ = taken();
        std::mem::forget(nvml);
    }

    /// Two processes sampled since the time asked from (5 and later: none since 6), the card going to sleep as it
    /// is asked how many there are.
    unsafe extern "C" fn nvml_processes_meanwhile(_: NvmlDevice, samples: *mut NvmlProcessSample, count: *mut u32, since: u64) -> i32 {
        if since >= 6 {
            asked("NVML: none since");
            return NVML_ERROR_NOT_FOUND;
        }
        if samples.is_null() {
            asked("NVML: how many processes");
            NVIDIA_ASLEEP.set(true);
            unsafe { *count = 2 };
            return NVML_ERROR_INSUFFICIENT_SIZE;
        }
        asked("NVML: processes");
        let list = [NvmlProcessSample { pid: 7, time_stamp: 5, sm: 90, ..Default::default() }, NvmlProcessSample { pid: 8, time_stamp: 6, decoder: 20, ..Default::default() }];
        unsafe {
            assert!(*count >= 2);
            std::ptr::copy_nonoverlapping(list.as_ptr(), samples, 2);
            *count = 2;
        }
        NVML_SUCCESS
    }
    unsafe extern "C" fn nvapi_sensors_asked(_: *mut c_void, _: *mut NvThermalSensors) -> i32 {
        asked("NVAPI: sensors");
        NVAPI_OK
    }

    /// Each call of a card's readings is made only as it is said awake just before it, not once for them all: an
    /// NVIDIA card gone to sleep as its power was read is asked nothing more (neither its fans, nor its hot spot, nor
    /// what holds its clock back), and one gone to sleep as its fans were counted has neither a fan's speed asked nor
    /// its hot spot. Awake all the while, each is asked.
    #[test]
    fn asks_each_reading_only_as_its_card_is_awake() {
        let at = (2, 0, 0);
        let nvml = Nvml {
            library: HMODULE::default(),
            by_bus_id: nvml_by_bus_id,
            power_usage: nvml_power_meanwhile,
            clock_reasons: Some(nvml_reasons),
            fans: Some((nvml_fans_meanwhile, nvml_fan_speed)),
            clock: Some(nvml_clock),
            utilization: Some(nvml_busy),
            process_utilization: Some(nvml_processes_meanwhile),
            processes_seen: Default::default(),
            shutdown: nvml_shutdown,
            devices: vec![(at, 1 as NvmlDevice)],
        };
        let nvapi = Nvapi { sensors: nvapi_sensors_asked, registers: None, bus: nvapi_bus, slot: nvapi_slot, architecture: nvapi_architecture, ram_type: None, cards: Vec::new(), devices: vec![NvCard { at, handle: std::ptr::dangling_mut::<c_void>(), hot_spot: Some(HotSpotFrom::Sensor), memory: false }] };
        let power = GpuPower { nvml: Some(Some(nvml)), nvapi: Some(Some(nvapi)), adl: None, igcl: None };
        let card = Reader::Nvidia(0);
        let mut awake = || !NVIDIA_ASLEEP.get();
        assert!(power.read(card, &mut awake).is_some());
        assert!(power.more(card, &mut awake).is_some_and(|more| more.hot_spot.is_none() && more.fan_rpm.is_none()));
        assert_eq!(power.limit(card, &mut awake), None);
        assert_eq!(taken(), ["NVML: power"]);
        NVIDIA_ASLEEP.set(false);
        power.more(card, &mut awake);
        assert_eq!(taken(), ["NVML: fans"]);
        NVIDIA_ASLEEP.set(false);
        power.limit(card, &mut awake);
        let more = power.more(card, &mut || true);
        assert_eq!(taken(), ["NVML: reasons", "NVML: fans", "NVML: fan speed", "NVAPI: sensors", "NVML: clock", "NVML: busy"]);
        assert_eq!(more.map(|more| (more.clock_mhz, more.busy)), Some((Some(2422.0), Some(97.0))));
        // (Each process's use: the card gone to sleep as it was asked how many there are, not asked for them. Awake,
        // they are told, and next asked from the latest of them on.)
        NVIDIA_ASLEEP.set(false);
        assert_eq!(power.processes(card, &mut awake), None);
        assert_eq!(taken(), ["NVML: how many processes"]);
        assert_eq!(power.processes(card, &mut || true), Some(vec![(7, 90.0), (8, 20.0)]));
        assert_eq!(taken(), ["NVML: how many processes", "NVML: processes"]);
        // (None sampled since, a sample due since they were read: none used the card.)
        let later = std::time::Instant::now() + std::time::Duration::from_secs(1);
        assert_eq!(power.nvml().unwrap().processes(0, &mut || true, later), Some(Vec::new()));
        assert_eq!(taken(), ["NVML: none since"]);
        // (Its libraries stand in for the makers' and have none to close.)
        std::mem::forget(power);
    }

    /// NVIDIA's card is looked up through NVML and then NVAPI, its maker's cards asked whether they are all awake just
    /// before each: one of them gone to sleep while NVML was opened and asked has NVAPI asked nothing (where it would
    /// ask each card where it sits), the look-up waiting, and once they are all awake again it goes on from NVAPI's
    /// step, NVML not asked again. A card of its maker asleep before any is asked, no library is opened, and a card of
    /// another maker waits for none.
    #[test]
    fn asks_each_library_only_as_its_makers_cards_are_awake() {
        let nvml = Nvml { library: HMODULE::default(), by_bus_id: nvml_by_bus_id, power_usage: nvml_power, clock_reasons: None, fans: None, clock: None, utilization: None, process_utilization: None, processes_seen: Default::default(), shutdown: nvml_shutdown, devices: Vec::new() };
        let nvapi = Nvapi { sensors: nvapi_sensors, registers: None, bus: nvapi_bus, slot: nvapi_slot, architecture: nvapi_architecture, ram_type: None, cards: vec![std::ptr::dangling_mut::<c_void>()], devices: Vec::new() };
        let mut power = GpuPower { nvml: Some(Some(nvml)), nvapi: Some(Some(nvapi)), adl: None, igcl: None };
        let at = (2, 0, 0);
        let mut awake = [true, false].into_iter();
        assert_eq!(power.reader(NVIDIA_VENDOR, at, &mut || awake.next().unwrap()), None);
        assert_eq!(taken(), ["NVML: found"]);
        assert_eq!(power.reader(NVIDIA_VENDOR, at, &mut || true), Some(Some(Reader::Nvidia(0))));
        assert_eq!(taken(), ["NVAPI: where", "NVAPI: what"]);
        assert_eq!(power.nvapi().map(|nvapi| nvapi.devices.len()), Some(1));
        // (Its libraries stand in for the makers' and have none to close.)
        std::mem::forget(power);
        let mut none_yet = GpuPower::new();
        for vendor in [NVIDIA_VENDOR, AMD_PCI_VENDOR, INTEL_VENDOR] {
            assert_eq!(none_yet.reader(vendor, at, &mut || false), None);
        }
        assert!(none_yet.nvml.is_none() && none_yet.nvapi.is_none() && none_yet.adl.is_none() && none_yet.igcl.is_none());
        assert_eq!(none_yet.reader(0x1AF4, at, &mut || false), Some(None));
    }

    // IGCL as it stands for Intel's below: each of its graphics' telemetry read takes long enough for the Arc card to
    // go to sleep.
    unsafe extern "C" fn igcl_telemetry(_: CtlHandle, read: *mut CtlTelemetry) -> u32 {
        asked("IGCL: telemetry");
        ARC_ASLEEP.set(true);
        unsafe { (*read).gpu_temperature.supported = true };
        CTL_SUCCESS
    }
    unsafe extern "C" fn igcl_properties(_: CtlHandle, _: *mut CtlAdapterProperties) -> u32 {
        CTL_SUCCESS
    }
    unsafe extern "C" fn igcl_close(_: CtlHandle) -> u32 {
        CTL_SUCCESS
    }

    /// Intel's graphics found are asked what they read, for a report, only where they are awake just before: an Arc
    /// card found awake, gone to sleep since (as the graphics in the CPU before it were asked), is asked nothing.
    #[test]
    fn describes_intels_graphics_asking_none_asleep() {
        let device = |at, handle: usize| IntelDevice { at, integrated: handle == 1, handle: handle as CtlHandle, last: Cell::new(None), active: Cell::new(None) };
        let devices = vec![device((0, 2, 0), 1), device((3, 0, 0), 2)];
        let igcl = Igcl { library: HMODULE::default(), api: std::ptr::null_mut(), close: igcl_close, telemetry: igcl_telemetry, properties: igcl_properties, handles: Vec::new(), devices };
        let power = GpuPower { nvml: None, nvapi: None, adl: None, igcl: Some(Some(igcl)) };
        let told = power.describe_intel(|at| at != (3, 0, 0) || !ARC_ASLEEP.get());
        assert_eq!(taken(), ["IGCL: telemetry"]);
        assert_eq!(told.as_deref(), Some("(0, 2, 0): temperature yes, memory temperature no, clock no, energy no, fans 0; (3, 0, 0): asleep, not asked"));
        std::mem::forget(power);
    }

    /// How busy Intel's graphics were is the rise of their busy time over their clock's between two readings, none
    /// where the clock stood or the count went back.
    #[test]
    fn tells_how_busy_intels_graphics_were_between_two_readings() {
        assert_eq!(super::busy_between((100.0, 40.0), (102.0, 41.5)), Some(75.0));
        assert_eq!(super::busy_between((100.0, 40.0), (100.0, 40.0)), None);
        assert_eq!(super::busy_between((100.0, 40.0), (101.0, 39.0)), None);
        assert_eq!(super::busy_between((100.0, 40.0), (101.0, 41.2)), Some(100.0));
    }

    #[test]
    fn lays_out_intels_structures() {
        use super::*;
        // As igcl_api.h lays them out, on 64-bit Windows.
        assert_eq!(size_of::<CtlItem>(), 24);
        assert_eq!(size_of::<CtlPsu>(), 8 + 2 * 24);
        assert_eq!(size_of::<CtlInitArgs>(), 4 + 4 + 4 + 4 + 4 + 16);
        assert_eq!(size_of::<CtlTelemetry>(), 8 + 8 * 24 + 8 + 7 * 24 + 8 + 24 + 5 * 56 + 5 * 24 + 9 * 24);
        assert_eq!(std::mem::offset_of!(CtlAdapterProperties, pci_vendor_id), 8 + 8 + 4 + 4 + 4 + 4 + 8 + 24);
        assert_eq!(std::mem::offset_of!(CtlAdapterProperties, bdf), 64 + 6 * 4 + 100 + 4 + 4 + 2 + 2);
        assert_eq!((size_of::<NvThermalSensors>(), size_of::<NvArchitecture>()), (168, 16));
        // (And as a program compiled against the header itself says they are.)
        assert_eq!((size_of::<CtlTelemetry>(), size_of::<CtlAdapterProperties>()), (1024, 320));
        assert_eq!(std::mem::offset_of!(CtlTelemetry, time_stamp), 8);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, gpu_energy), 32);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, gpu_clock), 80);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, gpu_temperature), 104);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, fans), 688);
        // A value in whichever type it is told.
        let item = |kind: i32, value: u64| CtlItem { supported: true, units: 0, kind, value };
        assert_eq!(item(9, 61.5f64.to_bits()).number(), Some(61.5));
        assert_eq!(item(8, 2400.0f32.to_bits() as u64).number(), Some(2400.0));
        assert_eq!(item(5, 1800).number(), Some(1800.0));
        assert_eq!(CtlItem { supported: false, ..item(9, 0) }.number(), None);
    }

    #[test]
    fn lays_out_the_vendors_structures() {
        // As their headers lay them out, on 64-bit Windows.
        assert_eq!(size_of::<super::AdapterInfo>(), 4 * 2 + 256 + 4 * 4 + 256 * 2 + 4 * 2 + 256 * 3 + 4);
        assert_eq!(size_of::<super::PmLogData>(), 4 + 256 * 8);
    }

    #[test]
    fn names_what_holds_a_clock_back() {
        use super::*;
        assert_eq!(limit_of(0), GpuLimit::Free);
        // Idle, and clocks the user set: nothing holding it back.
        assert_eq!(limit_of(0x1 | 0x2), GpuLimit::Free);
        assert_eq!(limit_of(SW_POWER_CAP), GpuLimit::Power);
        assert_eq!(limit_of(HW_SLOWDOWN | HW_POWER_BRAKE_SLOWDOWN), GpuLimit::Power);
        assert_eq!(limit_of(HW_SLOWDOWN | HW_THERMAL_SLOWDOWN), GpuLimit::Thermal);
        assert_eq!(limit_of(SW_POWER_CAP | SW_THERMAL_SLOWDOWN), GpuLimit::Thermal);
        assert_eq!(limit_of(HW_SLOWDOWN), GpuLimit::Hardware);
    }

    /// The cards before Blackwell tell their hot spot by their second sensor, Blackwell's by its register where the
    /// driver reads registers, and later architectures are not asked. A register's word is its low 16 bits in 1/256 °C
    /// (as an RTX 5080's read: 0x40001E00 is 30 °C), none where it says nothing.
    #[test]
    fn asks_each_architecture_for_its_hot_spot_where_it_keeps_it() {
        assert_eq!(hot_spot_from(0x190, true), Some(HotSpotFrom::Sensor));
        assert_eq!(hot_spot_from(0x190, false), Some(HotSpotFrom::Sensor));
        assert_eq!(hot_spot_from(0x1B0, true), Some(HotSpotFrom::Register));
        assert_eq!(hot_spot_from(0x1B0, false), None);
        assert_eq!(hot_spot_from(0x1C0, true), None);
        assert_eq!(blackwell_hot_spot(0x4000_1E00), Some(30.0));
        assert_eq!(blackwell_hot_spot(0x4000_1F70), Some(31.4375));
        assert_eq!(blackwell_hot_spot(0), None);
        assert_eq!(blackwell_hot_spot(0xFFFF), None);
        // The register call's structures as NVAPI lays them out (its version 1 is of this size).
        assert_eq!((size_of::<NvRegisterOp>(), size_of::<NvRegisterOps>()), (24, 8 + 256 * 24));
    }

    /// This PC's NVIDIA cards' hot spots and memory temperatures as Glance reads them, once a second for HOT_SPOT_SECS
    /// (10) seconds. Run by hand: a Blackwell card's hot spot, and any card's memory, need administrator rights.
    #[test]
    #[ignore = "reads this PC's NVIDIA cards; registers need administrator rights"]
    fn reads_this_pcs_hot_spots() {
        let mut nvapi = Nvapi::open().expect("NVAPI");
        let mut found = Vec::new();
        for &card in &nvapi.cards.clone() {
            let (mut on_bus, mut in_slot) = (0u32, 0u32);
            if unsafe { (nvapi.bus)(card, &mut on_bus) == NVAPI_OK && (nvapi.slot)(card, &mut in_slot) == NVAPI_OK } {
                found.push((on_bus, in_slot, 0));
            }
        }
        for &at in &found {
            nvapi.find(at);
        }
        let secs: u32 = std::env::var("HOT_SPOT_SECS").ok().and_then(|secs| secs.parse().ok()).unwrap_or(10);
        for _ in 0..secs {
            for card in &nvapi.devices {
                let (hot_spot, memory) = (nvapi.hot_spot(card.at, &mut || true), nvapi.memory_temp(card.at, &mut || true));
                println!("{:?} by {:?}: hot spot {hot_spot:?}, memory {memory:?} (told: {})", card.at, card.hot_spot, card.memory);
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }

    /// How busy this PC's NVIDIA cards are, as their driver counts it, each second for `BUSY_SECS` (5) seconds, to set
    /// beside nvidia-smi's GPU-Util. Run by hand.
    #[test]
    #[ignore = "reads this PC's NVIDIA cards"]
    fn reads_how_busy_this_pcs_cards_are() {
        let mut nvml = Nvml::open().expect("NVML");
        let index = (0..32).flat_map(|bus| (0..32).map(move |device| (bus, device, 0))).find_map(|at| nvml.device(at)).expect("a card");
        let secs: u32 = std::env::var("BUSY_SECS").ok().and_then(|secs| secs.parse().ok()).unwrap_or(5);
        for _ in 0..secs {
            let busy = nvml.busy(index, &mut || true);
            println!("{:?}: busy {busy:?}", nvml.devices[index].0);
            assert!(busy.is_some_and(|busy| (0.0..=100.0).contains(&busy)));
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}
