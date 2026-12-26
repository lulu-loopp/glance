//! System metrics: one PDH query for every rate counter, plus the direct APIs
//! PDH has no counter for (memory, NIC octets, GPU sensors, process list).

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};


use crate::dimm::Dimms;
use crate::gpu_libraries::{self, GpuLibraries};
use crate::guard::{self, Step};
use crate::gpu_power;
use crate::reading::{BatterySample, GameSample, GpuInfo, GpuSample, MemorySample, NetworkInfo, ProcessSample, Sample, StaticInfo, SystemSample, VolumeSample};
use crate::sensors::CpuReader;
use crate::mic::Microphone;
use crate::superio::SuperIo;
use windows::core::{w, PCWSTR};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromDeviceName, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, D3DKMT_ADAPTER_PERFDATA,
    D3DKMT_CLOSEADAPTER, D3DKMT_ADAPTERADDRESS, D3DKMT_ADAPTERTYPE, D3DKMT_NODE_PERFDATA, D3DKMT_OPENADAPTERFROMDEVICENAME,
    D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERTYPE,
    KMTQAITYPE_NODEPERFDATA,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_Get_Device_Interface_ListW,
    CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_PropertyW, CM_Locate_DevNodeW, CM_DEVNODE_STATUS_FLAGS, CM_GETIDLIST_FILTER_CLASS,
    CM_GETIDLIST_FILTER_PRESENT, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CM_PROB, CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS,
    DN_STARTED,
};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_InstanceId, DEVPKEY_Device_PowerData, DEVPROPTYPE};
use windows::Win32::System::Power::{CM_POWER_DATA, DEVICE_POWER_STATE, PowerDeviceD1, PowerDeviceD2, PowerDeviceD3};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, LUID, UNICODE_STRING};
use windows::Win32::Graphics::DXCore::{DXCoreCreateAdapterFactory, IDXCoreAdapter, IDXCoreAdapterFactory, IsIntegrated};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use crate::system_libraries::Optional;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetAdaptersAddresses, GetBestInterface, GetBestRoute, GetIfTable2, GAA_FLAG_SKIP_ANYCAST,
    GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH, MIB_IF_TABLE2, MIB_IPFORWARDROW,
};
use windows::Win32::Networking::WinSock::{IpDadStatePreferred, AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA,
    PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::GetTickCount64;

/// PDH_FMT_DOUBLE with PDH_FMT_NOCAP100, which lets a percentage counter
/// report above 100 (turbo frequencies do).
const PDH_FMT_DOUBLE_NOCAP100: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);

/// How many programs each ranking contributes; the page shows the top of
/// whichever ranking is chosen, and scrolls through the rest.
const TOP_PROCESSES: usize = 40;
const DRIVE_FIXED: u32 = 3;
/// How long a game can be away (another window in front, a screen that
/// draws nothing) and still be the same time playing it.
const PLAY_BREAK: Duration = Duration::from_secs(5 * 60);

struct Adapter {
    luid: (u32, i32),
    kmt_handle: u32,
    /// Its maker (its PCI vendor id), and where it sits on the PCI bus: which of the makers' libraries reads it, and
    /// which of that library's cards it is.
    vendor: u32,
    address: Option<gpu_power::PciAddress>,
    /// Its device, as Windows' device manager has it: whose power state says whether it sleeps (none where it is not
    /// found).
    device: Option<u32>,
    /// Whether it slept at the last sample (see `asleep`).
    asleep: bool,
    /// What Windows' counters counted of it at the last sample (see `Counted`), and whether its driver has counted
    /// how busy it is: from then on its use is told a sample late, as its driver's count is of then (see
    /// `of_one_time`), whether or not a sample has its driver's count.
    counted: Option<Counted>,
    driver_counts: bool,
}

/// How busy an adapter was as Windows' counters counted it, between two samples: the one taken at `at` and the one
/// before. Its driver's count, read as the sample at `at` asked for it, is of the same time (see `of_one_time`).
#[derive(Clone, Debug, PartialEq)]
struct Counted {
    at: Instant,
    usage: Option<f32>,
    engines: Option<Vec<(String, f32)>>,
}

/// What is read less often than every sample (see `Sampler::sample`).
#[derive(Default)]
struct Slow {
    processes: Vec<ProcessSample>,
    /// When `processes` was read (milliseconds since the Unix epoch).
    processes_t: u64,
    network: Option<NetworkInfo>,
}

/// Performance counters a machine may lack (disabled, or a display driver
/// too old for the GPU ones) are absent here; what they measure then goes
/// unreported, rather than everything else with it.
pub struct Sampler {
    /// Whether the hardware is read: its sensors (through the driver), its makers' libraries and drivers, and its
    /// firmware's readings. Not by a sampler of the meanwhile (see `meanwhile`).
    hardware: bool,
    /// When the system last started (see `Started`).
    started: Started,
    /// WSL, while its module is on.
    wsl: Option<crate::wsl::Wsl>,
    /// Docker, while its module is on.
    docker: Option<crate::docker::Docker>,
    query: PDH_HQUERY,
    cpu_utility: Option<PDH_HCOUNTER>,
    cpu_performance: Option<PDH_HCOUNTER>,
    /// The processor's nominal clock (MHz): what `cpu_performance` is a share of.
    cpu_nominal: Option<PDH_HCOUNTER>,
    /// Each logical processor's performance and nominal clock, and, on a
    /// processor with cores of more than one kind, its kind (see `Cores`).
    cores: Cores,
    /// The clock the nominal one is as this machine runs it (see `Reference`).
    reference: Reference,
    gpu_engine: Option<PDH_HCOUNTER>,
    gpu_dedicated: Option<PDH_HCOUNTER>,
    gpu_shared: Option<PDH_HCOUNTER>,
    disk_read: Option<PDH_HCOUNTER>,
    disk_write: Option<PDH_HCOUNTER>,
    /// Each physical drive's reading and writing (see `drive_rates`).
    drives_read: Option<PDH_HCOUNTER>,
    drives_written: Option<PDH_HCOUNTER>,
    disk_idle: Option<PDH_HCOUNTER>,
    /// The GPUs' last readings, kept through a momentary counter failure.
    /// Each processor's busy time at the last sample (see `Busy`).
    busy: Option<Busy>,
    processes: ProcessTable,
    slow: Slow,
    adapters: Vec<Adapter>,
    /// The GPU makers' libraries, on a thread of their own (none for a sampler of the meanwhile), what they read of
    /// each adapter, as last taken (see `sample_gpus`), and what the adapters' looking up through them has come to.
    libraries: Option<GpuLibraries>,
    /// Since when (in time awake) the readings are written down as begun, not yet taken to do the PC no harm (see
    /// `prove`).
    proving: Option<Duration>,
    from_libraries: Vec<Option<gpu_libraries::Read>>,
    gpus_found: gpu_libraries::Found,
    /// What was found of the rest of the hardware, for a report (`info.found` is these, then `gpus_found`'s), and
    /// whether `info.found` has changed since it was last told (see `found_anew`).
    hardware_found: Vec<String>,
    found_changed: bool,
    /// The totals at the last successful read of the interface table.
    net_prev: Option<(HashMap<u64, (u64, u64)>, Instant)>,
    /// Readers that need the driver; absent without it or without rights.
    cpu_sensors: Option<CpuReader>,
    /// What the CPU's graphics' plane drew at the last sample (see `CpuSensors::graphics_power`).
    graphics_power: Option<f32>,
    super_io: Option<crate::superio::Watched>,
    /// The board's chip was not looked at as Glance started, another
    /// program having the bus: looked for again every so often, since when.
    super_io_awaited: Option<Instant>,
    /// A laptop's fans, as its firmware reports them.
    laptop_fans: Option<LaptopFans>,
    dimms: Option<Dimms>,
    /// The modules' sensors were not looked at as Glance started, another program having the bus: looked for again
    /// every so often, since when.
    dimms_awaited: Option<Instant>,
    /// How many times they were looked for again, fewer having answered than there are modules (see `MODULES_AGAIN`).
    dimms_looked: u32,
    /// Whether the SMBus the modules are on does not answer (see `dimm::Missing::Silent`), as last read, and as last
    /// told (see `memory_bus_anew`).
    memory_bus_silent: bool,
    memory_bus_told: Option<bool>,
    mic: Option<Microphone>,
    /// Each process's GPU use at the last sample, by process id.
    /// Each process's use of the GPUs (unread where an instance of its
    /// was), from the last reading of the engine counters; `None` while
    /// they cannot be read.
    gpu_by_pid: Option<HashMap<usize, Option<f32>>>,
    /// The engine counters' instances at their last reading (see `engine_use`).
    engines_read: HashSet<String>,
    /// The adapter each process uses most, from the same reading.
    adapter_by_pid: HashMap<usize, (u32, i32)>,
    /// Each process's video memory, its dedicated part, and the part of the system's (counted for a card built into
    /// the processor: see `GpuInfo::memory`).
    gpu_process_memory: Option<PDH_HCOUNTER>,
    gpu_process_shared: Option<PDH_HCOUNTER>,
    /// The game being played: its program, when it was first seen, and when
    /// last.
    playing: Option<(String, Instant, Instant)>,
    /// The program last taken for a game by hand, as one presenting
    /// nothing: shown so while Glance's own window is the one in front.
    by_hand: Option<crate::presents::Presenting>,
    buf: Vec<u64>,
    /// Space on the drives, read on a thread of its own.
    spaces: Spaces,
    pub info: StaticInfo,
}

// PDH handles are plain pointers owned by this struct; it lives on one thread at a time.
unsafe impl Send for Sampler {}

/// (The readings change hands, as sensors come and go: a sampler let go of leaves no query behind.)
impl Drop for Sampler {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::Performance::PdhCloseQuery(self.query);
        }
        if self.proving.is_some() {
            guard::end(Step::Readings);
        }
    }
}

/// How long each part of making a sampler took, in the order they ran (see `Sampler::timed`).
pub type Parts = Vec<(&'static str, Duration)>;

/// The parts of making a sampler timed as they end, each from where the one before it ended, so that together they
/// take as long as all of it.
struct Timed {
    since: Instant,
    parts: Parts,
}

impl Timed {
    fn new() -> Self {
        Timed { since: Instant::now(), parts: Vec::new() }
    }

    /// `part` ended now.
    fn ended(&mut self, part: &'static str) {
        let now = Instant::now();
        self.parts.push((part, now - self.since));
        self.since = now;
    }
}

impl Sampler {
    /// A sampler of everything it can read.
    pub fn new() -> Self {
        Self::reading(true).0
    }

    /// A sampler of everything it can read, as `new`, with how long each part of making it took.
    pub fn timed() -> (Self, Parts) {
        Self::reading(true)
    }

    /// A sampler for the meanwhile, while the sensors' process is on its way: of the processors' and the memory's
    /// use, the network's and the drives' (and the GPUs' as Windows counts it), nothing that asks the hardware, the
    /// drives' models among it (see `drive_models`). That process looks at all of it as it starts, and the two are
    /// not to go through the same drivers at once (as they did at a sign-in on a laptop, both in its discrete GPU's).
    pub fn meanwhile() -> Self {
        Self::reading(false).0
    }

    /// A sampler, of the `hardware` too or not (see `hardware`), with how long each part of making it took.
    fn reading(hardware: bool) -> (Self, Parts) {
        let mut timed = Timed::new();
        let mut query = PDH_HQUERY::default();
        // Without a query no counter can be added, and every sample fails.
        let _ = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        let add = |path: PCWSTR| {
            let mut counter = PDH_HCOUNTER::default();
            (unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) } == ERROR_SUCCESS.0).then_some(counter)
        };
        let cpu_utility = add(w!(r"\Processor Information(_Total)\% Processor Utility"));
        let cpu_performance = add(w!(r"\Processor Information(_Total)\% Processor Performance"));
        // (Not the registry's ~MHz: on Intel's Core Ultra laptops it holds a clock far above the nominal one the
        // performance is counted against, and the clock read from it came to 8 and 10 GHz.)
        let cpu_nominal = add(w!(r"\Processor Information(_Total)\Processor Frequency"));
        let cores = Cores {
            classes: Cores::kinds_of_this_machine(),
            performance: add(w!(r"\Processor Information(*)\% Processor Performance")),
            nominal: add(w!(r"\Processor Information(*)\Processor Frequency")),
        };
        let gpu_engine = add(w!(r"\GPU Engine(*)\Utilization Percentage"));
        let gpu_dedicated = add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"));
        let gpu_shared = add(w!(r"\GPU Adapter Memory(*)\Shared Usage"));
        let gpu_process_memory = add(w!(r"\GPU Process Memory(*)\Dedicated Usage"));
        let gpu_process_shared = add(w!(r"\GPU Process Memory(*)\Shared Usage"));
        let disk_read = add(w!(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec"));
        let disk_write = add(w!(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec"));
        let drives_read = add(w!(r"\PhysicalDisk(*)\Disk Read Bytes/sec"));
        let drives_written = add(w!(r"\PhysicalDisk(*)\Disk Write Bytes/sec"));
        let disk_idle = add(w!(r"\PhysicalDisk(_Total)\% Idle Time"));
        // Rate counters need a first collection to diff against.
        unsafe { PdhCollectQueryData(query) };
        timed.ended("counters");
        let mut processes = ProcessTable::default();
        processes.sample(1, None);
        timed.ended("processes");

        let (adapters, gpus) = enumerate_gpus();
        timed.ended("GPUs");
        let cpu_key = w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        let mut found = Vec::new();
        let cards = || adapters.iter().zip(&gpus).map(|(adapter, gpu)| gpu_libraries::Card::new(gpu.name.clone(), adapter.vendor, adapter.address, adapter.device)).collect::<Vec<_>>();
        // (Looked at not at all where that stopped the PC.)
        let looks_at_gpus = hardware && guard::may(Step::Gpus);
        let gpus_found = if hardware && !looks_at_gpus { gpu_libraries::Found::default() } else { gpu_libraries::found_before(&cards()) };
        // Each GPU looked up through its maker's library, and read through it, on the libraries' own thread, from now:
        // nothing here waits for it (see `gpu_libraries`).
        let libraries = gpu_libraries_of(looks_at_gpus, cards, GpuLibraries::start);
        // (Each none for a sampler of the meanwhile.)
        let (mut cpu_sensors, mut super_io, mut dimms, mut laptop_fans) = (None, None, None, None);
        if hardware {
            cpu_sensors = look_at_cpu();
            timed.ended("CPU sensors");
            let (found_super_io, board_said) = look_at_board();
            timed.ended("board chip");
            let found_dimms = look_at_memory();
            timed.ended("memory sensors");
            let found_fans = look_at_fans();
            timed.ended("laptop fans");
            found = vec![
                format!("CPU sensors: {}", cpu_said(&cpu_sensors)),
                format!("Motherboard chip: {board_said}"),
                format!("Memory sensors: {}", found_dimms.as_ref().map_or_else(|why| why.describe().to_string(), Dimms::describe)),
                format!("Laptop fans: {}", found_fans.as_ref().map_or_else(Clone::clone, LaptopFans::describe)),
            ];
            if !looks_at_gpus {
                found.push(format!("GPU libraries: {}", guard::STOPPED));
            }
            if let Some(failed) = crate::pawnio::last_failure() {
                found.push(format!("PawnIO, the last that failed: {failed}"));
            }
            (super_io, dimms, laptop_fans) = (Some(found_super_io), Some(found_dimms), Some(found_fans));
            timed.ended("descriptions");
        } else {
            found.push("Sensors: not looked at yet (the sensors' process looks at them as it starts)".to_string());
        }
        let hardware_found = found.clone();
        // (Told the lights' program before it starts: started while the bus does not answer, it finds no module.)
        let memory_bus_silent = dimms.as_ref().and_then(|found| found.as_ref().err()) == Some(&crate::dimm::Missing::Silent);
        crate::openrgb::bus_silent(memory_bus_silent);
        if hardware {
            found.extend(gpus_found.lines.iter().cloned());
        }
        let modules = crate::smbios::memory_modules();
        timed.ended("memory modules");
        let drives = drive_models(hardware, crate::drives::models);
        timed.ended("drives");
        let network_adapter = default_interface().map(|adapter| adapter.model);
        let net_prev = net_octets().map(|adapters| (adapters, Instant::now()));
        timed.ended("network");
        let mic = Microphone::open();
        timed.ended("microphone");
        let started = Started::read();
        timed.ended("system's start");
        let info = StaticInfo {
            cpu_name: reg_string(cpu_key, w!("ProcessorNameString")),
            memory_modules: crate::smbios::describe(&modules),
            memory_speed: crate::smbios::speed(&modules),
            drives: drives.iter().map(|(_, name)| name.clone()).collect(),
            drive_ids: drives.iter().map(|(id, _)| *id).collect(),
            network_adapter,
            board: reg_string(w!(r"HARDWARE\DESCRIPTION\System\BIOS"), w!("BaseBoardProduct")),
            threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
            mem_total: performance_info().PhysicalTotal as u64 * performance_info().PageSize as u64,
            gpus,
            found,
        };
        let sampler = Sampler {
            hardware,
            query,
            cpu_utility,
            cpu_performance,
            cpu_nominal,
            cores,
            reference: Reference::of_this_machine(),
            gpu_engine,
            gpu_dedicated,
            gpu_shared,
            disk_read,
            disk_write,
            drives_read,
            drives_written,
            disk_idle,
            busy: Busy::now(),
            processes,
            slow: Slow::default(),
            from_libraries: Vec::new(),
            adapters,
            // (Read again and again from now: see `prove`.)
            proving: (hardware && guard::begin(Step::Readings)).then(crate::sensing::awake),
            libraries,
            gpus_found,
            hardware_found,
            found_changed: false,
            net_prev,
            cpu_sensors,
            graphics_power: None,
            super_io_awaited: super_io.as_ref().and_then(|found| found.as_ref().err()).filter(|why| crate::superio::waits_for_the_bus(why)).map(|_| Instant::now()),
            dimms_awaited: dimms.as_ref().is_some_and(|found| found.as_ref().map_or_else(|why| why.looked_for_again(), |found| found.missing() > 0)).then(Instant::now),
            dimms_looked: 0,
            super_io: super_io.and_then(Result::ok).map(crate::superio::Watched::new),
            laptop_fans: laptop_fans.and_then(Result::ok),
            memory_bus_silent,
            memory_bus_told: None,
            dimms: dimms.and_then(Result::ok),
            mic,
            gpu_by_pid: None,
            engines_read: HashSet::new(),
            adapter_by_pid: HashMap::new(),
            gpu_process_memory,
            gpu_process_shared,
            playing: None,
            by_hand: None,
            buf: Vec::new(),
            spaces: Spaces::start(),
            info,
            started,
            wsl: None,
            docker: None,
        };
        timed.ended("the rest");
        (sampler, timed.parts)
    }

    /// The game to show: of the programs presenting frames, the game in front,
    /// else a game on the pointer's screen, else a game on another.
    /// A game is one whose window covers its screen, or (asked for by hand,
    /// see `presents::GameMode`) the one in front.
    /// Named by its window's title, its program from the process list, and
    /// its use of the machine from the counters (never by opening its
    /// process: anti-cheat watches for that). `collected` says whether the
    /// counters were read this time.
    fn game(&mut self, collected: bool) -> Option<GameSample> {
        // A game: a program presenting frames whose window covers its screen.
        let front = crate::presents::game_mode() == crate::presents::GameMode::On;
        let found: Vec<crate::presents::Presenting> = crate::presents::presenting().into_iter().filter(|p| p.fills_screen || (front && p.in_front)).collect();
        let now = Instant::now();
        let chosen = found
            .iter()
            .find(|p| p.in_front)
            .or_else(|| found.iter().find(|p| p.under_pointer))
            .or_else(|| found.first())
            .cloned();
        if !front {
            self.by_hand = None;
        }
        // Taken for a game by hand, the window in front is one though it presents nothing just now: its frames are
        // none a second, not unknown. With Glance's own window in front (or the desktop), the one taken last, while it runs.
        let quiet = || crate::presents::in_front().or_else(|| self.by_hand.clone().filter(|last| self.processes.name_of(last.pid as usize).is_some()));
        // (Where frames cannot be counted, one taken by hand presents none known, not none.)
        let counted = chosen.is_some() || crate::presents::counting();
        let chosen = chosen.or_else(|| front.then(quiet).flatten());
        if let Some(taken) = chosen.as_ref().filter(|chosen| front && !chosen.fills_screen) {
            self.by_hand = Some(crate::presents::Presenting { stats: crate::frames::FrameStats { fps: 0.0, low: None, longest_ms: 0.0 }, ..taken.clone() });
        }
        let Some(presenting) = chosen.as_ref() else {
            // The game turned off by hand has gone: the next is shown as found.
            if crate::presents::game_mode() == crate::presents::GameMode::Off {
                crate::presents::set_game_mode(crate::presents::GameMode::Auto);
            }
            self.forget_playing(now);
            return None;
        };
        let pid = presenting.pid as usize;
        let program = self.processes.name_of(pid).unwrap_or_default();
        // The same game again soon after it was last seen is the same time
        // playing it (a look at another window, a loading screen that drew
        // nothing).
        let start = match &self.playing {
            Some((was, start, last)) if *was == program && now.duration_since(*last) < PLAY_BREAK => *start,
            _ => now,
        };
        self.playing = Some((program.clone(), start, now));
        let playing_s = now.duration_since(start).as_secs();
        let usage = self.processes.usage_of(pid);
        // What holds its card back, as its maker's library last read it (see `sample_gpus`), of a card awake.
        let used = self.adapter_by_pid.get(&pid).and_then(|luid| self.adapters.iter().position(|a| a.luid == *luid));
        let gpu_limit = used.filter(|at| !self.adapters[*at].asleep).and_then(|at| self.from_libraries.get(at)?.as_ref()?.limit);
        // Its memory on the card it uses most (or on every card, while it
        // uses none), as that card's is told (see `GpuInfo::memory`); unread
        // where an instance of it is.
        let card = self.adapter_by_pid.get(&pid).copied();
        let cards: Vec<(&Adapter, &GpuInfo)> = self.adapters.iter().zip(&self.info.gpus).filter(|(adapter, _)| card.is_none_or(|card| adapter.luid == card)).collect();
        let integrated: Vec<(u32, i32)> = cards.iter().filter(|(_, gpu)| gpu.integrated).map(|(adapter, _)| adapter.luid).collect();
        // (No more than the card has, or the cards together: past that, the counter says nothing.)
        let most = cards.iter().map(|(_, gpu)| gpu.memory()).sum();
        let vram = self.gpu_process_memory.filter(|_| collected).and_then(|counter| {
            let own = read_array(counter, &mut self.buf)?;
            let shared = match self.gpu_process_shared {
                Some(counter) if !integrated.is_empty() => read_array(counter, &mut self.buf)?,
                _ => Vec::new(),
            };
            process_vram(own, shared, pid, card, &integrated, most)
        });
        Some(GameSample {
            name: if presenting.title.is_empty() { program.clone() } else { presenting.title.clone() },
            program: program.clone(),
            pid: presenting.pid,
            fps: counted.then_some(presenting.stats.fps),
            low: presenting.stats.low.filter(|_| counted),
            longest_ms: counted.then_some(presenting.stats.longest_ms),
            refresh_hz: presenting.refresh_hz,
            screen: presenting.screen,
            gpu_index: self.adapter_by_pid.get(&pid).and_then(|luid| self.adapters.iter().position(|a| a.luid == *luid)),
            cpu: usage.map(|(cpu, _)| cpu),
            // A process the counters list nothing for uses no GPU.
            gpu: self.gpu_by_pid.as_ref().and_then(|by_pid| by_pid.get(&pid).copied().unwrap_or(Some(0.0))),
            mem: usage.map(|(_, mem)| mem),
            vram,
            gpu_limit,
            playing_s,
            by_hand: !presenting.fills_screen,
        })
    }

    /// Forgets the game played once it has been gone a while.
    fn forget_playing(&mut self, now: Instant) {
        if self.playing.as_ref().is_some_and(|(_, _, last)| now.duration_since(*last) >= PLAY_BREAK) {
            self.playing = None;
        }
    }

    /// Takes one sample. Reading the process list and the network adapters is
    /// the expensive part and nothing charts it, so the caller says when it is
    /// worth refreshing. Returns `None` when PDH has no valid data for this
    /// interval (it reports that for a tick now and then, e.g. after resume).
    /// A sample now; `refresh_slow`, with what is read less often read
    /// again; `wsl` and `docker`, with those watched (their modules on); samples taken every `interval`.
    pub fn sample(&mut self, refresh_slow: bool, wsl: bool, docker: bool, limits: bool, ports: bool, interval: Duration) -> Option<Sample> {
        // Watched only while asked for: nothing is read for them otherwise.
        if wsl != self.wsl.is_some() {
            self.wsl = wsl.then(crate::wsl::Wsl::new);
        }
        if docker != self.docker.is_some() {
            self.docker = docker.then(|| crate::docker::Docker::new(interval));
        }
        if let Some(docker) = &self.docker {
            docker.pace(interval);
        }
        // Counters not collected this time read as absent, not as their
        // last values; what does not depend on them is sampled regardless.
        let collected = unsafe { PdhCollectQueryData(self.query) } == ERROR_SUCCESS.0;
        let counter = |counter: Option<PDH_HCOUNTER>| counter.filter(|_| collected);

        let drive_rates = {
            let read = counter(self.drives_read).and_then(|counter| read_array(counter, &mut self.buf)).unwrap_or_default();
            let written = counter(self.drives_written).and_then(|counter| read_array(counter, &mut self.buf)).unwrap_or_default();
            drive_rates(&read, &written)
        };
        // Each thread's load in its processor's place, and the whole processor's (see `Busy::loads`).
        let busy = Busy::now();
        let (cpu, threads) = match (&self.busy, &busy) {
            (Some(before), Some(now)) => now.loads(before),
            _ => (None, Vec::new()),
        };
        self.busy = busy;
        // Looked up each time: processors can be added while Glance runs.
        let (group_starts, processors) = processor_groups();
        // The clock now, the nominal clock times the share of it the processors ran at, as Task Manager's speed is; the
        // nominal clock as this machine runs it (see `Reference`). (Without either counter the clock is not read: shown
        // as its nominal, it looked read when it was not.)
        let performance = counter(self.cpu_performance).and_then(|c| read_scalar(c, PDH_FMT_DOUBLE_NOCAP100));
        let nominal = counter(self.cpu_nominal).and_then(|c| read_scalar(c, PDH_FMT_DOUBLE)).filter(|mhz| *mhz > 0.0);
        let reference = nominal.map_or(1.0, |nominal| self.reference.scale(nominal));
        // Each thread's clock, and each kind of core's.
        let (kinds_ghz, threads_ghz) = if collected { self.cores.read(&group_starts, processors, reference, &mut self.buf) } else { (Vec::new(), Vec::new()) };
        let utility = counter(self.cpu_utility).and_then(|c| read_scalar(c, PDH_FMT_DOUBLE_NOCAP100)).map(|utility| utility as f32);

        // The driver installed meanwhile: what reads through it, not had without it, opened now.
        if self.hardware && crate::pawnio::arrived() {
            self.driver_arrived();
        }
        if self.proving.is_some_and(|since| crate::sensing::awake().saturating_sub(since) >= guard::PROVEN_AFTER) {
            self.proving = None;
            guard::end(Step::Readings);
        }
        // (Read before the GPUs: Intel's graphics built into the CPU take their power from it.)
        let cpu_sensors = self.cpu_sensors.as_mut().map(|cpu| cpu.read(limits));
        self.graphics_power = cpu_sensors.as_ref().and_then(|sensors| sensors.graphics_power);
        let gpus = self.sample_gpus(collected, interval);

        if refresh_slow {
            // A process's share of every processor there is now.
            self.slow.processes = self.processes.sample(processors, self.gpu_by_pid.as_ref());
            self.slow.processes_t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
            self.slow.network = default_interface();
        }

        // Traffic since the last successful read, over the time since then:
        // a read that fails counts nothing, and the next spans both. Each
        // adapter against its own last count: one that has just appeared
        // counts from its next read, one whose counters restarted counts
        // from zero.
        let now = Instant::now();
        let octets = net_octets();
        // No rate without two reads to take it between.
        let (net_down, net_up) = match (&octets, &self.net_prev) {
            (Some(adapters), Some((before, at))) => {
                let dt = now.duration_since(*at).as_secs_f64();
                let moved = |now: u64, then: u64| if now >= then { now - then } else { now };
                let (down, up) = adapters.iter().fold((0u64, 0u64), |(down, up), (luid, (rx, tx))| match before.get(luid) {
                    Some((rx_then, tx_then)) => (down + moved(*rx, *rx_then), up + moved(*tx, *tx_then)),
                    None => (down, up),
                });
                (Some(down as f64 / dt), Some(up as f64 / dt))
            }
            _ => (None, None),
        };
        if let Some(adapters) = octets {
            self.net_prev = Some((adapters, now));
        }
        let (down, up) = self
            .net_prev
            .as_ref()
            .map_or((0, 0), |(adapters, _)| adapters.values().fold((0, 0), |(down, up), (rx, tx)| (down + rx, up + tx)));

        let perf = performance_info();
        let page = perf.PageSize as u64;
        Some(Sample {
            t: SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64,
            cpu,
            cpu_utility: utility,
            threads,
            ghz: nominal.zip(performance).map(|(nominal, performance)| clock_ghz(nominal, performance, reference) as f32),
            kinds_ghz,
            threads_ghz,
            memory: MemorySample {
                used: (perf.PhysicalTotal - perf.PhysicalAvailable) as u64 * page,
                committed: perf.CommitTotal as u64 * page,
                commit_limit: perf.CommitLimit as u64 * page,
                cached: perf.SystemCache as u64 * page,
            },
            gpus,
            net_down,
            net_up,
            net_total_down: down,
            net_total_up: up,
            ping_ms: None,
            ping_loss: None,
            network: self.slow.network.clone(),
            disk_read: counter(self.disk_read).and_then(|c| read_scalar(c, PDH_FMT_DOUBLE)),
            disk_write: counter(self.disk_write).and_then(|c| read_scalar(c, PDH_FMT_DOUBLE)),
            drive_rates,
            disk_active: counter(self.disk_idle).and_then(|c| read_scalar(c, PDH_FMT_DOUBLE)).map(|idle| (100.0 - idle).clamp(0.0, 100.0) as f32),
            volumes: self.spaces.take(),
            processes: self.slow.processes.clone(),
            processes_t: self.slow.processes_t,
            system: SystemSample {
                uptime_s: self.started.uptime_s(),
                processes: perf.ProcessCount,
                threads: perf.ThreadCount,
                handles: perf.HandleCount,
            },
            battery: battery(self.hardware),
            cpu_sensors,
            board: self.board(),
            drive_temps: if self.hardware { crate::drives::temperatures() } else { Vec::new() },
            dimm_temps: self.dimm_temps(),
            mic_muted: self.mic.as_ref().and_then(Microphone::muted),
            wsl: self.wsl.as_mut().map(|wsl| wsl.read(self.gpu_by_pid.as_ref(), &self.processes.names)),
            docker: self.docker.as_ref().and_then(crate::docker::Docker::read),
            // (Each named as the processes listed last name it: see `ports`.)
            ports: ports.then(|| crate::ports::listening(&crate::ports::sockets(), |pid| self.processes.name_of(pid as usize).map(|name| (name, self.processes.is_service(pid as usize))))),
            game: self.game(collected),
            // (Read in Glance's own process, as each sample comes to it: see `lib`.)
            devices: Vec::new(),
        })
    }

    /// Each adapter's readings. Each counter is read on its own: one that
    /// cannot be read leaves its readings unread ("—"), and the others and
    /// what each driver gives (temperature, fan, clock, power) stand.
    /// Uncollected (`collected` false), the counters would only repeat their
    /// last values, and all of theirs are unread. What the makers' libraries
    /// give is what they last read, taken as it is (read on their own thread
    /// as the sample before asked, samples `interval` apart), and asked again.
    /// Where a driver counts how busy its card is, that count is of the time
    /// before the sample before (as it was read): the card's use is told of
    /// that time, Windows' counters' of it and the driver's together (see
    /// `of_one_time`).
    fn sample_gpus(&mut self, collected: bool, interval: Duration) -> Vec<GpuSample> {
        let engines = if collected { self.engine_use() } else { None };
        // (The libraries are asked again after this: what they read next begins after it.)
        let sampled = Instant::now();
        if engines.is_none() {
            // The processes kept from an earlier look no longer know theirs.
            self.gpu_by_pid = None;
            self.slow.processes.iter_mut().for_each(|process| process.gpu = None);
        }
        // Each adapter's memory in use, unread where any of its instances is.
        let mut memory = |counter: Option<PDH_HCOUNTER>| -> Option<HashMap<(u32, i32), Option<u64>>> {
            let mut per_adapter: HashMap<(u32, i32), Option<u64>> = HashMap::new();
            for (name, value) in read_array(counter?, &mut self.buf)? {
                if let Some(luid) = parse_luid(&name) {
                    let total = per_adapter.entry(luid).or_insert(Some(0));
                    *total = total.zip(value).map(|(total, value)| total + value as u64);
                }
            }
            Some(per_adapter)
        };
        let (dedicated, shared) = if collected { (memory(self.gpu_dedicated), memory(self.gpu_shared)) } else { (None, None) };
        self.from_libraries = self.libraries.as_ref().map_or_else(Vec::new, |libraries| libraries.take(interval * FROM_LIBRARIES_FOR));
        let mut found_gpus = false;
        if let Some(libraries) = &self.libraries {
            if let Some(found) = libraries.found() {
                found_gpus = true;
                self.gpus_found = found;
                self.info.found = self.hardware_found.iter().chain(&self.gpus_found.lines).cloned().collect();
                self.found_changed = true;
            }
            if let Some(stuck) = libraries.stuck() {
                crate::journal::note(stuck);
            }
        }
        // (One more may be read from now.)
        if found_gpus {
            self.prove();
        }
        let (from_libraries, integrated) = (&self.from_libraries, &self.gpus_found.integrated);
        let (gpu_by_pid, adapter_by_pid) = (&mut self.gpu_by_pid, &mut self.adapter_by_pid);
        // Whether each sleeps now, asked of each just before it is read (see `read_gpus`).
        read_gpus(self.hardware, &mut self.adapters, &DeviceManager, |at, adapter: &mut Adapter, asked| {
            // An adapter the counters list nothing for has nothing
            // running; one with an instance not read has no use known.
            let kinds: Option<Vec<(String, f32)>> = engines.as_ref().filter(|(_, unread)| !unread.contains(&adapter.luid)).map(|(engines, _)| {
                let mut kinds: Vec<(String, f32)> = Vec::new();
                for ((luid, _), (kind, usage)) in engines {
                    if *luid != adapter.luid {
                        continue;
                    }
                    let usage = usage.min(100.0) as f32;
                    match kinds.iter_mut().find(|(known, _)| known == kind) {
                        Some((_, busiest)) => *busiest = busiest.max(usage),
                        None => kinds.push((kind.clone(), usage)),
                    }
                }
                kinds.sort_by(|a, b| a.0.cmp(&b.0));
                kinds
            });
            let counted = GpuSample {
                usage: kinds.as_ref().map(|kinds| kinds.iter().map(|(_, usage)| *usage).fold(0.0, f32::max)),
                engines: kinds,
                mem_used: dedicated.as_ref().and_then(|used| used.get(&adapter.luid).copied().unwrap_or(Some(0))),
                shared_used: shared.as_ref().and_then(|used| used.get(&adapter.luid).copied().unwrap_or(Some(0))),
                temp: None,
                hot_spot: None,
                memory_temp: None,
                fan_rpm: None,
                clock_mhz: None,
                power: None,
                limit: None,
                asleep: adapter.asleep,
            };
            let before = adapter.counted.replace(Counted { at: sampled, usage: counted.usage, engines: counted.engines.clone() });
            let libraries = from_libraries.get(at).cloned().flatten();
            let driver = libraries.as_ref().filter(|_| asked).and_then(|read| read.more.busy.zip(read.more_began));
            // (Each process's use of it as its driver counts it, besides Windows' counters'.)
            if let Some(processes) = libraries.as_ref().filter(|_| asked).and_then(|read| read.processes.as_deref()) {
                by_driver(gpu_by_pid, adapter_by_pid, adapter.luid, processes);
            }
            adapter.driver_counts |= driver.is_some();
            let gpu = if asked { from_driver(libraries.as_ref(), integrated.get(at).copied().unwrap_or(false), self.graphics_power, adapter, counted) } else { counted };
            of_one_time(gpu, before.as_ref(), driver, adapter.driver_counts, sampled)
        })
    }

    /// What was found of the hardware, for a report, if it has changed since this was last asked (the GPUs' makers'
    /// libraries are looked up apart from the first look at the hardware, and their cards' lines come later).
    pub fn found_anew(&mut self) -> Option<Vec<String>> {
        std::mem::take(&mut self.found_changed).then(|| self.info.found.clone())
    }

    /// Each engine's use (its kind, and percent), by adapter and engine,
    /// and the adapters with an instance not read this time; each process's
    /// use of the GPUs is kept besides. `None` when the counters cannot be
    /// read.
    fn engine_use(&mut self) -> Option<Engines> {
        // An engine's utilisation is the sum over the processes using it; a
        // kind of engine is as busy as its busiest engine; an adapter is as
        // busy as its busiest kind.
        let mut engines: HashMap<((u32, i32), u32), (String, f64)> = HashMap::new();
        // A process's use is that of the engine it uses most.
        // Each process's use of each engine; unread where an instance of it is.
        let mut by_process: HashMap<(usize, (u32, i32), u32), Option<f64>> = HashMap::new();
        let mut unread = HashSet::new();
        let read = read_array(self.gpu_engine?, &mut self.buf)?;
        let before = std::mem::replace(&mut self.engines_read, read.iter().map(|(name, _)| name.clone()).collect());
        for (name, value) in read {
            // (An instance new since the last reading, a process just begun on an engine, has no use yet: a rate is
            // told from two readings, and its first comes unread. Counted from its second; taken as unread, every
            // process begun left the whole card's use unknown, the chart broken for a second.)
            if not_yet_counted(&name, value, &before) {
                continue;
            }
            if let (Some(luid), Some(engine), Some(kind)) = (parse_luid(&name), parse_engine(&name), parse_kind(&name)) {
                if let Some(pid) = parse_pid(&name) {
                    let total = by_process.entry((pid, luid, engine)).or_insert(Some(0.0));
                    *total = total.zip(value).map(|(total, value)| total + value);
                }
                let Some(value) = value else {
                    unread.insert(luid);
                    continue;
                };
                engines.entry((luid, engine)).or_insert_with(|| (kind, 0.0)).1 += value;
            }
        }
        let mut by_pid: HashMap<usize, Option<f32>> = HashMap::new();
        // The adapter of each process's busiest engine, and that engine's use.
        let mut adapters: HashMap<usize, ((u32, i32), f64)> = HashMap::new();
        for ((pid, luid, _), value) in by_process {
            let use_ = by_pid.entry(pid).or_insert(Some(0.0));
            *use_ = use_.zip(value).map(|(most, value)| most.max(value.min(100.0) as f32));
            // A process using no engine now uses no card.
            let value = value.unwrap_or(0.0);
            if value > 0.0 && adapters.get(&pid).is_none_or(|(_, most)| value > *most) {
                adapters.insert(pid, (luid, value));
            }
        }
        self.gpu_by_pid = Some(by_pid);
        self.adapter_by_pid = adapters.into_iter().map(|(pid, (luid, _))| (pid, luid)).collect();
        Some((engines, unread))
    }
}

/// Each process's use of the card `luid` as its driver counts it (`processes`, % by process id) taken with Windows'
/// counters' (`by_pid`, its busiest engine's on any card): the more of the two, the counters missing some work
/// altogether (a user's RTX 3090 running models, no screen on it, every program at 0 % while the card was busy), the
/// driver counting all of it. The card a process uses most (`adapters`) this one where its driver counts it busier
/// than that. A process whose use is unread stays so, and none where the counters could not be read at all.
fn by_driver(by_pid: &mut Option<HashMap<usize, Option<f32>>>, adapters: &mut HashMap<usize, (u32, i32)>, luid: (u32, i32), processes: &[(u32, f32)]) {
    let Some(by_pid) = by_pid else { return };
    for &(pid, used) in processes {
        let counted = by_pid.entry(pid as usize).or_insert(Some(0.0));
        if counted.is_some_and(|counted| used > counted) {
            *counted = Some(used.min(100.0));
            adapters.insert(pid as usize, luid);
        }
    }
}

/// What the makers' libraries last read is shown with the samples taken within this many samples' time of it: the one
/// after it was asked for, and the one after that, should the libraries be slow to answer. Older, it is not shown as
/// now (the libraries slow, or stuck: see `gpu_libraries`).
const FROM_LIBRARIES_FOR: u32 = 2;

/// `gpu` with what the adapter's driver gives now: its temperature, fan, clock and power, the rest from what its
/// maker's library last read of it (`libraries`), Intel's graphics built into the CPU (`integrated`) drawing what the
/// CPU counts its graphics' plane drew, its `graphics_power`, where it counts it (how busy it was as its driver counted
/// it is told apart, see `of_one_time`). (Asked only of an adapter awake: see `driver_asked`.)
fn from_driver(libraries: Option<&gpu_libraries::Read>, integrated: bool, graphics_power: Option<f32>, adapter: &Adapter, gpu: GpuSample) -> GpuSample {
    let perf = adapter_perf(adapter.kmt_handle);
    // (What Windows does not have of it, its maker's library may: Intel's graphics', so.)
    let more = libraries.map(|read| read.more).unwrap_or_default();
    possible_card(GpuSample {
        temp: perf.and_then(|p| (p.Temperature != 0).then(|| p.Temperature as f32 / 10.0)).or(more.temp),
        hot_spot: more.hot_spot,
        memory_temp: more.memory_temp,
        fan_rpm: perf.and_then(|p| (p.FanRPM != 0).then_some(p.FanRPM)).or(more.fan_rpm),
        // (The clock as its maker's library has it, where it has it, before Windows' account of the first engine's: an
        // NVIDIA laptop driver left that at its idle clock under load.)
        clock_mhz: more.clock_mhz.or_else(|| graphics_clock(adapter.kmt_handle)),
        // Intel's graphics built into the CPU: what the CPU counts its graphics' plane drew, where it counts it (its
        // library said, of older ones, what the whole CPU drew), else what the library says.
        power: graphics_power.filter(|_| integrated).or_else(|| libraries.and_then(|read| read.power)),
        limit: libraries.and_then(|read| read.limit),
        ..gpu
    })
}

/// `gpu`'s use as Windows' counters and its driver counted it over one time, it being `now`. Its driver's count
/// (`driver`: how busy, and when its reading began) is read as the sample before is taken, and is of the time before
/// it. So an adapter whose driver `counts` how busy it is is told a sample late, as Windows counted it `before` (the
/// sample before's, of that time), its use as busy as its busiest engine or as its driver counts it where that is
/// more (work Windows' counters miss, a model run on an RTX 3090 drawing 347 W with every engine idle in them, is in
/// the driver's). It is so at every sample from its driver's first count on, whatever its driver gave: a count not of
/// that time (read before that sample was taken, the library slow, or none read) leaves the time as Windows counted
/// it alone, no time told twice nor passed over. One whose driver counts none is told as Windows counted it now.
fn of_one_time(gpu: GpuSample, before: Option<&Counted>, driver: Option<(f32, Instant)>, counts: bool, now: Instant) -> GpuSample {
    let Some(before) = before.filter(|_| counts) else { return gpu };
    let of_then = driver.filter(|(_, began)| (before.at..now).contains(began)).map(|(busy, _)| busy);
    GpuSample { usage: busiest(before.usage, of_then), engines: before.engines.clone(), ..gpu }
}

/// The busier of two shares, either where one is unread.
fn busiest(counted: Option<f32>, driver: Option<f32>) -> Option<f32> {
    match (counted, driver) {
        (Some(counted), Some(driver)) => Some(counted.max(driver)),
        (counted, driver) => counted.or(driver),
    }
}

/// `gpu` but a reading no card can give (a driver's of a moment): a temperature past `GPU_HOTTEST` or not above 0, a
/// fan faster than `FAN_FASTEST`.
fn possible_card(gpu: GpuSample) -> GpuSample {
    let celsius = |celsius: Option<f32>| celsius.filter(|celsius| *celsius > 0.0 && *celsius <= GPU_HOTTEST);
    GpuSample { temp: celsius(gpu.temp), hot_spot: celsius(gpu.hot_spot), memory_temp: celsius(gpu.memory_temp), fan_rpm: gpu.fan_rpm.filter(|rpm| (*rpm as f32) <= FAN_FASTEST), ..gpu }
}

/// Whether an adapter whose device Windows has in the power state `state` (none: not known) sleeps: in any state
/// below D0, as a laptop's discrete GPU is (D3) while nothing draws on it. The state is the one Windows' power manager
/// last set (see `power_state`).
fn asleep(state: Option<DEVICE_POWER_STATE>) -> bool {
    state.is_some_and(|state| [PowerDeviceD1, PowerDeviceD2, PowerDeviceD3].contains(&state))
}

/// Whether an adapter's driver is asked for its readings (its temperature, clock, fan), as its maker's library is on
/// its own thread (see `gpu_libraries`): only by a sampler of the `hardware`, and never of an adapter `asleep`. Asked,
/// a GPU asleep may be woken to answer (NVML's finding one is, as NVIDIA documents), and asked every second it is kept
/// from sleeping. Asleep, it has no readings but what Windows counts of it (its use, its memory), and is shown asleep.
fn driver_asked(hardware: bool, asleep: bool) -> bool {
    hardware && !asleep
}

/// Each of `adapters` read by `read`, given its place among them and whether its driver is asked (see `driver_asked`),
/// whether it sleeps asked of `power` just before it is read: after those before it were, whose drivers may have held
/// the sample a while.
fn read_gpus<T>(hardware: bool, adapters: &mut [Adapter], power: &impl PowerNow, mut read: impl FnMut(usize, &mut Adapter, bool) -> T) -> Vec<T> {
    adapters
        .iter_mut()
        .enumerate()
        .map(|(at, adapter)| {
            adapter.asleep = power.sleeps(adapter.device);
            read(at, adapter, driver_asked(hardware, adapter.asleep))
        })
        .collect()
}

/// The GPU makers' libraries for the adapters (`cards` makes what they work on), started by `start`, by a sampler of
/// the `hardware` alone: a sampler of the meanwhile starts none, and calls into none (see `Sampler::meanwhile`).
fn gpu_libraries_of<T>(hardware: bool, cards: impl FnOnce() -> Vec<gpu_libraries::Card>, start: impl FnOnce(Vec<gpu_libraries::Card>) -> T) -> Option<T> {
    hardware.then(|| start(cards()))
}

/// What Windows' device manager says of the GPUs' power now, asked just before anything is asked of one: of
/// `DeviceManager`, or what stands for it in a test.
pub(crate) trait PowerNow {
    /// Whether the device `device` (none: not found) sleeps now (see `asleep`).
    fn sleeps(&self, device: Option<u32>) -> bool;

    /// Whether every card of the maker `vendor` (its PCI vendor id) there is now is awake, as its maker's library
    /// would find it (see `sleeps_for_its_library`): all those its library may list and ask as it is opened or as it
    /// looks for another (see `gpu_libraries`), one come since the sampler was made (a dock's) and one Windows'
    /// graphics list no adapter of (a compute card's) among them.
    fn makers_awake(&self, vendor: u32) -> bool;
}

/// Windows' device manager, which keeps each device's power state (see `power_state`).
pub(crate) struct DeviceManager;

impl PowerNow for DeviceManager {
    fn sleeps(&self, device: Option<u32>) -> bool {
        asleep(device.and_then(power_state))
    }

    fn makers_awake(&self, vendor: u32) -> bool {
        // (One gone since it was listed is not there to be woken.)
        display_devices().iter().filter(|id| pci_vendor(id) == Some(vendor)).all(|id| located(id).is_none_or(|device| !sleeps_for_its_library(started(device), power_state(device))))
    }
}

/// Whether a card, its driver `started` or not, in the power state `state` (see `asleep`), sleeps as its maker's
/// library would find it: a card whose driver is not started (disabled, or failed) is not one its library reaches,
/// and one whose driver is sleeps as `asleep` says.
fn sleeps_for_its_library(started: bool, state: Option<DEVICE_POWER_STATE>) -> bool {
    started && asleep(state)
}

/// The PCI vendor id of the device whose instance identifier is `id`, as the PCI bus names its devices
/// (`PCI\VEN_10DE&DEV_2860&...`): none for a device not on it (Windows' own basic display, a virtual one).
fn pci_vendor(id: &str) -> Option<u32> {
    let id = id.to_ascii_uppercase();
    let vendor = id.strip_prefix("PCI\\")?.split(['&', '\\']).find_map(|part| part.strip_prefix("VEN_"))?;
    u32::from_str_radix(vendor, 16).ok()
}

/// The setup class of display adapters' devices (`GUID_DEVCLASS_DISPLAY`), as the device manager takes it in a filter.
const DISPLAY_CLASS: PCWSTR = w!("{4d36e968-e325-11ce-bfc1-08002be10318}");

/// The instance identifiers of the display adapters' devices there are now (of their setup class, present), as the
/// device manager lists them: none where it does not.
fn display_devices() -> Vec<String> {
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let size = || {
        let mut length = 0u32;
        (unsafe { CM_Get_Device_ID_List_SizeW(&mut length, DISPLAY_CLASS, flags) } == CR_SUCCESS).then_some(length)
    };
    let list = |into: &mut [u16]| unsafe { CM_Get_Device_ID_ListW(DISPLAY_CLASS, into, flags) };
    // Each identifier ended by a zero, and the list by another.
    device_manager_list(size, list).map_or_else(Vec::new, |list| list.split(|&c| c == 0).filter(|id| !id.is_empty()).map(String::from_utf16_lossy).collect())
}

/// The device whose instance identifier is `id`, where it is there.
fn located(id: &str) -> Option<u32> {
    let id: Vec<u16> = id.encode_utf16().chain([0]).collect();
    let mut device = 0u32;
    (unsafe { CM_Locate_DevNodeW(&mut device, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) } == CR_SUCCESS).then_some(device)
}

/// Whether the device's driver is started, as the device manager says (no driver asked).
fn started(device: u32) -> bool {
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS::default(), CM_PROB::default());
    (unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, device, 0) } == CR_SUCCESS) && status.0 & DN_STARTED.0 != 0
}

/// The device's power state, as Windows' device manager keeps it (`DEVPKEY_Device_PowerData`, which Device Manager
/// shows): the one the power manager last set. Read from what the device manager keeps, not asked of the device or
/// its driver.
fn power_state(device: u32) -> Option<DEVICE_POWER_STATE> {
    let mut data = CM_POWER_DATA::default();
    let (mut kind, mut size) = (DEVPROPTYPE::default(), size_of::<CM_POWER_DATA>() as u32);
    let read = unsafe { CM_Get_DevNode_PropertyW(device, &DEVPKEY_Device_PowerData, &mut kind, Some((&mut data as *mut CM_POWER_DATA).cast()), &mut size, 0) };
    (read == CR_SUCCESS).then_some(data.PD_MostRecentPowerState)
}

/// The device interface class of display adapters (`GUID_DISPLAY_DEVICE_ARRIVAL`, ntddvdeo.h).
const DISPLAY_ADAPTERS: windows::core::GUID = windows::core::GUID::from_u128(0x1ca05180_a699_450a_9a0c_de4fbe3ddd89);

/// The device of each display adapter there is, by the adapter's LUID: each adapter's device interface opened as an
/// adapter (by its name, as Windows' kernel graphics opens one: which tells its LUID, and asks its driver nothing), and
/// its device found by the interface's.
fn adapter_devices() -> HashMap<(u32, i32), u32> {
    let mut devices = HashMap::new();
    let size = || {
        let mut length = 0u32;
        (unsafe { CM_Get_Device_Interface_List_SizeW(&mut length, &DISPLAY_ADAPTERS, PCWSTR::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } == CR_SUCCESS).then_some(length)
    };
    let list = |into: &mut [u16]| unsafe { CM_Get_Device_Interface_ListW(&DISPLAY_ADAPTERS, PCWSTR::null(), into, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) };
    let Some(list) = device_manager_list(size, list) else { return devices };
    // Each interface's name, ended by a zero, and the list by another.
    for name in list.split(|&c| c == 0).filter(|name| !name.is_empty()) {
        let name: Vec<u16> = name.iter().copied().chain([0]).collect();
        let interface = PCWSTR(name.as_ptr());
        let mut open = D3DKMT_OPENADAPTERFROMDEVICENAME { pDeviceName: interface, ..Default::default() };
        if unsafe { D3DKMTOpenAdapterFromDeviceName(&mut open) }.is_err() {
            continue;
        }
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter }) };
        let mut id = [0u16; 256];
        let (mut kind, mut size) = (DEVPROPTYPE::default(), size_of_val(&id) as u32);
        let mut device = 0u32;
        let found = unsafe { CM_Get_Device_Interface_PropertyW(interface, &DEVPKEY_Device_InstanceId, &mut kind, Some(id.as_mut_ptr().cast()), &mut size, 0) } == CR_SUCCESS
            && unsafe { CM_Locate_DevNodeW(&mut device, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) } == CR_SUCCESS;
        if found {
            devices.insert((open.AdapterLuid.LowPart, open.AdapterLuid.HighPart), device);
        }
    }
    devices
}

/// A list the device manager keeps (of device interfaces, or of devices), as `list` writes it into room of the length
/// `size` says it needs, asked again from its size for as long as it comes to more than that: one that arrives between
/// the two (a driver starting, a dock plugged in) makes the list longer than the room asked for, as Microsoft
/// documents. None where either fails.
fn device_manager_list(mut size: impl FnMut() -> Option<u32>, mut list: impl FnMut(&mut [u16]) -> CONFIGRET) -> Option<Vec<u16>> {
    loop {
        let mut room = vec![0u16; size()? as usize];
        match list(&mut room) {
            CR_SUCCESS => return Some(room),
            CR_BUFFER_SMALL => continue,
            _ => return None,
        }
    }
}

/// Whether the engine counter's instance `name`, read as `value`, is one new since the reading before (`before`, its
/// instances) that has no use yet (see `Sampler::engine_use`): left out of this reading, not unread.
fn not_yet_counted(name: &str, value: Option<f64>, before: &HashSet<String>) -> bool {
    value.is_none() && !before.contains(name)
}

/// One processor's times since boot, as the kernel keeps them (100 ns units;
/// kernel time includes idle time).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorTimes {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
}

/// The query class that answers with each processor's times, for one group.
const PROCESSOR_TIMES: u32 = 8;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformationEx(class: u32, input: *const core::ffi::c_void, input_length: u32, output: *mut core::ffi::c_void, output_length: u32, returned: *mut u32) -> i32;
}

/// Each active processor group's first processor, counted across the
/// groups, and how many active processors there are in all.
/// What reads each logical processor's clock, and the kinds of cores a
/// processor has (big and little: Windows' efficiency classes, the most
/// capable highest), where it has more than one.
struct Cores {
    /// Each logical processor's class, by its counters' instance name
    /// ("group,number"); none where they are all alike.
    classes: Option<HashMap<String, u8>>,
    performance: Option<PDH_HCOUNTER>,
    nominal: Option<PDH_HCOUNTER>,
}

impl Cores {
    /// Each logical processor's class, if they are not all alike.
    fn kinds_of_this_machine() -> Option<HashMap<String, u8>> {
        use windows::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
        let mut needed = 0u32;
        let _ = unsafe { GetSystemCpuSetInformation(None, 0, &mut needed, None, None) };
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        if !unsafe { GetSystemCpuSetInformation(Some(buf.as_mut_ptr().cast()), needed, &mut needed, None, None) }.as_bool() {
            return None;
        }
        // Records one after another, each as long as it says.
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), needed as usize) };
        let mut classes = HashMap::new();
        let mut at = 0;
        while at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes.len() {
            let record = unsafe { &*(bytes.as_ptr().add(at) as *const SYSTEM_CPU_SET_INFORMATION) };
            if record.Size == 0 {
                break;
            }
            let set = unsafe { record.Anonymous.CpuSet };
            classes.insert(format!("{},{}", set.Group, set.LogicalProcessorIndex), set.EfficiencyClass);
            at += record.Size as usize;
        }
        let mut kinds: Vec<u8> = classes.values().copied().collect();
        kinds.sort_unstable();
        kinds.dedup();
        (kinds.len() > 1).then_some(classes)
    }

    /// Each kind's clock now (GHz), the most capable first (none for a
    /// processor whose cores are alike), and each of the `processors`
    /// logical processors' (placed as `group_starts` say, as the threads'
    /// loads are), their nominal clocks as `reference` scales them (see
    /// `clock_ghz`).
    fn read(&self, group_starts: &[usize], processors: usize, reference: f64, buf: &mut Vec<u64>) -> (Vec<Option<f32>>, Vec<Option<f32>>) {
        let performance = self.performance.and_then(|c| read_array(c, buf)).unwrap_or_default();
        let nominal: HashMap<String, f64> = self.nominal.and_then(|c| read_array(c, buf)).unwrap_or_default().into_iter().filter_map(|(name, mhz)| Some((name, mhz?))).collect();
        let clocks: Vec<(String, f64)> = performance.into_iter().filter_map(|(name, share)| Some((name.clone(), clock_ghz(*nominal.get(&name)?, share?, reference)))).collect();
        let mut threads = vec![None; processors];
        for (name, ghz) in &clocks {
            let Some((group, index)) = name.split_once(',') else { continue };
            let (Ok(group), Ok(index)) = (group.parse::<usize>(), index.parse::<usize>()) else { continue };
            if let Some(cell) = group_starts.get(group).map(|start| start + index).and_then(|place| threads.get_mut(place)) {
                *cell = Some(*ghz as f32);
            }
        }
        let kinds = match &self.classes {
            Some(classes) => average_by_kind(classes, clocks.iter().filter_map(|(name, ghz)| Some((*classes.get(name)?, *ghz)))),
            None => Vec::new(),
        };
        (kinds, threads)
    }
}

/// The clock the processors' performance is counted against, as it runs on this machine: on an AMD processor (its
/// timestamp counter invariant), the timestamp counter's, which runs at the processor's first performance state as
/// MPERF does, both from its base clock; Windows' nominal clock is that state's clock at a base clock of 100 MHz, so
/// a base clock raised (to 105 MHz, say) leaves every clock read from it that much short (HWiNFO's, read from the
/// cores, are not). Intel's timestamp counter runs from a crystal of its own, not from the base clock MPERF follows:
/// there the nominal clock is taken as Windows says.
/// The counter's rate is timed only over the stretches between readings the machine was awake through: asleep or
/// hibernated, the counter stops, or starts again from nothing, as the time does not (timed over that, it read short
/// for good, or wildly).
#[derive(Default)]
struct Reference {
    /// Where it is the reference: the counter and the time as last read (see `Mark`); none before it is first read.
    last: Option<Mark>,
    reference: bool,
    /// What the counter counted and the time awake (100 ns) over every stretch it was timed over.
    counted: (u64, u64),
}

/// The timestamp counter as read, with the system's time awake then (100 ns, its interrupt time less the time it
/// slept) and the time it had slept.
#[derive(Clone, Copy)]
struct Mark {
    count: u64,
    awake: u64,
    slept: u64,
}

impl Mark {
    fn now() -> Mark {
        use windows::Win32::System::WindowsProgramming::{QueryInterruptTimePrecise, QueryUnbiasedInterruptTimePrecise};
        let (interrupt, awake) = unsafe { (QueryInterruptTimePrecise(), QueryUnbiasedInterruptTimePrecise()) };
        Mark { count: timestamp(), awake, slept: interrupt.saturating_sub(awake) }
    }
}

/// How far the time slept may seem to move between readings with no sleep between them (100 ns): the two times it is
/// told by are read a moment apart. Asleep, it moves by seconds at least.
const SLEPT_JITTER: u64 = 100_000;

impl Reference {
    /// Its first reading taken now, where the counter is the reference: the first sample's clock is timed from here.
    fn of_this_machine() -> Self {
        let mut reference = Reference { reference: counter_is_reference(), ..Reference::default() };
        if reference.reference {
            reference.took(Mark::now());
        }
        reference
    }

    /// How much faster than `nominal_mhz` (as Windows says it) the reference runs: its timestamp counter's rate
    /// (MHz) over the time it was timed awake, over that; 1 where that is not the reference, or no time is timed yet.
    fn scale(&mut self, nominal_mhz: f64) -> f64 {
        if !self.reference {
            return 1.0;
        }
        self.took(Mark::now());
        self.counter_mhz().map_or(1.0, |mhz| Self::scale_of(mhz, nominal_mhz))
    }

    /// The counter and the time read at `now`: the stretch since the last reading timed where the machine did not
    /// sleep through it and the counter went on (not started again).
    fn took(&mut self, now: Mark) {
        if let Some(last) = self.last {
            if now.slept.abs_diff(last.slept) <= SLEPT_JITTER && now.count > last.count && now.awake > last.awake {
                self.counted.0 += now.count - last.count;
                self.counted.1 += now.awake - last.awake;
            }
        }
        self.last = Some(now);
    }

    /// The counter's rate (MHz) over the time it was timed: none before any.
    fn counter_mhz(&self) -> Option<f64> {
        let (count, awake) = self.counted;
        (awake > 0).then(|| count as f64 / (awake as f64 * 1e-7) / 1e6)
    }

    /// How much faster a reference running at `counter_mhz` is than `nominal_mhz`.
    fn scale_of(counter_mhz: f64, nominal_mhz: f64) -> f64 {
        counter_mhz / nominal_mhz
    }
}

/// Whether the timestamp counter runs at the clock the processors' performance is counted against: an AMD processor's
/// (Hygon's, of the same make), invariant (counting alike in every state, as it says: CPUID 0x80000007, EDX bit 8).
fn counter_is_reference() -> bool {
    let vendor = std::arch::x86_64::__cpuid(0);
    let name: Vec<u8> = [vendor.ebx, vendor.edx, vendor.ecx].into_iter().flat_map(u32::to_le_bytes).collect();
    let amd = name == b"AuthenticAMD" || name == b"HygonGenuine";
    let invariant = std::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0007 && std::arch::x86_64::__cpuid(0x8000_0007).edx & (1 << 8) != 0;
    amd && invariant
}

/// The timestamp counter now.
fn timestamp() -> u64 {
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// A processor's clock (GHz): its nominal clock (MHz, as Windows tells it), times the share of it (%) it ran at, as Task
/// Manager's speed is; the nominal clock as the processor's reference clock runs it, `reference` times what Windows
/// says (see `Reference`).
fn clock_ghz(nominal_mhz: f64, share: f64, reference: f64) -> f64 {
    nominal_mhz * reference * share / 100_000.0
}

/// Each class's average of `clocks` (class, GHz), the highest class first;
/// a class `classes` has that has no clock read, none.
fn average_by_kind(classes: &HashMap<String, u8>, clocks: impl Iterator<Item = (u8, f64)>) -> Vec<Option<f32>> {
    let mut kinds: Vec<u8> = classes.values().copied().collect();
    kinds.sort_unstable_by(|a, b| b.cmp(a));
    kinds.dedup();
    let mut sums: HashMap<u8, (f64, u32)> = HashMap::new();
    for (class, ghz) in clocks {
        let sum = sums.entry(class).or_default();
        *sum = (sum.0 + ghz, sum.1 + 1);
    }
    kinds.iter().map(|class| sums.get(class).map(|(total, count)| (total / *count as f64) as f32)).collect()
}

/// When the system last started: from off, a restart, or with Fast Startup
/// on (where "Shut down" hibernates the system and the next start resumes
/// it, the tick count running on) or out of hibernation. Waking from sleep
/// is not starting it.
struct Started {
    /// The moment, as milliseconds of the tick count (which runs on through
    /// sleep and hibernation).
    at_tick: u64,
    /// How long the system had been asleep or hibernating, all told, when
    /// it was read (milliseconds): grown since, it may have started again.
    suspended: u64,
}

impl Started {
    fn read() -> Self {
        let (tick, suspended) = ticks();
        // The system's own record of the last start, else the tick count's
        // (which knows only a start from off).
        let at_tick = last_boot().map_or(0, |ago| tick.saturating_sub(ago));
        Started { at_tick, suspended }
    }

    fn uptime_s(&mut self) -> u64 {
        let (tick, suspended) = ticks();
        // Suspended since it was read: out of hibernation, a start of its
        // own (out of sleep, the record is as it was).
        if suspended > self.suspended + 1000 {
            *self = Started::read();
        }
        tick.saturating_sub(self.at_tick) / 1000
    }
}

/// The tick count (milliseconds since the system last started from off,
/// sleep and hibernation counted), and how much of it the system spent
/// asleep or hibernating.
fn ticks() -> (u64, u64) {
    let tick = unsafe { GetTickCount64() };
    let mut unbiased = 0u64;
    let _ = unsafe { windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut unbiased) };
    (tick, tick.saturating_sub(unbiased / 10_000))
}

/// How long ago the system last started (milliseconds), as its event log
/// records it: Kernel-Boot's event 27, written at each start from off, by
/// Fast Startup and out of hibernation, not out of sleep.
fn last_boot() -> Option<u64> {
    use windows::Win32::System::EventLog::{
        EvtClose, EvtCreateRenderContext, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender, EvtRenderContextValues, EvtRenderEventValues,
        EvtVarTypeFileTime, EVT_HANDLE, EVT_VARIANT,
    };
    struct Handle(EVT_HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            let _ = unsafe { EvtClose(self.0) };
        }
    }
    let query = w!("*[System[Provider[@Name='Microsoft-Windows-Kernel-Boot'] and EventID=27]]");
    let results = Handle(unsafe { EvtQuery(None, w!("System"), query, EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) }.ok()?);
    let mut events = [0isize; 1];
    let mut returned = 0u32;
    unsafe { EvtNext(results.0, &mut events, 0, 0, &mut returned) }.ok()?;
    if returned == 0 {
        return None;
    }
    let event = Handle(EVT_HANDLE(events[0]));
    let paths = [w!("Event/System/TimeCreated/@SystemTime")];
    let context = Handle(unsafe { EvtCreateRenderContext(Some(&paths), EvtRenderContextValues.0) }.ok()?);
    let mut value = EVT_VARIANT::default();
    let (mut used, mut count) = (0u32, 0u32);
    unsafe { EvtRender(Some(context.0), event.0, EvtRenderEventValues.0, size_of::<EVT_VARIANT>() as u32, Some(&mut value as *mut _ as *mut _), &mut used, &mut count) }.ok()?;
    if value.Type != EvtVarTypeFileTime.0 as u32 {
        return None;
    }
    // FILETIME (100 ns since 1601) against now.
    let then = unsafe { value.Anonymous.FileTimeVal };
    let now = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    let now = (now.dwHighDateTime as u64) << 32 | now.dwLowDateTime as u64;
    Some(now.saturating_sub(then) / 10_000)
}

fn processor_groups() -> (Vec<usize>, usize) {
    use windows::Win32::System::Threading::{GetActiveProcessorCount, GetActiveProcessorGroupCount};
    let mut starts = Vec::new();
    let mut total = 0;
    for group in 0..unsafe { GetActiveProcessorGroupCount() } {
        starts.push(total);
        total += unsafe { GetActiveProcessorCount(group) } as usize;
    }
    (starts, total)
}

/// All processors' idle time, and their busy (kernel and user, less idle)
/// time, since boot, in 100 ns units: every processor group's, where
/// GetSystemTimes would count only one group's beyond 64 processors.
pub(crate) fn system_times() -> Option<(u64, u64)> {
    processor_times().map(|times| times.iter().fold((0, 0), |(idle, busy), time| (idle + time.idle as u64, busy + time.busy())))
}

impl ProcessorTimes {
    /// Its time running anything but its idle thread (kernel and user, less idle), since boot (100 ns units).
    fn busy(&self) -> u64 {
        (self.kernel + self.user - self.idle) as u64
    }
}

/// Each logical processor's times, in its place (its group's first, and its number in the group), every group's.
fn processor_times() -> Option<Vec<ProcessorTimes>> {
    use windows::Win32::System::Threading::{GetActiveProcessorCount, GetActiveProcessorGroupCount};
    let mut all = Vec::new();
    for group in 0..unsafe { GetActiveProcessorGroupCount() } {
        let mut times = vec![ProcessorTimes::default(); unsafe { GetActiveProcessorCount(group) } as usize];
        let mut returned = 0u32;
        let status = unsafe {
            NtQuerySystemInformationEx(
                PROCESSOR_TIMES,
                (&group as *const u16).cast(),
                size_of::<u16>() as u32,
                times.as_mut_ptr().cast(),
                size_of_val(times.as_slice()) as u32,
                &mut returned,
            )
        };
        if status < 0 {
            return None;
        }
        all.extend_from_slice(&times[..returned as usize / size_of::<ProcessorTimes>()]);
    }
    Some(all)
}

/// Each logical processor's busy time (see `ProcessorTimes::busy`), in its place, and when it was read.
///
/// A processor's load is its busy time over the time between two readings. Not what is left of that time once its
/// idle time is taken away (the "% Processor Time" counter): a core Windows has parked, or one asleep in a deep idle
/// state, has its idle time booked as it wakes, so that idle time can be more than the time between the readings,
/// and the counter is then no reading at all (PDH_CSTATUS_INVALID_DATA, several times a minute on a 270K Plus, its
/// thread's cell left empty). Busy time is booked on the processor's clock interrupt while it runs, so a processor
/// that ran nothing has none to book late.
struct Busy {
    at: Instant,
    times: Vec<u64>,
}

impl Busy {
    fn now() -> Option<Busy> {
        let times = processor_times()?;
        Some(Busy { at: Instant::now(), times: times.iter().map(ProcessorTimes::busy).collect() })
    }

    /// Each processor's load (percent) since `before`, in its place, and the whole processor's, their average.
    /// A processor not there `before` (added since) is not read this time. Busy time is booked a clock interrupt at
    /// a time (15.6 ms), so a processor busy throughout can come to an interrupt more than the time between: its load
    /// is all of that time, no more.
    fn loads(&self, before: &Busy) -> (Option<f32>, Vec<Option<f32>>) {
        let span = self.at.duration_since(before.at).as_nanos() as f64 / 100.0;
        let threads: Vec<Option<f32>> = self
            .times
            .iter()
            .enumerate()
            .map(|(at, now)| before.times.get(at).map(|then| (now.saturating_sub(*then) as f64 / span * 100.0).min(100.0) as f32))
            .collect();
        let read: Vec<f32> = threads.iter().flatten().copied().collect();
        let whole = (!read.is_empty()).then(|| read.iter().sum::<f32>() / read.len() as f32);
        (whole, threads)
    }
}

fn valid(status: u32) -> bool {
    status == PDH_CSTATUS_VALID_DATA || status == PDH_CSTATUS_NEW_DATA
}

pub(crate) fn read_scalar(counter: PDH_HCOUNTER, format: PDH_FMT) -> Option<f64> {
    let mut value = PDH_FMT_COUNTERVALUE::default();
    let status = unsafe { PdhGetFormattedCounterValue(counter, format, None, &mut value) };
    (status == ERROR_SUCCESS.0 && valid(value.CStatus)).then(|| unsafe { value.Anonymous.doubleValue })
}

/// Reads every instance of a wildcard counter as (instance name, value); an
/// instance whose data is not valid this time has no value.
pub(crate) fn read_array(counter: PDH_HCOUNTER, buf: &mut Vec<u64>) -> Option<Vec<(String, Option<f64>)>> {
    loop {
        let mut bytes = (buf.len() * 8) as u32;
        let mut count = 0u32;
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE_NOCAP100, &mut bytes, &mut count, Some(items))
        };
        if status == PDH_MORE_DATA {
            // The instance set can grow between the sizing call and the read.
            buf.resize((bytes as usize).div_ceil(8), 0);
            continue;
        }
        if status != ERROR_SUCCESS.0 {
            return None;
        }
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        return Some(
            items
                .iter()
                .map(|item| unsafe {
                    let value = valid(item.FmtValue.CStatus).then(|| item.FmtValue.Anonymous.doubleValue);
                    (item.szName.to_string().unwrap_or_default(), value)
                })
                .collect(),
        );
    }
}

/// The head of each record `NtQuerySystemInformation` returns for the
/// process list. The performance counters for processes carry the same
/// numbers but cost an order of magnitude more to collect.
#[repr(C)]
struct ProcessRecord {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private: i64,
    hard_fault_count: u32,
    threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UNICODE_STRING,
    base_priority: i32,
    process_id: usize,
    inherited_from_process_id: usize,
    handle_count: u32,
    session_id: u32,
    process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
    read_operation_count: i64,
    write_operation_count: i64,
    other_operation_count: i64,
    read_transfer_count: i64,
    write_transfer_count: i64,
    other_transfer_count: i64,
}

const SYSTEM_PROCESS_INFORMATION: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
const IDLE_PROCESS_ID: usize = 0;

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, length: u32, returned: *mut u32) -> i32;
}

/// CPU time and bytes moved of every process at the previous sample, to
/// diff against.
#[derive(Default)]
struct ProcessTable {
    /// Keyed by (process id, creation time): ids are reused.
    totals: HashMap<(usize, i64), (i64, i64)>,
    /// Each process's name, by id, as of the last look.
    names: HashMap<usize, String>,
    /// The processes of the services' session (0) at the last look, by id.
    services: std::collections::HashSet<usize>,
    /// Each process's share of every processor (percent) and private
    /// memory, by id, as of the last look.
    usage: HashMap<usize, (f32, u64)>,
    at: Option<Instant>,
    buf: Vec<u64>,
}

impl ProcessTable {
    /// The name of process `pid` at the last look, if it was there.
    fn name_of(&self, pid: usize) -> Option<String> {
        self.names.get(&pid).cloned()
    }

    /// Whether process `pid` was of the services' session at the last look.
    fn is_service(&self, pid: usize) -> bool {
        self.services.contains(&pid)
    }

    /// The share of every processor (percent) and the private memory of
    /// process `pid` at the last look, if it was there and there was a look
    /// before it to take the share since.
    fn usage_of(&self, pid: usize) -> Option<(f32, u64)> {
        self.usage.get(&pid).copied()
    }

    /// The busiest programs since the previous call: the top of the ranking
    /// by CPU, by memory, by I/O and by GPU, together. Processes sharing an
    /// executable name are added together.
    fn sample(&mut self, processors: usize, gpu_by_pid: Option<&HashMap<usize, Option<f32>>>) -> Vec<ProcessSample> {
        let mut returned = 0u32;
        loop {
            let status = unsafe {
                NtQuerySystemInformation(
                    SYSTEM_PROCESS_INFORMATION,
                    self.buf.as_mut_ptr() as *mut c_void,
                    (self.buf.len() * 8) as u32,
                    &mut returned,
                )
            };
            if status != STATUS_INFO_LENGTH_MISMATCH {
                assert!(status >= 0, "process list query failed: {status:#x}");
                break;
            }
            // Processes can start between the sizing call and the read.
            self.buf.resize((returned as usize).div_ceil(8) + 1024, 0);
        }

        let now = Instant::now();
        // CPU time is in 100 ns units.
        let interval = self.at.map(|at| now.duration_since(at).as_secs_f64() * 1e7);
        let mut totals = HashMap::with_capacity(self.totals.len());
        let mut names = HashMap::with_capacity(self.names.len());
        let mut services = std::collections::HashSet::with_capacity(self.services.len());
        let mut usage = HashMap::with_capacity(self.usage.len());
        // CPU time, as a share of every processor over the interval.
        let share = |time: f64| interval.map(|interval| (time / (interval * processors as f64) * 100.0) as f32);
        let mut programs: HashMap<String, ProcessSample> = HashMap::new();
        let mut moved: HashMap<String, i64> = HashMap::new();
        let mut offset = 0usize;
        loop {
            let record = unsafe { &*((self.buf.as_ptr() as *const u8).add(offset) as *const ProcessRecord) };
            if record.process_id != IDLE_PROCESS_ID {
                let key = (record.process_id, record.create_time);
                let time = record.user_time + record.kernel_time;
                let bytes = record.read_transfer_count + record.write_transfer_count + record.other_transfer_count;
                // A process that was not there before has spent all its time,
                // and moved all its bytes, since.
                let (time_before, bytes_before) = self.totals.get(&key).copied().unwrap_or((0, 0));
                totals.insert(key, (time, bytes));
                // A counted string, not necessarily terminated.
                let image = &record.image_name;
                let name = if image.Buffer.is_null() {
                    String::new()
                } else {
                    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(image.Buffer.0, image.Length as usize / 2) })
                };
                let name = name.trim_end_matches(".exe").to_string();
                names.insert(record.process_id, name.clone());
                if record.session_id == 0 {
                    services.insert(record.process_id);
                }
                if let Some(cpu) = share((time - time_before) as f64) {
                    usage.insert(record.process_id, (cpu, record.working_set_private as u64));
                }
                *moved.entry(name.clone()).or_default() += bytes - bytes_before;
                let program = programs.entry(name.clone()).or_insert_with(|| ProcessSample {
                    name,
                    pid: record.process_id as u32,
                    cpu: 0.0,
                    mem: 0,
                    io: 0.0,
                    gpu: gpu_by_pid.map(|_| 0.0),
                });
                program.cpu += (time - time_before) as f32;
                program.mem += record.working_set_private as u64;
                // A process the counters list nothing for uses no GPU.
                let used = gpu_by_pid.map(|by_pid| by_pid.get(&record.process_id).copied().unwrap_or(Some(0.0)));
                program.gpu = program.gpu.zip(used.flatten()).map(|(total, used)| total + used);
            }
            if record.next_entry_offset == 0 {
                break;
            }
            offset += record.next_entry_offset as usize;
        }
        self.totals = totals;
        self.names = names;
        self.services = services;
        self.usage = usage;
        self.at = Some(now);

        // Without a previous sample there is no interval to take a share of.
        let Some(interval) = interval else { return Vec::new() };
        let mut all: Vec<ProcessSample> = programs
            .into_values()
            .map(|mut program| {
                program.cpu = share(program.cpu as f64).unwrap_or_default();
                program.io = moved[&program.name] as f64 / (interval / 1e7);
                program.gpu = program.gpu.map(|gpu| gpu.min(100.0));
                program
            })
            .collect();
        // The top of each ranking; a program high in several appears once.
        let mut keep = std::collections::HashSet::new();
        let rankings: [fn(&ProcessSample, &ProcessSample) -> std::cmp::Ordering; 4] = [
            |a, b| b.cpu.total_cmp(&a.cpu),
            |a, b| b.mem.cmp(&a.mem),
            |a, b| b.io.total_cmp(&a.io),
            |a, b| b.gpu.unwrap_or(-1.0).total_cmp(&a.gpu.unwrap_or(-1.0)),
        ];
        for ranking in rankings {
            all.sort_by(ranking);
            keep.extend(all.iter().take(TOP_PROCESSES).map(|program| program.name.clone()));
        }
        all.retain(|program| keep.contains(&program.name));
        all
    }
}

/// Space on the drives (see `volumes`), read on a thread of its own as each sample asks: a drive slow to answer (a USB
/// hard drive busy copying) holds that thread alone, never the sample, which takes what was read last.
struct Spaces {
    read: std::sync::Arc<std::sync::Mutex<Vec<VolumeSample>>>,
    ask: std::sync::mpsc::SyncSender<()>,
}

impl Spaces {
    /// Its thread started, a first reading asked (none read till it is), ending as it is dropped.
    fn start() -> Spaces {
        Spaces::reading(volumes)
    }

    /// Its thread started, reading as `volumes` does.
    fn reading(volumes: fn() -> Vec<VolumeSample>) -> Spaces {
        let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (ask, asked) = std::sync::mpsc::sync_channel::<()>(1);
        let _ = std::thread::Builder::new().name("glance: drive space".into()).spawn({
            let read = read.clone();
            move || {
                while asked.recv().is_ok() {
                    let spaces = volumes();
                    *read.lock().unwrap() = spaces;
                }
            }
        });
        let _ = ask.try_send(());
        Spaces { read, ask }
    }

    /// What was read last, a reading asked anew (one asked and not yet begun, not asked twice).
    fn take(&self) -> Vec<VolumeSample> {
        let _ = self.ask.try_send(());
        self.read.lock().unwrap().clone()
    }
}

/// The physical drives' models, by their numbers, as `models` finds them (each drive opened, and asked what it is):
/// by a sampler of the `hardware` alone. A sampler of the meanwhile lists none, and opens none: a drive's driver
/// stalled may be what holds the sensors' process up as it starts, and opened here too it would hold Glance's own
/// readings up with it. Glance has the drives listed as the readings come from what has looked (see
/// `Controller::drives_listed`).
fn drive_models(hardware: bool, models: impl FnOnce() -> Vec<(u32, String)>) -> Vec<(u32, String)> {
    if hardware {
        models()
    } else {
        Vec::new()
    }
}

/// Space on every fixed drive that is mounted with a letter, as it was read last (see `disk::space`: a drive not
/// answering holds none of the others).
fn volumes() -> Vec<VolumeSample> {
    let mounted = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|letter| mounted & (1 << letter) != 0)
        .filter_map(|letter| {
            let name = format!("{}:", (b'A' + letter) as char);
            let root: Vec<u16> = format!("{name}\\").encode_utf16().chain([0]).collect();
            let root = PCWSTR(root.as_ptr());
            if unsafe { GetDriveTypeW(root) } != DRIVE_FIXED {
                return None;
            }
            // (None where it is not read yet, or cannot be: a locked BitLocker drive.)
            let space = crate::disk::space::known(&format!("{name}\\"))?;
            Some(VolumeSample { name, used: space.total - space.free, total: space.total })
        })
        .collect()
}

/// `..._luid_0x00000000_0x00011D2B_...` → (low, high)
fn parse_luid(instance: &str) -> Option<(u32, i32)> {
    let rest = &instance[instance.find("luid_0x")? + 7..];
    let high = u32::from_str_radix(rest.get(..8)?, 16).ok()? as i32;
    let low = u32::from_str_radix(rest.get(11..19)?, 16).ok()?;
    Some((low, high))
}

/// A process's memory on its card (`card`, or every card while it uses none), from the instances of the counters of
/// each process's memory on each card, its own (`own`) and the system's it takes (`shared`, counted on the cards built
/// into the processor, `integrated`: see `GpuInfo::memory`): unread where an instance of it is, or where it comes to
/// more than the card has (`most`; as one laptop's driver counted, a game at 7 TB on an 8 GB card).
fn process_vram(own: Vec<(String, Option<f64>)>, shared: Vec<(String, Option<f64>)>, pid: usize, card: Option<(u32, i32)>, integrated: &[(u32, i32)], most: u64) -> Option<u64> {
    let mut total = Some(0u64);
    let shared = shared.into_iter().filter(|(name, _)| parse_luid(name).is_some_and(|luid| integrated.contains(&luid)));
    for (name, value) in own.into_iter().chain(shared) {
        if parse_pid(&name) == Some(pid) && card.is_none_or(|card| parse_luid(&name) == Some(card)) {
            total = total.zip(value).map(|(total, value)| total + value as u64);
        }
    }
    total.filter(|&total| total <= most)
}

/// `pid_12016_luid_...` → 12016
fn parse_pid(instance: &str) -> Option<usize> {
    let rest = instance.strip_prefix("pid_")?;
    rest[..rest.find('_')?].parse().ok()
}

/// `..._eng_3_engtype_VideoDecode` → 3
fn parse_engine(instance: &str) -> Option<u32> {
    let rest = &instance[instance.find("_eng_")? + 5..];
    rest[..rest.find('_')?].parse().ok()
}

/// `..._engtype_VideoDecode` → VideoDecode. Drivers spell kinds with spaces
/// and number repeated engines (`Compute_1`, `Video Codec 0`); numbered
/// engines are one kind, and spaces are dropped.
fn parse_kind(instance: &str) -> Option<String> {
    let kind = &instance[instance.find("_engtype_")? + 9..];
    let kind = match kind.rsplit_once(['_', ' ']) {
        Some((base, number)) if number.parse::<u32>().is_ok() => base,
        _ => kind,
    };
    Some(kind.replace(' ', ""))
}

/// Each GPU there is: how it is read, and what it is. Its driver is asked nothing (what the kernel is asked of each,
/// it says itself), nor its maker's library: a GPU asleep stays so.
fn enumerate_gpus() -> (Vec<Adapter>, Vec<GpuInfo>) {
    let mut adapters = Vec::new();
    let mut infos = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return (adapters, infos) };
    let devices = adapter_devices();
    // (What tells which is built into the processor, on a Windows that has it.)
    let dxcore: Option<IDXCoreAdapterFactory> = Optional::DxCore.present().then(|| unsafe { DXCoreCreateAdapterFactory() }.ok()).flatten();
    let mut index = 0;
    // Each adapter's number, as Glance has counted them since its first
    // version: those the kernel opens, whether or not they render.
    let mut slots = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
        index += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        // An adapter the kernel will not open for us (a remote session's,
        // say) is left out.
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: desc.AdapterLuid, hAdapter: 0 };
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_err() {
            continue;
        }
        // A display-only adapter (a virtual display's, as Parsec's or a
        // streaming tool's) goes by the name of the GPU that draws for it,
        // and has no work of its own to show: that GPU is listed already.
        let slot = slots;
        slots += 1;
        if !renders(open.hAdapter) {
            let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter }) };
            continue;
        }
        let LUID { LowPart, HighPart } = desc.AdapterLuid;
        let address = adapter_address(open.hAdapter);
        let identity = format!("{:04X}:{:04X}:{:08X}:{:02X}", desc.VendorId, desc.DeviceId, desc.SubSysId, desc.Revision)
            + &address.map_or(String::new(), |(bus, device, function)| format!("@{bus}.{device}.{function}"));
        adapters.push(Adapter { luid: (LowPart, HighPart), kmt_handle: open.hAdapter, vendor: desc.VendorId, address, device: devices.get(&(LowPart, HighPart)).copied(), asleep: false, counted: None, driver_counts: false });
        let name_len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        infos.push(GpuInfo {
            slot,
            identity,
            name: String::from_utf16_lossy(&desc.Description[..name_len]),
            mem_total: desc.DedicatedVideoMemory as u64,
            shared_total: desc.SharedSystemMemory as u64,
            integrated: dxcore.as_ref().is_some_and(|factory| integrated(factory, &desc.AdapterLuid)),
        });
    }
    (adapters, infos)
}

/// Whether the adapter `luid` is built into the processor, as DXCore says (asking it opens nothing on the adapter).
fn integrated(factory: &IDXCoreAdapterFactory, luid: &LUID) -> bool {
    let Ok(adapter) = (unsafe { factory.GetAdapterByLuid::<IDXCoreAdapter>(luid) }) else { return false };
    let mut integrated = 0u8;
    unsafe { adapter.IsPropertySupported(IsIntegrated) && adapter.GetProperty(IsIntegrated, size_of::<u8>(), &mut integrated as *mut u8 as *mut _).is_ok() && integrated != 0 }
}

/// What the driver reports to the kernel about the adapter (the same source
/// Task Manager uses). `None` when the driver does not answer.
fn adapter_perf(kmt_handle: u32) -> Option<D3DKMT_ADAPTER_PERFDATA> {
    let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: kmt_handle,
        Type: KMTQAITYPE_ADAPTERPERFDATA,
        pPrivateDriverData: &mut perf as *mut _ as *mut _,
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok().then_some(perf)
}

/// Whether the adapter renders, as the kernel classes it; one that does not
/// say is taken to.
fn renders(kmt_handle: u32) -> bool {
    const RENDER_SUPPORTED: u32 = 1;
    let mut kind = D3DKMT_ADAPTERTYPE::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: kmt_handle,
        Type: KMTQAITYPE_ADAPTERTYPE,
        pPrivateDriverData: &mut kind as *mut _ as *mut _,
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERTYPE>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_err() || unsafe { kind.Anonymous.Value } & RENDER_SUPPORTED != 0
}

/// Where the adapter sits on the PCI bus.
fn adapter_address(kmt_handle: u32) -> Option<gpu_power::PciAddress> {
    let mut address = D3DKMT_ADAPTERADDRESS::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: kmt_handle,
        Type: KMTQAITYPE_ADAPTERADDRESS,
        pPrivateDriverData: &mut address as *mut _ as *mut _,
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERADDRESS>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok().then_some((address.BusNumber, address.DeviceNumber, address.FunctionNumber))
}

/// Each engine's use (kind, and percent) by adapter and engine, and the
/// adapters with an instance not read.
type Engines = (HashMap<((u32, i32), u32), (String, f64)>, HashSet<(u32, i32)>);

/// Clock of the adapter's first engine (the graphics engine), in MHz. A
/// driver that gives the engine's top clock gives its clock: 0 is a GPU at
/// rest, its clock stopped, not one without a clock to read (a GPU powered
/// off does not answer at all).
fn graphics_clock(kmt_handle: u32) -> Option<f32> {
    let mut perf = D3DKMT_NODE_PERFDATA::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: kmt_handle,
        Type: KMTQAITYPE_NODEPERFDATA,
        pPrivateDriverData: &mut perf as *mut _ as *mut _,
        PrivateDriverDataSize: size_of::<D3DKMT_NODE_PERFDATA>() as u32,
    };
    let answered = unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok();
    // (A clock past the most the node may run at, overclocked too, is no reading: one integrated GPU said 8550 MHz.)
    let most = perf.MaxFrequency.max(perf.MaxFrequencyOC);
    (answered && perf.MaxFrequency != 0 && perf.Frequency <= most).then(|| (perf.Frequency as f64 / 1e6) as f32)
}

/// Octets received and sent by each hardware network interface, by its LUID. Virtual
/// and filter interfaces carry the same traffic again and are left out.
fn net_octets() -> Option<HashMap<u64, (u64, u64)>> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe { GetIfTable2(&mut table) }.ok().ok()?;
    let rows = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) };
    const HARDWARE_INTERFACE: u8 = 1;
    let adapters = rows
        .iter()
        .filter(|row| row.InterfaceAndOperStatusFlags._bitfield & HARDWARE_INTERFACE != 0)
        .map(|row| (unsafe { row.InterfaceLuid.Value }, (row.InOctets, row.OutOctets)))
        .collect();
    unsafe { FreeMibTable(table as *const _) };
    Some(adapters)
}

/// An IPv4 address as the system gives one (its bytes in order: network order), written as it is read.
fn dotted(address: u32) -> String {
    std::net::Ipv4Addr::from(address.to_ne_bytes()).to_string()
}

/// The interface that traffic to the internet would leave by, and the router it goes through. Asking for the
/// route sends nothing.
fn default_interface() -> Option<NetworkInfo> {
    let mut index = 0u32;
    // 1.1.1.1, in network byte order as the API wants it.
    let internet = u32::from_ne_bytes([1, 1, 1, 1]);
    if unsafe { GetBestInterface(internet, &mut index) } != ERROR_SUCCESS.0 {
        return None;
    }
    // The router the way out goes through (as the latency measured to it is: see `latency::address`), where there is
    // one (none on a network of one's own, nothing between).
    let gateway = {
        let mut route = MIB_IPFORWARDROW::default();
        let found = unsafe { GetBestRoute(internet, None, &mut route) } == ERROR_SUCCESS.0;
        (found && route.dwForwardIfIndex == index && route.dwForwardNextHop != 0).then(|| dotted(route.dwForwardNextHop))
    };
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf: Vec<u64> = Vec::new();
    let mut size = 0u32;
    loop {
        let list = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let status = unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(list), &mut size) };
        if status == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize((size as usize).div_ceil(8), 0);
            continue;
        }
        if status != ERROR_SUCCESS.0 {
            return None;
        }
        let mut adapter = list as *const IP_ADAPTER_ADDRESSES_LH;
        while !adapter.is_null() {
            let a = unsafe { &*adapter };
            if unsafe { a.Anonymous1.Anonymous.IfIndex } == index {
                // Its addresses: the first of IPv4, and of IPv6 a stable one the internet reaches.
                let (mut ipv4, mut ipv6) = (None, Vec::new());
                let mut unicast = a.FirstUnicastAddress;
                while !unicast.is_null() {
                    let one = unsafe { &*unicast };
                    let socket = one.Address.lpSockaddr;
                    match unsafe { (*socket).sa_family } {
                        family if family == AF_INET && ipv4.is_none() => ipv4 = Some(dotted(unsafe { (*(socket as *const SOCKADDR_IN)).sin_addr.S_un.S_addr })),
                        family if family == AF_INET6 => ipv6.push(V6 {
                            address: std::net::Ipv6Addr::from(unsafe { (*(socket as *const SOCKADDR_IN6)).sin6_addr.u.Byte }),
                            suffix: one.SuffixOrigin.0,
                            preferred: one.DadState == IpDadStatePreferred,
                        }),
                        _ => {}
                    }
                    unicast = one.Next;
                }
                return Some(NetworkInfo {
                    name: unsafe { a.FriendlyName.to_string() }.unwrap_or_default(),
                    model: unsafe { a.Description.to_string() }.unwrap_or_default(),
                    ipv4,
                    ipv6: stable_ipv6(&ipv6).map(|address| address.to_string()),
                    gateway,
                    link_bps: a.ReceiveLinkSpeed,
                    wifi: unsafe { a.AdapterName.to_string() }.ok().and_then(|adapter| wifi_name_on(&adapter, a.NetworkGuid)),
                });
            }
            adapter = a.Next;
        }
        return None;
    }
}

/// One of an interface's IPv6 addresses as Windows lists it: how its last 64 bits were made (`NL_SUFFIX_ORIGIN`), and
/// whether it is in use (its duplicate check passed, not deprecated).
struct V6 {
    address: std::net::Ipv6Addr,
    suffix: i32,
    preferred: bool,
}

/// Of an interface's IPv6 addresses `listed`, the one to show: one the internet reaches (global unicast, 2000::/3, not
/// a link-local or unique-local one), in use, and stable, not a temporary one (made at random for privacy, replaced
/// every day or so: `IpSuffixOriginRandom`). Of those, one set by hand first, then one a DHCPv6 server gave, then one
/// made from the router's prefix (by the adapter or, as Windows makes it, stable for the network).
fn stable_ipv6(listed: &[V6]) -> Option<std::net::Ipv6Addr> {
    // (NL_SUFFIX_ORIGIN: manual 1, well known 2, DHCP 3, link layer 4, random 5.)
    let rank = |suffix: i32| match suffix {
        1 => Some(0),
        3 => Some(1),
        4 => Some(2),
        _ => None,
    };
    listed
        .iter()
        .filter(|one| one.preferred && one.address.segments()[0] & 0xE000 == 0x2000)
        .filter_map(|one| Some((rank(one.suffix)?, one.address)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, address)| address)
}

/// Each physical drive's reading and writing, from the instances of `\PhysicalDisk(*)` `read` and `written` (each by
/// its name, the drive's number then its volumes' letters, "1 D: E:"): the whole (`_Total`) left out, as is an instance
/// not named by a number.
fn drive_rates(read: &[(String, Option<f64>)], written: &[(String, Option<f64>)]) -> Vec<crate::reading::DriveRate> {
    let number = |name: &str| name.split_whitespace().next()?.parse::<u32>().ok();
    let mut rates: Vec<crate::reading::DriveRate> = read
        .iter()
        .filter_map(|(name, read)| {
            let id = number(name)?;
            let write = written.iter().find(|(other, _)| other == name).and_then(|(_, write)| *write);
            Some(crate::reading::DriveRate { id, read: *read, write })
        })
        .collect();
    rates.sort_by_key(|rate| rate.id);
    rates
}

/// The wireless network the adapter `adapter` is on, by its name, as `wifi_name` says; asked of Windows only as the
/// adapter comes onto another network (`network`, Windows' identifier of the network it is on), else as it was. Windows
/// counts each asking as a use of the PC's location (a network's name can tell where it is), and lists it so in its
/// privacy settings: asked at each reading, that was every few seconds.
fn wifi_name_on(adapter: &str, network: windows::core::GUID) -> Option<String> {
    static KNOWN: std::sync::Mutex<Option<(String, windows::core::GUID, Option<String>, std::time::Instant)>> = std::sync::Mutex::new(None);
    let mut known = KNOWN.lock().unwrap();
    if let Some((on, of, name, asked)) = known.as_ref() {
        // Where Windows names no network (an identifier of zeros, which it may give), or said no name, what was
        // said serves a while only: the adapter may be on another network by then, or Windows answer now.
        let lasts = *of != windows::core::GUID::zeroed() && name.is_some();
        if on == adapter && *of == network && (lasts || asked.elapsed() < WIFI_ASKED_AGAIN) {
            return name.clone();
        }
    }
    let name = wifi_name(adapter);
    *known = Some((adapter.to_string(), network, name.clone(), std::time::Instant::now()));
    name
}

/// How long a network's name is taken to stand where Windows did not tell which network the adapter is on, or said
/// no name.
const WIFI_ASKED_AGAIN: Duration = Duration::from_secs(60);

/// The wireless network the adapter `adapter` (its identifier, in braces, as Windows names adapters) is on, by
/// its name; none for an adapter that is no wireless one, or is on none, or where Windows does not say (or has no
/// wireless library).
fn wifi_name(adapter: &str) -> Option<String> {
    use windows::Win32::NetworkManagement::WiFi::{wlan_intf_opcode_current_connection, WlanCloseHandle, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface, WLAN_CONNECTION_ATTRIBUTES};
    if !crate::system_libraries::Optional::Wireless.present() {
        return None;
    }
    let adapter = windows::core::GUID::try_from(adapter.trim_matches(|c| c == '{' || c == '}')).ok()?;
    let (mut version, mut client) = (0u32, windows::Win32::Foundation::HANDLE::default());
    if unsafe { WlanOpenHandle(2, None, &mut version, &mut client) } != ERROR_SUCCESS.0 {
        return None;
    }
    let (mut size, mut told) = (0u32, std::ptr::null_mut::<std::ffi::c_void>());
    let asked = unsafe { WlanQueryInterface(client, &adapter, wlan_intf_opcode_current_connection, None, &mut size, &mut told, None) };
    let name = (asked == ERROR_SUCCESS.0 && !told.is_null() && size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>()).then(|| {
        let network = unsafe { &(*(told as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes.dot11Ssid };
        String::from_utf8_lossy(&network.ucSSID[..(network.uSSIDLength as usize).min(network.ucSSID.len())]).into_owned()
    });
    unsafe {
        if !told.is_null() {
            WlanFreeMemory(told);
        }
        let _ = WlanCloseHandle(client, None);
    }
    name.filter(|name| !name.is_empty())
}

fn performance_info() -> PERFORMANCE_INFORMATION {
    let mut info = PERFORMANCE_INFORMATION::default();
    unsafe { GetPerformanceInfo(&mut info, size_of::<PERFORMANCE_INFORMATION>() as u32) }
        .expect("GetPerformanceInfo");
    info
}

/// A laptop's fans, as its maker's firmware reports them to the maker's own software.
/// Faster than a laptop's or a graphics card's fan turns (theirs reach 6,000 to 8,000 RPM, a card's 4,000): a speed
/// told above it is not one (a Vivobook's firmware told 23,300 RPM, a 5080's driver for a second 4,294,961,152, a
/// negative count), and is not shown, as a board's temperatures no sensor reads are not.
const FAN_FASTEST: f32 = 10_000.0;

/// Hotter than a graphics card's core, hot spot or memory reads: they hold themselves back by 110 °C. A driver told a
/// 5080's core 174 °C for a second, its hot spot at 33 °C.
const GPU_HOTTEST: f32 = 125.0;

/// The laptop's `fans` but those at a speed none turns at (see `FAN_FASTEST`).
fn possible(mut fans: Vec<(String, f32)>) -> Vec<(String, f32)> {
    fans.retain(|(_, rpm)| *rpm <= FAN_FASTEST);
    fans
}

enum LaptopFans {
    Asus(crate::asus::AsusFans),
    Lenovo(crate::lenovo::LenovoFans),
}

impl LaptopFans {
    /// The laptop's fans; else what was found of them, for a report.
    fn open() -> Result<Self, String> {
        if let Some(fans) = crate::asus::AsusFans::open() {
            return Ok(LaptopFans::Asus(fans));
        }
        crate::lenovo::LenovoFans::open().map(LaptopFans::Lenovo).map_err(|why| why.map_or_else(|| "not found".to_string(), |why| format!("not found ({why})")))
    }

    /// Each fan's speed (RPM), by name.
    fn read(&self) -> Vec<(String, f32)> {
        possible(match self {
            LaptopFans::Asus(fans) => fans.read(),
            LaptopFans::Lenovo(fans) => fans.read(),
        })
    }

    fn describe(&self) -> String {
        match self {
            LaptopFans::Asus(fans) => fans.describe(),
            LaptopFans::Lenovo(fans) => fans.describe(),
        }
    }
}

/// How often the board's chip is looked for again while another program has the bus.
const SUPER_IO_AGAIN: Duration = Duration::from_secs(30);

/// How many times the modules that did not answer are looked for again, those that did being read meanwhile: one whose
/// sensor never does is let be after 5 minutes.
const MODULES_AGAIN: u32 = 10;

/// Each part of the hardware looked at, written down meanwhile (see `guard`), or not at all where it is to be done
/// without.
fn look_at_cpu() -> Option<CpuReader> {
    guard::look(Step::Cpu, CpuReader::open).flatten()
}

/// (With what a report says of it, for which more of it is read.)
fn look_at_board() -> (Result<SuperIo, String>, String) {
    let found = guard::look(Step::Board, || {
        let found = SuperIo::open(&reg_string(w!(r"HARDWARE\DESCRIPTION\System\BIOS"), w!("BaseBoardManufacturer")), &reg_string(w!(r"HARDWARE\DESCRIPTION\System\BIOS"), w!("BaseBoardProduct")));
        let said = found.as_ref().map_or_else(|why| format!("not found ({why})"), SuperIo::describe);
        (found, said)
    });
    found.unwrap_or_else(|| (Err(guard::STOPPED.into()), guard::STOPPED.into()))
}

fn look_at_memory() -> Result<Dimms, crate::dimm::Missing> {
    guard::look(Step::Memory, Dimms::open).unwrap_or(Err(crate::dimm::Missing::Stopped))
}

fn look_at_fans() -> Result<LaptopFans, String> {
    guard::look(Step::Fans, LaptopFans::open).unwrap_or_else(|| Err(guard::STOPPED.into()))
}

fn cpu_said(cpu: &Option<CpuReader>) -> &'static str {
    let without = || if guard::stopped().0.contains(&Step::Cpu) { guard::STOPPED } else { "not found" };
    cpu.as_ref().map_or_else(without, CpuReader::describe)
}

impl Sampler {
    /// The modules' sensors; looked for again, every half minute, while another program had the bus as Glance
    /// started or the bus did not answer (and till it is free and answers), and a while where fewer answered than there
    /// are modules.
    fn dimms(&mut self) -> Option<&mut Dimms> {
        if self.dimms_awaited.is_some_and(|since| since.elapsed() >= SUPER_IO_AGAIN) {
            self.open_dimms();
        }
        self.dimms.as_mut()
    }

    /// Each module's temperature, and whether the bus they are on answers, as read now.
    fn dimm_temps(&mut self) -> Vec<f32> {
        let Some(dimms) = self.dimms() else { return Vec::new() };
        let read = dimms.read();
        let silent = dimms.silent();
        if silent != self.memory_bus_silent {
            crate::journal::note(if silent { "memory sensors: the SMBus no longer answers (every transfer timed out)" } else { "memory sensors: the SMBus answers again" });
            self.bus_answers(!silent);
        }
        read
    }

    /// The SMBus the modules are on found answering, or not: where it answers again, OpenRGB, run with the sensors'
    /// rights, is started afresh, having found no module on it as it started.
    fn bus_answers(&mut self, answers: bool) {
        let again = self.memory_bus_silent && answers;
        self.memory_bus_silent = !answers;
        crate::openrgb::bus_silent(!answers);
        if again {
            crate::openrgb::look_again();
        }
    }

    /// Whether the SMBus the modules are on does not answer, as it is now, taken as told (for a link begun anew).
    pub fn memory_bus_now(&mut self) -> bool {
        self.memory_bus_told = Some(self.memory_bus_silent);
        self.memory_bus_silent
    }

    /// Whether the SMBus the modules are on does not answer, if that has changed since it was last asked (the first
    /// time, as it is).
    pub fn memory_bus_anew(&mut self) -> Option<bool> {
        (self.memory_bus_told != Some(self.memory_bus_silent)).then(|| {
            self.memory_bus_told = Some(self.memory_bus_silent);
            self.memory_bus_silent
        })
    }

    /// The modules' sensors looked for again (and again later, while another program has the bus).
    fn open_dimms(&mut self) {
        match look_at_memory() {
            // (Those read already go on.)
            Err(_) if self.dimms.is_some() => {
                self.dimms_looked += 1;
                self.dimms_awaited = (self.dimms_looked < MODULES_AGAIN).then(Instant::now);
            }
            Ok(mut found) => {
                self.dimms_looked += 1;
                self.prove();
                // (Not known better than those read already, or not all read at once as those are: they go on.)
                let better = self.dimms.as_ref().is_none_or(|had| found.count() >= had.count() && found.missing() < had.missing() && found.read().len() == found.count());
                if !better {
                    self.dimms_awaited = (self.dimms_looked < MODULES_AGAIN).then(Instant::now);
                    return;
                }
                crate::journal::note(format!("memory sensors, looked for again: {}", found.describe()));
                self.memory_sensors_found(found.describe());
                self.dimms_awaited = (found.missing() > 0 && self.dimms_looked < MODULES_AGAIN).then(Instant::now);
                self.dimms = Some(found);
                self.bus_answers(true);
            }
            // (No hub of a DDR5 module's answered: a while more, as where some did.)
            Err(why) if why.looked_for_again() && (why != crate::dimm::Missing::Unanswered || self.dimms_looked < MODULES_AGAIN) => {
                self.dimms_looked += u32::from(why == crate::dimm::Missing::Unanswered);
                self.dimms_awaited = Some(Instant::now());
                if why == crate::dimm::Missing::Silent {
                    self.bus_answers(false);
                }
            }
            Err(why) => {
                // (Only a bus a transfer finished on answers: one whose driver went is not known to.)
                if matches!(why, crate::dimm::Missing::None | crate::dimm::Missing::Unanswered | crate::dimm::Missing::Off) {
                    self.bus_answers(true);
                }
                crate::journal::note(format!("memory sensors, looked for again: {}", why.describe()));
                self.memory_sensors_found(why.describe().to_string());
                self.dimms_awaited = None;
            }
        }
    }

    /// What was found of the modules' sensors, looked for again, in place of what was found before in what is
    /// reported.
    fn memory_sensors_found(&mut self, found: String) {
        self.found_now("Memory sensors", found);
    }

    fn found_now(&mut self, what: &str, found: String) {
        let line = format!("{what}: {found}");
        match self.hardware_found.iter_mut().find(|was| was.starts_with(&format!("{what}: "))) {
            Some(was) => *was = line,
            None => self.hardware_found.push(line),
        }
        self.info.found = self.hardware_found.iter().chain(&self.gpus_found.lines).cloned().collect();
        self.found_changed = true;
    }

    /// The readings written down as begun from now on, for as long as a part of them just opened has not been read long
    /// enough to be taken to do the PC no harm (see `guard`).
    fn prove(&mut self) {
        if self.hardware && guard::begin(Step::Readings) {
            self.proving = Some(crate::sensing::awake());
        }
    }

    /// The PawnIO driver installed since Glance started, or what was done without to be tried again (see `guard`): each
    /// reader not had without either, opened.
    fn driver_arrived(&mut self) {
        self.prove();
        if self.cpu_sensors.is_none() {
            self.cpu_sensors = look_at_cpu();
            let said = cpu_said(&self.cpu_sensors);
            self.found_now("CPU sensors", said.into());
            crate::journal::note(format!("CPU sensors, with the driver: {said}"));
        }
        if self.laptop_fans.is_none() {
            let fans = look_at_fans();
            self.found_now("Laptop fans", fans.as_ref().map_or_else(Clone::clone, LaptopFans::describe));
            self.laptop_fans = fans.ok();
        }
        if self.libraries.is_none() && guard::may(Step::Gpus) {
            let cards = self.adapters.iter().zip(&self.info.gpus).map(|(adapter, gpu)| gpu_libraries::Card::new(gpu.name.clone(), adapter.vendor, adapter.address, adapter.device)).collect();
            self.hardware_found.retain(|line| !line.starts_with("GPU libraries: "));
            self.libraries = Some(GpuLibraries::start(cards));
        }
        if self.super_io.is_none() {
            self.open_board();
        }
        if self.dimms.is_none() {
            self.open_dimms();
        }
    }

    /// The board's chip looked for again (and again later, while another program has the bus).
    fn open_board(&mut self) {
        let (found, said) = look_at_board();
        crate::superio::say_later(said);
        if found.is_ok() {
            self.prove();
        }
        self.super_io_awaited = found.as_ref().err().filter(|why| crate::superio::waits_for_the_bus(why)).map(|_| Instant::now());
        self.super_io = found.ok().map(crate::superio::Watched::new);
    }

    /// The motherboard's sensors, and a laptop's fans its firmware reports.
    fn board(&mut self) -> Option<crate::reading::BoardSensors> {
        // Another program had the bus as Glance started: the chip is looked for again, every half minute,
        // till the bus is free (or something else stands in the way, which waiting does not change).
        if self.super_io_awaited.is_some_and(|since| since.elapsed() >= SUPER_IO_AGAIN) {
            self.open_board();
        }
        let mut board = self.super_io.as_ref().map(crate::superio::Watched::read);
        if let Some(fans) = &self.laptop_fans {
            board.get_or_insert_with(Default::default).fans.extend(fans.read());
        }
        board
    }
}

/// `None` on machines without a battery. What it draws and its health are read of it only with the `hardware` (its
/// firmware is asked them).
fn battery(hardware: bool) -> Option<BatterySample> {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    const NO_BATTERY: u8 = 128;
    const CHARGING: u8 = 8;
    const UNKNOWN: u8 = 255;
    if status.BatteryFlag & NO_BATTERY != 0 || status.BatteryLifePercent == UNKNOWN {
        return None;
    }
    let figures = if hardware { crate::battery::read() } else { Default::default() };
    Some(BatterySample {
        percent: status.BatteryLifePercent,
        // (Charging, as the system says it apart from being plugged in.)
        charging: status.BatteryFlag & CHARGING != 0,
        plugged: status.ACLineStatus == 1,
        seconds_left: (status.BatteryLifeTime != u32::MAX).then_some(status.BatteryLifeTime),
        watts: figures.watts,
        health: figures.health,
    })
}

/// A number from the machine's registry; 0 where the value is missing.
pub fn reg_dword(key: PCWSTR, value: PCWSTR) -> u32 {
    let mut data = 0u32;
    let mut size = 4u32;
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key, value, RRF_RT_REG_DWORD, None, Some(&mut data as *mut _ as *mut _), Some(&mut size))
    };
    if read.is_ok() { data } else { 0 }
}

/// Text from the machine's registry; empty where the value is missing.
pub fn reg_string(key: PCWSTR, value: PCWSTR) -> String {
    let mut data = [0u16; 256];
    let mut size = size_of_val(&data) as u32;
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key, value, RRF_RT_REG_SZ, None, Some(data.as_mut_ptr() as *mut _), Some(&mut size))
    };
    if read.is_err() {
        return String::new();
    }
    let len = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    String::from_utf16_lossy(&data[..len]).trim().to_string()
}

#[cfg(test)]
mod tests {
    /// A process's use of a card as its driver counts it is taken where Windows' counters had it less (a process they
    /// missed altogether among them), the card it uses most then that one; one the counters had busier, or unread,
    /// is left as they had it; nothing where they could not be read.
    #[test]
    fn a_process_is_as_busy_as_its_driver_counts_it_where_the_counters_missed_it() {
        let (nvidia, intel) = ((0, 2), (0, 1));
        let mut by_pid = Some(HashMap::from([(10usize, Some(0.0)), (11, Some(30.0)), (12, None), (13, Some(5.0))]));
        let mut adapters = HashMap::from([(11usize, intel), (13, intel)]);
        super::by_driver(&mut by_pid, &mut adapters, nvidia, &[(10, 97.5), (11, 20.0), (12, 40.0), (14, 60.0), (13, 0.0)]);
        let by_pid = by_pid.unwrap();
        assert_eq!((by_pid[&10], by_pid[&11], by_pid[&12], by_pid[&13], by_pid[&14]), (Some(97.5), Some(30.0), None, Some(5.0), Some(60.0)));
        assert_eq!((adapters.get(&10), adapters.get(&11), adapters.get(&13), adapters.get(&14)), (Some(&nvidia), Some(&intel), Some(&intel), Some(&nvidia)));
        let mut unread = None;
        super::by_driver(&mut unread, &mut adapters, nvidia, &[(10, 97.5)]);
        assert!(unread.is_none());
    }

    /// A card is as busy as Windows counts its busiest engine, or as its driver counts it where that is more (work
    /// Windows' counters miss), either where the other is unread.
    #[test]
    fn a_card_is_as_busy_as_its_driver_says_where_windows_counts_less() {
        assert_eq!(super::busiest(Some(0.0), Some(97.0)), Some(97.0));
        assert_eq!(super::busiest(Some(40.0), Some(12.0)), Some(40.0));
        assert_eq!(super::busiest(None, Some(97.0)), Some(97.0));
        assert_eq!(super::busiest(Some(5.0), None), Some(5.0));
        assert_eq!(super::busiest(None, None), None);
    }

    /// A driver's count of how busy its card is, read as the sample before was taken, is told with what Windows counted
    /// at that sample (of the same time), never with what it counts now: a second's work then idle is busy once, not
    /// twice. One read before that sample (the library slow), or after this one began, is not told with it. A card
    /// whose driver counts none is told as Windows counts it now.
    #[test]
    fn a_cards_use_is_of_one_time() {
        use crate::reading::GpuSample;
        use std::time::Duration;
        let at = std::time::Instant::now();
        let (later, now_at) = (at + Duration::from_millis(3), at + Duration::from_secs(1));
        let before = super::Counted { at, usage: Some(100.0), engines: Some(vec![("3D".into(), 100.0)]) };
        let now = GpuSample { usage: Some(0.0), engines: Some(vec![("3D".into(), 0.0)]), ..Default::default() };
        let told = |before: &super::Counted, driver, counts| super::of_one_time(now.clone(), Some(before), driver, counts, now_at);
        let shown = told(&before, Some((100.0, later)), true);
        assert_eq!((shown.usage, shown.engines), (Some(100.0), before.engines.clone()), "the second worked, told once");
        let idle = super::Counted { usage: Some(0.0), engines: Some(vec![("3D".into(), 0.0)]), ..before.clone() };
        assert_eq!(told(&idle, Some((0.0, later)), true).usage, Some(0.0), "the idle second, idle");
        assert_eq!(told(&idle, Some((97.0, later)), true).usage, Some(97.0), "work Windows missed");
        assert_eq!(told(&idle, Some((97.0, at - Duration::from_millis(5))), true).usage, Some(0.0), "a driver's count of an earlier time");
        assert_eq!(told(&idle, Some((97.0, now_at + Duration::from_millis(1))), true).usage, Some(0.0), "a driver's count of the time since");
        let shown = told(&before, None, true);
        assert_eq!((shown.usage, shown.engines), (Some(100.0), before.engines.clone()), "a sample with no driver's count, still a sample late");
        let as_now = |told: GpuSample| (told.usage, told.engines);
        assert_eq!(as_now(told(&before, None, false)), as_now(now.clone()), "a driver that counts none");
        assert_eq!(as_now(super::of_one_time(now.clone(), None, None, true, now_at)), as_now(now), "no sample before");
    }

    /// Samples one after another, a driver's count missing at one of them: from the first count on, each time Windows
    /// counted is told once and in order, none twice nor passed over. (The time before the first is told again as it
    /// comes: till then the card was told as Windows counted it now.)
    #[test]
    fn a_missing_driver_count_tells_no_time_twice() {
        use crate::reading::GpuSample;
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let windows = [10.0, 20.0, 30.0, 40.0, 50.0];
        let (mut kept, mut counts, mut shown) = (None::<super::Counted>, false, Vec::new());
        for (n, usage) in windows.into_iter().enumerate() {
            let at = start + Duration::from_secs(n as u64);
            let gpu = GpuSample { usage: Some(usage), ..Default::default() };
            let before = kept.replace(super::Counted { at, usage: Some(usage), engines: None });
            // (The driver's count read just after the sample before, missing at the third: as busy as Windows counted.)
            let driver = before.as_ref().filter(|_| n != 2).map(|before| (0.0, before.at + Duration::from_millis(2)));
            counts |= driver.is_some();
            shown.push(super::of_one_time(gpu, before.as_ref(), driver, counts, at).usage);
        }
        assert_eq!(shown, [Some(10.0), Some(10.0), Some(20.0), Some(30.0), Some(40.0)]);
    }

    /// A graphics card's reading none gives (a driver's of a moment: a 5080's core at 174 °C, its fan at a negative
    /// count) is not shown; those a card gives are.
    #[test]
    fn a_cards_reading_none_gives_is_not_shown() {
        use crate::reading::GpuSample;
        let read = GpuSample { temp: Some(174.1), hot_spot: Some(33.4), memory_temp: Some(42.0), fan_rpm: Some(4_294_961_152), ..Default::default() };
        let shown = super::possible_card(read);
        assert_eq!((shown.temp, shown.hot_spot, shown.memory_temp, shown.fan_rpm), (None, Some(33.4), Some(42.0), None));
        let fine = GpuSample { temp: Some(84.0), hot_spot: Some(104.0), memory_temp: Some(96.0), fan_rpm: Some(3100), ..Default::default() };
        let kept = super::possible_card(fine.clone());
        assert_eq!((kept.temp, kept.hot_spot, kept.memory_temp, kept.fan_rpm), (fine.temp, fine.hot_spot, fine.memory_temp, fine.fan_rpm));
        assert_eq!(super::possible_card(GpuSample { temp: Some(0.0), fan_rpm: Some(0), ..Default::default() }).temp, None);
    }

    /// A laptop's fan at a speed none turns at is not shown, those at speeds fans turn at are.
    #[test]
    fn a_laptop_fan_at_a_speed_none_turns_at_is_not_shown() {
        let fans = vec![("cpu_fan".to_string(), 23_300.0), ("gpu_fan".to_string(), 3300.0), ("mid_fan".to_string(), 0.0)];
        assert_eq!(super::possible(fans), [("gpu_fan".to_string(), 3300.0), ("mid_fan".to_string(), 0.0)]);
    }

    /// Of an interface's IPv6 addresses, a stable one the internet reaches: not a temporary one (made at random), a
    /// link-local or unique-local one, or one not in use; one set by hand before one a DHCPv6 server gave, before one
    /// made from the router's prefix; none where there is none such.
    #[test]
    fn shows_a_stable_ipv6_address_the_internet_reaches() {
        let v6 = |address: &str, suffix: i32, preferred: bool| V6 { address: address.parse().unwrap(), suffix, preferred };
        // (As this PC lists them: made from the router's prefix, a temporary one, one from DHCPv6, link-local.)
        let listed = [v6("2409:8a20:1:2:a1b2:c3d4:e5f6:1", 4, true), v6("2409:8a20:1:2:9999:8888:7777:6666", 5, true), v6("2409:8a20:1:2::1a2b", 3, true), v6("fe80::1234", 4, true)];
        assert_eq!(stable_ipv6(&listed), Some("2409:8a20:1:2::1a2b".parse().unwrap()));
        assert_eq!(stable_ipv6(&listed[..2]), Some("2409:8a20:1:2:a1b2:c3d4:e5f6:1".parse().unwrap()));
        assert_eq!(stable_ipv6(&[v6("2001:db8::5", 1, true), v6("2409:8a20:1:2::1a2b", 3, true)]), Some("2001:db8::5".parse().unwrap()));
        // A temporary one alone, link-local or unique-local ones (Tailscale's), one not in use: none.
        assert_eq!(stable_ipv6(&[v6("2409:8a20:1:2:9999:8888:7777:6666", 5, true), v6("fe80::1234", 4, true), v6("fd7a:115c:a1e0::1", 1, true), v6("2409:8a20:1:2::9", 3, false)]), None);
        assert_eq!(stable_ipv6(&[]), None);
    }

    /// Each physical drive's reading and writing as Windows counts each by its number and its volumes, the whole and
    /// what is not a drive's number left out, in the drives' order; one written unread there, unread.
    #[test]
    fn reads_each_drives_rates_by_its_number() {
        let at = |name: &str, value: Option<f64>| (name.to_string(), value);
        let read = [at("1 D: E:", Some(7.0e6)), at("0 C:", Some(512.0)), at("_Total", Some(7.0e6)), at("2", Some(0.0)), at("x", Some(1.0))];
        let written = [at("0 C:", Some(8.3e6)), at("_Total", Some(9.0e6)), at("1 D: E:", None)];
        let rate = |id, read, write| crate::reading::DriveRate { id, read, write };
        assert_eq!(drive_rates(&read, &written), [rate(0, Some(512.0), Some(8.3e6)), rate(1, Some(7.0e6), None), rate(2, Some(0.0), None)]);
        assert!(drive_rates(&[], &written).is_empty());
    }

    /// Space on the drives is read on a thread of its own: a drive slow to answer holds no sample, which takes what
    /// was read last (none before the first reading), and the reading asked anew.
    #[test]
    fn a_drive_slow_to_tell_its_space_holds_no_sample() {
        fn slow() -> Vec<crate::reading::VolumeSample> {
            std::thread::sleep(std::time::Duration::from_millis(300));
            vec![crate::reading::VolumeSample { name: "G:".into(), used: 1, total: 2 }]
        }
        let spaces = super::Spaces::reading(slow);
        let began = std::time::Instant::now();
        assert!(spaces.take().is_empty());
        assert!(began.elapsed() < std::time::Duration::from_millis(100), "not waited for");
        let until = began + std::time::Duration::from_secs(5);
        while spaces.take().is_empty() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(spaces.take().first().map(|space| space.name.clone()), Some("G:".to_string()));
    }

    /// A process just begun on the GPU, its engine's instance new and not yet read, is left out of that reading (the
    /// card's use known still); one read before and unread now leaves it unknown; one read is counted.
    #[test]
    fn a_process_just_begun_on_the_gpu_leaves_its_use_known() {
        let before: std::collections::HashSet<String> = ["pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D".to_string()].into();
        assert!(super::not_yet_counted("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", None, &before));
        assert!(!super::not_yet_counted("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", None, &before));
        assert!(!super::not_yet_counted("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(3.0), &before));
    }

    /// A display adapter's interface that arrives between the list's size being asked and the list itself (a driver
    /// starting, a dock plugged in) has the list asked again from its size, till it fits: the adapters' devices are
    /// found, not left unknown for as long as the sampler runs (each GPU then taken for awake, and its driver asked).
    /// Either failing otherwise, there is none.
    #[test]
    fn a_list_of_interfaces_grown_meanwhile_is_asked_again() {
        let mut sizes = vec![4u32, 6].into_iter();
        // (The size says 4, and the list is 6 long by the time it is asked for.)
        let mut there = vec![6usize, 6].into_iter();
        let mut asked = 0;
        let list = device_manager_list(
            || sizes.next(),
            |room: &mut [u16]| {
                asked += 1;
                if room.len() < there.next().unwrap() {
                    return CR_BUFFER_SMALL;
                }
                room.fill(7);
                CR_SUCCESS
            },
        );
        assert_eq!(list, Some(vec![7; 6]));
        assert_eq!(asked, 2);
        assert_eq!(device_manager_list(|| None, |_: &mut [u16]| CR_SUCCESS), None);
        assert_eq!(device_manager_list(|| Some(2), |_: &mut [u16]| windows::Win32::Devices::DeviceAndDriverInstallation::CR_FAILURE), None);
    }

    use super::*;

    /// A GPU asleep (D3, as a laptop's discrete GPU is while nothing draws on it, and D1 and D2 alike) is asked
    /// nothing, by its driver or its maker's library. One awake (D0), or one whose state Windows does not say, is, as
    /// it always was. A sampler of the meanwhile asks none.
    #[test]
    fn a_gpu_asleep_is_not_woken() {
        use windows::Win32::System::Power::{PowerDeviceD0, PowerDeviceUnspecified};
        for state in [PowerDeviceD1, PowerDeviceD2, PowerDeviceD3] {
            assert!(asleep(Some(state)), "{state:?}");
            assert!(!driver_asked(true, asleep(Some(state))), "{state:?}");
        }
        for state in [Some(PowerDeviceD0), Some(PowerDeviceUnspecified), None] {
            assert!(!asleep(state), "{state:?}");
            assert!(driver_asked(true, asleep(state)), "{state:?}");
        }
        assert!(!driver_asked(false, false));
    }

    use crate::gpu_libraries::tests::{Machine, AMD, INTEL, NVIDIA};

    /// The adapter of the maker `vendor` whose device is `device`, as the sampler found it.
    fn card(vendor: u32, device: u32) -> Adapter {
        Adapter { luid: (device, 0), kmt_handle: 0, vendor, address: Some((device, 0, 0)), device: Some(device), asleep: false, counted: None, driver_counts: false }
    }

    /// A sampler of the meanwhile starts no GPU maker's library (nor makes the cards they would work on), a sampler of
    /// the hardware starts them.
    #[test]
    fn the_meanwhile_starts_no_gpu_library() {
        assert!(gpu_libraries_of(false, || -> Vec<gpu_libraries::Card> { panic!("the cards made") }, |_| -> usize { panic!("a library started") }).is_none());
        assert_eq!(gpu_libraries_of(true, || vec![gpu_libraries::Card::new("card".into(), NVIDIA, None, None)], |cards| cards.len()), Some(1));
    }

    /// Whether a card sleeps is asked just before it is read, after the cards before it were: an NVIDIA card gone to
    /// sleep while Intel's graphics before it were read is not asked for its readings, and is shown asleep. A sampler
    /// of the meanwhile asks none, and shows those asleep so.
    #[test]
    fn a_card_gone_to_sleep_while_another_was_read_is_not_asked() {
        let laptop = Machine::new(&[(INTEL, 1), (NVIDIA, 2)], &[]);
        let mut adapters = [card(INTEL, 1), card(NVIDIA, 2)];
        let asked = read_gpus(true, &mut adapters, &laptop, |_, adapter, asked| {
            if adapter.vendor == INTEL {
                laptop.sleep(2);
            }
            asked
        });
        assert_eq!(asked, [true, false]);
        assert!(!adapters[0].asleep && adapters[1].asleep);
        assert_eq!(read_gpus(false, &mut adapters, &laptop, |_, _, asked| asked), [false, false]);
        assert!(adapters[1].asleep);
    }

    /// A display adapter's device is told to be of its maker by the vendor id the PCI bus names it by, as Windows
    /// writes it, in either case. One not on the PCI bus (Windows' own basic display, a remote one) is of none.
    #[test]
    fn tells_a_display_devices_maker() {
        assert_eq!(pci_vendor(r"PCI\VEN_10DE&DEV_2C05&SUBSYS_89EC1043&REV_A1\4&2F4A1C3&0&0008"), Some(NVIDIA));
        assert_eq!(pci_vendor(r"pci\ven_8086&dev_a7a0&subsys_3f1a17aa&rev_04\3&11583659&0&10"), Some(INTEL));
        assert_eq!(pci_vendor(r"PCI\VEN_1002&DEV_13C0&SUBSYS_88771043&REV_C9\4&1B8DA3AD&0&0041"), Some(AMD));
        assert_eq!(pci_vendor(r"ROOT\BASICDISPLAY\0000"), None);
        assert_eq!(pci_vendor(r"SWD\REMOTEDISPLAYENUM\RDPIDD_INDIRECTDISPLAY&SESSIONID_0002"), None);
    }

    /// A card holds back its maker's others only where its library would reach it: its driver started and the card
    /// asleep. One disabled, or whose driver failed, is not reached however it is.
    #[test]
    fn a_card_without_its_driver_holds_back_none() {
        use windows::Win32::System::Power::PowerDeviceD0;
        assert!(sleeps_for_its_library(true, Some(PowerDeviceD3)));
        assert!(!sleeps_for_its_library(true, Some(PowerDeviceD0)));
        assert!(!sleeps_for_its_library(false, Some(PowerDeviceD3)));
    }

    /// This PC's GPUs (whether each is built into the processor, and its memory), the power state Windows has each one's
    /// device in (no driver asked), and its display adapters' devices there now, by maker:
    /// `cargo test --lib -- --ignored says_how_this_machines_gpus_are --nocapture`.
    #[test]
    #[ignore = "lists this PC's GPUs"]
    fn says_how_this_machines_gpus_are() {
        let (adapters, gpus) = enumerate_gpus();
        assert!(!adapters.is_empty());
        for (adapter, gpu) in adapters.iter().zip(&gpus) {
            println!("{} ({}): device {:?}, {:?}, its maker's all awake: {}, built in: {}, memory {} MB (its own {} MB)", gpu.name, gpu.identity, adapter.device, adapter.device.and_then(power_state), DeviceManager.makers_awake(adapter.vendor), gpu.integrated, gpu.memory() >> 20, gpu.mem_total >> 20);
            assert!(adapter.device.and_then(power_state).is_some(), "{} has its power state", gpu.name);
        }
        let devices = display_devices();
        for id in &devices {
            let device = located(id);
            println!("{id}: maker {:X?}, started {:?}, {:?}", pci_vendor(id), device.map(started), device.and_then(power_state));
        }
        for adapter in &adapters {
            assert!(devices.iter().any(|id| pci_vendor(id) == Some(adapter.vendor) && located(id) == adapter.device), "each adapter's device is listed");
        }
    }

    /// What this PC's GPUs awake read through their makers' libraries, on the libraries' own thread, and what their
    /// looking up came to: `cargo test --lib -- --ignored reads_this_machines_gpus --nocapture`.
    #[test]
    #[ignore = "asks this PC's GPU makers' libraries"]
    fn reads_this_machines_gpus() {
        let (adapters, gpus) = enumerate_gpus();
        let libraries = GpuLibraries::start(adapters.iter().zip(&gpus).map(|(adapter, gpu)| gpu_libraries::Card::new(gpu.name.clone(), adapter.vendor, adapter.address, adapter.device)).collect());
        let began = Instant::now();
        // (Each card told as it is looked up, till none is still to be.)
        let mut found = gpu_libraries::found_before(&[]);
        while found.lines.len() < gpus.len() || found.lines.iter().any(|line| line.contains("not looked for yet")) {
            found = libraries.found().unwrap_or(found);
            assert!(began.elapsed() < Duration::from_secs(60), "the GPUs looked up");
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("looked up in {} ms", began.elapsed().as_millis());
        // (A reading asked, and taken once it is read, Intel's library's line told meanwhile.)
        let _ = libraries.take(Duration::ZERO);
        std::thread::sleep(Duration::from_secs(1));
        println!("{}", libraries.found().unwrap_or(found).lines.join("\n"));
        for (gpu, read) in gpus.iter().zip(libraries.take(Duration::from_secs(60))) {
            println!("{}: {read:?}", gpu.name);
        }
    }

    #[test]
    fn counts_every_processors_time() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::GetSystemTimes;
        let (idle, busy) = system_times().expect("processor times");
        let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)) }.unwrap();
        let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        // On a machine of one processor group the two accounts agree, but
        // for the moment between the two calls (a second at most). Beyond
        // one group, GetSystemTimes sees only its own, and there is nothing
        // to compare with.
        if unsafe { windows::Win32::System::Threading::GetActiveProcessorGroupCount() } != 1 {
            return;
        }
        let total = idle + busy;
        let system = ticks(k) + ticks(u);
        let cpus = std::thread::available_parallelism().unwrap().get() as u64;
        assert!(total.abs_diff(system) < cpus * 10_000_000, "{total} vs {system}");
    }

    /// A sampler of the meanwhile opens no drive to ask its model (it lists none), a sampler of the hardware lists
    /// them all.
    #[test]
    fn the_meanwhile_opens_no_drive() {
        let listed = || vec![(0, "Samsung SSD".to_string())];
        assert!(drive_models(false, || -> Vec<(u32, String)> { panic!("a drive opened") }).is_empty());
        assert_eq!(drive_models(true, listed), listed());
    }

    #[test]
    fn averages_each_kind_of_core() {
        // Two big cores (class 1), two little (class 0).
        let classes: HashMap<String, u8> = [("0,0", 1), ("0,1", 1), ("0,2", 0), ("0,3", 0)].map(|(n, c)| (n.to_string(), c)).into_iter().collect();
        let kinds = average_by_kind(&classes, [(1, 5.0), (1, 4.6), (0, 3.6), (0, 3.2)].into_iter());
        assert_eq!(kinds.len(), 2);
        assert!((kinds[0].unwrap() - 4.8).abs() < 1e-5 && (kinds[1].unwrap() - 3.4).abs() < 1e-5);
        // A kind none of whose clocks was read: none, in its place.
        assert_eq!(average_by_kind(&classes, [(1, 5.0)].into_iter())[1], None);
    }

    #[test]
    #[ignore = "reads this machine's processors, its first half taken for one kind of core and the rest another; run with --ignored"]
    fn reads_kinds_of_cores() {
        let threads = processor_groups().1;
        let classes: HashMap<String, u8> = (0..threads).map(|i| (format!("0,{i}"), u8::from(i < threads / 2))).collect();
        let mut query = PDH_HQUERY::default();
        let _ = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        let add = |path| {
            let mut counter = PDH_HCOUNTER::default();
            (unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) } == ERROR_SUCCESS.0).then_some(counter)
        };
        let kinds = Cores { classes: Some(classes), performance: add(w!(r"\Processor Information(*)\% Processor Performance")), nominal: add(w!(r"\Processor Information(*)\Processor Frequency")) };
        unsafe { PdhCollectQueryData(query) };
        std::thread::sleep(std::time::Duration::from_millis(1000));
        unsafe { PdhCollectQueryData(query) };
        let (starts, processors) = processor_groups();
        let (read, threads) = kinds.read(&starts, processors, 1.0, &mut Vec::new());
        println!("{read:?} {threads:?}");
        assert!(read.len() == 2 && read.iter().all(|ghz| ghz.is_some_and(|ghz| (0.4..8.0).contains(&ghz))));
        assert!(threads.len() == processors && threads.iter().all(Option::is_some));
        assert_eq!(Cores::kinds_of_this_machine().map(|classes| classes.len()), None, "this machine's cores are all of one kind");
    }

    #[test]
    fn parses_gpu_instance_names() {
        let engine = "pid_12016_luid_0x00000000_0x00011D2B_phys_0_eng_3_engtype_VideoDecode";
        {
            // A process's memory on its card, summed; none past what the card has.
            let gb = 1u64 << 30;
            let card = Some((0x11D2B, 0));
            let instances = |a: f64, b: f64| vec![
                ("pid_7_luid_0x00000000_0x00011D2B_phys_0".to_string(), Some(a)),
                ("pid_7_luid_0x00000000_0x00022222_phys_0".to_string(), Some(b)),
                ("pid_8_luid_0x00000000_0x00011D2B_phys_0".to_string(), Some(5.0 * gb as f64)),
            ];
            assert_eq!(process_vram(instances(2.0 * gb as f64, 1.0), Vec::new(), 7, card, &[], 8 * gb), Some(2 * gb));
            assert_eq!(process_vram(instances(7223.0 * gb as f64, 1.0), Vec::new(), 7, card, &[], 8 * gb), None);
            // (On a card built into the processor, the system's memory it takes too; on another, its own alone.)
            let shared = vec![("pid_7_luid_0x00000000_0x00011D2B_phys_0".to_string(), Some(3.0 * gb as f64)), ("pid_7_luid_0x00000000_0x00022222_phys_0".to_string(), Some(4.0 * gb as f64))];
            assert_eq!(process_vram(instances(0.0, 1.0), shared.clone(), 7, card, &[(0x11D2B, 0)], 32 * gb), Some(3 * gb));
            assert_eq!(process_vram(instances(0.0, 1.0), shared.clone(), 7, card, &[(0x22222, 0)], 32 * gb), Some(0));
            assert_eq!(process_vram(instances(0.0, 0.0), shared, 7, None, &[(0x11D2B, 0)], 32 * gb), Some(3 * gb));
        }
        assert_eq!(parse_luid(engine), Some((0x11D2B, 0)));
        assert_eq!(parse_engine(engine), Some(3));
        assert_eq!(parse_kind(engine).as_deref(), Some("VideoDecode"));
        assert_eq!(parse_kind("pid_4_luid_0x0_0x1_phys_0_eng_9_engtype_Compute_1").as_deref(), Some("Compute"));
        assert_eq!(parse_kind("luid_0x0_0x1_phys_0_eng_2_engtype_Video Codec 0").as_deref(), Some("VideoCodec"));
        assert_eq!(parse_luid("luid_0x00000001_0x0000C6B4_phys_0"), Some((0xC6B4, 1)));
        assert_eq!(parse_engine("luid_0x00000001_0x0000C6B4_phys_0"), None);
    }

    #[test]
    #[ignore = "opens the PawnIO driver's readers when elevated; run with --ignored"]
    fn samples_this_machine() {
        let mut sampler = Sampler::new();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let sample = sampler.sample(true, true, false, true, true, std::time::Duration::from_secs(1)).expect("a valid sample after one interval");
        println!("{}", serde_json::to_string_pretty(&sampler.info).unwrap());
        println!("{}", serde_json::to_string_pretty(&sample).unwrap());
        assert_eq!(sample.threads.len(), sampler.info.threads);
        // Every processor's thread read, each in its place.
        assert!(sample.threads.iter().all(Option::is_some));
        assert!(sample.cpu.is_some_and(|cpu| (0.0..=100.0).contains(&cpu)));
        assert!(sample.memory.used > 0 && sample.memory.used < sampler.info.mem_total);
        assert!(sample.memory.committed <= sample.memory.commit_limit);
        assert_eq!(sample.gpus.len(), sampler.info.gpus.len());
        assert!(sample.processes.len() >= TOP_PROCESSES);
        assert!(sample.processes.iter().any(|p| p.io > 0.0));
        assert!(sample.volumes.iter().any(|volume| volume.name == "C:"));
        assert!(sample.system.uptime_s > 0 && sample.system.processes > 0);
        // The last start the system recorded, no earlier than the tick
        // count's start from off.
        let since = last_boot().expect("the last start in the event log");
        assert!(since <= unsafe { GetTickCount64() } + 1000, "{since} ms ago, the tick count {}", unsafe { GetTickCount64() });
        assert!(sample.system.uptime_s.abs_diff(since / 1000) <= 2);
    }

    /// A Ryzen whose base clock was raised from 100 to 105 MHz (as a user's 9950X3D was, HWiNFO's cores at 5,460 MHz):
    /// Windows still says its nominal clock is 4,300 MHz, and counts the share it ran at (120.93 %, 5.20 GHz of that)
    /// against the clock its timestamp counter runs at, 4,515 MHz. Its clock is that share of 4,515, 5.46 GHz. Where the
    /// reference is as Windows says (an AMD at its base clock, any Intel), what Task Manager says.
    #[test]
    fn a_raised_base_clock_raises_the_clock() {
        let reference = Reference::scale_of(4515.0, 4300.0);
        assert!((super::clock_ghz(4300.0, 120.93, reference) - 5.46).abs() < 0.005, "{}", super::clock_ghz(4300.0, 120.93, reference));
        assert!((super::clock_ghz(4300.0, 120.93, 1.0) - 5.20).abs() < 0.005);
        // (This PC's 9950X at its base clock: its counter's 4,299.82 MHz is the nominal 4,300 to within a ten-thousandth.)
        assert!((super::clock_ghz(4300.0, 123.7, Reference::scale_of(4299.82, 4300.0)) - 5.319).abs() < 0.001);
    }

    /// The counter's rate is timed over the stretches the machine was awake through: asleep or hibernated the counter
    /// stopped, or started again from nothing, and timed over that it read short for good, or wildly; a stretch slept
    /// through is left out, and timing goes on from the reading after it.
    #[test]
    fn the_counters_rate_is_timed_awake() {
        // (4,515 counts a microsecond: 451.5 per 100 ns.)
        let at = |count: u64, awake_s: u64, slept_s: u64| Mark { count, awake: awake_s * 10_000_000, slept: slept_s * 10_000_000 };
        let mhz = |marks: &[Mark]| {
            let mut reference = Reference { reference: true, ..Reference::default() };
            marks.iter().for_each(|mark| reference.took(*mark));
            reference.counter_mhz()
        };
        let second = 4_515_000_000u64;
        assert_eq!(mhz(&[at(1_000, 100, 0)]), None);
        assert_eq!(mhz(&[at(1_000, 100, 0), at(1_000 + 2 * second, 102, 0)]), Some(4515.0));
        // (Slept an hour, the counter stopped there: the hour left out.)
        assert_eq!(mhz(&[at(1_000, 100, 0), at(1_000 + second, 101, 0), at(1_000 + second, 102, 3600), at(1_000 + 3 * second, 104, 3600)]), Some(4515.0));
        // (Hibernated, the counter started again from nothing: neither the stretch over it nor a wrapped count.)
        assert_eq!(mhz(&[at(9 * second, 100, 0), at(10 * second, 101, 0), at(5_000, 102, 7200), at(5_000 + second, 103, 7200)]), Some(4515.0));
        // (Slept with the counter going on, a stretch with the sleep's counts and none of its time: left out too.)
        assert_eq!(mhz(&[at(0, 100, 0), at(second, 101, 0), at(3602 * second, 102, 3600)]), Some(4515.0));
    }

    #[test]
    #[ignore = "reads this machine's processors' clocks; run with --ignored"]
    fn reads_the_clock_as_its_processors_run() {
        let mut sampler = Sampler::meanwhile();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let sample = sampler.sample(false, false, false, true, false, std::time::Duration::from_secs(1)).expect("a valid sample after one interval");
        let ghz = sample.ghz.expect("the clock read");
        // The whole processor's clock among its logical processors' own (each its nominal clock times its share of
        // it, read apart from the whole's): not above the fastest of them, and near their average.
        let threads: Vec<f32> = sample.threads_ghz.iter().flatten().copied().collect();
        let (fastest, average) = (threads.iter().copied().fold(0.0, f32::max), threads.iter().sum::<f32>() / threads.len() as f32);
        println!("{ghz} GHz, its processors' {average} GHz on average, {fastest} at the most");
        assert!((0.4..8.0).contains(&ghz) && ghz <= fastest * 1.05);
        assert!((ghz - average).abs() <= average * 0.25);
    }

    /// A processor's load is its busy time over the time between two readings: one busy a quarter of a second of a
    /// second is at 25, one that ran nothing at 0, one booked an interrupt more than the second at all of it, and one
    /// added since the reading before is not read; the whole processor's is the average of those read.
    #[test]
    fn a_processors_load_is_its_busy_time_over_the_time_between() {
        let at = Instant::now();
        let second = 10_000_000u64;
        let before = Busy { at, times: vec![1_000 * second, 5 * second, 7 * second] };
        let now = Busy { at: at + Duration::from_secs(1), times: vec![1_000 * second + second / 4, 5 * second, 7 * second + second + second / 64, 3] };
        let (whole, threads) = now.loads(&before);
        assert_eq!(threads, [Some(25.0), Some(0.0), Some(100.0), None]);
        assert_eq!(whole, Some(125.0 / 3.0));
    }

    /// Every logical processor's load is read at every sample, the idle and the parked as well: on a processor whose
    /// cores Windows parks (the 270K Plus's), a core's idle time is booked as it wakes, more of it than the second the
    /// sample spans, and a load taken as what is left of that second (the "% Processor Time" counter) was no reading
    /// at all several times a minute, its thread's cell left empty.
    #[test]
    #[ignore = "samples this machine's processors for 40 seconds; run with --ignored"]
    fn reads_every_processors_load_every_time() {
        let mut sampler = Sampler::meanwhile();
        let mut unread = Vec::new();
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let sample = sampler.sample(false, false, false, true, false, std::time::Duration::from_secs(1)).expect("a sample");
            assert!(!sample.threads.is_empty(), "the processors' loads read");
            assert!(sample.threads.iter().flatten().all(|load| (0.0..=100.0).contains(load)), "{:?}", sample.threads);
            unread.extend(sample.threads.iter().enumerate().filter(|(_, load)| load.is_none()).map(|(at, _)| at));
            let loads: Vec<String> = sample.threads.iter().map(|load| load.map_or("-".into(), |load| format!("{load:.0}"))).collect();
            println!("{:5.1} | {}", sample.cpu.unwrap_or(f32::NAN), loads.join(" "));
        }
        assert!(unread.is_empty(), "processors not read: {unread:?}");
    }
}

#[cfg(test)]
mod network_tests {
    /// On a PC: the interface the default route goes through, and the wireless network it is on; read three times,
    /// as at three readings (its name asked of Windows only the first time).
    #[test]
    #[ignore = "reads this PC's network"]
    fn says_the_default_interface() {
        for _ in 0..3 {
            let found = super::default_interface();
            println!("{:?}", found.map(|network| (network.name, network.ipv4.is_some(), network.gateway.is_some(), network.link_bps, network.wifi.is_some())));
        }
    }
}
