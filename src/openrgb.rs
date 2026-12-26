//! OpenRGB with an administrator's rights, for the lights reached only over the board's SMBus (the memory's): run by
//! the sensors, as the user asked it to be. The phone remote, which runs as the user, then asks that one as it would
//! its own. Never on a laptop (see `runs_on`): the remote sets the light under a laptop's keys its own way (its
//! `keys`), and runs OpenRGB itself, without these rights, for the rest.
//!
//! What runs is the OpenRGB put in Glance's own folder with it, where there is one (see `with_glance`), run from there
//! if only administrators can change it; else the release Glance names, file by file: each is read from the user's
//! folder (where the remote fetched it), checked, and written to a folder of administrators' alone, made new each
//! time. It keeps its configuration in that folder (where it would look for plugins), hears this machine alone, and
//! takes nothing of the user's environment (see `environment`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::POWER_PLATFORM_ROLE;
use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, HKEY, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, RRF_RT_REG_DWORD};

/// OpenRGB 1.0 for 64-bit Windows, as the remote unpacks it (see `fetch` there): each file and its SHA-256.
const RELEASE: [(&str, &str); 22] = [
    ("LedsValve.bin", "1c1809281ae6f3e3c5b362f1536c0e6706013e6e33bfba66cad74636e61436d6"),
    ("LpcIO.bin", "b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e"),
    ("OpenRGB.exe", "86a88b99f60a086e13e6f6ecfb8260a94dbcd598ddeabffda7070d78c97d7e95"),
    ("PawnIOLib.dll", "c6e7c2f54643ef9cb51b9a3ec7b0efc9e204803c206f33014e39f281546ea9b4"),
    ("Qt6Core.dll", "8632f4a9f57355680f1b0de5013eb4657b1038b0cedc7c0534db827f73162014"),
    ("Qt6Core5Compat.dll", "0d949a077144cfe2fecd4a030a3a6fbf0d651501e1b39bbdaaa11f56c74c25a2"),
    ("Qt6Gui.dll", "1c6ab7a785ade7a8964f67cce21e6099b1209301498726019189ea0023e6f24c"),
    ("Qt6OpenGL.dll", "bfb1be764c0e9d75682319b14d8ba0493d89a52d1680e1cc914525ea1ad944fb"),
    ("Qt6Widgets.dll", "baf97dfdb7fe72a14e1675f37b21cc8634c7ec26cc9082f4883aa7492292a1db"),
    ("SmbusI801.bin", "a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c"),
    ("SmbusIntelSkylakeIMC.bin", "2e2d6c1e541fdfe598aa8df4d334e11c491c8a84f23e8256dd18119dd420dbd2"),
    ("SmbusNCT6793.bin", "db068c6a87c0066ebfb7f691d88422fee8af350898e7a7f0db100fd6632bab17"),
    ("SmbusPIIX4.bin", "91f9b4b1c39e3d399ce48477a89d8f6bd3e58a2241064a4daec3a1513dff56e5"),
    ("dxcompiler.dll", "6ec587d1952778a41a5a90647b39d0c86958e7dabf87fa1cf2b14408bfe1e8de"),
    ("dxil.dll", "a0cfaf3e930894e9b5d48efcacaed6ace5c645bad3c4e99b4a23c9831a078120"),
    ("hidapi-hotplug.dll", "263a662b014a7082871bb3e46f4d3c4790d7ed253768dcd585264fd598892dfb"),
    ("imageformats/qgif.dll", "9cb2a7645576e72db54f957e9431b6145daf55bb83f4879cc01f864d4af96621"),
    ("imageformats/qico.dll", "41038802daf3a01d4701f88e2c7730c41a9e7e63fa8c985e2ef4a9a9370b2d6e"),
    ("imageformats/qjpeg.dll", "c6d100f40b051a1750cda26c46b66694b8854eae01de45a0d4510b779b5ea88d"),
    ("libusb-1.0.dll", "a8c91f0ff68fb7802a9f4416728f0eeb4d99af4ceaa4ef7dfe9374e76e375018"),
    ("platforms/qwindows.dll", "d858a41e1617052f113442ea755696bc6dbe8030e64266e3ff3dc27fddea6bef"),
    ("styles/qmodernwindowsstyle.dll", "518118bbe1eba484b431a5eff1a212a1ffe8b92305db18a3476a6a6217a78c9f"),
];
/// The folders it runs from, in ProgramData, each named after this and made new.
const FOLDERS: &str = "Glance-OpenRGB-";
/// The folder in those it keeps its configuration in.
const CONFIGURATION: &str = "config";
/// Where it is kept that the user wants it (which only administrators can write).
const KEY: PCWSTR = w!(r"SOFTWARE\Glance");
const WANTED: PCWSTR = w!("OpenRGBRaised");
/// The makers' programs that take the lights for themselves as they start (the remote's `lights::RIVALS`): one
/// started or gone, OpenRGB is started afresh, as the remote does its own.
const RIVALS: [&str; 1] = ["GCC.exe"];
/// How often they are looked for.
const WATCH: Duration = Duration::from_secs(2);
/// How long after it is started it is seen still to be running.
const STAYS_WITHIN: Duration = Duration::from_secs(1);
/// How often it is seen whether it ended by itself, to be started again: seldom, for one that cannot run.
const ENDED_LOOKED_FOR: Duration = Duration::from_secs(60);
/// How long it is waited for as it is ended.
const ENDED_WITHIN: Duration = Duration::from_secs(5);
/// How long it may take, once started, to begin answering (it finds the lights first): a running one not answering
/// past it has stopped (as one on the owner's PC did, its port still held, every connection refused, the remote's
/// night waiting on it), and is started afresh.
const ANSWERS_WITHIN: Duration = Duration::from_secs(60);
/// How long an answer is waited for.
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
/// Where it hears, as the remote asks it (OpenRGB's own port, on this machine alone: see `arguments`).
const SERVER: ([u8; 4], u16) = ([127, 0, 0, 1], 6742);

struct Running {
    /// Its program: none while it is to be started again, not having started as it was started afresh (tried again
    /// as it is next looked for, see `watch`).
    program: Option<Child>,
    /// Which start of it this is (see `STARTS`), and when it was.
    start: u64,
    since: std::time::Instant,
    /// Whether it started while the memory modules' SMBus did not answer: it found none of them on it then.
    blind: bool,
    /// Where its program is, and the folder of administrators' alone its configuration is kept in.
    from: PathBuf,
    folder: crate::elevation::Private,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// How many times it has been started: each start's own number, the one running told apart from one started since.
static STARTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Running {
    /// Whether its program is running.
    fn alive(&mut self) -> bool {
        self.program.as_mut().is_some_and(|program| matches!(program.try_wait(), Ok(None)))
    }
}

/// The start of it there is now (running, ended, or to be started again), where it was run.
fn the_start() -> Option<u64> {
    RUNNING.lock().unwrap().as_ref().map(|running| running.start)
}

fn next_start() -> u64 {
    STARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// Whether the memory modules' SMBus does not answer, as the sensors last found it (see `dimm::Missing::Silent`).
static BUS_SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The memory modules' SMBus found answering, or not (as it starts, it found the modules or not then).
pub fn bus_silent(silent: bool) {
    BUS_SILENT.store(silent, std::sync::atomic::Ordering::Relaxed);
}

fn bus_is_silent() -> bool {
    BUS_SILENT.load(std::sync::atomic::Ordering::Relaxed)
}

/// A job its program runs in, so that it goes with the sensors however they go (as a number, the handle being the
/// process's own: it is closed only as the process ends, ending what is in it).
static JOB: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

/// Whether it is running: as this process runs it, where it watches it, else as the process that does last told it.
pub fn on() -> bool {
    if WATCHING.load(std::sync::atomic::Ordering::Acquire) {
        return running_here();
    }
    shared().is_some_and(Shared::running)
}

fn running_here() -> bool {
    RUNNING.lock().unwrap().as_mut().is_some_and(Running::alive)
}

/// Runs it or ends it, as the user asked, and keeps that for the sensors' next start: whether it is running then. (Not
/// wanted any more before it is ended: a start of it as it was wanted, under way, then runs none.) Done by the process
/// that watches it (see `watch`): asked of another, that one is asked to (see `Shared::ask`), and whether it runs once
/// it has is told. Where none answers in time, whether it runs as last told.
pub fn turn(on: bool) -> bool {
    if WATCHING.load(std::sync::atomic::Ordering::Acquire) {
        return turn_here(on);
    }
    let Some(shared) = shared() else { return false };
    match shared.ask(|| keep_wanted(on), ASKED_WITHIN) {
        Some(running) => running,
        // (Watched by this process now, the one that did gone meanwhile: done here.)
        None if WATCHING.load(std::sync::atomic::Ordering::Acquire) => turn_here(on),
        None => shared.running(),
    }
}

/// `turn` as the process that watches it does it, telling the others whether it runs then.
fn turn_here(on: bool) -> bool {
    let running = if on {
        let started = start();
        keep_wanted(started);
        started
    } else {
        keep_wanted(false);
        stop();
        false
    };
    if let Some(shared) = shared() {
        shared.tell(running);
    }
    running
}

/// How long the process that watches it is waited for, asked to run it or end it (it may be starting it afresh first).
const ASKED_WITHIN: Duration = Duration::from_secs(15);

/// The namespace what Glance's elevated processes share of it is named in (see `Shared`): a private namespace of
/// Windows' bounded by the Administrators' group, which only a process holding that group (an administrator's, run
/// elevated) can make or open, of the whole PC as `Global\` is (the lights, OpenRGB's port and what is kept of it are
/// the PC's, not one user's session's). Not `Global\`: there any process may make a name first, and hold it, or let no
/// other open it, so that none of Glance's would ever run OpenRGB, nor be told of it.
const NAMESPACE: &str = "Glance";

/// What Glance's elevated processes share of it, by name in `NAMESPACE`, made by the first of them and opened by the
/// rest, each kept open as long as its process runs. One process runs it (its sensors', or Glance run whole with an
/// administrator's rights), the one that holds `watcher`: two of them (one started elevated as the other ran) not each
/// its own. Another asks that one to run it or end it (see `ask`).
struct Shared {
    /// Held by the process that watches it.
    watcher: Kept,
    /// Held by a process asking, one at a time.
    asking: Kept,
    /// Held by the process that watches it as it does what it was asked, and by one asking as it asks.
    applying: Kept,
    /// Told as one asks, and as what was asked is done.
    asked: Kept,
    done: Kept,
    /// Set while it runs, as the process that watches it last told.
    running: Kept,
}

/// A handle kept open as long as the process runs (as a number: shared between its threads).
#[derive(Clone, Copy)]
struct Kept(isize);

impl Kept {
    fn of(handle: HANDLE) -> Kept {
        Kept(handle.0 as isize)
    }

    fn handle(self) -> HANDLE {
        HANDLE(self.0 as *mut _)
    }
}

static SHARED: std::sync::OnceLock<Option<Shared>> = std::sync::OnceLock::new();

/// What this process shares of it with the others (see `Shared`): none where Windows did not make or open it (in a
/// process not elevated).
fn shared() -> Option<&'static Shared> {
    SHARED
        .get_or_init(|| {
            Shared::named()
                .inspect_err(|error| crate::journal::note(format!("OpenRGB: nothing shared with Glance's other processes ({error})")))
                .ok()
        })
        .as_ref()
}

/// Whether `mutex` was taken by this thread within `milliseconds` (taken too where the thread that held it ended
/// holding it).
fn taken(mutex: Kept, milliseconds: u32) -> bool {
    use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::WaitForSingleObject;
    matches!(unsafe { WaitForSingleObject(mutex.handle(), milliseconds) }, WAIT_OBJECT_0 | WAIT_ABANDONED)
}

fn milliseconds(within: Duration) -> u32 {
    within.as_millis().min(u128::from(u32::MAX - 1)) as u32
}

impl Shared {
    /// Made in `NAMESPACE`, or opened where another of Glance's processes made it first: why not, as Windows tells it,
    /// where it was not.
    fn named() -> windows::core::Result<Shared> {
        use windows::Win32::Security::{SECURITY_ATTRIBUTES, PSECURITY_DESCRIPTOR};
        use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
        use windows::Win32::System::Threading::{CreateEventW, CreateMutexW};
        // Administrators and the system alone, everything.
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:(A;;GA;;;BA)(A;;GA;;;SY)"), SDDL_REVISION_1, &mut descriptor, None) }?;
        let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: false.into() };
        let made = namespace(&attributes).and_then(|_| {
            let name = |object: &str| windows::core::HSTRING::from(format!("{NAMESPACE}\\OpenRGB.{object}"));
            let mutex = |object: &str| unsafe { CreateMutexW(Some(&attributes), false, &name(object)) }.map(Kept::of);
            let event = |object: &str, manual: bool| unsafe { CreateEventW(Some(&attributes), manual, false, &name(object)) }.map(Kept::of);
            Ok(Shared {
                watcher: mutex("Watcher")?,
                asking: mutex("Asking")?,
                applying: mutex("Applying")?,
                asked: event("Asked", false)?,
                done: event("Done", false)?,
                running: event("Running", true)?,
            })
        });
        unsafe { windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(descriptor.0))) };
        made
    }

    /// The same, named nowhere: for the tests, whose threads stand in for Glance's processes.
    #[cfg(test)]
    fn unnamed() -> Shared {
        use windows::Win32::System::Threading::{CreateEventW, CreateMutexW};
        let mutex = || Kept::of(unsafe { CreateMutexW(None, false, PCWSTR::null()) }.unwrap());
        let event = |manual| Kept::of(unsafe { CreateEventW(None, manual, false, PCWSTR::null()) }.unwrap());
        Shared { watcher: mutex(), asking: mutex(), applying: mutex(), asked: event(false), done: event(false), running: event(true) }
    }

    /// Asks the process that watches it (another) to do what `put` wants of it (written where that one reads it), and
    /// waits for it to be done, as long as `within`: whether it runs then, none where it was not done in time. What it
    /// did before, for one that asked before, is not taken for this (see `answer`).
    fn ask(&self, put: impl FnOnce(), within: Duration) -> Option<bool> {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::{ReleaseMutex, ResetEvent, SetEvent, WaitForSingleObject};
        let until = std::time::Instant::now() + within;
        let left = || milliseconds(until.saturating_duration_since(std::time::Instant::now()));
        if !taken(self.asking, left()) {
            return None;
        }
        let answered = taken(self.applying, left()).then(|| {
            // (What was done before, all of it, `applying` held while it was: its having been done is forgotten.)
            let _ = unsafe { ResetEvent(self.done.handle()) };
            put();
            let _ = unsafe { SetEvent(self.asked.handle()) };
            let _ = unsafe { ReleaseMutex(self.applying.handle()) };
            (unsafe { WaitForSingleObject(self.done.handle(), left()) } == WAIT_OBJECT_0).then(|| self.running())
        });
        let _ = unsafe { ReleaseMutex(self.asking.handle()) };
        answered.flatten()
    }

    /// For the process that watches it: waits as long as `within` for another to ask (see `ask`), and does what it
    /// asked by `apply` (whether it runs then), telling it and that it is done. Whether one asked.
    fn answer(&self, within: Duration, apply: impl FnOnce() -> bool) -> bool {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::{ReleaseMutex, SetEvent, WaitForSingleObject, INFINITE};
        if unsafe { WaitForSingleObject(self.asked.handle(), milliseconds(within)) } != WAIT_OBJECT_0 {
            return false;
        }
        let held = taken(self.applying, INFINITE);
        self.tell(apply());
        let _ = unsafe { SetEvent(self.done.handle()) };
        if held {
            let _ = unsafe { ReleaseMutex(self.applying.handle()) };
        }
        true
    }

    /// For the process that watches it: tells whether it runs.
    fn tell(&self, running: bool) {
        use windows::Win32::System::Threading::{ResetEvent, SetEvent};
        let _ = unsafe { if running { SetEvent(self.running.handle()) } else { ResetEvent(self.running.handle()) } };
    }

    /// Whether it runs, as the process that watches it last told.
    fn running(&self) -> bool {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForSingleObject;
        (unsafe { WaitForSingleObject(self.running.handle(), 0) }) == WAIT_OBJECT_0
    }
}

/// `NAMESPACE`, made (with `attributes`) or opened where another process made it first, kept open as long as the
/// process runs (what is named in it is named as long as any process holds it): why not, as Windows tells it, where it
/// was refused (to a process not holding the Administrators' group).
fn namespace(attributes: &windows::Win32::Security::SECURITY_ATTRIBUTES) -> windows::core::Result<Kept> {
    use windows::core::Error;
    use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
    use windows::Win32::Security::{CreateWellKnownSid, WinBuiltinAdministratorsSid, PSID};
    use windows::Win32::System::Threading::{AddSIDToBoundaryDescriptor, CreateBoundaryDescriptorW, CreatePrivateNamespaceW, DeleteBoundaryDescriptor, OpenPrivateNamespaceW};
    let alias = windows::core::HSTRING::from(NAMESPACE);
    let mut boundary = unsafe { CreateBoundaryDescriptorW(&alias, 0) };
    if boundary.is_invalid() {
        return Err(Error::from_thread());
    }
    let mut administrators = [0u8; 68];
    let mut size = administrators.len() as u32;
    let bounded = unsafe { CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(PSID(administrators.as_mut_ptr().cast())), &mut size) }
        .and_then(|()| unsafe { AddSIDToBoundaryDescriptor(&mut boundary, PSID(administrators.as_mut_ptr().cast())) });
    // (Made by one process as another opens it, or let go of by the last that held it as this one made it: tried again
    // till it is either.)
    let namespace = bounded.and_then(|()| loop {
        let made = unsafe { CreatePrivateNamespaceW(Some(attributes), boundary.0, &alias) };
        if !made.is_invalid() {
            break Ok(Kept::of(made));
        }
        let refused = Error::from_thread();
        if refused.code() != ERROR_ALREADY_EXISTS.to_hresult() {
            break Err(refused);
        }
        let opened = unsafe { OpenPrivateNamespaceW(boundary.0, &alias) };
        if !opened.is_invalid() {
            break Ok(Kept::of(opened));
        }
    });
    unsafe { DeleteBoundaryDescriptor(boundary) };
    namespace
}

/// Whether this process watches it (holds `Shared::watcher`).
static WATCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `shared`'s `watcher` taken by this thread, held as long as it runs (it runs as long as the process does): at once
/// where none holds it, else once the process that does has ended. Whether it was taken (not where Windows refused it).
fn take_watcher(shared: &Shared) -> bool {
    use windows::Win32::System::Threading::INFINITE;
    if !taken(shared.watcher, 0) {
        crate::journal::note("OpenRGB: run by another of Glance's processes, run by this one once that has ended");
        if !taken(shared.watcher, INFINITE) {
            return false;
        }
    }
    WATCHING.store(true, std::sync::atomic::Ordering::Release);
    true
}

/// How long after a start of it that failed, as this process came to watch it, it is tried again, tried again `after`
/// the one before (none: the first to fail): soon at first (the process that ran it before may still be ending, its
/// OpenRGB still holding the port), then each time after twice as long, never after longer than `ENDED_LOOKED_FOR`.
fn again_after(after: Option<Duration>) -> Duration {
    after.map_or(WATCH, |after| (after * 2).min(ENDED_LOOKED_FOR))
}

/// For the sensors, as they start, and Glance run whole with an administrator's rights: once this process watches it
/// (see `take_watcher`), runs it if that is wanted (tried again while it is, where it did not start: see
/// `again_after`), does what another of Glance's processes asks (see `Shared::ask`), and from then on starts it afresh
/// after a maker's program has taken the lights. On a thread of its own, which never ends.
pub fn watch() {
    std::thread::Builder::new()
        .name("glance sensors: lights' program".into())
        .spawn(|| {
            let Some(shared) = shared().filter(|shared| take_watcher(shared)) else { return };
            // (When a start that failed is tried again, and how long after the one before.)
            let mut again: Option<(std::time::Instant, Duration)> = None;
            if !start_if_wanted(true) {
                crate::journal::note("OpenRGB, wanted with an administrator's rights, did not start");
                again = Some((std::time::Instant::now() + again_after(None), again_after(None)));
            }
            shared.tell(running_here());
            let mut rivals = rivals_running();
            let mut looked_for_it = std::time::Instant::now();
            loop {
                // (Asked meanwhile by another of Glance's processes: done as `turn` does it here, as it is wanted now.)
                shared.answer(WATCH, || turn_here(wanted()));
                if let Some((_, after)) = again.filter(|(due, _)| *due <= std::time::Instant::now()) {
                    let next = again_after(Some(after));
                    again = (!start_if_wanted(false)).then(|| (std::time::Instant::now() + next, next));
                }
                // (The start there was before the rivals were looked for: one started since, as the memory modules'
                // SMBus answered again or as it was turned off and on, began after them and is not started afresh.)
                let before = the_start();
                let now = rivals_running();
                if now != rivals {
                    rivals = now;
                    if let Some(before) = before {
                        afresh(Some(before));
                    }
                } else if looked_for_it.elapsed() >= ENDED_LOOKED_FOR {
                    looked_for_it = std::time::Instant::now();
                    if let Some(ended) = ended_by_itself() {
                        afresh(Some(ended));
                    } else if let Some(silent) = stopped_answering() {
                        if afresh(Some(silent)) {
                            crate::journal::note("OpenRGB running but not answering: started afresh");
                        }
                    }
                }
                // (Ended by itself, or started afresh, meanwhile.)
                shared.tell(running_here());
            }
        })
        .expect("a thread started");
}

/// Started afresh, if it was run while the memory modules' SMBus did not answer, to look again for the modules it
/// found nothing of as it started, the bus answering now (see `dimm::Missing::Silent`). One that started while the
/// bus answered knows them, and goes on. On a thread of its own: ending it is waited for.
pub fn look_again() {
    let Some(blind) = RUNNING.lock().unwrap().as_ref().filter(|running| running.blind).map(|running| running.start) else { return };
    crate::journal::note("OpenRGB started afresh, the memory modules' SMBus answering again");
    let _ = std::thread::Builder::new().name("glance sensors: lights' program afresh".into()).spawn(move || afresh(Some(blind)));
}

/// The start of it that was run and has ended, not having been asked to, or did not start as it was started afresh,
/// where one has.
fn ended_by_itself() -> Option<u64> {
    RUNNING.lock().unwrap().as_mut().and_then(|running| (!running.alive()).then_some(running.start))
}

/// The start of it that was run, is running still, has had the time to begin answering, and does not answer, where
/// one is. (Asked with the lock let go of: it may be started afresh meanwhile, see `afresh`.)
fn stopped_answering() -> Option<u64> {
    let (start, since) = RUNNING.lock().unwrap().as_mut().and_then(|running| running.alive().then_some((running.start, running.since)))?;
    (since.elapsed() >= ANSWERS_WITHIN && !answers(SERVER.into())).then_some(start)
}

/// Whether the OpenRGB at `at` answers within `ANSWER_WITHIN`: asked how many devices it has, its answer is the header
/// of that question's.
fn answers(at: std::net::SocketAddr) -> bool {
    use std::io::{Read, Write};
    let Ok(mut server) = std::net::TcpStream::connect_timeout(&at, ANSWER_WITHIN) else { return false };
    let _ = (server.set_read_timeout(Some(ANSWER_WITHIN)), server.set_write_timeout(Some(ANSWER_WITHIN)));
    // ("ORGB", the device 0, the question of how many there are, nothing more.)
    let mut asked = b"ORGB".to_vec();
    asked.extend([0u32, 0, 0].iter().flat_map(|word| word.to_le_bytes()));
    let mut answer = [0u8; 16];
    server.write_all(&asked).is_ok() && server.read_exact(&mut answer).is_ok() && answer[..4] == *b"ORGB" && answer[8..12] == [0, 0, 0, 0]
}

/// Ended, and started again from the folder it ran from, if it was run (by `start`, which runs it on no laptop) and is
/// still the start `of` it found wanting that (whichever runs, none given): one started since, by another of the
/// ways it is started afresh, is not ended for what was found of the one before it. One that does not start is kept
/// to be started again (see `Running::program`). Whether it started.
fn afresh(of: Option<u64>) -> bool {
    let mut running = RUNNING.lock().unwrap();
    if running.as_ref().is_none_or(|running| of.is_some_and(|of| running.start != of)) {
        return false;
    }
    let Some(mut was) = running.take() else { return false };
    let tried = was.program.is_none();
    if let Some(program) = was.program.as_mut() {
        end(program);
    }
    // (Whether the bus answers as it starts: what it finds is of then.)
    let blind = bus_is_silent();
    let program = match run_guarded(&was.from, &was.folder) {
        Ok(program) => Some(program),
        Err(error) => {
            // (Noted once, not each time it is tried again.)
            if !tried {
                crate::journal::note(format!("OpenRGB did not start again, tried again each minute: {error}"));
            }
            None
        }
    };
    let started = program.is_some();
    *running = Some(Running { program, start: next_start(), since: std::time::Instant::now(), blind, from: was.from, folder: was.folder });
    started
}

fn stop() {
    if let Some(mut running) = RUNNING.lock().unwrap().take() {
        if let Some(program) = running.program.as_mut() {
            end(program);
        }
    }
    forget_folders();
}

/// Takes all that is kept of it away: for the uninstaller (the sensors, gone by then, took it with them).
pub fn forget() {
    keep_wanted(false);
    forget_folders();
}

fn forget_folders() {
    if let Some(program_data) = crate::update::program_data() {
        crate::elevation::remove_private_folders(&program_data, FOLDERS);
    }
}

fn start() -> bool {
    start_in(&mut RUNNING.lock().unwrap(), true)
}

/// Started, where it is wanted (asked with `RUNNING` held: turned off meanwhile, it is not started), why it did not
/// start `noted`: whether it runs, or was not wanted.
fn start_if_wanted(noted: bool) -> bool {
    let mut running = RUNNING.lock().unwrap();
    !wanted() || start_in(&mut running, noted)
}

fn start_in(running: &mut Option<Running>, noted: bool) -> bool {
    if running.as_mut().is_some_and(Running::alive) {
        return true;
    }
    *running = None;
    match started() {
        Ok(now) => {
            *running = Some(now);
            true
        }
        Err(error) => {
            if noted {
                crate::journal::note(format!("OpenRGB with an administrator's rights: {error}"));
            }
            false
        }
    }
}

/// `run_from`, written down for a while from now, as the readings are (see `guard`): it looks at the memory's bus itself
/// as it starts, each time it does.
fn run_guarded(from: &Path, folder: &crate::elevation::Private) -> Result<Child, String> {
    use crate::guard::{self, Step};
    /// When it was last run, in time awake, while that is written down.
    static LAST: Mutex<Option<Duration>> = Mutex::new(None);
    if !guard::begin(Step::Lights) {
        return Err(guard::STOPPED.into());
    }
    let first = LAST.lock().unwrap().replace(crate::sensing::awake()).is_none();
    if first {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(1));
            let mut last = LAST.lock().unwrap();
            if last.is_none_or(|last| crate::sensing::awake().saturating_sub(last) >= guard::PROVEN_AFTER) {
                *last = None;
                guard::end(Step::Lights);
                break;
            }
        });
    }
    run_from(from, folder)
}

fn started() -> Result<Running, String> {
    if !runs_on(&crate::smbios::table(), crate::laptop::role()) {
        return Err("not run on a laptop, whose SMBus is its embedded controller's too".into());
    }
    let program_data = crate::update::program_data().ok_or("no ProgramData")?;
    // (What an earlier run left, gone: it ran from a folder of its own.)
    crate::elevation::remove_private_folders(&program_data, FOLDERS);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_nanos());
    let name = format!("{FOLDERS}{}-{stamp}", std::process::id());
    let folder = crate::elevation::private_folder(&program_data, &name).ok_or("no folder of administrators' alone")?;
    let from = match std::env::current_exe().ok().as_deref().and_then(Path::parent).and_then(with_glance) {
        Some(with_glance) => {
            let from = crate::elevation::vouched_folder(&with_glance).ok_or("the OpenRGB in Glance's folder can be changed by others than administrators")?;
            std::fs::create_dir_all(folder.path().join(CONFIGURATION)).map_err(|error| error.to_string())?;
            from
        }
        None => {
            put_in(&RELEASE, &fetched().ok_or("no folder of the user's")?, folder.path())?;
            folder.path().to_path_buf()
        }
    };
    // (Whether the bus answers as it starts: what it finds is of then.)
    let blind = bus_is_silent();
    let program = run_guarded(&from, &folder)?;
    Ok(Running { program: Some(program), start: next_start(), since: std::time::Instant::now(), blind, from, folder })
}

/// The OpenRGB put in Glance's own folder `installed` with it, where there is one: a newer one than the release, or
/// one changed for this PC's lights, which the remote runs too (see its `lights::program`).
fn with_glance(installed: &Path) -> Option<PathBuf> {
    let folder = installed.join(crate::elevation::OPENRGB);
    folder.join("OpenRGB.exe").is_file().then_some(folder)
}

/// Whether it is run, with the PawnIO modules that reach the board's SMBus and its LPC bus (`RELEASE`'s), on the
/// machine whose firmware's table is `table` and whose power role is `role`: not on a laptop (see `laptop::laptop`),
/// however it was asked for (as the sensors start, turned on, started again after a maker's program). As it starts it
/// looks for every controller it knows of on those buses, and on a laptop they are its embedded controller's (its
/// battery, its charger, its keyboard and its fans), which the sensors leave alone for that (see `superio::probed`,
/// `dimm::looked_for`). A laptop's memory has no lights to set.
fn runs_on(table: &[u8], role: POWER_PLATFORM_ROLE) -> bool {
    !crate::laptop::laptop(&crate::smbios::chassis(table), role)
}

/// Where the remote unpacked the release, for this user.
fn fetched() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("dev.weiyi.glance.remote").join("OpenRGB").join("OpenRGB Windows 64-bit"))
}

/// All it needs put in `to`.
fn put_in(files: &[(&str, &str)], from: &Path, to: &Path) -> Result<(), String> {
    copy_checked(files, from, to)?;
    std::fs::create_dir_all(to.join(CONFIGURATION)).map_err(|error| error.to_string())
}

/// Each of `files` read from `from` and written under `to`, once it is known to be what it should be: what is checked
/// is what is written, and nothing runs till all of them are there.
fn copy_checked(files: &[(&str, &str)], from: &Path, to: &Path) -> Result<(), String> {
    for (name, digest) in files {
        let bytes = std::fs::read(from.join(name)).map_err(|error| format!("{name}: {error}"))?;
        if !is(&bytes, digest) {
            return Err(format!("{name} is not the release's"));
        }
        let path = to.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("{name}: {error}"))?;
        }
        std::fs::write(&path, &bytes).map_err(|error| format!("{name}: {error}"))?;
    }
    Ok(())
}

fn is(bytes: &[u8], digest: &str) -> bool {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut made = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut made) }.is_ok() && made.iter().map(|byte| format!("{byte:02x}")).collect::<String>() == digest
}

/// What it is started with: as a server alone, hearing this machine alone, its configuration in `folder`.
fn arguments(folder: &Path) -> Vec<std::ffi::OsString> {
    ["--server", "--server-host", "127.0.0.1", "--noautoconnect", "--config"].iter().map(Into::into).chain([folder.join(CONFIGURATION).into_os_string()]).collect()
}

/// The environment it runs in, made afresh: the user's is the sensors' too, and anything of the user's may set it, so
/// that what it names would be loaded with an administrator's rights (`QT_PLUGIN_PATH` a folder of Qt's plugins, `PATH`
/// a folder searched for each library a program loads by its name alone that Windows' own folders lack, as OpenRGB
/// does AMD's). Windows' own folders alone (`windows`, where Windows is), its temporary files in `folder` (of
/// administrators' alone), and the few names a program reads of the machine, as they are.
fn environment(windows: &Path, folder: &Path) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let system = windows.join("System32");
    let path = std::env::join_paths([system.clone(), windows.to_path_buf(), system.join("Wbem")]).expect("Windows' folders hold no ';'");
    let drive = windows.components().next().map_or_else(Default::default, |drive| drive.as_os_str().to_os_string());
    let mut made: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
        ("SystemRoot".into(), windows.into()),
        ("windir".into(), windows.into()),
        ("SystemDrive".into(), drive),
        ("ComSpec".into(), system.join("cmd.exe").into()),
        ("PATH".into(), path),
        ("TEMP".into(), folder.into()),
        ("TMP".into(), folder.into()),
    ];
    made.extend(["NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "PROCESSOR_IDENTIFIER", "PROCESSOR_LEVEL", "PROCESSOR_REVISION", "OS"].into_iter().filter_map(|name| Some((name.into(), std::env::var_os(name)?))));
    made
}

/// Where Windows is, as the system says (not as the environment does).
fn windows_folder() -> Option<PathBuf> {
    use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buffer = [0u16; 260];
    let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
    (length > 0 && length < buffer.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
}

/// Runs the OpenRGB in `from`, its configuration in `folder`.
fn run_from(from: &Path, folder: &crate::elevation::Private) -> Result<Child, String> {
    use std::os::windows::process::CommandExt;
    /// CREATE_NO_WINDOW: no console for a program started without one.
    const NO_WINDOW: u32 = 0x0800_0000;
    let windows = windows_folder().ok_or("Windows' folder not told")?;
    let mut command = Command::new(from.join("OpenRGB.exe"));
    command.args(arguments(folder.path())).current_dir(from).creation_flags(NO_WINDOW).env_clear().envs(environment(&windows, folder.path()));
    let mut program = command.spawn().map_err(|error| error.to_string())?;
    in_the_job(&program);
    // (What it does not like it says by ending at once, and by nothing else.)
    std::thread::sleep(STAYS_WITHIN);
    match program.try_wait() {
        Ok(None) => Ok(program),
        Ok(Some(status)) => Err(format!("it ended as it started ({status})")),
        Err(error) => Err(error.to_string()),
    }
}

fn in_the_job(program: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};
    let job = JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) else { return 0 };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32).is_err() {
            let _ = CloseHandle(job);
            return 0;
        }
        job.0 as isize
    });
    if *job != 0 {
        let _ = unsafe { AssignProcessToJobObject(HANDLE(*job as *mut _), HANDLE(program.as_raw_handle())) };
    }
}

fn end(program: &mut Child) {
    let _ = program.kill();
    let since = std::time::Instant::now();
    while since.elapsed() < ENDED_WITHIN && matches!(program.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The makers' programs running, by their numbers.
fn rivals_running() -> Vec<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut found = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
            if RIVALS.iter().any(|rival| rival.eq_ignore_ascii_case(&name)) {
                found.push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found.sort_unstable();
    found
}

fn wanted() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, KEY, WANTED, RRF_RT_REG_DWORD, None, Some((&mut value as *mut u32).cast()), Some(&mut size)) }.is_ok() && value != 0
}

fn keep_wanted(on: bool) {
    let mut key = HKEY::default();
    if unsafe { RegCreateKeyExW(HKEY_LOCAL_MACHINE, KEY, None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) }.is_err() {
        return;
    }
    unsafe {
        if on {
            let _ = windows::Win32::System::Registry::RegSetValueExW(key, WANTED, None, REG_DWORD, Some(&1u32.to_le_bytes()));
        } else {
            let _ = RegDeleteValueW(key, WANTED);
        }
        let _ = RegCloseKey(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(test: &str) -> PathBuf {
        let path = crate::test_path(&format!("openrgb-{test}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    // SHA-256 of "first" and of "second".
    const FIRST: &str = "a7937b64b8caa58f03721bb6bacf5c78cb235febe0e70b1b84cd99541461a08e";
    const SECOND: &str = "16367aacb67a4a017c8da8ab95682ccb390863780f7114dda0a0e0c55644c7c4";

    /// An OpenRGB that answers is told from one that holds its port and answers nothing, and from none there.
    #[test]
    fn tells_an_openrgb_that_answers_from_one_that_does_not() {
        use std::io::{Read, Write};
        let answering = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = answering.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut asked, _) = answering.accept().unwrap();
            let mut question = [0u8; 16];
            asked.read_exact(&mut question).unwrap();
            assert_eq!(&question[..4], b"ORGB");
            asked.write_all(&[b"ORGB".as_slice(), &[0; 4], &[0; 4], &4u32.to_le_bytes(), &3u32.to_le_bytes()].concat()).unwrap();
        });
        assert!(super::answers(at));
        server.join().unwrap();
        // (Held, never accepted from, never answering.)
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(!super::answers(silent.local_addr().unwrap()));
        let gone = silent.local_addr().unwrap();
        drop(silent);
        assert!(!super::answers(gone));
    }

    /// A process that watches it, standing in by a thread: what it is asked it does, as it is wanted then, till told
    /// to stop. Each time, it is wanted as `wanted` says (read as it begins), it runs that way, and `meanwhile` is
    /// done before it is done.
    fn watching(shared: &'static Shared, wanted: &'static std::sync::atomic::AtomicBool, meanwhile: impl Fn() + Send + 'static) -> (std::thread::JoinHandle<()>, &'static std::sync::atomic::AtomicBool) {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let watcher = std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                shared.answer(Duration::from_millis(20), || {
                    let on = wanted.load(Ordering::Acquire);
                    meanwhile();
                    on
                });
            }
        });
        (watcher, stop)
    }

    /// A process that does not watch it, asked to run it or end it, has the one that does do it, and tells whether it
    /// runs once that one has: not whether one answers on OpenRGB's port meanwhile, which says nothing of what was
    /// asked (one starting answers nothing yet). The others are told it too.
    #[test]
    fn another_process_has_the_one_that_watches_it_turn_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let shared: &'static Shared = Box::leak(Box::new(Shared::unnamed()));
        let wanted: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let (watcher, stop) = watching(shared, wanted, || {});
        assert_eq!(shared.ask(|| wanted.store(true, Ordering::Release), Duration::from_secs(10)), Some(true));
        assert!(shared.running());
        assert_eq!(shared.ask(|| wanted.store(false, Ordering::Release), Duration::from_secs(10)), Some(false));
        assert!(!shared.running());
        stop.store(true, Ordering::Release);
        watcher.join().unwrap();
        // With none watching it, nothing is taken as done.
        assert_eq!(shared.ask(|| wanted.store(true, Ordering::Release), Duration::from_millis(100)), None);
    }

    /// Asked again after one that asked before waited no longer, what was done for that one is not taken for this:
    /// turned on, the one that watches it still doing it as the first gives up, then off, it is told off once that is
    /// done, not on as the first was done.
    #[test]
    fn what_was_done_for_one_that_asked_before_is_not_taken_for_the_next() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc;
        let shared: &'static Shared = Box::leak(Box::new(Shared::unnamed()));
        let wanted: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let times: &'static AtomicUsize = Box::leak(Box::new(AtomicUsize::new(0)));
        let (began, begun) = mpsc::channel::<()>();
        let (go, gone) = mpsc::channel::<()>();
        let (began, gone) = (std::sync::Mutex::new(began), std::sync::Mutex::new(gone));
        // (The first time, it waits to be let go on once it has begun.)
        let (watcher, stop) = watching(shared, wanted, move || {
            if times.fetch_add(1, Ordering::AcqRel) == 0 {
                began.lock().unwrap().send(()).unwrap();
                gone.lock().unwrap().recv().unwrap();
            }
        });
        assert_eq!(shared.ask(|| wanted.store(true, Ordering::Release), Duration::from_millis(100)), None);
        begun.recv().unwrap();
        let second = std::thread::spawn(move || shared.ask(|| wanted.store(false, Ordering::Release), Duration::from_secs(10)));
        go.send(()).unwrap();
        assert_eq!(second.join().unwrap(), Some(false));
        stop.store(true, Ordering::Release);
        watcher.join().unwrap();
    }

    /// A start that failed, as this process came to watch it, is tried again soon, then each time after twice as long,
    /// never after more than a minute.
    #[test]
    fn a_start_that_failed_is_tried_again_ever_less_often() {
        let mut after = None;
        let tried: Vec<u64> = (0..8)
            .map(|_| {
                let next = again_after(after);
                after = Some(next);
                next.as_secs()
            })
            .collect();
        assert_eq!(tried, [2, 4, 8, 16, 32, 60, 60, 60]);
    }

    /// What Glance's processes share of it is named where only an administrator's process can make it or open it:
    /// none of it for a process run as the user, which might otherwise make it first and hold it.
    #[test]
    fn a_process_not_elevated_shares_none_of_it() {
        if crate::elevation::is_elevated() {
            return;
        }
        assert!(Shared::named().is_err());
    }

    #[test]
    fn writes_only_what_is_the_release() {
        let from = folder("from");
        let to = folder("to");
        std::fs::create_dir_all(from.join("inner")).unwrap();
        std::fs::write(from.join("a.bin"), "first").unwrap();
        std::fs::write(from.join("inner/b.bin"), "second").unwrap();
        copy_checked(&[("a.bin", FIRST), ("inner/b.bin", SECOND)], &from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("inner/b.bin")).unwrap(), "second");
        // Changed in the user's folder, it is refused, and what comes after it is not written.
        let other = folder("other");
        std::fs::write(from.join("a.bin"), "changed").unwrap();
        assert!(copy_checked(&[("a.bin", FIRST), ("inner/b.bin", SECOND)], &from, &other).is_err());
        assert!(!other.join("a.bin").exists() && !other.join("inner").exists());
        // One that is not there, the same.
        assert!(copy_checked(&[("gone.bin", FIRST)], &from, &other).is_err());
        for path in [from, to, other] {
            let _ = std::fs::remove_dir_all(path);
        }
    }

    /// Told of a folder for its configuration that is not there, the program ends at once, saying nothing.
    #[test]
    fn its_configuration_has_a_folder_before_it_runs() {
        let from = folder("put-from");
        let to = folder("put-to");
        std::fs::write(from.join("a.bin"), "first").unwrap();
        put_in(&[("a.bin", FIRST)], &from, &to).unwrap();
        assert!(to.join("config").is_dir());
        for path in [from, to] {
            let _ = std::fs::remove_dir_all(path);
        }
    }

    #[test]
    fn hears_this_machine_alone_and_keeps_its_configuration_with_it() {
        let said: Vec<String> = arguments(Path::new(r"C:\Kept")).iter().map(|argument| argument.to_string_lossy().into_owned()).collect();
        let host = said.iter().position(|argument| argument == "--server-host").unwrap();
        assert_eq!(said[host + 1], "127.0.0.1");
        let config = said.iter().position(|argument| argument == "--config").unwrap();
        assert_eq!(said[config + 1], r"C:\Kept\config");
    }

    /// Not run on a laptop (the G14, a notebook, or one whose firmware lists a desktop's enclosure but gives it a
    /// mobile role), whatever asks for it: run on a desktop as it was.
    #[test]
    fn is_run_on_no_laptop() {
        use crate::smbios::examples;
        use windows::Win32::System::Power::{PlatformRoleDesktop, PlatformRoleMobile, PlatformRoleSlate, PlatformRoleUnspecified};
        assert!(!runs_on(&examples::g14(), PlatformRoleMobile));
        assert!(!runs_on(&examples::so_dimm_laptop(), PlatformRoleUnspecified));
        assert!(!runs_on(&examples::desktop(), PlatformRoleMobile));
        assert!(!runs_on(&examples::desktop(), PlatformRoleSlate));
        assert!(runs_on(&examples::desktop(), PlatformRoleDesktop));
        assert!(runs_on(&examples::ddr4_desktop(), PlatformRoleUnspecified));
    }

    /// The OpenRGB in Glance's folder is the one there with its program, and none where its folder has no program.
    #[test]
    fn finds_the_openrgb_put_with_glance() {
        let installed = folder("installed");
        assert_eq!(with_glance(&installed), None);
        std::fs::create_dir_all(installed.join("OpenRGB")).unwrap();
        assert_eq!(with_glance(&installed), None);
        std::fs::write(installed.join("OpenRGB").join("OpenRGB.exe"), "x").unwrap();
        assert_eq!(with_glance(&installed), Some(installed.join("OpenRGB")));
        let _ = std::fs::remove_dir_all(installed);
    }

    /// It runs with nothing of the user's environment: no folder of the user's to be searched for a library or Qt's
    /// plugins, whatever the user set, `PATH` Windows' own folders alone, its temporary files in its own folder.
    #[test]
    fn takes_nothing_from_the_users_environment() {
        let (windows, folder) = (Path::new(r"C:\Windows"), Path::new(r"C:\ProgramData\Glance-OpenRGB-1"));
        let made = environment(windows, folder);
        let names: Vec<String> = made.iter().map(|(name, _)| name.to_string_lossy().to_ascii_uppercase()).collect();
        assert!(names.iter().all(|name| !name.starts_with("QT") && !matches!(name.as_str(), "APPDATA" | "LOCALAPPDATA" | "USERPROFILE" | "PSMODULEPATH")), "{names:?}");
        let value = |wanted: &str| made.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.clone());
        let path: Vec<PathBuf> = std::env::split_paths(&value("PATH").unwrap()).collect();
        assert_eq!(path, [windows.join("System32"), windows.to_path_buf(), windows.join("System32").join("Wbem")]);
        assert_eq!((value("TEMP"), value("TMP")), (Some(folder.into()), Some(folder.into())));
        assert_eq!(value("SystemDrive"), Some("C:".into()));
    }
}
