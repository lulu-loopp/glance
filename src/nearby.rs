//! Nearby transfer, Glance's side (see `docs/nearby.md`): files sent from devices on the local network by the
//! LocalSend protocol, into the station and recent files, and the station's sent to them.
//!
//! The phone remote's helper (`glance-remote.exe`, running as the user, the one process of Glance's that opens a port)
//! receives and sends. Glance serves the two pipes it tells and is asked by (for this user alone, and only to that
//! helper beside it), asks the user what the helper asks, says what goes on, and takes in what came: each receiving
//! that ended is written down by the helper (a receipt beside its inbox) before Glance is told, and Glance takes in
//! each receipt once, what it took kept before the receipt goes (what the pipe says is only a nudge).

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Deserialize;
use serde_json::json;

/// A device sending, as the helper tells of it: what it said of itself, from where, and whether its fingerprint is its
/// own beyond doubt (it presented the certificate) or only said.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Sender {
    pub alias: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    pub fingerprint: String,
    pub verified: bool,
    pub address: IpAddr,
}

/// A file as a sending offers it: where the sending is words (a message), their first words too.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Offered {
    pub name: String,
    pub size: u64,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub words: Option<String>,
}

impl Offered {
    /// The words of a sending of `files` that is words (one "file", sent as a message), where it is.
    pub fn words_of(files: &[Offered]) -> Option<&str> {
        match files {
            [one] => one.words.as_deref(),
            _ => None,
        }
    }
}

/// A device seen nearby, to be sent to.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Device {
    pub fingerprint: String,
    pub alias: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// It said it is Glance's (a PC's or a phone's), not only LocalSend's.
    #[serde(default)]
    pub glance: bool,
    /// It said it can be paired (a Glance PC: see `pcs`).
    #[serde(default)]
    pub pairs: bool,
}

/// Where other devices reach this PC (see `Told::Me`): the port it receives on, and each network's address, its IPv6
/// one first.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Me {
    pub port: u16,
    pub addresses: Vec<MyAddress>,
}

/// One of this PC's addresses: on which network (as Windows names it), and the address.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MyAddress {
    pub network: String,
    pub address: IpAddr,
}

impl Me {
    /// `address` as another device is to be given it: the port after it where it is neither Glance's own nor
    /// LocalSend's (both are looked for on an address given without one).
    pub fn given(&self, address: IpAddr) -> String {
        said_at(SocketAddr::new(address, self.port))
    }
}

/// An address as it is shown and given: the port after it (an IPv6 address in brackets then) where it is neither
/// Glance's own nor LocalSend's.
pub fn said_at(at: SocketAddr) -> String {
    match (at.ip(), at.port()) {
        (ip, OWN_PORT | LOCALSEND_PORT) => ip.to_string(),
        (_, _) => at.to_string(),
    }
}

/// The ports a device given by its address alone is looked for on (see the helper's `run::PORTS_TRIED`).
const OWN_PORT: u16 = 53320;
const LOCALSEND_PORT: u16 = 53317;

/// How adding a device by its address went, as the helper told (see `add`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Adding {
    /// Added, as the device of `fingerprint`: `known` where it was already (found nearby, or added before).
    Added { fingerprint: String, known: bool },
    NotAnAddress,
    /// Nothing answered there (or the helper was not there to ask).
    Unreachable,
    /// Something answered, but not as a LocalSend device does.
    NotLocalSend,
    /// It is this PC.
    Itself,
}

/// How a sending of this PC's goes.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Sending {
    /// Offered: the device's user is to take it.
    Waiting,
    /// Held for a paired phone this PC did not reach to take, over what it is paired by: it does as its app is opened,
    /// or receives in the background.
    Held,
    #[serde(rename = "sending")]
    Going { done: u64, of: u64 },
    Sent,
    /// Over, `sent` of the `of` things offered taken there: its user did not take the others.
    SentPart { sent: usize, of: usize },
    Refused,
    /// The device is receiving another sending.
    Busy,
    /// It asks for a PIN (given with `pin`), and how many given it turned down so far.
    Pin {
        #[serde(default)]
        tried: u32,
    },
    Cancelled,
    Failed { why: String },
    /// Not begun: the file or folder `name` of what was to be sent could not be read (see `station::send::outgoing`).
    #[serde(skip)]
    Unread { name: String },
}

impl From<crate::station::send::Unread> for Sending {
    fn from(unread: crate::station::send::Unread) -> Sending {
        Sending::Unread { name: unread.0 }
    }
}

impl Sending {
    /// Whether it is over: sent, or not to be.
    pub fn over(&self) -> bool {
        !matches!(self, Sending::Waiting | Sending::Held | Sending::Going { .. } | Sending::Pin { .. })
    }
}

/// What is said of a sending over, `sent` of its `of` things taken.
pub fn sent_part(lang: crate::ui::text::Lang, sent: usize, of: usize) -> String {
    match lang {
        crate::ui::text::Lang::Zh => format!("已发送 {sent} 个，共 {of} 个"),
        crate::ui::text::Lang::En => format!("Sent {sent} of {of}"),
    }
}

/// A sending of this PC's as it was asked for: to which device (its fingerprint, what it calls itself, its kind), and
/// what (the first file's name, how many files, how large all of them are).
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    pub fingerprint: String,
    pub to: String,
    pub kind: Option<String>,
    pub first: String,
    pub files: usize,
    pub bytes: u64,
}

/// What a sending gives the device (see `send`), each with the name the device is told: a file where it is, or words
/// (sent as LocalSend sends text: alone, a message the device shows as words; with files, a text file beside them).
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    File(PathBuf, String),
    Words(String, String),
}

impl Part {
    /// The name the device is told.
    pub fn name(&self) -> &str {
        match self {
            Part::File(_, name) | Part::Words(_, name) => name,
        }
    }

    /// How large it is (bytes): a file as it is now (none where it cannot be read), words as UTF-8.
    fn size(&self) -> Option<u64> {
        match self {
            Part::File(path, _) => std::fs::metadata(path).ok().map(|meta| meta.len()),
            Part::Words(words, _) => Some(words.len() as u64),
        }
    }
}

/// What the helper tells.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Told {
    /// Whether to take what a device not trusted sends (answered with `answer`).
    Ask { id: u64, from: Sender, files: Vec<Offered> },
    /// That asking given up (not answered in time).
    Unasked { id: u64 },
    Coming { session: String, from: Sender, files: Vec<Offered> },
    Progress { session: String, done: u64, of: u64 },
    /// A receiving over (its receipt written: see `receipts`), and why it ended short, where it did.
    Came { session: String, short: Option<String> },
    /// The devices seen lately, and those added by their addresses (found or not).
    Devices {
        devices: Vec<Device>,
        #[serde(default)]
        added: Vec<crate::phone::Added>,
    },
    /// Where other devices reach this PC.
    Me { port: u16, addresses: Vec<MyAddress> },
    /// How adding a device by its address (`job`, see `add`) went.
    Added { job: u64, outcome: Adding },
    Sending { job: u64, state: Sending },
    /// A device found, trusted (what the helper keeps says so now), or why not.
    Trusted { fingerprint: String, why_not: Option<String> },
    /// A PC asks to pair with this one: the digits for the user to compare, allowed or declined (`pcs::answer`).
    PairAsked { id: String, from: crate::pcs::Asker, code: String },
    /// That asking over unanswered.
    PairUnasked { id: String },
    /// How pairing `job` goes (see `pcs::pair`).
    Pairing { job: u64, state: crate::pcs::Pairing },
    /// A paired PC views this one, or none does any longer (see `pcs::watch`).
    Watched { on: bool },
    /// A PC viewed: its hardware and interval, its samples, how viewing it goes, and how it answered its hello (see
    /// `pcs`).
    Machine { pc: String, info: serde_json::Value, interval_ms: u64 },
    Samples { pc: String, samples: Vec<serde_json::Value> },
    Folders { pc: String, folders: serde_json::Value },
    Paged { job: u64, pc: String, answer: Option<serde_json::Value>, why: Option<String> },
    Viewing { pc: String, state: crate::pcs::Viewing },
    Hello {
        pc: String,
        reached: bool,
        view: bool,
        #[serde(default)]
        loads: Option<crate::pcs::Loads>,
        /// Where it was not reached across networks, why (`blocked`: the two networks let no direct connection
        /// through; `unmet`: never met there, it is off or its Glance is too old; else it is off, or a network is
        /// down).
        #[serde(default)]
        why: Option<String>,
    },
    /// A paired PC asks this one's search, quick look, disk organizer or sound (see `pcs::served`): answered with a
    /// `reply` by `until_ms` (ms since 1970 by this PC's clock, which the helper shares), let go of after it.
    Question { id: u64, question: serde_json::Value, until_ms: u64 },
    /// What a paired PC found for search `job` (see `pcs::seek::search`), or why it did not answer.
    Found { job: u64, pc: String, hits: Vec<crate::pcs::seek::Hit>, total: u64, folders: u64 },
    Unsearched { job: u64, pc: String, why: crate::pcs::seek::Unsearched },
    /// What a look at a paired PC's file came to (see `pcs::seek::look`).
    Looked { job: u64, look: Option<serde_json::Value> },
    /// How fetch `job` goes (see `pcs::seek::fetch`).
    Listed { job: u64, total: u64, skipped: u64 },
    Fetching { job: u64, done: u64, of: u64 },
    Fetched { job: u64 },
    Unfetched { job: u64, why: crate::pcs::seek::Unfetched },
    /// What a paired PC's disk organizer shows, or why it did not answer (see `pcs::disk::ask`).
    DiskRead { job: u64, answer: serde_json::Value },
    DiskUnread { job: u64, why: crate::pcs::disk::Unread },
    /// What a paired PC's history shows, or why it did not answer (see `pcs::history::ask`).
    HistoryRead { job: u64, answer: serde_json::Value },
    HistoryUnread { job: u64, why: crate::pcs::disk::Unread },
    /// What plays on a PC viewed and how loud, where it changed, and a control of it answered (see `pcs::playback`).
    Playing { pc: String, playing: serde_json::Value },
    Controlled { job: u64, pc: String, playing: Option<serde_json::Value> },
    /// A paired PC's sound as a sound ask or set answered, or why it did not (see `pcs::sound`).
    SoundRead { job: u64, pc: String, answer: serde_json::Value },
    SoundUnread { job: u64, pc: String, why: crate::pcs::disk::Unread },
}

/// A device's sending the user is asked about.
#[derive(Clone, Debug, PartialEq)]
pub struct Asking {
    pub id: u64,
    pub from: Sender,
    pub files: Vec<Offered>,
}

/// A receiving under way: from whom, what, and how much of it has come.
#[derive(Clone, Debug, PartialEq)]
pub struct Receiving {
    pub session: String,
    pub from: Sender,
    pub files: Vec<Offered>,
    pub done: u64,
    pub of: u64,
}

/// What nearby transfer shows: whether the helper is there to tell, what the user is asked, what comes, the devices
/// seen and those added by their addresses, where other devices reach this PC, the devices being added, and this PC's
/// sendings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub there: bool,
    pub asks: Vec<Asking>,
    pub receiving: Option<Receiving>,
    pub devices: Vec<Device>,
    pub added: Vec<crate::phone::Added>,
    /// Where other devices reach this PC, once the helper told.
    pub me: Option<Me>,
    /// The devices being added by their addresses (see `add`), by job: none till the helper tells how it went.
    pub adding: HashMap<u64, Option<Adding>>,
    pub sendings: HashMap<u64, Sending>,
    /// What each sending sends, to whom.
    pub outgoing: HashMap<u64, Outgoing>,
    /// The devices found that are being trusted (see `trust`), by their fingerprints: none while the helper reaches
    /// one, and why not where it could not be.
    pub trusting: HashMap<String, Option<String>>,
    /// The pairings PCs ask of this one, to be answered (see `pcs`), and those this PC asks for, by job.
    pub pair_asks: Vec<crate::pcs::PairAsked>,
    pub pairings: HashMap<u64, crate::pcs::Pairing>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
static TOLD: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// Where the helper is told, while it is there.
static DOWN: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// The most one line the helper tells may be (bytes): an offer of many files.
const MOST: u64 = 8 << 20;
/// The most files one receipt may hold, and the longest name or alias kept of what it says.
const MOST_FILES: usize = 10_000;
const MOST_NAME: usize = 1_000;
/// The most words a receipt may hold (UTF-8 bytes: as much as the helper takes in a sending's offer).
const MOST_WORDS: usize = 8 << 20;

/// What nearby transfer shows now.
pub fn shown() -> Shown {
    SHOWN.lock().unwrap().clone().unwrap_or_default()
}

/// For pictures: the devices nearby as if the helper had found these.
#[cfg(all(test, feature = "studio"))]
pub fn pretend_devices(devices: Vec<Device>) {
    change(|shown| shown.devices = devices);
}

/// For pictures: where other devices reach this PC, and the devices added by their addresses, as if the helper had
/// told these.
#[cfg(all(test, feature = "studio"))]
pub fn pretend_addresses(me: Option<Me>, added: Vec<crate::phone::Added>) {
    change(|shown| (shown.me, shown.added) = (me, added));
}

/// For pictures: this PC's sendings as if the helper had told these.
#[cfg(all(test, feature = "studio"))]
pub fn pretend_sendings(sendings: HashMap<u64, Sending>) {
    change(|shown| shown.sendings = sendings);
}

pub(crate) fn change(act: impl FnOnce(&mut Shown)) {
    act(SHOWN.lock().unwrap().get_or_insert_with(Shown::default));
    told();
}

/// Whoever shows what nearby transfer (or a PC viewed, see `pcs`) shows told it changed.
pub(crate) fn told() {
    if let Some(told) = TOLD.get() {
        told();
    }
}

/// Serves the helper's pipes on a thread of its own, and takes in what came while Glance was not there; `told` is
/// called whenever what it shows changed.
pub fn start(told: impl Fn() + Send + Sync + 'static) {
    if TOLD.set(Box::new(told)).is_err() {
        return;
    }
    crate::station::run::ask(crate::station::run::Ask::Arrivals(None));
    std::thread::Builder::new().name("glance: nearby".into()).spawn(serve).expect("a thread started");
    std::thread::Builder::new().name("glance: nearby let go".into()).spawn(sending_let_go).expect("a thread started");
}

/// The answer to what the helper asked (`id`): whether to take it, and whether to take what that device sends from
/// now on without asking.
pub fn answer(id: u64, take: bool, trust: bool) {
    change(|shown| shown.asks.retain(|asking| asking.id != id));
    command(&json!({ "kind": "answer", "id": id, "take": take, "trust": trust }));
}

/// The device at `address` (an IP address as typed, with a port or not) added, as adding `job` (see `job`): reached
/// there, it is kept by the helper and listed among the devices this PC may send to (see `targets`), told how it went
/// in what is shown (`Shown::adding`). The helper not there to be asked, nothing answered.
pub fn add(job: u64, address: &str) {
    change(|shown| {
        shown.adding.insert(job, None);
    });
    if !command(&json!({ "kind": "add", "job": job, "address": address })) {
        change(|shown| {
            shown.adding.insert(job, Some(Adding::Unreachable));
        });
    }
}

/// How adding `job` went no longer shown, and, where it is still being tried, given up: the helper keeps nothing of
/// it and tells no device of this PC.
pub fn forget_adding(job: u64) {
    let mut going = false;
    change(|shown| going = shown.adding.remove(&job).is_some_and(|outcome| outcome.is_none()));
    if going {
        cancel(job);
    }
}

/// A device this PC may send to: its fingerprint, what it calls itself (a paired phone not found, what it was paired
/// as; nothing said, empty), its kind and model (as LocalSend says them), whether it is paired with this PC (a phone,
/// or a PC: see `paired_pc`),
/// whether it is Glance's, whether it is found nearby now (see `reachable`), and where it was added by its address,
/// the address it last answered at.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub fingerprint: String,
    pub name: String,
    pub kind: Option<String>,
    pub model: Option<String>,
    pub paired: bool,
    pub glance: bool,
    pub found: bool,
    pub added: Option<SocketAddr>,
}

impl Target {
    /// Whether it may be sent to now: found nearby, a phone paired (what this PC does not reach it with is held for its
    /// app to take, over what it is paired by), or a PC paired (reached at the addresses it is kept with, or across
    /// networks). A device added by its address not found is not answering.
    pub fn reachable(&self) -> bool {
        self.found || self.paired
    }

    /// Whether it is a PC paired with this one, not a phone.
    pub fn paired_pc(&self) -> bool {
        self.paired && self.kind.as_deref() != Some("mobile")
    }
}

/// The devices this PC may send to, as `devices` are found nearby: the phones paired (`phones`), each by the
/// certificate it told (`trusted`), found or not, a browser paired by the remote's page while it is open (the helper
/// lists it among the devices, see `web_page`); then the PCs paired (`paired`), found or not, in their order; then the
/// others found, Glance's first, by name; then the devices added
/// by their addresses (`added`) not found, as they were added. A device added that is found is listed where it is
/// found, its address said.
pub fn targets(devices: &[Device], phones: &[crate::phone::Phone], trusted: &[crate::phone::Trusted], paired: &[crate::pcs::Paired], added: &[crate::phone::Added]) -> Vec<Target> {
    let added_at = |fingerprint: &str| added.iter().find(|added| added.fingerprint.eq_ignore_ascii_case(fingerprint)).and_then(|added| added.addresses.first().copied());
    let found_of = |fingerprint: &str| devices.iter().find(|device| device.fingerprint.eq_ignore_ascii_case(fingerprint));
    let model = |device: Option<&Device>| device.and_then(|device| device.model.clone()).filter(|model| !model.trim().is_empty());
    let mut targets: Vec<Target> = Vec::new();
    for phone in phones {
        let (fingerprint, said) = if phone.web {
            let page = format!("{WEB_PAGE}{}", phone.id);
            if found_of(&page).is_none() {
                continue;
            }
            (page, String::new())
        } else {
            let Some(trusted) = trusted.iter().find(|trusted| trusted.phone.as_deref() == Some(phone.id.as_str())) else { continue };
            (trusted.fingerprint.clone(), trusted.alias.clone())
        };
        let found = found_of(&fingerprint);
        // (The name it goes by nearby: as it is found, else as it last said it. The one it was paired by is its
        // model, as the app pairs, only where it said none.)
        let name = [found.map(|device| device.alias.clone()).unwrap_or_default(), said].into_iter().find(|alias| !alias.trim().is_empty()).unwrap_or_else(|| phone.name.clone());
        let added = added_at(&fingerprint);
        targets.push(Target { fingerprint, name, kind: Some("mobile".into()), model: model(found), paired: true, glance: true, found: found.is_some(), added });
    }
    for pc in paired {
        let found = found_of(&pc.fingerprint);
        let name = found.map(|device| device.alias.clone()).filter(|alias| !alias.trim().is_empty()).unwrap_or_else(|| pc.alias.clone());
        targets.push(Target { fingerprint: pc.fingerprint.clone(), name, kind: Some("desktop".into()), model: model(found), paired: true, glance: true, found: found.is_some(), added: added_at(&pc.fingerprint) });
    }
    let mut others: Vec<&Device> = devices.iter().filter(|device| !targets.iter().any(|target| target.fingerprint.eq_ignore_ascii_case(&device.fingerprint))).collect();
    others.sort_by_key(|device| (!device.glance, device.alias.to_lowercase()));
    targets.extend(others.into_iter().map(|device| Target { fingerprint: device.fingerprint.clone(), name: device.alias.clone(), kind: device.kind.clone(), model: model(Some(device)), paired: false, glance: device.glance, found: true, added: added_at(&device.fingerprint) }));
    let away: Vec<Target> = added
        .iter()
        .filter(|added| !targets.iter().any(|target| target.fingerprint.eq_ignore_ascii_case(&added.fingerprint)))
        .map(|added| Target { fingerprint: added.fingerprint.clone(), name: added.alias.clone(), kind: added.kind.clone(), model: added.model.clone().filter(|model| !model.trim().is_empty()), paired: false, glance: added.glance, found: false, added: added.addresses.first().copied() })
        .collect();
    targets.extend(away);
    targets
}

/// What the fingerprint of a paired phone's open page begins with, as the helper lists it among the devices (a page
/// has no certificate: it is known by its phone's id after this).
const WEB_PAGE: &str = "web:";

/// Whether the device known by `fingerprint` is a paired phone's page (see `WEB_PAGE`): no device found nearby, nor
/// one to be trusted, but a phone listed as paired.
pub fn web_page(fingerprint: &str) -> bool {
    fingerprint.starts_with(WEB_PAGE)
}

/// The devices this PC may send to now (see `targets`): the phones and PCs paired and the certificates trusted as the helper
/// keeps them, the devices as they are found.
pub fn targets_now() -> Vec<Target> {
    let shown = shown();
    targets(&shown.devices, &crate::phone::phones(), &crate::phone::trusted_kept(), &crate::pcs::listed(), &shown.added)
}

/// What is offered to drop onto (see `station::send::tick`): the devices found nearby, then the phones paired
/// (`phones`, see `paired_phones`) that are not found (what is sent to one is held for its app to take, as from a
/// menu's "发送到"), then the PCs paired that are not found and are reached all the same (at an address kept, or across
/// networks: see `pcs::answers`).
pub fn droppable(shown: &Shown, phones: &[Device]) -> Vec<Device> {
    droppable_of(&shown.devices, phones, &crate::pcs::listed(), |pc| crate::pcs::answers(pc))
}

fn droppable_of(devices: &[Device], phones: &[Device], paired: &[crate::pcs::Paired], reached: impl Fn(&str) -> bool) -> Vec<Device> {
    let away = |fingerprint: &str| !devices.iter().any(|device| device.fingerprint.eq_ignore_ascii_case(fingerprint));
    let phones = phones.iter().filter(|phone| away(&phone.fingerprint)).cloned();
    let pcs = paired.iter().filter(|pc| away(&pc.fingerprint) && reached(&pc.fingerprint)).map(Device::from);
    devices.iter().cloned().chain(phones).chain(pcs).collect()
}

/// The phones paired whose app may be sent to whether they are found nearby or not (see `targets`), read from where the
/// helper keeps them.
pub fn paired_phones() -> Vec<Device> {
    targets(&[], &crate::phone::phones(), &crate::phone::trusted_kept(), &[], &[]).into_iter().map(Device::from).collect()
}

/// The device of `fingerprint`, found nearby or one this PC may send to all the same (a phone or a PC paired), to say
/// how a sending to it goes.
pub fn sendable(fingerprint: &str) -> Option<Device> {
    let found = shown().devices.into_iter().find(|device| device.fingerprint.eq_ignore_ascii_case(fingerprint));
    found.or_else(|| targets_now().into_iter().find(|target| target.fingerprint.eq_ignore_ascii_case(fingerprint)).map(Device::from))
}

impl From<Target> for Device {
    fn from(target: Target) -> Device {
        let pairs = target.paired_pc();
        Device { fingerprint: target.fingerprint, alias: target.name, model: target.model, kind: target.kind, glance: target.glance, pairs }
    }
}

impl From<&crate::pcs::Paired> for Device {
    fn from(pc: &crate::pcs::Paired) -> Device {
        Device { fingerprint: pc.fingerprint.clone(), alias: pc.alias.clone(), model: None, kind: Some("desktop".into()), glance: true, pairs: true }
    }
}

/// The devices a sending of this PC's goes to now, by their fingerprints (as `shown` says).
pub fn sending_to(shown: &Shown) -> Vec<String> {
    shown.outgoing.iter().filter(|(job, _)| shown.sendings.get(job).is_none_or(|state| !state.over())).map(|(_, outgoing)| outgoing.fingerprint.clone()).collect()
}

/// A number for a sending of this PC's, none other's: of this run's either. The helper and a phone keep a sending by its
/// number past this Glance's end (one held for a phone, what came of one), so the numbers are counted on from one drawn
/// at random as the first is wanted (see `first_job`), not from 1 again.
pub fn job() -> u64 {
    static NEXT: std::sync::OnceLock<std::sync::atomic::AtomicU64> = std::sync::OnceLock::new();
    NEXT.get_or_init(|| std::sync::atomic::AtomicU64::new(first_job())).fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Where a run's sendings are numbered from: drawn from the system's random numbers, below 2^52 (so its numbers stay
/// whole in the JavaScript number a page reads them as, 2^53). Two runs' numbers meet by a chance of about one in 2^52
/// for each sending.
fn first_job() -> u64 {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 8];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().expect("the system's random numbers");
    u64::from_le_bytes(bytes) >> 12
}

/// `files` (each a file where it is or words, and the name the device is told: see `Part`) sent to the device `to`
/// (its fingerprint), as sending `job` (see `job`). Nothing to send, or the helper not there to be asked, it failed at
/// once. The station is told as it is over (see `station::run::Ask::Sent`).
pub fn send(job: u64, to: &str, files: &[Part]) {
    if files.is_empty() {
        sending(job, Sending::Failed { why: "nothing to send".into() });
        return;
    }
    let bytes = files.iter().filter_map(Part::size).sum();
    let first = files[0].name().rsplit('/').next().unwrap_or_default().to_string();
    // (What it is called and what it is, as it is listed: a paired phone not found, as it was paired.)
    let target = targets_now().into_iter().find(|target| target.fingerprint.eq_ignore_ascii_case(to));
    let (alias, kind) = target.map_or_else(|| (String::new(), None), |target| (target.name, target.kind));
    // (Cancelled while its files were told apart: the helper is told nothing of it.)
    let mut unsent = UNSENT.lock().unwrap();
    if unsent.remove(&job) {
        // (What was written for it meanwhile goes.)
        crate::station::run::ask(crate::station::run::Ask::Sent(job));
        return;
    }
    change(|shown| {
        shown.outgoing.insert(job, Outgoing { fingerprint: to.to_string(), to: alias, kind, first, files: files.len(), bytes });
        shown.sendings.insert(job, Sending::Waiting);
    });
    if !command(&send_line(job, to, files)) {
        sending(job, Sending::Failed { why: "the helper is not there".into() });
    }
}

/// What `given` is sent to the device `to` as sending `job` (see `send`), told apart first (a folder's files are listed one
/// by one, on a drive slow to answer perhaps: called on a thread of its own). Not begun, where something of it could not be
/// read.
pub fn send_given(job: u64, to: &str, given: &[crate::station::clipboard::Content]) {
    match crate::station::send::outgoing(given, &crate::station::send::folder_of(job)) {
        Ok(files) => send(job, to, &files),
        // (Cancelled meanwhile, it is that still.)
        Err(unread) if !UNSENT.lock().unwrap().remove(&job) => sending(job, unread.into()),
        Err(_) => crate::station::run::ask(crate::station::run::Ask::Sent(job)),
    }
}

/// The sendings cancelled before the helper was told of them, not to be. Held while it is told of a sending, or to cancel
/// one: which of the two came first is the same to both.
static UNSENT: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

/// What the helper is told to send `files` to `to` as sending `job` (see `send`).
fn send_line(job: u64, to: &str, files: &[Part]) -> serde_json::Value {
    let files: Vec<serde_json::Value> = files
        .iter()
        .map(|part| match part {
            Part::File(path, name) => json!({ "path": path, "name": name }),
            Part::Words(words, name) => json!({ "words": words, "name": name }),
        })
        .collect();
    json!({ "kind": "send", "job": job, "to": to, "files": files })
}

/// Sending `job` no longer shown (over, and shown so long enough).
pub fn forget(job: u64) {
    change(|shown| {
        shown.sendings.remove(&job);
        shown.outgoing.remove(&job);
    });
}

/// The sendings nothing shows any more though they are not over (see `leave`).
static LEFT: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

/// Sending `job` no longer shown, over or not: over, forgotten now, else as soon as it is.
pub fn leave(job: u64) {
    let mut left = LEFT.lock().unwrap();
    if shown().sendings.get(&job).is_some_and(|state| !state.over()) {
        left.insert(job);
    } else {
        drop(left);
        forget(job);
    }
}

/// The sending held for the phone `to` to take that nothing shows any more (see `leave`), where there is one: shown
/// again by who asks, and its to forget or leave.
pub fn take_up(shown: &Shown, to: &str) -> Option<u64> {
    let mut left = LEFT.lock().unwrap();
    let job = left.iter().copied().find(|job| shown.sendings.get(job) == Some(&Sending::Held) && shown.outgoing.get(job).is_some_and(|outgoing| outgoing.fingerprint.eq_ignore_ascii_case(to)))?;
    left.remove(&job);
    Some(job)
}

/// Sending `job` goes as `state`: shown so, and the station told where it is over.
fn sending(job: u64, state: Sending) {
    let over = state.over();
    let mut left = LEFT.lock().unwrap();
    let unseen = over && left.remove(&job);
    change(|shown| {
        if unseen {
            shown.sendings.remove(&job);
            shown.outgoing.remove(&job);
        } else {
            shown.sendings.insert(job, state);
        }
    });
    drop(left);
    if over {
        crate::station::run::ask(crate::station::run::Ask::Sent(job));
    }
}

/// Sending `job` cancelled (the helper tells it is, as it ends).
pub fn cancel(job: u64) -> bool {
    let mut unsent = UNSENT.lock().unwrap();
    if !shown().sendings.contains_key(&job) {
        unsent.insert(job);
        sending(job, Sending::Cancelled);
        return true;
    }
    command(&json!({ "kind": "cancel", "job": job }))
}

/// The PIN the device of sending `job` asked for, given: offered again with it (the helper tells how that goes).
pub fn pin(job: u64, pin: &str) -> bool {
    command(&json!({ "kind": "pin", "job": job, "pin": pin }))
}

/// The station's room for what comes (bytes, see `shelf::Shelf::room`): as last wanted, and as last told the helper.
static ROOM: Mutex<(Option<u64>, Option<u64>)> = Mutex::new((None, None));
/// Held while the helper is told it (once at a time: the latest wanted told last).
static TELLING_ROOM: Mutex<()> = Mutex::new(());

/// The most a sending to this PC may be, `bytes` (what the station has room for), told to the helper where it was told
/// otherwise (on a thread of its own: the helper is a program run, see `phone::nearby_most`). An offer larger is
/// refused up front.
pub fn room(bytes: u64) {
    {
        let mut room = ROOM.lock().unwrap();
        if room.0 == Some(bytes) {
            return;
        }
        room.0 = Some(bytes);
    }
    std::thread::spawn(|| {
        let _one = TELLING_ROOM.lock().unwrap();
        let (wanted, told) = *ROOM.lock().unwrap();
        if let Some(wanted) = wanted.filter(|wanted| told != Some(*wanted)) {
            if crate::phone::nearby_most(wanted) {
                ROOM.lock().unwrap().1 = Some(wanted);
            }
        }
    });
}

/// The device found nearby by `fingerprint` trusted, once the helper has reached it and it proved it holds that
/// certificate (how that goes: `Shown::trusting`). Whether the helper was there to be told.
pub fn trust(fingerprint: &str) -> bool {
    change(|shown| {
        shown.trusting.insert(fingerprint.to_string(), None);
    });
    let told = command(&json!({ "kind": "trust", "fingerprint": fingerprint }));
    if !told {
        change(|shown| {
            shown.trusting.insert(fingerprint.to_string(), Some("the helper is not there".into()));
        });
    }
    told
}

/// How long the helper is kept running to send after sending was last wanted (see `want_to_send`), and how often that
/// is looked at.
const SENDING_KEPT: std::time::Duration = std::time::Duration::from_secs(60);
const SENDING_LOOKED_AT: std::time::Duration = std::time::Duration::from_secs(5);
/// After the helper could not be run to send, how long till it is tried again (while still wanted).
const SENDING_TRIED_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// When sending was last wanted (see `want_to_send`), and whether a thread keeps the helper running for it.
static SENDING_WANTED: Mutex<(Option<std::time::Instant>, bool)> = Mutex::new((None, false));

/// Sending to devices nearby wanted now (where it can be chosen: the settings' sending pane shows, say): this PC found
/// by them and they by it while receiving is off too. The helper is run for it (see `phone::turn_sending`, through the
/// sensors: the firewall wants their rights) while it is wanted, and let go a while after it last was, no sending of
/// this PC's under way then.
pub fn want_to_send() {
    let mut wanted = SENDING_WANTED.lock().unwrap();
    wanted.0 = Some(std::time::Instant::now());
    if wanted.1 {
        return;
    }
    wanted.1 = true;
    std::thread::Builder::new().name("glance: nearby sending".into()).spawn(keep_sending).expect("a thread started");
}

/// Keeps the helper running to send while that is wanted (see `want_to_send`): run for it where it runs for nothing
/// that finds devices (receiving off), and let go once it is wanted no longer, the thread ending with it.
fn keep_sending() {
    use crate::link::Switch;
    // (Whether the helper runs is asked of Task Scheduler.)
    let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
    let mut tried: Option<std::time::Instant> = None;
    loop {
        let wanted = |at: Option<std::time::Instant>| at.is_some_and(|at| at.elapsed() < SENDING_KEPT) || shown().sendings.values().any(|state| !state.over());
        if !wanted(SENDING_WANTED.lock().unwrap().0) {
            if crate::phone::sending_on() {
                crate::source::switch(Switch::NearbySend, false);
            }
            // (Wanted again meanwhile: kept, by this thread still.)
            let mut held = SENDING_WANTED.lock().unwrap();
            if !wanted(held.0) {
                held.1 = false;
                return;
            }
            continue;
        }
        let runs = crate::phone::nearby_on() || crate::phone::sending_on();
        if !runs && tried.is_none_or(|at| at.elapsed() >= SENDING_TRIED_AGAIN) {
            tried = Some(std::time::Instant::now());
            crate::source::switch(Switch::NearbySend, true);
        }
        std::thread::sleep(SENDING_LOOKED_AT);
    }
}

/// The helper no longer run to send where it was left so (Glance ended while sending was wanted): as Glance starts,
/// nothing wants it yet. (Through the sensors, once they are reached: their rights close the firewall.)
fn sending_let_go() {
    let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
    if !crate::phone::sending_on() {
        return;
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !crate::source::linked() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    if !SENDING_WANTED.lock().unwrap().1 {
        crate::source::switch(crate::link::Switch::NearbySend, false);
    }
}

/// This PC announced to the devices nearby, and which they are said again (the devices are about to be shown).
pub fn announce() -> bool {
    command(&json!({ "kind": "announce" }))
}

/// The helper as if it were there, for a test: what is told it written to nothing, till what this gives is dropped.
#[cfg(test)]
pub(crate) fn pretend_down() -> PretendedDown {
    *DOWN.lock().unwrap() = Some(std::fs::OpenOptions::new().write(true).open("NUL").expect("NUL"));
    PretendedDown
}

#[cfg(test)]
pub(crate) struct PretendedDown;

#[cfg(test)]
impl Drop for PretendedDown {
    fn drop(&mut self) {
        *DOWN.lock().unwrap() = None;
    }
}

/// Writes `line` to the helper, if it is there.
pub(crate) fn command(line: &serde_json::Value) -> bool {
    let mut down = DOWN.lock().unwrap();
    let Some(pipe) = down.as_mut() else { return false };
    // (In one write: written as it is put into words, each word and number of it would be a write to the pipe of its own.)
    let written = pipe.write_all(format!("{line}\n").as_bytes());
    if written.is_err() {
        *down = None;
    }
    written.is_ok()
}

/// What the helper told, as it is shown or done.
fn heard(told: Told) {
    match told {
        Told::Ask { id, from, files } => change(|shown| shown.asks.push(Asking { id, from, files })),
        Told::Unasked { id } => change(|shown| shown.asks.retain(|asking| asking.id != id)),
        // (What comes is shown on the station, by its thread: see `station::run::Shown::receiving`.)
        Told::Coming { session, from, files } => {
            let of = files.iter().map(|file| file.size).sum();
            change(|shown| shown.receiving = Some(Receiving { session, from, files, done: 0, of }));
            crate::station::run::ask(crate::station::run::Ask::Receiving(shown().receiving));
        }
        Told::Progress { session, done, of } => {
            change(|shown| {
                if let Some(receiving) = shown.receiving.as_mut().filter(|receiving| receiving.session == session) {
                    (receiving.done, receiving.of) = (done, of);
                }
            });
            crate::station::run::ask(crate::station::run::Ask::Receiving(shown().receiving));
        }
        Told::Came { session, short } => {
            if let Some(why) = short {
                crate::journal::note(format!("nearby: a receiving ended short ({why})"));
            }
            change(|shown| {
                if shown.receiving.as_ref().is_some_and(|receiving| receiving.session == session) {
                    shown.receiving = None;
                }
            });
            crate::station::run::ask(crate::station::run::Ask::Arrivals(Some(session)));
        }
        Told::Devices { devices, added } => {
            change(|shown| (shown.devices, shown.added) = (devices, added));
            crate::phone::follow_pcs();
        }
        Told::Me { port, addresses } => change(|shown| shown.me = Some(Me { port, addresses })),
        Told::Added { job, outcome } => change(|shown| {
            // (Given up meanwhile: not shown.)
            if let Some(adding) = shown.adding.get_mut(&job) {
                *adding = Some(outcome);
            }
        }),
        Told::Sending { job, state } => sending(job, state),
        // (Trusted, it is gone from those being trusted: the settings read what the helper keeps again as it changes.)
        Told::Trusted { fingerprint, why_not } => change(|shown| match why_not {
            Some(why) => {
                shown.trusting.insert(fingerprint, Some(why));
            }
            None => {
                shown.trusting.remove(&fingerprint);
            }
        }),
        Told::PairAsked { id, from, code } => change(|shown| {
            shown.pair_asks.retain(|asked| asked.id != id);
            shown.pair_asks.push(crate::pcs::PairAsked { id, from, code });
        }),
        Told::PairUnasked { id } => change(|shown| shown.pair_asks.retain(|asked| asked.id != id)),
        // (Given up here meanwhile: not shown.)
        Told::Pairing { job, state } => change(|shown| {
            if let Some(going) = shown.pairings.get_mut(&job) {
                *going = state;
            }
        }),
        Told::Watched { on } => crate::pcs::watch(on),
        Told::Machine { pc, info, interval_ms } => crate::pcs::machine_told(&pc, info, interval_ms),
        Told::Samples { pc, samples } => crate::pcs::samples_told(&pc, samples),
        Told::Folders { pc, folders } => crate::pcs::folders_told(&pc, folders),
        Told::Paged { job, pc, answer, why } => crate::pcs::page::answered(job, &pc, answer.ok_or_else(|| crate::pcs::page::Why::said(why.as_deref()))),
        Told::Viewing { pc, state } => crate::pcs::viewing_told(&pc, state),
        Told::Hello { pc, reached, view, loads, why } => crate::pcs::hello_told(&pc, crate::pcs::Hello { reached, view, loads, blocked: !reached && why.as_deref() == Some("blocked"), unmet: !reached && why.as_deref() == Some("unmet") }),
        Told::Question { id, question, until_ms } => crate::pcs::served::asked(id, question, std::time::Duration::from_millis(until_ms.saturating_sub(crate::pcs::served::now_ms()))),
        Told::Found { job, pc, hits, total, folders } => crate::pcs::seek::answered(job, &pc, crate::pcs::seek::Answer::Found { hits, total, folders }),
        Told::Unsearched { job, pc, why } => crate::pcs::seek::answered(job, &pc, crate::pcs::seek::Answer::Unsearched(why)),
        Told::Looked { job, look } => crate::pcs::seek::looked(job, look),
        Told::Listed { job, total, skipped } => crate::pcs::seek::listed(job, total, skipped),
        Told::Fetching { job, done, of } => crate::pcs::seek::fetching(job, done, of),
        Told::Fetched { job } => crate::pcs::seek::came(job),
        Told::Unfetched { job, why } => crate::pcs::seek::failed(job, why),
        Told::DiskRead { job, answer } => crate::pcs::disk::answered(job, Ok(answer)),
        Told::DiskUnread { job, why } => crate::pcs::disk::answered(job, Err(why)),
        Told::HistoryRead { job, answer } => crate::pcs::history::answered(job, Ok(answer)),
        Told::HistoryUnread { job, why } => crate::pcs::history::answered(job, Err(why)),
        Told::Playing { pc, playing } => crate::pcs::playback::told(&pc, playing),
        Told::Controlled { job, pc, playing } => crate::pcs::playback::controlled(job, &pc, playing),
        Told::SoundRead { job, pc, answer } => crate::pcs::sound::answered(job, &pc, Ok(answer)),
        Told::SoundUnread { job, pc, why } => crate::pcs::sound::answered(job, &pc, Err(why)),
    }
}

// ---- The pipes ----

/// The pipes' names, this user's: the one the helper tells by, and the one it is told by (as it names them). A test's
/// are its own, so that it never meets the Glance running.
fn names() -> Option<(String, String)> {
    let sid = crate::elevation::user_sid()?;
    let test = if cfg!(test) { format!(".test{}", std::process::id()) } else { String::new() };
    Some((format!(r"\\.\pipe\dev.weiyi.glance.nearby.{sid}{test}.up"), format!(r"\\.\pipe\dev.weiyi.glance.nearby.{sid}{test}.down")))
}

/// Glance's ends of the two pipes: made for this user alone (and the system), the first of their names (nothing else
/// made them first), open to ordinary processes, reached from this PC only.
fn made() -> Option<(windows::Win32::Foundation::HANDLE, windows::Win32::Foundation::HANDLE)> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL, INVALID_HANDLE_VALUE};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND};
    use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
    let (up, down) = names()?;
    let sid = crate::elevation::user_sid()?;
    // The system all; the user (and whoever owns the pipes, which may not change who may use them), ordinary (medium
    // integrity) processes too, only reading and writing data (FILE_GENERIC_READ | FILE_WRITE_DATA: no further
    // instance of a pipe made).
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;0x0012008B;;;OW)(A;;0x0012008B;;;{sid})S:(ML;;NW;;;ME)"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut descriptor, None) }.ok()?;
    let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: false.into() };
    let make = |name: &str, access| unsafe {
        CreateNamedPipeW(&HSTRING::from(name), access | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 1 << 16, 1 << 20, 0, Some(&attributes))
    };
    let (up, down) = (make(&up, PIPE_ACCESS_INBOUND), make(&down, PIPE_ACCESS_OUTBOUND));
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    if up == INVALID_HANDLE_VALUE || down == INVALID_HANDLE_VALUE {
        unsafe {
            let _ = CloseHandle(up);
            let _ = CloseHandle(down);
        }
        return None;
    }
    Some((up, down))
}

/// Serves the helper, as it comes and goes: what it tells heard, what it is told written.
fn serve() {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE};
    use windows::Win32::System::Pipes::{DisconnectNamedPipe, GetNamedPipeClientProcessId};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let Some((up, down)) = made() else {
        crate::journal::note("nearby: its pipes could not be made (another Glance has them?); nearby transfer is not shown");
        return;
    };
    // (The same reason not noted again each time the helper comes.)
    let mut noted = None;
    loop {
        // (The helper opens the one and at once the other: the other not opened soon after the one, both are let go
        // of, so that the one is free for the helper to open again.)
        let connected = opened(up) && opened_within(down, WHOLE_WITHIN);
        // Believed only from the helper beside this Glance, one process at both ends.
        let (mut one, mut other) = (0u32, 0u32);
        let why = if !connected {
            Some("it did not come whole".to_string())
        } else if unsafe { GetNamedPipeClientProcessId(up, &mut one).and(GetNamedPipeClientProcessId(down, &mut other)) }.is_err() || one != other {
            Some(format!("two processes, {one} and {other}"))
        } else if !crate::link::runs(one, HELPER) {
            Some(format!("process {one} is not the helper beside Glance"))
        } else {
            None
        };
        if let Some(why) = why {
            if noted.as_ref() != Some(&why) {
                crate::journal::note(format!("nearby: what came to its pipes was turned away: {why}"));
            }
            noted = Some(why);
            unsafe {
                let _ = DisconnectNamedPipe(up);
                let _ = DisconnectNamedPipe(down);
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
            continue;
        }
        noted = None;
        let copy = |pipe: HANDLE| unsafe {
            let process = GetCurrentProcess();
            let mut copied = HANDLE::default();
            DuplicateHandle(process, pipe, process, &mut copied, 0, false, DUPLICATE_SAME_ACCESS).ok().map(|()| std::fs::File::from_raw_handle(copied.0))
        };
        if let (Some(told), Some(telling)) = (copy(up), copy(down)) {
            *DOWN.lock().unwrap() = Some(telling);
            change(|shown| shown.there = true);
            // (The PCs this PC's panels view, told again: it may have started anew.)
            crate::pcs::tell_viewed();
            // (What came while it was not linked, taken in now.)
            crate::station::run::ask(crate::station::run::Ask::Arrivals(None));
            listen(told);
        }
        // Gone: nothing to tell it, nothing it asked to answer, nothing coming, what it was sending not sent, and the
        // devices it was trying to add not reached.
        *DOWN.lock().unwrap() = None;
        crate::pcs::helper_gone();
        let going: Vec<u64> = shown().sendings.iter().filter(|(_, state)| !state.over()).map(|(job, _)| *job).collect();
        let left = left_by_helper(shown());
        change(|shown| *shown = left);
        for job in going {
            sending(job, Sending::Failed { why: "the helper went".into() });
        }
        crate::station::run::ask(crate::station::run::Ask::Receiving(None));
        unsafe {
            let _ = DisconnectNamedPipe(up);
            let _ = DisconnectNamedPipe(down);
        }
    }
}

/// What is shown once the helper has gone: what was being sent (each told failed after), and how each adding went, one
/// still tried not reached. Nothing else it told holds.
fn left_by_helper(shown: Shown) -> Shown {
    let Shown { sendings, outgoing, mut adding, mut pairings, .. } = shown;
    for outcome in adding.values_mut() {
        outcome.get_or_insert(Adding::Unreachable);
    }
    // (A pairing going on failed with it.)
    for state in pairings.values_mut().filter(|state| !state.over()) {
        *state = crate::pcs::Pairing::Failed { why: "the helper went".into() };
    }
    Shown { sendings, outgoing, adding, pairings, ..Shown::default() }
}

/// The helper's program, beside Glance's.
const HELPER: &str = "glance-remote.exe";

/// How long after one of the pipes is opened the other is waited for.
const WHOLE_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// Waits for `pipe` (its server's end) to be opened: whether it was.
fn opened(pipe: windows::Win32::Foundation::HANDLE) -> bool {
    use windows::Win32::Foundation::ERROR_PIPE_CONNECTED;
    use windows::Win32::System::Pipes::ConnectNamedPipe;
    match unsafe { ConnectNamedPipe(pipe, None) } {
        Ok(()) => true,
        Err(error) => error.code() == ERROR_PIPE_CONNECTED.to_hresult(),
    }
}

/// Waits `within` that at most for `pipe` to be opened: whether it was. A wait has no time limit of its own: it is
/// waited on a thread of its own, which does nothing else, its wait cancelled once the time is over (again and again
/// till it ends, in case it had not begun).
fn opened_within(pipe: windows::Win32::Foundation::HANDLE, within: std::time::Duration) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::CancelSynchronousIo;
    let raw = pipe.0 as usize;
    let (done, came) = std::sync::mpsc::channel();
    let waiting = std::thread::spawn(move || {
        let _ = done.send(opened(HANDLE(raw as *mut _)));
    });
    let whole = came.recv_timeout(within).unwrap_or(false);
    while !waiting.is_finished() {
        let _ = unsafe { CancelSynchronousIo(HANDLE(waiting.as_raw_handle())) };
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = waiting.join();
    whole
}

/// Hears what the helper tells on `told`, a line each, till it goes (or tells a line too long to be one).
fn listen(told: std::fs::File) {
    let mut lines = BufReader::new(told);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut lines).take(MOST).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) if line.last() != Some(&b'\n') => {
                crate::journal::note("nearby: the helper told a line too long; let go of");
                return;
            }
            Ok(_) => match serde_json::from_slice::<Told>(&line) {
                Ok(told) => heard(told),
                Err(error) => crate::journal::note(format!("nearby: the helper told what is not understood ({error})")),
            },
        }
    }
}

// ---- What came ----

/// A receiving the helper wrote down as it ended: the sending, from whom, the files that came whole (each by its name
/// in the inbox, the name it was sent by, how large it is), or the words that came (a message: never with files), and
/// when it ended (seconds since 1970).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Receipt {
    pub session: String,
    pub from: Sender,
    pub files: Vec<CameFile>,
    #[serde(default)]
    pub words: Vec<String>,
    pub at: u64,
    /// What came was fetched from a paired PC, not sent (see `pcs::seek::fetch`): which fetch.
    #[serde(default)]
    pub fetched: Option<Fetched>,
}

/// The fetch a receipt holds what came of: its number, and the PC it came from.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Fetched {
    pub job: u64,
    pub pc: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CameFile {
    pub file: String,
    pub name: String,
    pub size: u64,
}

impl Receipt {
    /// Whether it holds only what the helper writes: a sending's number and its files' names in the inbox of letters
    /// and digits (with an extension of them), so none names anything but a file of the inbox, or words and no files,
    /// within bounds.
    fn sound(&self) -> bool {
        let plain = |text: &str, most: usize| !text.is_empty() && text.len() <= most && text.bytes().all(|byte| byte.is_ascii_alphanumeric());
        let file = |name: &str| match name.split_once('.') {
            Some((stem, extension)) => plain(stem, 64) && plain(extension, 8),
            None => plain(name, 64),
        };
        let words: usize = self.words.iter().map(String::len).sum();
        plain(&self.session, 64) && self.files.len() <= MOST_FILES && self.files.iter().all(|came| file(&came.file)) && words <= MOST_WORDS && (self.words.is_empty() || self.files.is_empty())
    }

    /// The device it came from, as the station keeps it.
    pub fn device(&self) -> crate::station::shelf::Device {
        crate::station::shelf::Device { alias: self.from.alias.chars().take(MOST_NAME).collect(), kind: self.from.kind.clone(), fingerprint: self.from.fingerprint.clone() }
    }

    /// Its files as the station takes them in (see `Keep::arrived`): each where it is in `inbox`, as it was sent, how
    /// large it is.
    pub fn files_in(&self, inbox: &Path) -> Vec<(PathBuf, String, u64)> {
        self.files.iter().map(|came| (inbox.join(&came.file), came.name.chars().take(MOST_NAME).collect(), came.size)).collect()
    }
}

/// The helper's folder for nearby transfer (where its inbox and receipts are), reached through no link of the user's
/// making: the user's local application data, as it really is, and the helper's folders in it by their names.
pub fn helper_folder() -> Option<PathBuf> {
    Some(real(crate::settings::local_dir().parent()?)?.join("dev.weiyi.glance.remote").join("nearby"))
}

/// Where the folder at `path` really is (every link on the way followed), as a plain path.
pub(crate) fn real(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).ok()?;
    let text = real.to_string_lossy();
    Some(match text.strip_prefix(r"\\?\UNC\") {
        Some(shared) => PathBuf::from(format!(r"\\{shared}")),
        None => PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text)),
    })
}

/// The receipts written in `folder` (the helper's: see `helper_folder`), the oldest first, each with where it is. One
/// that is not sound is noted and taken away (nothing would ever take it in). One that is broken is noted and set aside: the
/// helper keeps what came while it is there.
pub fn receipts(folder: &Path) -> Vec<(PathBuf, Receipt)> {
    let Ok(entries) = std::fs::read_dir(folder.join("receipts")) else { return Vec::new() };
    let mut found: Vec<(PathBuf, Receipt)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|path| {
            let read = std::fs::read(&path).ok()?;
            match serde_json::from_slice::<Receipt>(&read) {
                Ok(receipt) if receipt.sound() => Some((path, receipt)),
                Err(error) => {
                    crate::journal::note(format!("nearby: a broken receipt was set aside, what it names stays in the inbox ({}: {error})", path.display()));
                    let _ = std::fs::rename(&path, path.with_extension("broken"));
                    None
                }
                Ok(_) => {
                    crate::journal::note(format!("nearby: a receipt that is not as the helper writes them was taken away ({})", path.display()));
                    let _ = std::fs::remove_file(&path);
                    None
                }
            }
        })
        .collect();
    found.sort_by_key(|(_, receipt)| receipt.at);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the helper tells of the devices added by their addresses, where other devices reach this PC, and how an
    /// adding went, is read as it writes it (see its `Event`).
    #[test]
    fn what_the_helper_tells_of_addresses_is_read() {
        let devices: Told = serde_json::from_str(r#"{"kind":"devices","devices":[{"fingerprint":"AB","alias":"实验室电脑","model":"Windows","kind":"desktop","address":"10.21.140.12","port":53320,"https":true,"glance":true}],"added":[{"fingerprint":"AB","alias":"实验室电脑","model":"Windows","kind":"desktop","glance":true,"https":true,"addresses":["[2001:da8::1c]:53320","10.21.140.12:53320"],"since":5}]}"#).unwrap();
        let Told::Devices { devices, added } = devices else { panic!("not devices") };
        assert_eq!((devices.len(), added[0].addresses[0]), (1, "[2001:da8::1c]:53320".parse().unwrap()));
        // (An older helper tells no devices added.)
        assert!(matches!(serde_json::from_str::<Told>(r#"{"kind":"devices","devices":[]}"#).unwrap(), Told::Devices { added, .. } if added.is_empty()));
        let me: Told = serde_json::from_str(r#"{"kind":"me","port":53320,"addresses":[{"network":"以太网","address":"2001:da8:215:3c01::5a2"},{"network":"以太网","address":"10.21.134.57"}]}"#).unwrap();
        assert!(matches!(me, Told::Me { port: 53320, addresses } if addresses.len() == 2 && addresses[0].network == "以太网"));
        let added: Told = serde_json::from_str(r#"{"kind":"added","job":4,"outcome":{"outcome":"added","fingerprint":"AB","known":false}}"#).unwrap();
        assert!(matches!(added, Told::Added { job: 4, outcome: Adding::Added { known: false, .. } }));
        let failed: Told = serde_json::from_str(r#"{"kind":"added","job":5,"outcome":{"outcome":"not_local_send"}}"#).unwrap();
        assert!(matches!(failed, Told::Added { job: 5, outcome: Adding::NotLocalSend }));
    }

    /// An address is given without its port where the port is one looked for on an address given alone (Glance's own,
    /// LocalSend's), with it otherwise (an IPv6 address in brackets then).
    #[test]
    fn an_address_is_given_with_its_port_only_where_it_is_another() {
        let said = |at: &str| said_at(at.parse().unwrap());
        assert_eq!(said("10.21.140.12:53320"), "10.21.140.12");
        assert_eq!(said("10.21.140.12:53317"), "10.21.140.12");
        assert_eq!(said("10.21.140.12:53318"), "10.21.140.12:53318");
        assert_eq!(said("[2001:da8::1c]:53320"), "2001:da8::1c");
        assert_eq!(said("[2001:da8::1c]:53318"), "[2001:da8::1c]:53318");
    }

    /// A device added by its address is listed where it is found (its address said), else after the devices found, as
    /// it was added, not found; a paired phone added stays a paired phone.
    #[test]
    fn a_device_added_is_listed_found_or_not() {
        let device = |fingerprint: &str, alias: &str| Device { fingerprint: fingerprint.into(), alias: alias.into(), model: Some("Windows".into()), kind: Some("desktop".into()), glance: true, pairs: false };
        let added = |fingerprint: &str, alias: &str, at: &str| crate::phone::Added { fingerprint: fingerprint.into(), alias: alias.into(), glance: true, addresses: vec![at.parse().unwrap()], ..Default::default() };
        let found = [device("AB", "实验室电脑"), device("CD", "Desk")];
        let kept = [added("ab", "实验室电脑", "10.21.140.12:53320"), added("EF", "图书馆电脑", "[2001:da8::9]:53320")];
        let targets = targets(&found, &[], &[], &[], &kept);
        let listed: Vec<(&str, bool, Option<SocketAddr>)> = targets.iter().map(|target| (target.name.as_str(), target.found, target.added)).collect();
        assert_eq!(listed, [("Desk", true, None), ("实验室电脑", true, Some("10.21.140.12:53320".parse().unwrap())), ("图书馆电脑", false, Some("[2001:da8::9]:53320".parse().unwrap()))]);
    }

    /// A PC paired is listed, and may be sent to, found nearby or not, once, by the name it says as it is found and else
    /// the one it is kept by: before the others found.
    #[test]
    fn a_paired_pc_is_listed_found_or_not() {
        let device = |fingerprint: &str, alias: &str| Device { fingerprint: fingerprint.into(), alias: alias.into(), model: Some("Windows".into()), kind: Some("desktop".into()), glance: true, pairs: true };
        let paired = |fingerprint: &str, alias: &str| crate::pcs::Paired { fingerprint: fingerprint.into(), alias: alias.into(), ..Default::default() };
        let targets = targets(&[device("CD", "Desk"), device("ab", "Study now")], &[], &[], &[paired("AB", "Study"), paired("EF", "Lab")], &[]);
        let listed: Vec<(&str, bool, bool, bool)> = targets.iter().map(|target| (target.name.as_str(), target.paired_pc(), target.found, target.reachable())).collect();
        assert_eq!(listed, [("Study now", true, true, true), ("Lab", true, false, true), ("Desk", false, true, true)]);
    }

    /// A sending cancelled while its files are still told apart is not begun as they are.
    #[test]
    fn a_sending_cancelled_before_it_is_told_of_is_not_sent() {
        let job = super::job();
        assert!(super::cancel(job));
        super::send(job, "nobody", &[Part::Words("a".into(), "a.txt".into())]);
        let shown = super::shown();
        assert_eq!(shown.sendings.get(&job), Some(&Sending::Cancelled));
        assert!(!shown.outgoing.contains_key(&job));
        super::forget(job);
    }

    /// Dropped onto: those found, then each PC paired that is reached without being found, once. One not reached is not.
    #[test]
    fn a_paired_pc_reached_is_dropped_onto_though_not_found() {
        let found = [Device { fingerprint: "ab".into(), alias: "Study".into(), model: None, kind: Some("desktop".into()), glance: true, pairs: true }];
        let paired = ["AB", "CD", "EF"].map(|fingerprint| crate::pcs::Paired { fingerprint: fingerprint.into(), alias: fingerprint.into(), ..Default::default() });
        let phone = |fingerprint: &str| Device { fingerprint: fingerprint.into(), alias: "Fold".into(), model: None, kind: Some("mobile".into()), glance: true, pairs: false };
        let listed = |found: &[Device]| -> Vec<String> { super::droppable_of(found, &[phone("12")], &paired, |pc| pc != "EF").into_iter().map(|device| device.fingerprint).collect() };
        // (A phone paired is dropped onto found or not, once: what is sent to it is held for it to take.)
        assert_eq!(listed(&found), ["ab", "12", "CD"]);
        assert_eq!(listed(&[found[0].clone(), phone("12")]), ["ab", "12", "CD"]);
    }

    /// A sending held for a phone, no longer shown, is taken up again by who shows that phone, and forgotten as it is
    /// over where none did.
    #[test]
    fn a_sending_left_is_forgotten_once_it_is_over() {
        let outgoing = |to: &str| Outgoing { fingerprint: to.into(), to: "Fold".into(), kind: Some("mobile".into()), first: "a.jpg".into(), files: 1, bytes: 1 };
        let (held, unseen, over) = (job(), job(), job());
        change(|shown| {
            for (job, to, state) in [(held, "f0a1", Sending::Held), (unseen, "f0a2", Sending::Held), (over, "f0a3", Sending::Sent)] {
                shown.outgoing.insert(job, outgoing(to));
                shown.sendings.insert(job, state);
            }
        });
        for job in [held, unseen, over] {
            leave(job);
        }
        assert!(!shown().sendings.contains_key(&over) && !shown().outgoing.contains_key(&over));
        assert_eq!((take_up(&shown(), "F0A1"), take_up(&shown(), "F0A1")), (Some(held), None));
        sending(held, Sending::Sent);
        sending(unseen, Sending::Sent);
        assert_eq!(shown().sendings.get(&held), Some(&Sending::Sent));
        assert!(!shown().sendings.contains_key(&unseen) && !shown().outgoing.contains_key(&unseen));
        forget(held);
    }

    /// A phone paired by its browser is listed among the paired phones while its page is open (the helper lists the
    /// page among the devices, see `web_page`), by its name, and not among the others: closed, it is not listed. A
    /// phone of the app is listed found or not.
    #[test]
    fn a_phone_paired_by_its_browser_is_listed_while_its_page_is_open() {
        let phone = |id: &str, name: &str, web: bool| crate::phone::Phone { id: id.into(), name: name.into(), control: true, files: true, web };
        let phones = [phone("a", "Fold", false), phone("b", "iPhone (web)", true)];
        let trusted = [crate::phone::Trusted { fingerprint: "AB".into(), alias: "Fold".into(), kind: Some("mobile".into()), since: 0, phone: Some("a".into()), glance: true }];
        let page = Device { fingerprint: "web:b".into(), alias: "iPhone (web)".into(), model: None, kind: Some("mobile".into()), glance: true, pairs: false };
        let desk = Device { fingerprint: "CD".into(), alias: "Desk".into(), model: None, kind: Some("desktop".into()), glance: true, pairs: false };
        let listed = |devices: &[Device]| -> Vec<(String, bool, bool)> { targets(devices, &phones, &trusted, &[], &[]).into_iter().map(|target| (target.fingerprint, target.paired, target.found)).collect() };
        assert_eq!(listed(&[desk.clone(), page]), [("AB".into(), true, false), ("web:b".into(), true, true), ("CD".into(), false, true)]);
        assert_eq!(listed(&[desk]), [("AB".into(), true, false), ("CD".into(), false, true)]);
        assert!(web_page("web:b") && !web_page("AB"));
        // (The app's phone not found is sent to all the same: what is not reached is held for it to take.)
        assert!(targets(&[], &phones, &trusted, &[], &[])[0].reachable());
    }

    /// A paired phone keeps the name it goes by nearby while it is not found (the name it last said, as it is
    /// trusted), not the one it was paired by (the app pairs by its model): the name it was paired by only where it
    /// said none.
    #[test]
    fn a_paired_phone_not_found_keeps_the_name_it_goes_by() {
        let phones = [crate::phone::Phone { id: "a".into(), name: "samsung SM-F971U1".into(), control: true, files: true, web: false }];
        let trusted = |alias: &str| [crate::phone::Trusted { fingerprint: "AB".into(), alias: alias.into(), kind: Some("mobile".into()), since: 0, phone: Some("a".into()), glance: true }];
        let found = [Device { fingerprint: "ab".into(), alias: "Lin 的 Z Fold8".into(), model: None, kind: Some("mobile".into()), glance: true, pairs: false }];
        let named = |devices: &[Device], alias: &str| targets(devices, &phones, &trusted(alias), &[], &[])[0].name.clone();
        assert_eq!(named(&found, "Lin 的 Z Fold8"), "Lin 的 Z Fold8");
        assert_eq!(named(&[], "Lin 的 Z Fold8"), "Lin 的 Z Fold8");
        assert_eq!(named(&[], ""), "samsung SM-F971U1");
    }

    /// A sending's number is of this run alone: counted on from a number drawn at random (the helper and a phone keep
    /// a sending by its number past this Glance's end, and the next Glance's must not be taken for it), whole in a
    /// JavaScript number (a page reads it).
    #[test]
    fn a_sending_s_number_is_of_this_run_alone() {
        let (first, next) = (job(), job());
        assert!(next > first && next < 1 << 53);
        let (one, other) = (first_job(), first_job());
        assert_ne!(one, other);
        assert!(one < 1 << 52 && other < 1 << 52);
    }

    /// What the helper is told to send, as it reads it (see its `link::Command::Send`): each file where it is, and
    /// the name the device is told, and words as they are.
    #[test]
    fn a_sending_is_told_as_the_helper_reads_it() {
        let files = [Part::File(PathBuf::from(r"C:\Users\me\trip\a.jpg"), "trip/a.jpg".to_string()), Part::Words("周四开会".into(), "周四开会.txt".into())];
        assert_eq!(send_line(3, "AB12", &files).to_string(), r#"{"files":[{"name":"trip/a.jpg","path":"C:\\Users\\me\\trip\\a.jpg"},{"name":"周四开会.txt","words":"周四开会"}],"job":3,"kind":"send","to":"AB12"}"#);
    }

    fn receipt(session: &str, files: &[&str]) -> Receipt {
        Receipt {
            session: session.into(),
            from: Sender { alias: "Z Fold".into(), model: None, kind: Some("mobile".into()), fingerprint: "AB".into(), verified: true, address: "10.0.0.5".parse().unwrap() },
            files: files.iter().map(|file| CameFile { file: (*file).into(), name: "照片.jpg".into(), size: 3 }).collect(),
            words: Vec::new(),
            at: 1,
            fetched: None,
        }
    }

    /// A receipt names only files of the inbox, by names the helper gives: one that names anything else is not sound.
    #[test]
    fn a_receipt_names_only_files_of_the_inbox() {
        assert!(receipt("a1b2", &["0f3a9c.jpg", "77e1"]).sound());
        for file in ["..\\station.json", "a/b.jpg", "a.b.c", "", "x.jpeg2000long", "C:x", "a..jpg", ".jpg"] {
            assert!(!receipt("a1b2", &[file]).sound(), "{file:?}");
        }
        assert!(!receipt("..", &["a.jpg"]).sound());
        assert!(!receipt("", &["a.jpg"]).sound());
        // Words, and no files with them.
        let words = Receipt { words: vec!["https://example.com".into()], ..receipt("c3d4", &[]) };
        assert!(words.sound());
        assert!(!Receipt { words: vec!["x".into()], ..receipt("c3d4", &["0f3a9c.jpg"]) }.sound());
        assert!(!Receipt { words: vec!["x".repeat(MOST_WORDS + 1)], ..receipt("c3d4", &[]) }.sound());
    }

    /// Of the receipts there the sound ones are taken in. One that names what it may not goes, and one that is broken (a
    /// power cut) is set aside once, for the helper to keep what came by.
    #[test]
    fn a_broken_receipt_is_set_aside() {
        let folder = std::env::temp_dir().join(format!("glance-receipts-{}", std::process::id()));
        let at = |name: &str| folder.join("receipts").join(name);
        std::fs::create_dir_all(folder.join("receipts")).unwrap();
        let written = |file: &str| serde_json::json!({ "session": "a1b2", "from": { "alias": "Fold", "fingerprint": "AB", "verified": true, "address": "127.0.0.1" }, "files": [{ "file": file, "name": "a.jpg", "size": 3 }], "at": 1 }).to_string();
        std::fs::write(at("whole.json"), written("0f3a9c.jpg")).unwrap();
        std::fs::write(at("wrong.json"), written("..\\x")).unwrap();
        std::fs::write(at("cut.json"), [0u8; 200]).unwrap();
        for _ in 0..2 {
            assert_eq!(receipts(&folder).iter().map(|(path, _)| path.clone()).collect::<Vec<_>>(), [at("whole.json")]);
            assert_eq!(["wrong.json", "wrong.broken", "cut.json", "cut.broken"].map(|name| at(name).exists()), [false, false, false, true]);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The pipes are made once (none made again while they are), and the helper opens them as it does (writing the
    /// one, reading the other, asking no more), what it writes read whole.
    #[test]
    fn the_helper_opens_the_pipes_as_it_does() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::FromRawHandle;
        let (up, down) = made().expect("made");
        assert!(made().is_none(), "made once");
        let (up_name, down_name) = names().unwrap();
        let mut telling = std::fs::OpenOptions::new().access_mode(0x0010_0082).open(&up_name).expect("opened to write");
        let _told = std::fs::OpenOptions::new().access_mode(0x0012_0089).open(&down_name).expect("opened to read");
        // (More than that is not given: a further instance of a pipe made by the user.)
        assert!(std::fs::OpenOptions::new().write(true).open(&up_name).is_err());
        writeln!(telling, r#"{{"kind":"unasked","id":4}}"#).unwrap();
        let mut heard = String::new();
        BufReader::new(unsafe { std::fs::File::from_raw_handle(up.0) }).read_line(&mut heard).unwrap();
        assert!(matches!(serde_json::from_str::<Told>(&heard).unwrap(), Told::Unasked { id: 4 }));
        drop(unsafe { std::fs::File::from_raw_handle(down.0) });
    }

    /// One of the pipes opened and not the other: the other is waited for no longer than it is to be, and both let go
    /// of, one opening both after that is taken whole.
    #[test]
    fn one_pipe_opened_alone_is_let_go_of() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Storage::FileSystem::{PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND};
        use windows::Win32::System::Pipes::{CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
        let name = |end: &str| format!(r"\\.\pipe\dev.weiyi.glance.nearby.whole.{}.{end}", std::process::id());
        let make = |end: &str, access| unsafe { CreateNamedPipeW(&HSTRING::from(name(end)), access, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 1 << 16, 1 << 16, 0, None) };
        let (up, down) = (make("up", PIPE_ACCESS_INBOUND), make("down", PIPE_ACCESS_OUTBOUND));
        let open_up = || std::fs::OpenOptions::new().access_mode(0x0010_0082).open(name("up"));
        let open_down = || std::fs::OpenOptions::new().access_mode(0x0012_0089).open(name("down"));
        // The one alone: not whole, in about the time given.
        let alone = open_up().expect("the one opened");
        let began = std::time::Instant::now();
        assert!(opened(up));
        assert!(!opened_within(down, std::time::Duration::from_millis(300)), "not whole");
        assert!(began.elapsed() < std::time::Duration::from_secs(2), "not waited for longer: {:?}", began.elapsed());
        drop(alone);
        unsafe {
            let _ = DisconnectNamedPipe(up);
            let _ = DisconnectNamedPipe(down);
        }
        // Then both, as the helper opens them (each busy till it is waited on, waited for), as they are served: whole.
        let (up_at, down_at) = (up.0 as usize, down.0 as usize);
        let serving = std::thread::spawn(move || opened(HANDLE(up_at as *mut _)) && opened_within(HANDLE(down_at as *mut _), std::time::Duration::from_secs(2)));
        let when_free = |end: &str| unsafe { WaitNamedPipeW(&HSTRING::from(name(end)), 2000) }.as_bool();
        assert!(when_free("up"));
        let _telling = open_up().expect("opened again");
        assert!(when_free("down"));
        let _told = open_down().expect("the other opened");
        assert!(serving.join().unwrap(), "whole");
        unsafe {
            let _ = CloseHandle(up);
            let _ = CloseHandle(down);
        }
    }

    /// What the helper tells is read as it writes it, the receipts too.
    #[test]
    fn what_the_helper_tells_is_read() {
        let from = r#"{"alias":"Z Fold","model":"SM-F956","kind":"mobile","fingerprint":"AB","verified":true,"address":"10.0.0.5"}"#;
        let ask: Told = serde_json::from_str(&format!(r#"{{"kind":"ask","id":3,"from":{from},"files":[{{"id":"f","name":"a.jpg","size":5,"type":"image/jpeg"}}]}}"#)).unwrap();
        assert!(matches!(ask, Told::Ask { id: 3, ref files, .. } if files[0].size == 5));
        let sending: Told = serde_json::from_str(r#"{"kind":"sending","job":7,"state":{"state":"sending","done":1,"of":2}}"#).unwrap();
        assert!(matches!(sending, Told::Sending { job: 7, state: Sending::Going { done: 1, of: 2 } }));
        let pin: Told = serde_json::from_str(r#"{"kind":"sending","job":7,"state":{"state":"pin","tried":2}}"#).unwrap();
        assert!(matches!(pin, Told::Sending { job: 7, state: Sending::Pin { tried: 2 } }));
        assert!(!Sending::Pin { tried: 2 }.over(), "waits on the PIN");
        let came: Told = serde_json::from_str(&format!(r#"{{"kind":"came","session":"s1","from":{from},"files":[],"short":null}}"#)).unwrap();
        assert!(matches!(came, Told::Came { ref session, short: None } if session == "s1"));
        let receipt: Receipt = serde_json::from_str(&format!(r#"{{"session":"s1","from":{from},"files":[{{"file":"9a.jpg","name":"a.jpg","size":5,"type":"image/jpeg"}}],"at":9}}"#)).unwrap();
        assert!(receipt.sound());
    }

    /// The helper gone while a device is tried, the adding is told as not reached (the box is not left greyed), and
    /// one told already stays as told.
    #[test]
    fn an_adding_the_helper_left_is_told_not_reached() {
        let mut shown = Shown { there: true, ..Shown::default() };
        shown.adding.insert(1, None);
        shown.adding.insert(2, Some(Adding::Itself));
        shown.me = Some(Me::default());
        let left = left_by_helper(shown);
        assert_eq!((left.adding.get(&1), left.adding.get(&2)), (Some(&Some(Adding::Unreachable)), Some(&Some(Adding::Itself))));
        assert!(!left.there && left.me.is_none());
    }
}
