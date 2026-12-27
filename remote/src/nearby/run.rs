//! Nearby transfer as the helper runs it: its receiver on its port, finding devices, the link to Glance, and what
//! Glance asks (sending, and announcing this PC); and what the helper's configuration keeps of it, as Glance's
//! settings ask (`glance-remote nearby ...`).

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::json;

use super::discover::Discovery;
use super::link::{Command, Link};
use super::{page, pair, pcs, seek, send, tls, Added, Adding, Event, Info, Kept, Receiver, Told};
use crate::config::Config;

/// How often a receiving gone quiet is looked for.
const EXPIRE_EVERY: Duration = Duration::from_secs(10);
/// How often the devices added by their addresses are told of this PC (they keep it found as long again as they would
/// one that announced itself, `discover::FRESH`, and it learns whether they are there).
const REACH_ADDED_EVERY: Duration = Duration::from_secs(60);

/// The folder this user's helper keeps what comes in (`inbox`) and what came (`receipts`): its own, in the user's
/// local application data (what comes may be large: not to roam with the profile).
pub fn local_folder() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("dev.weiyi.glance.remote").join("nearby")
}

/// What nearby transfer, as it runs, has to hand.
pub struct Running {
    pub receiver: Arc<Receiver>,
    pub discovery: Arc<Discovery>,
    told: Arc<Link>,
    /// The sendings going on, each by its number.
    jobs: Mutex<HashMap<u64, Arc<send::Job>>>,
    /// The pairings this PC asks for, each by its number.
    pairings: Mutex<HashMap<u64, Arc<pair::Going>>>,
    /// The paired PCs viewed.
    views: pcs::Views,
    /// What this PC asks of paired PCs' files: their search, quick look, fetching.
    searches: Arc<seek::Searches>,
    looks: seek::Looks,
    fetches: Arc<seek::Fetches>,
    asks: Arc<seek::Asks>,
    controls: Arc<seek::Controls>,
}

/// The nearby transfer this helper runs, once started.
pub static RUNNING: OnceLock<Arc<Running>> = OnceLock::new();

/// What Glance's commands wait on, told as it goes that nothing is made, where nothing was: a start that failed keeps none
/// of them waiting (the pipe is read on, and Glance's going noticed).
struct Unmade(Arc<OnceLock<Option<Arc<Running>>>>);

impl Drop for Unmade {
    fn drop(&mut self) {
        let _ = self.0.set(None);
    }
}

/// That nearby transfer runs, said to Glance for as long as this helper goes on: by a mutex of this name being there (held by
/// nobody). Glance starts a helper anew whose nearby transfer could not start, and leaves one alone whose does (its
/// `phone::run_for`).
fn said_to_run() {
    // (Never closed: gone with this process, however it ends.)
    if let Err(error) = unsafe { windows::Win32::System::Threading::CreateMutexW(None, false, windows::core::w!("Local\\dev.weiyi.glance.remote.nearby")) } {
        crate::journal::note(format!("nearby: that it runs could not be said: {error}"));
    }
}

/// Starts nearby transfer, as this PC called `name` unless its configuration says otherwise (as it says each time: see
/// `Receiver::me`): its receiver on the first of its own ports free (another, where all of them are taken: reached
/// then from the local network alone, as the firewall lets it), finding devices, and Glance told and asked.
pub fn start(name: &str, own: tls::Own, across: Arc<super::across::Across>) -> std::io::Result<()> {
    let listener = super::OWN_PORTS.map(listening).find_map(Result::ok).map_or_else(|| listening(0), Ok)?;
    let port = listener.local_addr()?.port();
    let info = Info {
        alias: name.to_string(),
        device_model: Some("Windows".into()),
        device_type: Some("desktop".into()),
        port: Some(port),
        protocol: Some("https".into()),
        machine: pair::machine(),
        ..Info::default()
    };
    // (Glance's commands reach what is made after the link, and wait for it: handed over once it is, or that it is not.)
    let made: Arc<OnceLock<Option<Arc<Running>>>> = Arc::new(OnceLock::new());
    let unmade = Unmade(made.clone());
    let commanded = made.clone();
    let linking = made.clone();
    let link = Link::start(
        move |command| {
            if let Some(running) = commanded.wait() {
                running.commanded(command);
            }
        },
        // (Glance gone: what it told of its readings let go of, and the PCs it viewed no longer viewed: it says which
        // again as it comes.)
        move |there| {
            if let Some(running) = linking.get().and_then(Option::as_ref).filter(|_| !there) {
                running.receiver.mirror.gone();
                running.views.view(&running.receiver, &[]);
                running.fetches.stop_all();
                running.controls.drop_waiting(&*running.told);
            }
        },
    );
    let told: Arc<dyn Told> = link.clone();
    let receiver = Arc::new(Receiver::new(own, across, info, local_folder().join("inbox"), told, || kept_of(&Config::load()), |change| {
        let _ = Config::change(|config| change_kept(config, change));
    })?);
    // (Kept so by versions to 0.5.10, which trusted each paired PC that sent, and let go of the certificate it has alone.)
    if (receiver.kept)().trust_none_paired() {
        (receiver.keep)(&|kept| _ = kept.trust_none_paired());
    }
    let discovery = Discovery::start(receiver.clone())?;
    let running = Arc::new(Running { receiver: receiver.clone(), discovery: discovery.clone(), told: link, jobs: Mutex::default(), pairings: Mutex::default(), views: pcs::Views::default(), searches: Arc::default(), looks: seek::Looks::default(), fetches: Arc::default(), asks: Arc::default(), controls: Arc::default() });
    let _ = made.set(Some(running.clone()));
    drop(unmade);
    let _ = RUNNING.set(running);
    said_to_run();
    crate::journal::note(format!("nearby: on, as \"{}\" on port {port}, fingerprint {}", receiver.me().alias, receiver.info.fingerprint));
    let serving = receiver.clone();
    std::thread::spawn(move || serving.serve(listener));
    std::thread::spawn(move || loop {
        std::thread::sleep(EXPIRE_EVERY);
        receiver.expire();
        receiver.let_go_quiet();
        receiver.pages.expire();
        receiver.pairings.expire(&*receiver.told);
        receiver.mirror.quiet(&*receiver.told);
        // (The sendings over, a page's among them, let go of: a sending to a device holds its own while it goes.)
        if let Some(running) = RUNNING.get() {
            running.jobs.lock().unwrap().retain(|_, job| Arc::strong_count(job) > 1);
        }
    });
    discovery.announce();
    let reaching = RUNNING.get().expect("nearby transfer is running").clone();
    std::thread::spawn(move || loop {
        reaching.reach_added();
        std::thread::sleep(REACH_ADDED_EVERY);
    });
    let greeting = RUNNING.get().expect("nearby transfer is running").clone();
    std::thread::spawn(move || loop {
        greeting.receiver.hello_all();
        std::thread::sleep(pcs::HELLO_EVERY);
    });
    Ok(())
}

/// An address as typed (IPv4 or IPv6, with a port or not: "10.21.140.12", "10.21.140.12:53318", "2001:da8::1",
/// "[2001:da8::1]:53318"): the address and the port given, where it is one.
pub fn parse_address(typed: &str) -> Option<(std::net::IpAddr, Option<u16>)> {
    let typed = typed.trim();
    if let Ok(at) = typed.parse::<SocketAddr>() {
        return (at.port() != 0).then_some((at.ip().to_canonical(), Some(at.port())));
    }
    let bare = typed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')).unwrap_or(typed);
    bare.parse::<std::net::IpAddr>().ok().map(|ip| (ip.to_canonical(), None))
}

/// The ports a device at an address typed without one is looked for on: a Glance PC's own, then LocalSend's.
pub const PORTS_TRIED: [u16; 2] = [super::OWN_PORT, super::PORT];

/// A listener on `port` (none: one of the system's choosing) for devices over IPv6 and IPv4 alike (an IPv6 socket that
/// takes IPv4 too), where this PC has IPv6; else over IPv4.
pub fn listening(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Socket, Type};
    let both = || -> std::io::Result<TcpListener> {
        let socket = Socket::new(Domain::IPV6, Type::STREAM, None)?;
        socket.set_only_v6(false)?;
        socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
        socket.listen(128)?;
        Ok(socket.into())
    };
    both().or_else(|error| match error.kind() {
        // (Taken over IPv6 is taken: another port is asked for, as over IPv4.)
        std::io::ErrorKind::AddrInUse => Err(error),
        _ => TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)),
    })
}

impl Running {
    /// Does what Glance asks.
    fn commanded(self: &Arc<Self>, command: Command) {
        match command {
            Command::Announce => {
                self.discovery.announce();
                self.receiver.tell_me();
                self.receiver.tell_devices();
                let reaching = self.clone();
                std::thread::spawn(move || reaching.reach_added());
            }
            Command::Add { job, address } => {
                let going = Arc::new(send::Job::default());
                self.jobs.lock().unwrap().insert(job, going.clone());
                let running = self.clone();
                std::thread::spawn(move || {
                    let outcome = running.receiver.add(&address, &PORTS_TRIED, &going);
                    running.jobs.lock().unwrap().remove(&job);
                    if let Some(outcome) = outcome {
                        running.told.tell(Event::Added { job, outcome });
                    }
                });
            }
            // (To a page open, it waits for the page to fetch it: see `page::offer`.)
            Command::Send { job, to, files } if page::phone_of(&to).is_some() => {
                let going = Arc::new(send::Job::default());
                self.jobs.lock().unwrap().insert(job, going.clone());
                let running = self.clone();
                std::thread::spawn(move || running.receiver.pages.offer(page::phone_of(&to).expect("a page's"), job, &files, going, running.told.clone()));
            }
            // To a paired PC, sent wherever it is reached, found nearby or not (see `Receiver::send_paired`).
            Command::Send { job, to, files } if kept_of(&Config::load()).paired_with(&to).is_some() => {
                let going = Arc::new(send::Job::default());
                self.jobs.lock().unwrap().insert(job, going.clone());
                let running = self.clone();
                std::thread::spawn(move || {
                    let told: Arc<dyn Told> = running.told.clone();
                    if !running.receiver.send_paired(&to, &files, job, &told, &going) {
                        told.tell(Event::Sending { job, state: send::State::Failed { why: "the device was not reached".into() } });
                    }
                });
            }
            // To a device found, sent to it. To a paired phone's app this PC does not reach (not found, or found where
            // it answers nothing), held for it to take over what it is paired by (see `page::hold`).
            Command::Send { job, to, files } => {
                let device = self.receiver.devices_now().into_iter().find(|device| device.fingerprint.eq_ignore_ascii_case(&to));
                let phone = app_of(&Config::load(), &to);
                let going = Arc::new(send::Job::default());
                self.jobs.lock().unwrap().insert(job, going.clone());
                let Some(device) = device else {
                    match phone {
                        Some(phone) => {
                            let running = self.clone();
                            std::thread::spawn(move || running.receiver.pages.hold(&phone, job, &files, going, running.told.clone()));
                        }
                        None => self.told.tell(Event::Sending { job, state: send::State::Failed { why: "the device is not nearby".into() } }),
                    }
                    return;
                };
                let running = self.clone();
                std::thread::spawn(move || {
                    let told: Arc<dyn Told> = running.told.clone();
                    if !send::send(&running.receiver.own, &running.receiver.me(), &device, &files, job, &told, &going) {
                        match phone {
                            Some(phone) => running.receiver.pages.hold(&phone, job, &files, going, told),
                            None => told.tell(Event::Sending { job, state: send::State::Failed { why: "the device was not reached".into() } }),
                        }
                    }
                });
            }
            // (One offered to a page or held for an app is given up at once: nothing goes on that would see it.)
            Command::Cancel { job } => {
                if let Some(going) = self.jobs.lock().unwrap().get(&job) {
                    going.cancel();
                }
                if let Some(going) = self.pairings.lock().unwrap().get(&job) {
                    going.cancel();
                }
                self.receiver.pages.cancel(job);
            }
            Command::Pair { job, fingerprint } => {
                let going = Arc::new(pair::Going::default());
                self.pairings.lock().unwrap().insert(job, going.clone());
                let running = self.clone();
                std::thread::spawn(move || {
                    running.receiver.pair_with(&fingerprint, &going, &|state| running.told.tell(Event::Pairing { job, state }));
                    running.pairings.lock().unwrap().remove(&job);
                });
            }
            Command::PairConfirm { job } => {
                if let Some(going) = self.pairings.lock().unwrap().get(&job) {
                    going.confirm();
                }
            }
            Command::PairAnswer { id, allow } => self.receiver.pairings.answered(&id, allow),
            Command::Unpair { fingerprint } => {
                let running = self.clone();
                std::thread::spawn(move || running.receiver.unpair(&fingerprint));
            }
            Command::View { pcs } => self.views.view(&self.receiver, &pcs),
            Command::Search { job, pcs, search } => match pcs::searched(&search) {
                Some(search) => self.searches.search(&self.receiver, job, &pcs, search),
                None => {
                    for pc in pcs {
                        self.told.tell(Event::Unsearched { job, pc, why: "refused".into() });
                    }
                }
            },
            Command::Look { job, pc, path, side } => self.looks.look(&self.receiver, job, pc, path, side),
            Command::Fetch { job, pc, path } => self.fetches.fetch(&self.receiver, job, pc, path),
            Command::Disk { job, pc, ask } => match pcs::disk_asked(&ask) {
                Some(ask) => self.asks.ask(&self.receiver, seek::Newest::Disk, job, pc, ask),
                None => self.told.tell(Event::DiskUnread { job, pc, why: "refused".into() }),
            },
            Command::History { job, pc, ask } => match pcs::history_asked(&ask) {
                Some(ask) => self.asks.ask(&self.receiver, seek::Newest::History, job, pc, ask),
                None => self.told.tell(Event::HistoryUnread { job, pc, why: "refused".into() }),
            },
            Command::Sound { job, pc, ask } => match pcs::sound_asked(&ask) {
                Some(ask) => self.asks.ask(&self.receiver, seek::Newest::Sound, job, pc, ask),
                None => self.told.tell(Event::SoundUnread { job, pc, why: "refused".into() }),
            },
            Command::SoundSet { job, pc, set } => match pcs::sound_set_asked(&set) {
                Some(set) => self.controls.set_sound(&self.receiver, job, pc, set),
                None => self.told.tell(Event::SoundUnread { job, pc, why: "refused".into() }),
            },
            Command::Control { job, pc, act } => match pcs::control_asked(&act) {
                Some(_) => self.controls.control(&self.receiver, job, pc, act),
                None => self.told.tell(Event::Controlled { job, pc, playing: None, taken: false }),
            },
            Command::Page { job, pc, ask } => match pcs::page_asked(&ask) {
                Some(_) => self.controls.page(&self.receiver, job, pc, ask),
                None => self.told.tell(Event::Paged { job, pc, answer: None, why: None }),
            },
            Command::FetchGo { job } => self.fetches.decide(job, true),
            Command::StopFetch { job } => self.fetches.decide(job, false),
            Command::Hello => {
                let running = self.clone();
                std::thread::spawn(move || running.receiver.hello_all());
            }
            Command::Machine { info, interval_ms } => self.receiver.mirror.machine(info, interval_ms),
            Command::Samples { samples } => self.receiver.mirror.samples(samples),
            Command::HistoryDone => self.receiver.mirror.history_done(),
            Command::Folders { folders } => self.receiver.mirror.folders(folders),
            Command::Pin { job, pin } => {
                if let Some(going) = self.jobs.lock().unwrap().get(&job) {
                    going.give_pin(pin);
                }
            }
            Command::Trust { fingerprint } => {
                let running = self.clone();
                std::thread::spawn(move || {
                    let why_not = running.trust(&fingerprint).err();
                    if let Some(why) = &why_not {
                        crate::journal::note(format!("nearby: {fingerprint} not trusted: {why}"));
                    }
                    running.told.tell(Event::Trusted { fingerprint, why_not });
                });
            }
            // (Answers and replies are the link's own.)
            Command::Answer { .. } | Command::Reply { .. } => {}
        }
    }
}

impl Running {
    /// Each device added by its address told of this PC (`register`), at the address that last answered first, then
    /// at each other it is known at, till one answers: heard as it answers (kept as reached there, see
    /// `Receiver::heard`). One that answers nowhere is not heard: it is not found till it does.
    pub fn reach_added(self: &Arc<Self>) {
        for added in self.receiver.added() {
            let running = self.clone();
            std::thread::spawn(move || {
                let info = Info { fingerprint: added.fingerprint.clone(), protocol: Some(if added.https { "https" } else { "http" }.into()), ..Info::default() };
                for at in &added.addresses {
                    let info = Info { port: Some(at.port()), ..info.clone() };
                    if running.receiver.tell_added(&added.fingerprint, *at, &info) {
                        break;
                    }
                }
            });
        }
    }

    /// The device found nearby by `fingerprint` trusted, once it proved it holds that certificate (see `send::proven`).
    fn trust(&self, fingerprint: &str) -> Result<(), String> {
        let device = self.receiver.devices_now().into_iter().find(|device| device.fingerprint.eq_ignore_ascii_case(fingerprint)).ok_or("the device is not nearby")?;
        let info = send::proven(&self.receiver.own, &device).map_err(|error| error.to_string())?;
        let alias = super::shown_name(&info.alias);
        Config::change(|config| change_kept(config, &|kept| kept.trust_proven(&device.fingerprint, &alias, info.device_type.clone().or(device.kind.clone()), info.glance || device.glance, false))).map_err(|error| error.to_string())?;
        crate::journal::note(format!("nearby: {alias} ({}) trusted, as found", device.address));
        Ok(())
    }
}

impl Receiver {
    /// `files` sent to the paired PC of `fingerprint` as sending `job` (told and given up as `send::send` has it), at the
    /// first it is reached at: the way it is reached now or last was (see `reached_at`), each other address it is known
    /// at, then across networks. Reached nowhere, false: nothing is told of how it ended.
    pub fn send_paired(&self, fingerprint: &str, files: &[super::link::Outgoing], job: u64, told: &Arc<dyn Told>, going: &send::Job) -> bool {
        let alias = (self.kept)().paired_with(fingerprint).map(|paired| paired.alias.clone()).unwrap_or_default();
        let _used = self.across.used_for(fingerprint);
        let me = self.me();
        // (Asked across networks only once none of the others answered.)
        let across = std::iter::once_with(|| if going.cancelled() { None } else { self.reached_across(fingerprint).ok() }).flatten();
        let mut reached = self.reached_at(fingerprint).into_iter().chain(across).map(|at| super::Device {
            fingerprint: fingerprint.to_string(),
            alias: alias.clone(),
            model: None,
            kind: Some("desktop".into()),
            address: at.ip(),
            port: at.port(),
            https: true,
            glance: true,
            pairs: true,
            heard: std::time::Instant::now(),
            proven: false,
        });
        if reached.any(|device| send::send(&self.own, &me, &device, files, job, told, going)) {
            return true;
        }
        // (Given up while it was looked for across networks.)
        if going.cancelled() {
            told.tell(Event::Sending { job, state: send::State::Cancelled });
        }
        going.cancelled()
    }
}

/// Devices added by their addresses, as the receiver adds them and tells them of this PC.
impl Receiver {
    /// The device at `typed` (an address, see `parse_address`) added: reached by its address alone (see
    /// `send::reached`, on the port given, else on each of `ports_tried`), told of this PC (it then finds this PC as
    /// one that announced itself), and kept with the addresses it was reached at and tells of, where it was not known
    /// already (found nearby, or added before). Given up meanwhile (`going` cancelled), nothing: nothing is kept and no
    /// device told.
    pub fn add(&self, typed: &str, ports_tried: &[u16], going: &send::Job) -> Option<Adding> {
        let Some((ip, port)) = parse_address(typed) else { return Some(Adding::NotAnAddress) };
        let ports = port.map_or(ports_tried.to_vec(), |port| vec![port]);
        let mut reached = Err(send::Unreached::Nothing);
        for port in ports {
            if going.cancelled() {
                return None;
            }
            reached = send::reached(&self.own, SocketAddr::new(ip, port));
            // (Something answered there: what it is, it is, on any other port too.)
            if reached != Err(send::Unreached::Nothing) {
                break;
            }
        }
        // (Given up meanwhile: nothing kept, nothing told.)
        if going.cancelled() {
            return None;
        }
        let info = match reached {
            Ok(info) => info,
            Err(send::Unreached::Nothing) => return Some(Adding::Unreachable),
            Err(send::Unreached::NotLocalSend) => return Some(Adding::NotLocalSend),
        };
        if info.fingerprint.eq_ignore_ascii_case(&self.info.fingerprint) {
            return Some(Adding::Itself);
        }
        let fingerprint = info.fingerprint.clone();
        let https = info.protocol.as_deref() != Some("http");
        let at = SocketAddr::new(ip, info.port.unwrap_or(super::PORT));
        let known = self.devices_now().iter().any(|device| device.fingerprint.eq_ignore_ascii_case(&fingerprint)) || self.added().iter().any(|added| added.fingerprint.eq_ignore_ascii_case(&fingerprint));
        if !known {
            let alias = super::shown_name(&info.alias);
            let mut added = Added { fingerprint: fingerprint.clone(), alias, model: info.device_model.clone(), kind: info.device_type.clone(), glance: info.glance, https, addresses: Vec::new(), since: super::seconds(), later: Default::default() };
            added.reached_at(at, &info.addresses);
            self.change_added(&|kept| {
                kept.retain(|was| !was.fingerprint.eq_ignore_ascii_case(&added.fingerprint));
                kept.push(added.clone());
                true
            });
            crate::journal::note(format!("nearby: {} ({at}) added by its address", added.alias));
        }
        // Told of this PC, as it is now and then (`reach_added`): found by it, and heard as it answers.
        self.tell_added(&fingerprint, at, &info);
        Some(Adding::Added { fingerprint, known })
    }

    /// The device of `fingerprint`, at `at`, as `info` says it speaks, told of this PC: heard as it answers (proven,
    /// over HTTPS: pinned to its fingerprint). Whether it answered.
    pub fn tell_added(&self, fingerprint: &str, at: SocketAddr, info: &Info) -> bool {
        match send::register(&self.own, &self.me(), at.ip(), info) {
            Ok(answered) => {
                let known = Info { port: Some(at.port()), protocol: info.protocol.clone(), ..answered };
                let https = info.protocol.as_deref() != Some("http");
                self.heard(&known, at.ip(), https.then_some(fingerprint));
                true
            }
            Err(_) => false,
        }
    }
}

/// What `config` keeps for nearby transfer, as it holds now: called by this PC's name; the devices of phones no longer
/// paired, or whose files are to be asked about (see `Phone::files`), not trusted.
pub fn kept_of(config: &Config) -> Kept {
    let mut kept = config.nearby.clone();
    kept.name = config.name.clone();
    kept.remote_off = !config.remote;
    kept.trusted.retain(|trusted| trusted.phone.as_ref().is_none_or(|id| config.phones.iter().any(|phone| &phone.id == id && phone.device.is_some() && phone.files)));
    kept
}

/// What `config` keeps for nearby transfer changed by `change`, and the switch of each phone it said to take the files
/// of turned on (see `Kept::phones_direct`).
fn change_kept(config: &mut Config, change: &dyn Fn(&mut Kept)) {
    change(&mut config.nearby);
    for id in std::mem::take(&mut config.nearby.phones_direct) {
        if let Some(phone) = config.phones.iter_mut().find(|phone| phone.id == id) {
            phone.files = true;
        }
    }
}

/// Where a device knocking across networks by the certificate of `fingerprint` may reach `service` on this PC (see
/// `across::Across::own`): the nearby channel, while nearby transfer runs, for a paired PC and a paired phone's app,
/// and the phone channel (on `phones`, the helper's port) for a paired phone's app alone. Asked as kept now.
pub fn across_allowed(fingerprint: &str, service: u8, phones: u16) -> Option<u16> {
    allowed_in(&Config::load(), fingerprint, service, RUNNING.get().and_then(|running| running.receiver.info.port), phones)
}

/// `across_allowed` as `config` has it, nearby transfer receiving on `nearby` (none: not running).
pub fn allowed_in(config: &Config, fingerprint: &str, service: u8, nearby: Option<u16>, phones: u16) -> Option<u16> {
    let app = app_of(config, fingerprint).is_some();
    match service {
        super::across::NEARBY => nearby.filter(|_| app || kept_of(config).paired_with(fingerprint).is_some()),
        super::across::PHONE => app.then_some(phones),
        _ => None,
    }
}

/// The paired phone (its id) whose app told the certificate of `fingerprint` (see `phone_trusted`), as `config` keeps
/// it: what this PC sends it where it does not reach it is held for it to take (see `page::Pages::hold`).
pub fn app_of(config: &Config, fingerprint: &str) -> Option<String> {
    let trusted = config.nearby.trusted.iter().find(|trusted| trusted.fingerprint.eq_ignore_ascii_case(fingerprint))?;
    let phone = trusted.phone.as_ref()?;
    config.phones.iter().any(|paired| &paired.id == phone && paired.device.is_some() && !paired.web).then(|| phone.clone())
}

/// The paired phones whose apps this PC may be asked by where it is met (see `across::Across::meet_phones`), each by its
/// id and key: those that took their pairing, a phone's browser aside (it does not knock).
pub fn apps_of(config: &Config) -> Vec<(String, [u8; 32])> {
    config.phones.iter().filter(|phone| phone.device.is_some() && !phone.web).filter_map(|phone| Some((phone.id.clone(), crate::sign::key(&phone.key)?))).collect()
}

/// The app of the paired phone `phone` (by its id), as it asked where this PC is met, trusted by the certificate of
/// `fingerprint` it said (see `phone_trusted`): whether it is, a phone no longer paired not.
pub fn app_trusted(phone: &str, fingerprint: &str) -> bool {
    let Some(name) = Config::load().phones.into_iter().find(|paired| paired.id == phone && paired.device.is_some() && !paired.web).map(|paired| paired.name) else { return false };
    phone_trusted(phone, fingerprint, &name).unwrap_or(false)
}

/// The certificate the paired phone `phone` (by its id) presents when it sends, as it told it over what it is paired
/// by, trusted for as long as it is paired, as it calls itself (`alias`): whether it is (see `trust_phone`).
pub fn phone_trusted(phone: &str, fingerprint: &str, alias: &str) -> std::io::Result<bool> {
    let now = std::time::SystemTime::now().duration_since(std::time::SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut trusted = false;
    Config::change(|config| trusted = trust_phone(config, phone, fingerprint, alias, now))?;
    Ok(trusted)
}

/// The paired phone `phone` trusted in `config` by the certificate of `fingerprint` it told (under `alias`, `now`, see
/// `phone_trusted`): whether it was. Not where that is not a certificate's fingerprint, nor where it is another paired
/// phone's (what is sent to that phone and held would be held for this one: a phone tells what it receives by, it
/// cannot prove it).
pub fn trust_phone(config: &mut Config, phone: &str, fingerprint: &str, alias: &str, now: u64) -> bool {
    if fingerprint.len() != 64 || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    let fingerprint = fingerprint.to_ascii_uppercase();
    let others = config.nearby.trusted.iter().filter(|trusted| trusted.fingerprint.eq_ignore_ascii_case(&fingerprint)).filter_map(|trusted| trusted.phone.as_deref());
    if others.filter(|other| *other != phone).any(|other| config.phones.iter().any(|paired| paired.id == other)) {
        return false;
    }
    let alias = super::shown_name(alias);
    let trusted = &mut config.nearby.trusted;
    // (One phone, one certificate: what it told before goes. Told again, it is trusted since it first was, and last
    // sent when it did.)
    let (last, since) = trusted.iter().find(|trusted| trusted.phone.as_deref() == Some(phone) && trusted.fingerprint.eq_ignore_ascii_case(&fingerprint)).map_or((0, now), |was| (was.last, was.since));
    trusted.retain(|trusted| trusted.phone.as_deref() != Some(phone) && !trusted.fingerprint.eq_ignore_ascii_case(&fingerprint));
    trusted.push(super::Trusted { fingerprint, alias, kind: Some("mobile".into()), last, since, phone: Some(phone.to_string()), glance: true, later: Default::default() });
    true
}

/// The page of phone `phone` (named `name`) asked how this PC is, from `address`: it may be sent to while it is open
/// (the devices told anew as it opens). What it is offered meanwhile (see `page::offered_to`).
pub fn page_asked(phone: &str, name: &str, address: std::net::IpAddr) -> Option<serde_json::Value> {
    let running = RUNNING.get()?;
    if running.receiver.pages.seen(phone, name, address) {
        running.receiver.tell_devices();
    }
    running.receiver.pages.offered_to(phone)
}

/// What is held for the app of `phone` to take (see `page::Pages::waited_for`), waited for up to `most`: as long,
/// where nearby transfer does not run (the app asks again as it is answered).
pub fn held_for(phone: &str, most: Duration) -> Option<serde_json::Value> {
    match RUNNING.get() {
        Some(running) => running.receiver.pages.waited_for(phone, most),
        None => {
            std::thread::sleep(most);
            None
        }
    }
}

/// A piece of what this PC sends the page of `phone` (see `page::Pages::piece_of`).
pub fn piece_for_page(phone: &str, job: u64, at: usize, from: u64) -> Result<Vec<u8>, super::Refused> {
    RUNNING.get().ok_or((404, "no such sending"))?.receiver.pages.piece_of(phone, job, at, from)
}

/// What this PC sends the page of `phone`, all of it there (see `page::Pages::done`).
pub fn page_done(phone: &str, job: u64) -> Result<(), super::Refused> {
    RUNNING.get().map_or(Ok(()), |running| running.receiver.pages.done(phone, job))
}

/// What this PC sends the page of `phone`, turned down there.
pub fn page_refused(phone: &str, job: u64) {
    if let Some(running) = RUNNING.get() {
        running.receiver.pages.refused(phone, job);
    }
}

/// What a page sends, as `sender` (see `Receiver::offered_by_page`): refused where nearby transfer does not run.
pub fn from_page(id: &str, sender: super::Sender, files: &[(String, u64, String)], words: Option<String>, direct: bool) -> Result<page::Begun, super::Refused> {
    RUNNING.get().ok_or((403, "not receiving"))?.receiver.offered_by_page(id, sender, files, words, direct)
}

/// A piece of what a page sends (see `Receiver::piece`).
pub fn piece_from_page(session: &str, file: &str, from: &str, at: u64, bytes: &[u8]) -> Result<(), super::Refused> {
    RUNNING.get().ok_or((403, "not receiving"))?.receiver.piece(session, file, from, at, bytes)
}

/// What a page sends, given up by it (see `Receiver::cancelled_by`).
pub fn page_cancelled(session: &str, from: &str, offer: &str) {
    if let Some(running) = RUNNING.get() {
        running.receiver.cancelled_by(session, from, offer);
    }
}

/// What a paired phone is told of nearby transfer: whether it is on, where and as whom this PC receives (its
/// certificate's fingerprint, to be pinned), and the most it takes (`Receiver::limits`: one file, all of one sending;
/// and how many files one sending may hold).
pub fn told_to_phones() -> serde_json::Value {
    let running = RUNNING.get();
    let limits = running.map(|running| running.receiver.limits());
    json!({
        "most_file": limits.map(|(file, _)| file),
        "most_sending": limits.and_then(|(_, sending)| sending),
        "most_files": super::MOST_FILES,
        "on": running.is_some() && kept_of(&Config::load()).on,
        "alias": running.map(|running| running.receiver.me().alias),
        "port": running.and_then(|running| running.receiver.info.port),
        "fingerprint": running.map(|running| running.receiver.info.fingerprint.clone()),
    })
}

/// What nearby transfer is, as Glance's settings show it: whether it receives, whether it runs to send, what this PC
/// is called, its fingerprint, its port (where it runs), the devices trusted, whether others are turned away.
pub fn said(config: &Config) -> serde_json::Value {
    let kept = &kept_of(config);
    let fingerprint = tls::Own::in_folder(&crate::config::folder()).map(|own| own.fingerprint).ok();
    json!({
        "on": kept.on,
        "send": kept.send,
        "name": config.name,
        "fingerprint": fingerprint,
        "port": RUNNING.get().and_then(|running| running.receiver.info.port),
        "trusted": kept.trusted,
        "others_refused": kept.others_refused,
        "added": kept.added,
        "paired": kept.paired,
    })
}

/// `glance-remote nearby [on | off | send on|off | name NAME | forget FINGERPRINT | drop FINGERPRINT | others ask|refuse
/// | most FILE SENDING | paired FINGERPRINT view|files on|off]` (`drop`: a device added by its address no longer kept): what is kept changed as said, then (or with nothing said) said as `said` has it. A name that is none (or
/// nothing at all) names this PC as its computer is.
pub fn asked(words: &[String]) -> std::io::Result<serde_json::Value> {
    let word = |at: usize| words.get(at).map(String::as_str);
    let change = |with: &dyn Fn(&mut Kept)| Config::change(|config| with(&mut config.nearby)).map(|_| ());
    match (word(0), word(1)) {
        (Some("on"), _) => change(&|kept| kept.on = true)?,
        (Some("off"), _) => change(&|kept| kept.on = false)?,
        (Some("send"), Some(how)) => {
            let wanted = how == "on";
            change(&|kept| kept.send = wanted)?
        }
        (Some("name"), name) => {
            let name = name.filter(|name| !name.trim().is_empty()).map(super::shown_name).unwrap_or_else(computer_name);
            Config::change(|config| config.name = name.clone())?;
        }
        (Some("forget"), Some(fingerprint)) => change(&|kept| kept.trusted.retain(|trusted| !trusted.fingerprint.eq_ignore_ascii_case(fingerprint)))?,
        (Some("drop"), Some(fingerprint)) => change(&|kept| kept.added.retain(|added| !added.fingerprint.eq_ignore_ascii_case(fingerprint)))?,
        // (A paired PC's switches: `paired FINGERPRINT view|control|files on|off`.)
        (Some("paired"), Some(fingerprint)) => {
            let on = word(3) == Some("on");
            let which = word(2).unwrap_or_default().to_string();
            change(&|kept| {
                if let Some(paired) = kept.paired.iter_mut().find(|paired| paired.fingerprint.eq_ignore_ascii_case(fingerprint)) {
                    match which.as_str() {
                        "view" => paired.view_me = on,
                        "control" => paired.control_me = on,
                        "files" => paired.files = on,
                        _ => {}
                    }
                }
            })?
        }
        (Some("others"), Some(how)) => {
            let refused = how == "refuse";
            change(&|kept| kept.others_refused = refused)?
        }
        (Some("most"), Some(file)) => {
            let (file, sending) = (file.parse().ok(), word(2).and_then(|sending| sending.parse().ok()));
            change(&|kept| {
                kept.most_file = file;
                kept.most_sending = sending;
            })?
        }
        _ => {}
    }
    Ok(said(&Config::load()))
}

/// This computer's name, as Windows has it.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Phone;

    /// A device a paired phone told of is trusted while that phone is paired, and no longer; one trusted as it sent
    /// stays trusted.
    #[test]
    fn a_phones_certificate_is_trusted_while_it_is_paired() {
        let trusted = |fingerprint: &str, phone: Option<&str>| super::super::Trusted { fingerprint: fingerprint.into(), phone: phone.map(str::to_string), ..Default::default() };
        let mut config = Config::default();
        config.nearby.trusted = vec![trusted("AA", None), trusted("BB", Some("one")), trusted("CC", Some("two")), trusted("DD", Some("offered"))];
        config.nearby.trusted.push(trusted("EE", Some("asked")));
        config.phones = vec![
            Phone { id: "one".into(), device: Some("phone".into()), ..Default::default() },
            Phone { id: "offered".into(), offered_till: Some(u64::MAX), ..Default::default() },
            // (Paired, but what it sends is asked about: see `Phone::files`.)
            Phone { id: "asked".into(), device: Some("other".into()), files: false, ..Default::default() },
        ];
        let kept: Vec<String> = kept_of(&config).trusted.into_iter().map(|trusted| trusted.fingerprint).collect();
        assert_eq!(kept, ["AA", "BB"]);
    }

    /// A start that failed lets go of what waits for it.
    #[test]
    fn what_waits_for_a_start_that_failed_is_let_go() {
        let made = Arc::new(OnceLock::new());
        let unmade = Unmade(made.clone());
        let waiting = std::thread::spawn(move || made.wait().is_none());
        drop(unmade);
        assert!(waiting.join().unwrap());
    }

    /// A paired phone whose files are asked about, its box ticked as it is: its own switch is turned on, so that it is
    /// trusted from then on. Sending alone turns nothing on.
    #[test]
    fn a_phone_trusted_as_it_is_asked_about_has_its_switch_turned_on() {
        let mut config = Config::default();
        config.nearby.trusted = vec![super::super::Trusted { fingerprint: "AA".into(), phone: Some("one".into()), ..Default::default() }];
        config.phones = vec![Phone { id: "one".into(), device: Some("phone".into()), files: false, ..Default::default() }, Phone { id: "two".into(), device: Some("other".into()), files: false, ..Default::default() }];
        let sender = super::super::Sender { alias: "Fold".into(), model: None, kind: None, fingerprint: "AA".into(), verified: true, address: Ipv4Addr::LOCALHOST.into(), glance: true };
        assert!(!kept_of(&config).trusts(&sender));
        change_kept(&mut config, &|kept| kept.sent(&sender));
        assert!(!kept_of(&config).trusts(&sender));
        change_kept(&mut config, &|kept| kept.trust(&sender));
        assert!(kept_of(&config).trusts(&sender));
        assert_eq!(config.phones.iter().map(|phone| phone.files).collect::<Vec<_>>(), [true, false]);
    }

    /// Across networks, a paired PC reaches the nearby channel alone, and that while nearby transfer runs. A paired
    /// phone's app, by the certificate it told, reaches the nearby channel and the phone channel. A phone's browser,
    /// a pairing not taken, a phone's certificate once it is unpaired and anyone else reach nothing.
    #[test]
    fn across_a_paired_pc_reaches_nearby_and_a_phones_app_both() {
        use super::super::across::{NEARBY, PHONE};
        let trusted = |fingerprint: &str, phone: &str| super::super::Trusted { fingerprint: fingerprint.into(), phone: Some(phone.into()), ..Default::default() };
        let mut config = Config::default();
        config.nearby.paired = vec![super::super::Paired { fingerprint: "PC".into(), ..Default::default() }];
        config.nearby.trusted = vec![trusted("APP", "app"), trusted("WEB", "web"), trusted("OFFERED", "offered"), trusted("GONE", "gone")];
        config.phones = vec![
            Phone { id: "app".into(), device: Some("phone".into()), ..Default::default() },
            Phone { id: "web".into(), device: Some("browser".into()), web: true, ..Default::default() },
            Phone { id: "offered".into(), offered_till: Some(u64::MAX), ..Default::default() },
        ];
        let reach = |fingerprint: &str, service: u8, nearby: Option<u16>| allowed_in(&config, fingerprint, service, nearby, 47631);
        assert_eq!(reach("PC", NEARBY, Some(53320)), Some(53320));
        assert_eq!(reach("pc", NEARBY, Some(53320)), Some(53320));
        assert_eq!(reach("PC", PHONE, Some(53320)), None);
        assert_eq!(reach("PC", NEARBY, None), None);
        assert_eq!(reach("APP", NEARBY, Some(53320)), Some(53320));
        assert_eq!(reach("APP", PHONE, None), Some(47631));
        for other in ["WEB", "OFFERED", "GONE", "ELSE"] {
            for service in [NEARBY, PHONE, 3] {
                assert_eq!(reach(other, service, Some(53320)), None, "{other} {service}");
            }
        }
        assert_eq!(reach("APP", 3, Some(53320)), None);
    }

    /// An address is read as typed: IPv4 or IPv6, with a port or not, in brackets or not, spaces around it aside; an
    /// IPv4 address written as IPv6 maps it is that IPv4 address; what is no address, or port 0, is none.
    #[test]
    fn an_address_is_read_as_typed() {
        let read = |typed: &str| parse_address(typed).map(|(ip, port)| (ip.to_string(), port));
        assert_eq!(read("10.21.140.12"), Some(("10.21.140.12".into(), None)));
        assert_eq!(read(" 10.21.140.12:53318 "), Some(("10.21.140.12".into(), Some(53318))));
        assert_eq!(read("2001:da8:215:4a07::1c"), Some(("2001:da8:215:4a07::1c".into(), None)));
        assert_eq!(read("[2001:da8::1]"), Some(("2001:da8::1".into(), None)));
        assert_eq!(read("[2001:da8::1]:53318"), Some(("2001:da8::1".into(), Some(53318))));
        assert_eq!(read("::ffff:10.21.140.12"), Some(("10.21.140.12".into(), None)));
        assert_eq!(read("10.21.140"), None);
        assert_eq!(read("10.21.140.12:0"), None);
        assert_eq!(read("实验室电脑"), None);
        assert_eq!(read(""), None);
    }

    /// A device added is kept at the address it last answered at first, then those it told of, then those known
    /// before, each once and no more than eight; whether that changed is said.
    #[test]
    fn a_device_added_keeps_the_address_it_answered_at_first() {
        let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let mut added = Added { addresses: vec![at("10.0.0.1:53320"), at("[2001:da8::1]:53320")], ..Added::default() };
        assert!(added.reached_at(at("[2001:da8::1]:53320"), &[at("10.0.0.2:53320"), at("10.0.0.1:53320")]));
        assert_eq!(added.addresses, [at("[2001:da8::1]:53320"), at("10.0.0.2:53320"), at("10.0.0.1:53320")]);
        assert!(!added.reached_at(at("[2001:da8::1]:53320"), &[]));
        let many: Vec<SocketAddr> = (1..=20).map(|n| at(&format!("10.0.1.{n}:53320"))).collect();
        added.reached_at(at("10.0.2.1:53320"), &many);
        assert_eq!(added.addresses.len(), 8);
        assert_eq!(added.addresses[0], at("10.0.2.1:53320"));
    }

    /// A PC paired is no longer trusted nor kept as added by its address: it is kept paired, at the address it answered
    /// at first, then those it was added with.
    #[test]
    fn a_pc_paired_takes_the_place_of_its_trust_and_its_addition() {
        let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let mut kept = Kept {
            trusted: vec![super::super::Trusted { fingerprint: "ab".into(), ..Default::default() }, super::super::Trusted { fingerprint: "CD".into(), ..Default::default() }],
            added: vec![Added { fingerprint: "AB".into(), addresses: vec![at("10.0.0.1:53320"), at("10.0.0.2:53320")], ..Added::default() }, Added { fingerprint: "EF".into(), ..Added::default() }],
            ..Kept::default()
        };
        kept.pair("AB", "Desk", &[at("10.0.0.2:53320")], None);
        assert_eq!(kept.trusted.iter().map(|trusted| trusted.fingerprint.as_str()).collect::<Vec<_>>(), ["CD"]);
        assert_eq!(kept.added.iter().map(|added| added.fingerprint.as_str()).collect::<Vec<_>>(), ["EF"]);
        assert_eq!(kept.paired.len(), 1);
        assert_eq!((kept.paired[0].fingerprint.as_str(), kept.paired[0].alias.as_str()), ("AB", "Desk"));
        assert_eq!(kept.paired[0].addresses, [at("10.0.0.2:53320"), at("10.0.0.1:53320")]);
        assert!(kept.paired[0].view_me && kept.paired[0].files);
    }

    /// The PC's name is the one the helper keeps, nearby too.
    #[test]
    fn nearby_is_called_by_the_pcs_name() {
        let mut config = Config::default();
        config.name = "书房".into();
        assert_eq!(kept_of(&config).name, "书房");
    }
}
