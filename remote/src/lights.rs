//! The PC's lights, through OpenRGB: its SDK server on this machine is asked
//! to put each lighting device out, or to light it as the configuration has
//! it. OpenRGB is started for that if it is not running, and needs no
//! administrator rights for the devices it reaches over USB and the
//! graphics card's own bus.
//!
//! The protocol is OpenRGB's network protocol, spoken at version 3: a header
//! ("ORGB", device, packet, size) and a body, all little-endian.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{Config, Effect, Light};

const SERVER: ([u8; 4], u16) = ([127, 0, 0, 1], 6742);
/// The protocol version asked for: modes have a brightness; zones have no
/// segments yet.
const VERSION: u32 = 3;
/// How long OpenRGB is given to find the devices after it is started.
const STARTING: Duration = Duration::from_secs(40);
/// How long any one answer may take.
const ANSWER: Duration = Duration::from_secs(8);
/// How often a device is asked to be as wanted before it is left as it
/// is, and how long it is given each time before it is read back.
const TRIES: usize = 4;
const SETTLING: Duration = Duration::from_millis(400);
/// How long a device is left alone before what it is sent is sure to be taken: some drop all that comes within about half a
/// second of what they were sent last (NZXT's Kraken, and a Colorful card by how it was left lit), what is dropped putting that off again.
const QUIET: Duration = Duration::from_millis(1000);
/// How often a wait looks whether something else is wanted meanwhile.
const LOOKS: Duration = Duration::from_millis(50);

const CONTROLLER_COUNT: u32 = 0;
const CONTROLLER_DATA: u32 = 1;
const PROTOCOL_VERSION: u32 = 40;
const CLIENT_NAME: u32 = 50;
const RESIZE_ZONE: u32 = 1000;
const UPDATE_LEDS: u32 = 1050;
const UPDATE_MODE: u32 = 1101;
/// A mode's colour mode that shows the colours of the device's LEDs.
const COLORS_PER_LED: u32 = 1;

/// A mode of a device, as the server describes it: its name, and all of it
/// as it was sent (handed back as it is to choose it), with where its
/// colours are in that.
#[derive(Clone, Debug, PartialEq)]
pub struct Mode {
    pub name: String,
    raw: Vec<u8>,
    /// Where in `raw` its colours are (their count, then each).
    colors_at: usize,
    /// Where in `raw` its speed is, and its range: its slowest may be the larger number.
    speed_at: usize,
    slowest: u32,
    fastest: u32,
    /// It shows the colours of the device's LEDs, not any of its own.
    per_led: bool,
}

impl Mode {
    /// The mode at `share` of its range of speeds, from its slowest (0) to its fastest (1).
    fn at_pace(&self, share: f64) -> Mode {
        let mut mode = self.clone();
        let speed = (self.slowest as f64 + (self.fastest as f64 - self.slowest as f64) * share).round() as u32;
        mode.raw[self.speed_at..self.speed_at + 4].copy_from_slice(&speed.to_le_bytes());
        mode
    }

    /// The mode in `colour` (0x00BBGGRR): each colour it has, that one. A
    /// mode with none of its own (every colour in turn, say) is as it is.
    fn in_color(&self, colour: u32) -> Mode {
        let mut mode = self.clone();
        for chunk in mode.raw[self.colors_at + 2..].chunks_exact_mut(4) {
            chunk.copy_from_slice(&colour.to_le_bytes());
        }
        mode
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    pub leds_max: u32,
    pub leds: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub modes: Vec<Mode>,
    /// The mode it is in, as its place among them.
    pub active: usize,
    pub zones: Vec<Zone>,
    pub leds: usize,
    /// Each LED's colour as the server has it (0x00BBGGRR).
    pub colors: Vec<u32>,
}

impl Device {
    /// Whether it is lit: not in its "off" mode, and, in a mode that shows
    /// the colours it is sent, not all black.
    pub fn lit(&self) -> bool {
        let mode = self.modes.get(self.active).map_or("", |mode| mode.name.as_str());
        let painted = mode.eq_ignore_ascii_case("Direct") || mode.eq_ignore_ascii_case("Static");
        !mode.eq_ignore_ascii_case("Off") && !(painted && self.colors.iter().all(|color| color & 0x00FF_FFFF == 0))
    }
}

/// A reader over a packet's body.
struct Body<'a>(&'a [u8]);

impl<'a> Body<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    /// A string: its length (with the zero that ends it), then its bytes.
    fn string(&mut self) -> Option<String> {
        let length = self.u16()? as usize;
        let bytes = self.take(length)?;
        Some(String::from_utf8_lossy(bytes.strip_suffix(&[0]).unwrap_or(bytes)).into_owned())
    }
}

/// A device from the body of a "controller data" answer (protocol 3).
pub fn device(body: &[u8]) -> Option<Device> {
    let mut b = Body(body);
    b.u32()?; // the body's size
    b.u32()?; // the device's type
    let name = b.string()?;
    // Its vendor, description, version, serial and location.
    for _ in 0..5 {
        b.string()?;
    }
    let count = b.u16()?;
    let active = b.u32()? as usize;
    let mut modes = Vec::new();
    for _ in 0..count {
        let whole = b.0;
        let name = b.string()?;
        // Its value and flags, speeds, brightnesses, colour counts, speed,
        // brightness, direction and colour mode.
        b.take(2 * 4)?;
        let (slowest, fastest) = (b.u32()?, b.u32()?);
        b.take(4 * 4)?;
        let speed_at = whole.len() - b.0.len();
        b.take(3 * 4)?;
        let per_led = b.u32()? == COLORS_PER_LED;
        let colors_at = whole.len() - b.0.len();
        let colors = b.u16()? as usize;
        b.take(colors * 4)?;
        modes.push(Mode { name, raw: whole[..whole.len() - b.0.len()].to_vec(), colors_at, speed_at, slowest, fastest, per_led });
    }
    let mut zones = Vec::new();
    for _ in 0..b.u16()? {
        let name = b.string()?;
        b.u32()?; // its type
        b.u32()?; // the fewest LEDs it may have
        let (leds_max, leds) = (b.u32()?, b.u32()?);
        let matrix = b.u16()? as usize;
        b.take(matrix)?;
        zones.push(Zone { name, leds_max, leds });
    }
    let leds = b.u16()? as usize;
    for _ in 0..leds {
        b.string()?;
        b.u32()?; // the LED's own value
    }
    let colors = (0..b.u16()?).map(|_| b.u32()).collect::<Option<Vec<u32>>>()?;
    Some(Device { name, modes, active, zones, leds, colors })
}

pub struct Client(TcpStream);

impl Client {
    /// The server on this machine, if it answers.
    fn connect() -> std::io::Result<Client> {
        let stream = TcpStream::connect_timeout(&SocketAddr::from(SERVER), Duration::from_secs(1))?;
        stream.set_read_timeout(Some(ANSWER))?;
        stream.set_write_timeout(Some(ANSWER))?;
        let mut client = Client(stream);
        client.send(0, CLIENT_NAME, b"Glance\0")?;
        client.send(0, PROTOCOL_VERSION, &VERSION.to_le_bytes())?;
        client.answer(PROTOCOL_VERSION)?;
        Ok(client)
    }

    fn send(&mut self, device: u32, packet: u32, body: &[u8]) -> std::io::Result<()> {
        let mut out = Vec::with_capacity(16 + body.len());
        out.extend_from_slice(b"ORGB");
        for word in [device, packet, body.len() as u32] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(body);
        self.0.write_all(&out)
    }

    /// The body of the next answer to `packet` (what else the server says
    /// meanwhile, that its devices changed, is passed over).
    fn answer(&mut self, packet: u32) -> std::io::Result<Vec<u8>> {
        loop {
            let mut header = [0u8; 16];
            self.0.read_exact(&mut header)?;
            if &header[..4] != b"ORGB" {
                return Err(std::io::Error::other("not OpenRGB's answer"));
            }
            let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
            // No answer of the protocol's is near this large.
            let size = word(12) as usize;
            if size > 16 << 20 {
                return Err(std::io::Error::other("an answer too large"));
            }
            let mut body = vec![0u8; size];
            self.0.read_exact(&mut body)?;
            if word(8) == packet {
                return Ok(body);
            }
        }
    }

    fn devices(&mut self) -> std::io::Result<Vec<Device>> {
        self.send(0, CONTROLLER_COUNT, &[])?;
        let count = self.answer(CONTROLLER_COUNT)?;
        let count = u32::from_le_bytes(count.get(..4).and_then(|c| c.try_into().ok()).ok_or_else(|| std::io::Error::other("no count"))?);
        (0..count)
            .map(|index| {
                self.send(index, CONTROLLER_DATA, &VERSION.to_le_bytes())?;
                device(&self.answer(CONTROLLER_DATA)?).ok_or_else(|| std::io::Error::other("a device not understood"))
            })
            .collect()
    }

    /// Puts device `index` in `mode`: the mode handed back as the server
    /// described it.
    fn set_mode(&mut self, index: u32, at: usize, mode: &Mode) -> std::io::Result<()> {
        let mut body = Vec::new();
        body.extend_from_slice(&((8 + mode.raw.len()) as u32).to_le_bytes());
        body.extend_from_slice(&(at as u32).to_le_bytes());
        body.extend_from_slice(&mode.raw);
        self.send(index, UPDATE_MODE, &body)
    }

    /// The LEDs of device `index`, each in its colour (0x00BBGGRR).
    fn set_colors(&mut self, index: u32, colors: &[u32]) -> std::io::Result<()> {
        let mut body = Vec::new();
        body.extend_from_slice(&((4 + 2 + 4 * colors.len()) as u32).to_le_bytes());
        body.extend_from_slice(&(colors.len() as u16).to_le_bytes());
        for color in colors {
            body.extend_from_slice(&color.to_le_bytes());
        }
        self.send(index, UPDATE_LEDS, &body)
    }
}

/// Where OpenRGB is: where the configuration says, where its installer
/// puts it, or where this helper fetched it to.
pub fn program(config: &Config) -> Option<PathBuf> {
    if config.lights_left_alone {
        return None;
    }
    let installed = std::env::var_os("ProgramFiles").map(|files| Path::new(&files).join("OpenRGB").join("OpenRGB.exe"));
    config.openrgb.clone().into_iter().chain(with_glance()).chain(installed).find(|path| path.is_file()).or_else(crate::fetch::fetched)
}

/// The program of the OpenRGB put in Glance's own folder with it (this helper's), where there is one: the one Glance's
/// sensors run too (see their `openrgb`), and then none is fetched for them.
pub fn with_glance() -> Option<PathBuf> {
    std::env::current_exe().ok().as_deref().and_then(Path::parent).map(beside).filter(|program| program.is_file())
}

/// Where that program is, beside this helper in `folder`.
fn beside(folder: &Path) -> PathBuf {
    folder.join("OpenRGB").join("OpenRGB.exe")
}

/// CREATE_NO_WINDOW: no console for a program started without one.
const NO_WINDOW: u32 = 0x0800_0000;

/// The server, started if it is not running: as a server alone (no window,
/// none of its warnings shown, a third of the memory), and without its
/// trying to reach a server itself.
fn server(config: &Config) -> std::io::Result<Client> {
    use std::os::windows::process::CommandExt;
    if let Ok(client) = Client::connect() {
        return Ok(client);
    }
    // (One Glance's sensors run is theirs to start: it is only waited for, as one started here is.)
    let mut started = None;
    if !Config::load().lights_raised {
        let program = program(config).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "OpenRGB is not installed"))?;
        let child = std::process::Command::new(&program).args(["--server", "--noautoconnect"]).current_dir(program.parent().unwrap()).creation_flags(NO_WINDOW).spawn()?;
        let _ = Config::change(|config| config.openrgb_started = Some(child.id()));
        started = Some(child);
    }
    found_all_of(started.as_mut())
}

/// Waits for an OpenRGB being started (by Glance's sensors, or elsewhere) to have its devices: see `found_all_of`.
pub fn found_all() -> std::io::Result<Client> {
    found_all_of(None)
}

/// Waits for an OpenRGB being started (as `started`, where it was started here) to have its devices: it listens before
/// it has found them, and finds them one after another. Asked until it has some, and as many twice running. One that
/// does not answer in time is said why, as far as can be told (see `unanswered`).
fn found_all_of(mut started: Option<&mut std::process::Child>) -> std::io::Result<Client> {
    let since = Instant::now();
    let mut before = 0;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if let Ok(mut client) = Client::connect() {
            let found = client.devices().map_or(0, |devices| devices.len());
            if (found > 0 && found == before) || since.elapsed() > STARTING {
                return Ok(client);
            }
            before = found;
        } else {
            let ended = started.as_deref_mut().and_then(|child| child.try_wait().ok().flatten()).map(|status| status.code().unwrap_or(-1) as u32);
            if ended.is_some() || since.elapsed() > STARTING {
                let listening = listener(SERVER.1).map(|pid| (pid, crate::actions::programs().into_iter().find(|(number, _)| *number == pid).map(|(_, name)| name)));
                let openrgb_running = crate::actions::programs().iter().any(|(_, name)| name.eq_ignore_ascii_case("OpenRGB.exe"));
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, unanswered(ended, listening, openrgb_running, Config::load().lights_raised)));
            }
        }
    }
}

/// Why OpenRGB did not answer: another program holds its port (`listening`: its number and name, where it is not
/// OpenRGB), with the exit code of the one started here where it ended (`ended`), else that it ended, or it listens
/// but does not answer as OpenRGB does, or none is running (one wanted run by Glance's sensors, with administrator
/// rights, where `raised`), or one runs and has not begun to listen.
pub(crate) fn unanswered(ended: Option<u32>, listening: Option<(u32, Option<String>)>, openrgb_running: bool, raised: bool) -> String {
    let ended_too = ended.map(|code| format!(", and the OpenRGB started ended, its exit code {code:#x}")).unwrap_or_default();
    match listening {
        Some((pid, Some(name))) if !name.eq_ignore_ascii_case("OpenRGB.exe") => format!("OpenRGB's port {} is held by {name} ({pid}){ended_too}", SERVER.1),
        Some((pid, None)) => format!("OpenRGB's port {} is held by a program not listed ({pid}){ended_too}", SERVER.1),
        _ if ended.is_some() => format!("OpenRGB ended as it started, its exit code {:#x}", ended.unwrap_or_default()),
        Some(_) => format!("OpenRGB listens on {} and does not answer", SERVER.1),
        None if raised && !openrgb_running => "OpenRGB is not running: Glance's sensors run it, with administrator rights, and did not (see their lines in Glance's log)".into(),
        None if openrgb_running => format!("OpenRGB runs, and did not listen on {} within {} s", SERVER.1, STARTING.as_secs()),
        None => "OpenRGB did not start".into(),
    }
}

/// The program listening on the TCP port `port` of IPv4, on every address or on the one OpenRGB is asked at, where one
/// is: its number.
fn listener(port: u16) -> Option<u32> {
    use windows::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER};
    use windows::Win32::Networking::WinSock::AF_INET;
    let mut size = 0u32;
    let mut buffer: Vec<u64> = Vec::new();
    for _ in 0..4 {
        let result = unsafe { GetExtendedTcpTable((!buffer.is_empty()).then(|| buffer.as_mut_ptr().cast()), &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if result == 0 && !buffer.is_empty() {
            let count = unsafe { *(buffer.as_ptr() as *const u32) } as usize;
            let rows = unsafe { (buffer.as_ptr() as *const u8).add(4) as *const MIB_TCPROW_OWNER_PID };
            let local = |address: u32| matches!(std::net::Ipv4Addr::from(u32::from_be(address)).octets(), [0, 0, 0, 0] | [127, 0, 0, 1]);
            return (0..count).map(|at| unsafe { *rows.add(at) }).find(|row| u16::from_be(row.dwLocalPort as u16) == port && local(row.dwLocalAddr)).map(|row| row.dwOwningPid);
        }
        // (ERROR_INSUFFICIENT_BUFFER, or the size first asked: room made for what it said, and asked again.)
        if result != 122 && !(result == 0 && buffer.is_empty()) {
            return None;
        }
        buffer = vec![0; (size as usize).div_ceil(8) + 1];
    }
    None
}

/// The programs of the makers' own that take a board's lights for
/// themselves once they start: an OpenRGB running since before can set
/// those lights no more (it goes on believing it does), one started after
/// can, whether or not the maker's program is still there. (As seen on a
/// Gigabyte board, by a camera on the case: lights set before, during and
/// after Gigabyte Control Center, and after OpenRGB was started afresh.)
pub const RIVALS: [&str; 1] = ["GCC.exe"];

/// Stops the OpenRGB this helper started, so that the next asking starts
/// one afresh; whether there was one of its own to stop.
pub fn afresh() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
    let Some(started) = Config::load().openrgb_started else { return false };
    // (A number is given again to another program in time: it is OpenRGB's only while OpenRGB has it.)
    if !crate::actions::programs().iter().any(|(number, name)| *number == started && name.eq_ignore_ascii_case("OpenRGB.exe")) {
        return false;
    }
    unsafe {
        let Ok(program) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, started) else { return false };
        let stopped = TerminateProcess(program, 0).is_ok();
        WaitForSingleObject(program, 5000);
        let _ = CloseHandle(program);
        stopped
    }
}

fn rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let value = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6)?;
    Some(((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

/// A device's modes that go through every colour by themselves, by their
/// names as OpenRGB's drivers have them, the likeliest first.
const RAINBOWS: [&str; 6] = ["Rainbow Wave", "Rainbow", "Spectrum Cycle", "Color Cycle", "Wave", "Wave 2"];

/// The devices lit in one colour by their own "Static", by their names as OpenRGB's drivers have them, not by the
/// colours of their LEDs sent ("Direct"). NZXT's Kraken Elite of 2024 (1E71:3012) drops all it is sent within half a
/// second once that is more than about four packets, and "Direct" takes ten: the mode sends the LEDs' colours and so
/// does their sending, each three packets for the ring and two for the fans. "Static" is one for each. (Measured on
/// its firmware 1.2.12 in OpenRGB's issue 5950.)
const LIT_BY_STATIC: [&str; 1] = ["NZXT Kraken 2024 ELITE Series RGB"];

/// The mode a device is lit in one `colour` (0x00BBGGRR) by, where it has one: "Direct", else its own "Static" in that
/// colour, and that first for one in `LIT_BY_STATIC`.
fn painted(device: &Device, colour: u32) -> Option<(usize, Mode)> {
    let names = if LIT_BY_STATIC.contains(&device.name.as_str()) { ["Static", "Direct"] } else { ["Direct", "Static"] };
    let at = names.iter().find_map(|name| device.modes.iter().position(|mode| mode.name.eq_ignore_ascii_case(name)))?;
    Some((at, device.modes[at].in_color(colour)))
}

/// When the devices were last sent anything by this helper (none: not since it started).
static LAST_SENT: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// The lights put out, or lit as `light` has them: every device in that
/// colour and doing that, as nearly as it can (one with no such mode of
/// its own, steady in the colour). Returns how many devices there are, or
/// none where it was given up, the lights wanted otherwise meanwhile
/// (`superseded`): what is wanted then sets them all.
pub fn set(config: &Config, on: bool, light: &Light, superseded: &dyn Fn() -> bool) -> std::io::Result<Option<usize>> {
    let mut last = LAST_SENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    set_by(&|| server(config), config.strip_leds, on, light, superseded, &mut last)
}

/// `set`, OpenRGB reached by `server`, the devices last sent something at `last`. Asked at once, however lately they were set
/// before. What was sent then may have been dropped by some (see `QUIET`): done again once they were left alone.
fn set_by(server: &dyn Fn() -> std::io::Result<Client>, strip_leds: u32, on: bool, light: &Light, superseded: &dyn Fn() -> bool, last: &mut Option<Instant>) -> std::io::Result<Option<usize>> {
    let mut hurried = last.is_some_and(|last| last.elapsed() < QUIET);
    // (Begun again, a few times at most, should the devices there are change under it, and done again so as well.)
    let (mut others, mut again) = (0, 0);
    while others < TRIES {
        match set_those_there(&mut server()?, strip_leds, on, light, superseded, last)? {
            Done::GivenUp => return Ok(None),
            // (Those sent something may have dropped it, and are told as OpenRGB has them, not as they are.)
            Done::Others => (hurried, others) = (true, others + 1),
            Done::Set { devices, doubtful } if (!hurried && !doubtful) || again == AGAIN_MOST => return Ok(Some(devices)),
            Done::Set { .. } => {
                if !waited(QUIET.saturating_sub(last.map_or(QUIET, |last| last.elapsed())), superseded) {
                    return Ok(None);
                }
                (hurried, again) = (false, again + 1);
            }
        }
    }
    Err(std::io::Error::other("the lighting devices keep changing"))
}

/// How many times the devices are set again at most, left alone before each.
const AGAIN_MOST: usize = 2;

/// Waits `long`, false where the lights are wanted otherwise by then.
fn waited(long: Duration, superseded: &dyn Fn() -> bool) -> bool {
    let until = Instant::now() + long;
    loop {
        if superseded() {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(LOOKS));
    }
}

/// How setting the devices there were ended.
enum Done {
    /// Those, all asked. `doubtful`: one was sent things so close together that it may have dropped what counts.
    Set { devices: usize, doubtful: bool },
    /// They were others by the time they were read back.
    Others,
    /// The lights are wanted otherwise.
    GivenUp,
}

/// The breathing of a device among others, as near theirs as it can be: a mode showing its LEDs' colours (the memory's)
/// breathes far more slowly than the rest even at its fastest, so it goes at that, and the rest, where there is one
/// such among them, at their slowest. With none, each goes as it would.
fn paced(mode: &Mode, one_is_slow: bool) -> Mode {
    match (mode.per_led, one_is_slow) {
        (true, _) => mode.at_pace(1.0),
        (false, true) => mode.at_pace(0.0),
        (false, false) => mode.clone(),
    }
}

/// `set`, for the devices there are as it begins: they may be others by
/// the time they are read back (OpenRGB still finding them, or one
/// plugged in or out).
fn set_those_there(client: &mut Client, strip_leds: u32, on: bool, light: &Light, superseded: &dyn Fn() -> bool, last: &mut Option<Instant>) -> std::io::Result<Done> {
    let mut devices = client.devices()?;
    // A header for addressable strips that OpenRGB has no LEDs for sends
    // nothing: given some, so that what is plugged into it is reached.
    let mut resized = false;
    for (index, device) in devices.iter().enumerate() {
        for (zone, of) in device.zones.iter().enumerate() {
            if of.leds == 0 && of.leds_max > 0 {
                let mut body = (zone as u32).to_le_bytes().to_vec();
                body.extend_from_slice(&strip_leds.min(of.leds_max).to_le_bytes());
                client.send(index as u32, RESIZE_ZONE, &body)?;
                resized = true;
            }
        }
    }
    if resized {
        devices = client.devices()?;
    }
    let (r, g, b) = rgb(&light.color).unwrap_or((255, 255, 255));
    // As bright as asked: each of its three lights that share of itself.
    let dimmed = |part: u8| ((part as u32 * light.brightness.min(100) as u32 + 50) / 100) as u8;
    let (r, g, b) = (dimmed(r), dimmed(g), dimmed(b));
    let colour = u32::from_le_bytes([r, g, b, 0]);
    let one_is_slow = devices.iter().any(|device| device.modes.iter().any(|mode| mode.per_led && mode.name.eq_ignore_ascii_case("Breathing")));
    // What each device is to be: a mode (as it is sent), and, in the mode
    // that shows the colours it is sent, those colours.
    let wanted: Vec<(Option<(usize, Mode)>, Option<Vec<u32>>)> = devices
        .iter()
        .map(|device| {
            let named = |name: &str| device.modes.iter().position(|mode| mode.name.eq_ignore_ascii_case(name)).map(|at| (at, device.modes[at].clone()));
            let paint = |colour: u32| (painted(device, colour), Some(vec![colour; device.leds]));
            if !on {
                // Out: the device's own "off", where it has one.
                return named("Off").map_or_else(|| paint(0), |off| (Some(off), None));
            }
            let own = match light.effect {
                // (Following the heat, the colour is what changes: whoever
                // asks gives the colour of the moment.)
                Effect::Steady | Effect::Heat => None,
                Effect::Breathing => named("Breathing").map(|(at, mode)| (at, paced(&mode, one_is_slow).in_color(colour))),
                Effect::Rainbow => RAINBOWS.iter().find_map(|name| named(name)),
            };
            // (One that shows its LEDs' colours is sent them too: else it shows what they were last.)
            own.map_or_else(|| paint(colour), |(at, mode)| {
                let colors = mode.per_led.then(|| vec![colour; device.leds]);
                (Some((at, mode)), colors)
            })
        })
        .collect();
    // One going from a mode of its own to one that shows its LEDs' colours is sent those in the mode it is in still, which some
    // take for that mode again, and drop the one after.
    let doubtful = devices.iter().zip(&wanted).any(|(device, (mode, _))| mode.as_ref().is_some_and(|(_, mode)| mode.per_led) && device.modes.get(device.active).is_some_and(|mode| !mode.per_led));
    // Asked, then read back: a device that is not in the mode asked for
    // (what is sent over its bus does not always arrive) is asked again.
    for attempt in 0..TRIES {
        let behind: Vec<usize> = (0..devices.len()).filter(|at| attempt == 0 || wanted[*at].0.as_ref().is_some_and(|(mode, _)| devices[*at].active != *mode)).collect();
        // (Putting out, one asking is enough: what has not gone out by its
        // own "off" is painted dark below, which it takes at once.)
        if behind.is_empty() || (!on && attempt > 0) {
            break;
        }
        let mut asked = vec![false; devices.len()];
        for at in behind {
            let (mode, colors) = &wanted[at];
            // (The colours first: some drivers send the LEDs' colours as they are put in the mode, those they have
            // then, and a card that drops what follows at once, as Colorful's do, kept the colour before.)
            if let (Some((_, Mode { per_led: true, .. })) | None, Some(colors)) = (mode, colors) {
                client.set_colors(at as u32, colors)?;
            }
            if let Some((index, mode)) = mode {
                client.set_mode(at as u32, *index, mode)?;
            }
            asked[at] = true;
        }
        *last = Some(Instant::now());
        if !waited(SETTLING, superseded) {
            return Ok(Done::GivenUp);
        }
        // Then again, the mode settled: a driver that sends no colours as the mode is chosen has them only now.
        for at in (0..devices.len()).filter(|at| asked[*at]) {
            if let (Some(_), Some(colors)) = &wanted[at] {
                client.set_colors(at as u32, colors)?;
            }
        }
        if asked.iter().zip(&wanted).any(|(asked, (_, colors))| *asked && colors.is_some()) {
            *last = Some(Instant::now());
            if !waited(SETTLING, superseded) {
                return Ok(Done::GivenUp);
            }
        }
        let named: Vec<String> = devices.iter().map(|device| device.name.clone()).collect();
        devices = client.devices()?;
        if devices.iter().map(|device| &device.name).ne(named.iter()) {
            return Ok(Done::Others);
        }
    }
    // Put out, a device that would not go to its own "off" (some take a
    // colour but not a change of mode) is painted with no light instead.
    if !on {
        let lit: Vec<usize> = (0..devices.len()).filter(|at| devices[*at].lit() && painted(&devices[*at], 0).is_some()).collect();
        // (Their colours before the mode and after it, as above.)
        for &at in &lit {
            let (index, mode) = painted(&devices[at], 0).expect("one it is painted by");
            if mode.per_led {
                client.set_colors(at as u32, &vec![0; devices[at].leds])?;
            }
            client.set_mode(at as u32, index, &mode)?;
        }
        if !lit.is_empty() {
            *last = Some(Instant::now());
            if !waited(SETTLING, superseded) {
                return Ok(Done::GivenUp);
            }
            for &at in &lit {
                client.set_colors(at as u32, &vec![0; devices[at].leds])?;
            }
            *last = Some(Instant::now());
            if !waited(SETTLING, superseded) {
                return Ok(Done::GivenUp);
            }
        }
    }
    Ok(Done::Set { devices: devices.len(), doubtful })
}

/// Whether the lights are on: any device lit. None while OpenRGB is not
/// running (it is not started to be asked: how they are is then as they
/// were left).
pub fn lit() -> Option<bool> {
    Some(Client::connect().ok()?.devices().ok()?.iter().any(Device::lit))
}

/// The lighting devices as an OpenRGB running already has them: none while none runs.
pub fn known() -> Option<Vec<Device>> {
    Client::connect().ok()?.devices().ok()
}

/// The lighting devices, for choosing how each is lit.
pub fn devices(config: &Config) -> std::io::Result<Vec<Device>> {
    server(config)?.devices()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(text: &str) -> Vec<u8> {
        let mut out = ((text.len() + 1) as u16).to_le_bytes().to_vec();
        out.extend_from_slice(text.as_bytes());
        out.push(0);
        out
    }

    #[test]
    fn reads_a_device_as_the_server_describes_it() {
        let mode = |name: &str, colors: u16| {
            let mut out = string(name);
            out.extend_from_slice(&[0u8; 48]);
            out.extend_from_slice(&colors.to_le_bytes());
            out.extend(std::iter::repeat_n(0u8, colors as usize * 4));
            out
        };
        let zone = |name: &str, max: u32, leds: u32| {
            let mut out = string(name);
            for word in [1u32, 0, max, leds] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        };
        let mut body = vec![0u8; 4];
        body.extend_from_slice(&2u32.to_le_bytes());
        for text in ["A card", "Its maker", "", "1.0", "", "I2C"] {
            body.extend(string(text));
        }
        body.extend_from_slice(&2u16.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        let (off, wave) = (mode("Off", 0), mode("Rainbow Wave", 2));
        body.extend(off.iter().chain(&wave));
        body.extend_from_slice(&2u16.to_le_bytes());
        body.extend(zone("GPU", 1, 1));
        body.extend(zone("Strip", 300, 0));
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend(string("LED 1"));
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&0x0000_FF00u32.to_le_bytes());
        let read = device(&body).unwrap();
        assert_eq!(read.name, "A card");
        let plain = |name: &str, raw: Vec<u8>, colors_at: usize| Mode { name: name.into(), speed_at: colors_at - 16, slowest: 0, fastest: 0, per_led: false, colors_at, raw };
        assert_eq!(read.modes, [plain("Off", off.clone(), off.len() - 2), plain("Rainbow Wave", wave.clone(), wave.len() - 10)]);
        // A mode's colours, each made the one asked for; the rest of it as it was.
        let red = read.modes[1].in_color(0xFF);
        assert_eq!(&red.raw[wave.len() - 8..], [0xFF, 0, 0, 0, 0xFF, 0, 0, 0]);
        assert_eq!(red.raw[..wave.len() - 8], wave[..wave.len() - 8]);
        assert_eq!(read.modes[0].in_color(0xFF), read.modes[0]);
        assert_eq!(read.zones, [Zone { name: "GPU".into(), leds_max: 1, leds: 1 }, Zone { name: "Strip".into(), leds_max: 300, leds: 0 }]);
        assert_eq!((read.leds, read.active, read.colors.as_slice()), (1, 0, &[0x0000_FF00u32][..]));
        // In its "off" mode it is out, whatever its colours; in a mode of
        // its own, lit; painted black, out.
        assert!(!read.lit());
        assert!(Device { active: 1, ..read.clone() }.lit());
        let painted = Device { modes: vec![Mode { name: "Direct".into(), raw: Vec::new(), colors_at: 0, speed_at: 0, slowest: 0, fastest: 0, per_led: false }], active: 0, ..read.clone() };
        assert!(painted.lit() && !Device { colors: vec![0], ..painted }.lit());
        // Cut short, it is none.
        assert_eq!(device(&body[..body.len() - 3]), None);
        assert_eq!(rgb("ff8000"), Some((255, 128, 0)));
        assert_eq!(rgb("fff"), None);
    }

    /// A mode as the server describes it: `speeds` from slowest to fastest, at `speed`, showing `colour_mode`.
    fn breathing(speeds: (u32, u32), speed: u32, colour_mode: u32) -> Mode {
        let mut body = vec![0u8; 8];
        for _ in 0..6 {
            body.extend(string(""));
        }
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend(string("Breathing"));
        for word in [0, 0, speeds.0, speeds.1, 0, 0, 0, 0, speed, 0, 0, colour_mode] {
            body.extend_from_slice(&word.to_le_bytes());
        }
        body.extend_from_slice(&0u16.to_le_bytes());
        // No zones, LEDs or colours.
        body.extend_from_slice(&[0u8; 6]);
        device(&body).unwrap().modes.remove(0)
    }

    fn speed(mode: &Mode) -> u32 {
        u32::from_le_bytes(mode.raw[mode.speed_at..mode.speed_at + 4].try_into().unwrap())
    }

    /// Its slowest may be the larger number (the memory's and the board's are, the card's is not).
    /// One colour is a device's "Direct", its LEDs sent it, or its own "Static" in that colour where it has no other,
    /// or where it drops what "Direct" sends.
    #[test]
    fn one_colour_is_shown_by_the_mode_a_device_takes() {
        let mode = |name: &str, per_led: bool, colours: u16| {
            let mut raw = colours.to_le_bytes().to_vec();
            raw.extend(std::iter::repeat_n(0u8, colours as usize * 4));
            Mode { name: name.into(), raw, colors_at: 0, speed_at: 0, slowest: 0, fastest: 0, per_led }
        };
        let with = |name: &str, modes: Vec<Mode>| Device { name: name.into(), modes, active: 0, zones: Vec::new(), leds: 24, colors: vec![0; 24] };
        let both = || vec![mode("Direct", true, 0), mode("Static", false, 1)];
        let (at, shown) = painted(&with("A strip", both()), 0x00FF_46A3).unwrap();
        assert_eq!((at, shown), (0, mode("Direct", true, 0)));
        let (at, shown) = painted(&with(LIT_BY_STATIC[0], both()), 0x00FF_46A3).unwrap();
        assert_eq!((at, shown.raw), (1, vec![1, 0, 0xA3, 0x46, 0xFF, 0]));
        // One with a "Static" alone is in the colour too, not in the one it had.
        let (at, shown) = painted(&with("A fan", vec![mode("Rainbow", false, 0), mode("Static", false, 1)]), 0xFF).unwrap();
        assert_eq!((at, shown.raw), (1, vec![1, 0, 0xFF, 0, 0, 0]));
        assert_eq!(painted(&with("A lamp", vec![mode("Rainbow", false, 0)]), 0xFF), None);
    }

    #[test]
    fn a_mode_goes_at_a_share_of_its_speeds_whichever_way_they_run() {
        assert_eq!(speed(&breathing((4, 0), 2, 1).at_pace(1.0)), 0);
        assert_eq!(speed(&breathing((9, 0), 4, 2).at_pace(0.0)), 9);
        assert_eq!(speed(&breathing((0, 2), 1, 2).at_pace(0.0)), 0);
        assert_eq!(speed(&breathing((0, 2), 1, 2).at_pace(1.0)), 2);
    }

    #[test]
    fn breathing_slows_the_rest_only_for_a_device_that_cannot_keep_up() {
        let (memory, board) = (breathing((4, 0), 2, COLORS_PER_LED), breathing((9, 0), 4, 2));
        assert!(memory.per_led && !board.per_led);
        assert_eq!(speed(&paced(&memory, true)), 0);
        assert_eq!(speed(&paced(&board, true)), 9);
        assert_eq!(speed(&paced(&board, false)), 4);
    }

    /// Why OpenRGB did not answer is told: ended, its port another's, listening and silent, not run by the sensors
    /// that were to run it, running and not listening yet.
    #[test]
    fn says_why_openrgb_did_not_answer() {
        assert_eq!(super::unanswered(Some(0xC0000135), None, false, false), "OpenRGB ended as it started, its exit code 0xc0000135");
        assert_eq!(super::unanswered(None, Some((812, Some("SignalRgb.exe".into()))), true, false), "OpenRGB's port 6742 is held by SignalRgb.exe (812)");
        assert_eq!(super::unanswered(None, Some((812, None)), false, false), "OpenRGB's port 6742 is held by a program not listed (812)");
        assert_eq!(super::unanswered(Some(1), Some((812, Some("SignalRgb.exe".into()))), false, false), "OpenRGB's port 6742 is held by SignalRgb.exe (812), and the OpenRGB started ended, its exit code 0x1");
        assert_eq!(super::unanswered(None, Some((812, Some("OpenRGB.exe".into()))), true, false), "OpenRGB listens on 6742 and does not answer");
        assert!(super::unanswered(None, None, false, true).starts_with("OpenRGB is not running: Glance's sensors run it"));
        assert_eq!(super::unanswered(None, None, true, true), "OpenRGB runs, and did not listen on 6742 within 40 s");
        assert_eq!(super::unanswered(None, None, false, false), "OpenRGB did not start");
    }

    /// The program listening on a port is found: this one, on a port it listens on.
    #[test]
    fn finds_who_listens_on_a_port() {
        let listening = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listening.local_addr().unwrap().port();
        assert_eq!(super::listener(port), Some(std::process::id()));
        drop(listening);
        assert_eq!(super::listener(port), None);
    }

    /// A card as Colorful's: whatever comes within half a second of what it was sent last is dropped, and puts that off.
    #[derive(Default)]
    struct Card {
        /// As OpenRGB has it: its mode (0 "Direct", 1 "Spectrum Cycle") and its colour.
        mode: u32,
        colour: u32,
        /// As it is lit: none while it goes through every colour.
        shown: Option<u32>,
        sent: Option<Instant>,
    }

    impl Card {
        fn takes(&mut self) {
            if self.sent.replace(Instant::now()).is_none_or(|sent| sent.elapsed() >= Duration::from_millis(500)) {
                self.shown = (self.mode == 0).then_some(self.colour);
            }
        }

        fn described(&self) -> Vec<u8> {
            let mut body = vec![0u8; 8];
            for text in ["A card", "Its maker", "", "", "", ""] {
                body.extend(string(text));
            }
            body.extend_from_slice(&2u16.to_le_bytes());
            body.extend_from_slice(&self.mode.to_le_bytes());
            for (name, colour_mode) in [("Direct", COLORS_PER_LED), ("Spectrum Cycle", 0)] {
                body.extend(string(name));
                body.extend_from_slice(&[0u8; 44]);
                body.extend_from_slice(&colour_mode.to_le_bytes());
                body.extend_from_slice(&0u16.to_le_bytes());
            }
            // No zones, one LED, its colour.
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&1u16.to_le_bytes());
            body.extend(string("LED"));
            body.extend_from_slice(&0u32.to_le_bytes());
            body.extend_from_slice(&1u16.to_le_bytes());
            body.extend_from_slice(&self.colour.to_le_bytes());
            body
        }
    }

    /// An OpenRGB with `card` alone: what reaches it.
    fn openrgb(card: std::sync::Arc<std::sync::Mutex<Card>>) -> impl Fn() -> std::io::Result<Client> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let card = card.clone();
                std::thread::spawn(move || -> std::io::Result<()> {
                    loop {
                        let mut header = [0u8; 16];
                        stream.read_exact(&mut header)?;
                        let word = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
                        let mut body = vec![0u8; word(12) as usize];
                        stream.read_exact(&mut body)?;
                        let mut card = card.lock().unwrap();
                        let answer = match word(8) {
                            CONTROLLER_COUNT => 1u32.to_le_bytes().to_vec(),
                            CONTROLLER_DATA => card.described(),
                            UPDATE_LEDS => {
                                card.colour = u32::from_le_bytes(body[6..10].try_into().unwrap());
                                card.takes();
                                continue;
                            }
                            UPDATE_MODE => {
                                card.mode = u32::from_le_bytes(body[4..8].try_into().unwrap());
                                card.takes();
                                continue;
                            }
                            other => panic!("not asked by Glance: {other}"),
                        };
                        let mut out = b"ORGB".to_vec();
                        for word in [0, word(8), answer.len() as u32] {
                            out.extend_from_slice(&word.to_le_bytes());
                        }
                        stream.write_all(&[out, answer].concat())?;
                    }
                });
            }
        });
        move || TcpStream::connect(at).map(Client)
    }

    /// However fast the lights are switched, a card that drops what comes too close is left as they were last wanted: given up
    /// as something else is wanted, and what was sent too close sent again once it was left alone.
    #[test]
    fn a_card_that_drops_what_comes_too_close_is_as_last_wanted() {
        let card = std::sync::Arc::new(std::sync::Mutex::new(Card::default()));
        let server = openrgb(card.clone());
        let mut last = None;
        let mut set = |on: bool, color: &str, effect: Effect, till: Duration| {
            let began = Instant::now();
            set_by(&server, 0, on, &Light { color: color.into(), effect, brightness: 100 }, &|| began.elapsed() >= till, &mut last).unwrap()
        };
        let whole = Duration::MAX;
        for gap in [0, 120, 300, 450, 600] {
            let gap = Duration::from_millis(gap);
            assert_eq!(set(true, "FF0000", Effect::Steady, gap), None, "{gap:?}");
            assert_eq!(set(false, "FF0000", Effect::Steady, gap), None, "{gap:?}");
            assert_eq!(set(true, "00FF00", Effect::Steady, whole), Some(1));
            assert_eq!(card.lock().unwrap().shown, Some(0x0000_FF00), "{gap:?}");
        }
        // From going through every colour to one, and to none.
        for (on, shown) in [(true, 0x00FF_0000), (false, 0)] {
            assert_eq!(set(true, "FF0000", Effect::Rainbow, whole), Some(1));
            assert_eq!(card.lock().unwrap().shown, None);
            std::thread::sleep(QUIET);
            assert_eq!(set(on, "0000FF", Effect::Steady, whole), Some(1));
            assert_eq!(card.lock().unwrap().shown, Some(shown));
        }
    }
}
