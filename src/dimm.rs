//! The memory modules' own temperature sensors, on the SMBus: the SPD5118
//! hub of each DDR5 module, or the JC-42.4 sensor of a DDR4 one. Read
//! through PawnIO's SMBus modules, the way Linux's spd5118 and jc42 drivers
//! read them, and nothing is ever written to a module. Only where the firmware
//! lists modules that carry such a sensor, and never on a laptop (see
//! `looked_for`).

use crate::pawnio::Module;
use crate::sensors::{NamedLock, LOCK_WAIT};

use windows::Win32::Foundation::ERROR_SEM_TIMEOUT;
use windows::Win32::System::Power::POWER_PLATFORM_ROLE;
use windows::core::w;

/// The chipset's SMBus controller: AMD's (PIIX4-compatible) or Intel's.
const SMBUS_PIIX4: &[u8] = include_bytes!("../pawnio-modules/SmbusPIIX4.bin");
const SMBUS_I801: &[u8] = include_bytes!("../pawnio-modules/SmbusI801.bin");

/// Intel's again, of release 0.2.9, for the one thing the releases since do not do: see `let_go`.
const SMBUS_I801_LETS_GO: &[u8] = include_bytes!("../pawnio-modules/SmbusI801-0.2.9.bin");

/// The lock every program using the SMBus takes around its transfers.
const SMBUS_LOCK: windows::core::PCWSTR = w!("Global\\Access_SMBUS.HTP.Method");

const READ: u64 = 1;
const BYTE_DATA: u64 = 2;
const WORD_DATA: u64 = 3;

/// DDR5: each module's SPD hub answers at 0x50 + its slot.
const SPD5118_ADDRESSES: std::ops::Range<u64> = 0x50..0x58;
/// The hub's device type (MR0, MR1), its temperature sensor's configuration
/// (MR26, bit 0 set when the sensor is off) and reading (MR49, MR50).
const SPD5118_TYPE: (u64, u64) = (0x00, 0x01);
const SPD5118_TEMP_CONFIG: u64 = 0x1A;
const SPD5118_TEMP: u64 = 0x31;
/// What else a hub that is not taken for one tells of why: what it can do (MR5, bit 1 set where it has a sensor), and how
/// it is read (MR11, bit 3 set where by two-byte addresses, the lowest three its page).
const SPD5118_CAPABILITY: u64 = 0x05;
const SPD5118_MODE: u64 = 0x0B;

/// DDR4: each module's sensor answers at 0x18 + its slot.
const JC42_ADDRESSES: std::ops::Range<u64> = 0x18..0x20;
/// Capabilities, configuration, temperature and manufacturer registers.
const JC42_CAPABILITY: u64 = 0x00;
const JC42_CONFIG: u64 = 0x01;
const JC42_TEMP: u64 = 0x05;
const JC42_MANUFACTURER: u64 = 0x06;

/// Forms of module put into a slot, as SMBIOS numbers them (a DIMM, an SO-DIMM, a CAMM), and the memory types whose
/// modules carry a sensor (a DDR5 module's SPD hub, a DDR4 one's where it has one). Soldered memory (LPDDR, chips on
/// the board) has none.
const DIMM: u8 = 0x09;
const SO_DIMM: u8 = 0x0D;
const CAMM: u8 = 0x11;
const DDR4: u8 = 0x1A;
const DDR5: u8 = 0x22;

/// Which modules' sensors are looked for on the bus.
#[derive(Debug, PartialEq)]
struct LookedFor {
    spd5118: bool,
    jc42: bool,
    /// How many modules carry a hub: every DDR5 one in a slot does (a DDR4 one need not have a sensor).
    hubs: usize,
}

/// Which modules' sensors are looked for on the machine whose firmware's table is `table` and whose power role is
/// `role`: the sensors of the kinds of module in its slots (DDR5's hubs, DDR4's sensors), none where it has none of
/// either, and none on a laptop (see `laptop::laptop`), whatever it has. A laptop's SMBus is its embedded controller's too (its battery, its charger), whose firmware
/// need not take the lock programs take around the bus, and a transfer that meets one of the firmware's may leave
/// the bus stuck till the power is cut (as PawnIO's own module for AMD's chipsets warns).
fn looked_for(table: &[u8], role: POWER_PLATFORM_ROLE) -> Result<LookedFor, Missing> {
    if crate::laptop::laptop(&crate::smbios::chassis(table), role) {
        return Err(Missing::Laptop);
    }
    let modules = crate::smbios::modules(table);
    let in_slots = |memory_type| modules.iter().filter(|module| matches!(module.form_factor, DIMM | SO_DIMM | CAMM) && module.memory_type == memory_type).count();
    let hubs = in_slots(DDR5);
    let looked = LookedFor { spd5118: hubs > 0, jc42: in_slots(DDR4) > 0, hubs };
    if !looked.spd5118 && !looked.jc42 {
        return Err(Missing::NoModules);
    }
    Ok(looked)
}

#[derive(Clone, Copy)]
enum Kind {
    Spd5118,
    Jc42,
}

pub struct Dimms {
    module: Module,
    kind: Kind,
    /// The bus address of each module's sensor, by slot.
    sensors: Vec<u64>,
    /// The modules with no hub found, and those whose hub has its sensor switched off.
    missing: usize,
    off: usize,
    /// Where modules have no hub found: what answered at the hubs' other addresses (see `other`).
    others: Vec<String>,
    /// The latest readings and when they were read, kept while another program holds the bus or a module does not
    /// answer (no longer than `STALE_AFTER`).
    last: (Vec<f32>, std::time::Instant),
    /// Whether no transfer of the last read finished (see `Missing::Silent`).
    silent: bool,
}

/// How long the last readings stand while they cannot be read again: after, none (a frozen temperature would show
/// as live).
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

/// Why no module's sensor was found.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Missing {
    /// The driver the SMBus is reached through is not there (or not to be had without rights).
    NoDriver,
    /// Another program had the bus all the while it was waited for (one that lights the modules, as a rule).
    BusHeld,
    /// None answered as a module's sensor.
    None,
    /// The bus's first transfer timed out, nothing having answered or been found empty: its controller is held (its
    /// in-use flag taken by the firmware and never given back, as an ASUS B860 board's is at every start, which
    /// PawnIO's module waits on where Linux's driver does not) or its lines are. Nothing on it can be read or set
    /// then, the modules' lights either, till a program that takes no notice of the flag clears it (CPU-Z, reading
    /// the modules, does): looked for again (see `metrics::Sampler::dimms`).
    Silent,
    /// The bus answers, and no hub on it did, though there are DDR5 modules in the slots, each with one.
    Unanswered,
    /// The modules' hubs answered, and the sensor of each is switched off.
    Off,
    /// Not looked for: a laptop (see `looked_for`).
    Laptop,
    /// Not looked for: the PC froze as they last were (see `guard`).
    Stopped,
    /// Not looked for: no DDR4 or DDR5 module in a slot, as the firmware lists them.
    NoModules,
}

impl Missing {
    /// Whether the sensors are looked for again a while later: the bus may be free by then, or answer.
    pub fn looked_for_again(self) -> bool {
        matches!(self, Missing::BusHeld | Missing::Silent | Missing::Unanswered)
    }

    pub fn describe(self) -> &'static str {
        match self {
            Missing::NoDriver => "not found (the SMBus driver not available)",
            Missing::BusHeld => "not found yet (another program had the SMBus; looked for again)",
            Missing::None => "not found",
            Missing::Unanswered => "not found yet (no module's hub answered; looked for again)",
            Missing::Off => "found, each switched off",
            Missing::Silent => "not found yet (the SMBus does not answer: its transfers time out; looked for again)",
            Missing::Laptop => "not looked for on a laptop (its SMBus is its embedded controller's too)",
            Missing::Stopped => crate::guard::STOPPED,
            Missing::NoModules => "not looked for (no DDR4 or DDR5 module in a slot)",
        }
    }
}

impl Dimms {
    /// What was found, for a report.
    pub fn describe(&self) -> String {
        let kind = match self.kind {
            Kind::Spd5118 => "DDR5 SPD5118",
            Kind::Jc42 => "DDR4 JC-42.4",
        };
        let mut said = format!("{} {kind} sensor(s)", self.sensors.len());
        if self.off > 0 {
            said += &format!(", {} switched off", self.off);
        }
        if self.missing > 0 {
            let others = if self.others.is_empty() { "nothing answers at the other addresses".to_string() } else { self.others.join(", ") };
            said += &format!(", {} module(s) with no such sensor found ({others})", self.missing);
        }
        said
    }

    /// How many modules are read, and how many there are whose hub did not answer.
    pub fn count(&self) -> usize {
        self.sensors.len()
    }

    pub fn missing(&self) -> usize {
        self.missing
    }

    /// Finds the modules' sensors, if the chipset's SMBus can be reached and there are any to look for (see
    /// `looked_for`), or else says why not.
    pub fn open() -> Result<Self, Missing> {
        let looked = looked_for(&crate::smbios::table(), crate::laptop::role())?;
        // (Each loads where its controller is, and only there.)
        let amd = Module::load(SMBUS_PIIX4);
        let intel = amd.is_err();
        let module = amd.or_else(|_| Module::load(SMBUS_I801)).map_err(|_| Missing::NoDriver)?;
        let _lock = NamedLock::acquire(SMBUS_LOCK, 1000).ok_or(Missing::BusHeld)?;
        if intel && !answers(&module) {
            let_go();
            crate::journal::note(format!("memory sensors: the SMBus was left in use by the PC's firmware, and is let go of (it answers now: {})", answers(&module)));
        }
        // Whether any transfer finished, answered or found nothing there, and whether the bus was given up on: its
        // first transfer timed out, and each other would hold the bus as long for nothing.
        let (heard, silent) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        let read = |address, register, protocol| {
            if silent.get() {
                return None;
            }
            let read = transfer(&module, address, register, protocol);
            heard.set(heard.get() || read != Err(Unread::TimedOut));
            silent.set(!heard.get());
            read.ok()
        };
        let byte = |address, register| read(address, register, BYTE_DATA);
        // A DDR5 hub names its type in its first two registers, and its
        // sensor is in use only when not switched off.
        let hubs: Vec<u64> = SPD5118_ADDRESSES
            .filter(|_| looked.spd5118)
            .filter(|&address| byte(address, SPD5118_TYPE.0) == Some(0x51) && byte(address, SPD5118_TYPE.1) == Some(0x18))
            .collect();
        let configured: Vec<(u64, Option<u64>)> = hubs.iter().map(|&address| (address, byte(address, SPD5118_TEMP_CONFIG))).collect();
        let spd5118: Vec<u64> = configured.iter().filter(|(_, config)| config.is_some_and(|config| config & 1 == 0)).map(|(address, _)| *address).collect();
        if !spd5118.is_empty() {
            let off = configured.iter().filter(|(_, config)| config.is_some_and(|config| config & 1 == 1)).count();
            let missing = looked.hubs.saturating_sub(spd5118.len() + off);
            let others = if missing > 0 { SPD5118_ADDRESSES.filter(|address| !hubs.contains(address)).filter_map(|address| other(address, |register| byte(address, register))).collect() } else { Vec::new() };
            return Ok(Dimms { module, kind: Kind::Spd5118, missing, off, others, last: (Vec::new(), std::time::Instant::now()), silent: false, sensors: spd5118 });
        }
        // A DDR4 sensor: as Linux's jc42 checks, reserved bits clear and a
        // manufacturer set.
        let word = |address, register| read(address, register, WORD_DATA).map(|w| (w as u16).swap_bytes());
        let jc42: Vec<u64> = JC42_ADDRESSES
            .filter(|_| looked.jc42)
            .filter(|&address| {
                let (Some(capability), Some(config), Some(maker)) =
                    (word(address, JC42_CAPABILITY), word(address, JC42_CONFIG), word(address, JC42_MANUFACTURER))
                else {
                    return false;
                };
                capability & 0xFE00 == 0 && config & 0xF800 == 0 && maker != 0 && maker != 0xFFFF
            })
            .collect();
        if jc42.is_empty() {
            return Err(match heard.get() {
                false => Missing::Silent,
                true if looked.hubs > 0 && hubs.len() >= looked.hubs && configured.iter().all(|(_, config)| config.is_some_and(|config| config & 1 == 1)) => Missing::Off,
                true if looked.hubs > 0 => Missing::Unanswered,
                true => Missing::None,
            });
        }
        Ok(Dimms { module, kind: Kind::Jc42, missing: 0, off: 0, others: Vec::new(), last: (Vec::new(), std::time::Instant::now()), silent: false, sensors: jc42 })
    }

    /// Each module's temperature (°C), in slot order. While another program
    /// is using the bus, the previous readings stand.
    pub fn read(&mut self) -> Vec<f32> {
        let Some(_lock) = NamedLock::acquire(SMBUS_LOCK, LOCK_WAIT) else {
            return self.standing();
        };
        // (The first module's transfer timing out, the others are not asked: each would hold the bus as long for
        // nothing.)
        let mut read: Vec<Result<f32, Unread>> = Vec::with_capacity(self.sensors.len());
        for &address in &self.sensors {
            read.push(match self.kind {
                // MR49 then MR50, little-endian: an 11-bit two's complement
                // count of quarter degrees in bits 12..2.
                Kind::Spd5118 => transfer(&self.module, address, SPD5118_TEMP, WORD_DATA).map(|raw| spd5118_celsius(raw as u16)),
                // Most significant byte first: a 13-bit two's complement
                // count of sixteenths of a degree.
                Kind::Jc42 => transfer(&self.module, address, JC42_TEMP, WORD_DATA).map(|raw| jc42_celsius((raw as u16).swap_bytes())),
            });
            if read == [Err(Unread::TimedOut)] {
                break;
            }
        }
        self.silent = read.iter().all(|read| *read == Err(Unread::TimedOut));
        let readings: Option<Vec<f32>> = read.into_iter().map(Result::ok).collect();
        match readings {
            Some(readings) => {
                self.last = (readings.clone(), std::time::Instant::now());
                readings
            }
            None => self.standing(),
        }
    }

    /// Whether no transfer of the last read finished: the bus stopped answering since the sensors were found (see
    /// `Missing::Silent`).
    pub fn silent(&self) -> bool {
        self.silent
    }

    /// The last readings while they stand; none once they are too old.
    fn standing(&self) -> Vec<f32> {
        let (last, at) = &self.last;
        if at.elapsed() < STALE_AFTER { last.clone() } else { Vec::new() }
    }
}

/// What answers at a hub's `address` and is not taken for one, by its registers as `read` reads them: its type, what it can
/// do and how it is read (each `--` where that did not answer). None where nothing there does.
fn other(address: u64, read: impl Fn(u64) -> Option<u64>) -> Option<String> {
    let [first, second] = [SPD5118_TYPE.0, SPD5118_TYPE.1].map(&read);
    first.or(second)?;
    let said = |value: Option<u64>| value.map_or_else(|| "--".to_string(), |value| format!("{:02X}", value & 0xFF));
    Some(format!("at {address:#x}: type {} {}, capability {}, mode {}", said(first), said(second), said(read(SPD5118_CAPABILITY)), said(read(SPD5118_MODE))))
}

/// Why a transfer read nothing.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Unread {
    /// It did not finish in the time the bus gives it: the bus did not answer at all.
    TimedOut,
    /// Nothing answered there, or the transfer failed otherwise.
    Unanswered,
}

/// One read transfer: a byte or a word from `register` of the device at `address`.
fn transfer(module: &Module, address: u64, register: u64, protocol: u64) -> Result<u64, Unread> {
    let mut out = [0u64; 1];
    match module.call("ioctl_smbus_xfer", &[address, READ, register, protocol], &mut out) {
        Ok(_) => Ok(out[0]),
        Err(error) => Err(unread(error.code())),
    }
}

/// Whether a transfer finishes on the bus, one that found nothing there too.
fn answers(module: &Module) -> bool {
    transfer(module, SPD5118_ADDRESSES.start, SPD5118_TYPE.0, BYTE_DATA) != Err(Unread::TimedOut)
}

/// Intel's controller has a flag that says it is in use (INUSE_STS), for the firmware and the system to take turns. Some
/// boards' firmware (ASUS's for Arrow Lake) leaves it set as the PC starts, and the module waits for it at each transfer
/// till it gives up. Release 0.2.9 of it waits as long, and then lets go of the flag whether it was its own or not, which
/// the ones since do not (see PawnIO.Modules' issue 187 and pull request 137). So one read by it, whatever it comes to,
/// frees the bus till the next start. Only with `SMBUS_LOCK` held, so that no program is in the midst of a transfer.
fn let_go() {
    if let Ok(module) = Module::load(SMBUS_I801_LETS_GO) {
        let _ = transfer(&module, SPD5118_ADDRESSES.start, SPD5118_TYPE.0, BYTE_DATA);
    }
}

/// What a failed transfer's `code` says: PawnIO's SMBus modules end a transfer the bus never finished with
/// STATUS_IO_TIMEOUT, which reaches us as ERROR_SEM_TIMEOUT.
fn unread(code: windows::core::HRESULT) -> Unread {
    if code == ERROR_SEM_TIMEOUT.to_hresult() { Unread::TimedOut } else { Unread::Unanswered }
}

fn spd5118_celsius(raw: u16) -> f32 {
    // Sign-extend the 11 bits above the two lowest.
    let count = ((raw as i16) << 3) >> 5;
    count as f32 * 0.25
}

fn jc42_celsius(raw: u16) -> f32 {
    // Sign-extend the low 13 bits.
    let count = ((raw as i16) << 3) >> 3;
    count as f32 / 16.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_temperatures() {
        // 45.25 °C: 181 quarter degrees, shifted past the two low bits.
        assert_eq!(spd5118_celsius(181 << 2), 45.25);
        // -2 °C: -8 quarter degrees, in 11 bits.
        assert_eq!(spd5118_celsius(((-8i16 as u16) & 0x7FF) << 2), -2.0);
        // JC-42: 0x01A2 is 26.125 °C; the top three bits are flags.
        assert_eq!(jc42_celsius(0xE1A2), 26.125);
        assert_eq!(jc42_celsius(0x1FF0), -1.0);
    }

    /// What answers and is no hub Glance reads is told with what it says of itself, and an address with nothing on it is not.
    #[test]
    fn what_answers_in_a_hubs_place_is_told() {
        let two_byte = |register| [(0x00, 0x51), (0x01, 0x08), (0x05, 0x00), (0x0B, 0x08)].into_iter().find(|(at, _)| *at == register).map(|(_, value)| value);
        assert_eq!(other(0x51, two_byte).unwrap(), "at 0x51: type 51 08, capability 00, mode 08");
        assert_eq!(other(0x52, |register| (register == 0x01).then_some(0x18)).unwrap(), "at 0x52: type -- 18, capability --, mode --");
        assert_eq!(other(0x53, |_| None), None);
    }

    /// A transfer the bus never finished is told from one nothing answered: PawnIO's timeout is ERROR_SEM_TIMEOUT,
    /// a missing device STATUS_NO_SUCH_DEVICE (ERROR_FILE_NOT_FOUND here) or an error of the transfer.
    #[test]
    fn a_bus_that_never_answers_is_told_apart() {
        use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_IO_DEVICE};
        assert_eq!(unread(ERROR_SEM_TIMEOUT.to_hresult()), Unread::TimedOut);
        assert_eq!(unread(ERROR_FILE_NOT_FOUND.to_hresult()), Unread::Unanswered);
        assert_eq!(unread(ERROR_IO_DEVICE.to_hresult()), Unread::Unanswered);
    }

    /// The bus is looked at for the sensors of the modules in the slots alone: DDR5's hubs on a desktop of DDR5
    /// DIMMs, DDR4's sensors on one of DDR4, and nothing on a laptop (by its enclosure or by its power role),
    /// soldered memory (the G14's) or a slot of an SO-DIMM alike.
    #[test]
    fn looks_for_the_sensors_of_the_modules_there_are() {
        use crate::smbios::examples;
        use windows::Win32::System::Power::{PlatformRoleDesktop, PlatformRoleMobile, PlatformRoleWorkstation};
        assert_eq!(looked_for(&examples::desktop(), PlatformRoleDesktop), Ok(LookedFor { spd5118: true, jc42: false, hubs: 2 }));
        assert_eq!(looked_for(&examples::ddr4_desktop(), PlatformRoleWorkstation), Ok(LookedFor { spd5118: false, jc42: true, hubs: 0 }));
        assert_eq!(looked_for(&examples::g14(), PlatformRoleMobile), Err(Missing::Laptop));
        assert_eq!(looked_for(&examples::so_dimm_laptop(), PlatformRoleDesktop), Err(Missing::Laptop));
        // A desktop's enclosure, but a mobile role: a laptop all the same.
        assert_eq!(looked_for(&examples::desktop(), PlatformRoleMobile), Err(Missing::Laptop));
        // A desktop whose firmware lists no module in a slot (soldered memory, a mini PC's): nothing.
        let mut soldered = examples::g14();
        soldered[5] = 0x03;
        assert_eq!(looked_for(&soldered, PlatformRoleDesktop), Err(Missing::NoModules));
        assert_eq!(looked_for(&[], PlatformRoleDesktop), Err(Missing::NoModules));
    }

    /// Run as administrator with `cargo test reads_these_modules -- --nocapture`.
    #[test]
    #[ignore = "needs administrator rights and the PawnIO driver; run with --ignored"]
    fn reads_these_modules() {
        let mut dimms = Dimms::open().expect("no module sensors (administrator needed)");
        println!("{:?}", dimms.read());
    }
}
