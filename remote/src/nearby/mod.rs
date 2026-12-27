//! Nearby transfer: files to and from the devices on this network, as LocalSend's open protocol (v2) has it, so that
//! any phone or computer with LocalSend sends to this PC and takes from it (see `docs/nearby.md`).
//!
//! This helper is the only one of Glance's programs to open a port, and it runs as the user: what comes is written
//! into a folder of its own (`inbox`, in the user's local application data), named by this helper (the name it came
//! with is kept only to be shown), and marked as from the Internet; Glance takes it from there onto the station.
//! What Glance is told and asked goes by `Told` (a pipe of Glance's: see `link`); with no Glance to ask, a device not
//! trusted is turned away and a trusted one's files are taken, and left for Glance to take in when it runs.

pub mod across;
pub mod discover;
pub mod fetch;
pub mod http;
pub mod link;
pub mod page;
pub mod pair;
pub mod pcs;
mod private;
pub mod run;
pub mod seek;
pub mod send;
pub mod tls;

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// LocalSend's port: its multicast group's, and the one a device answers on unless it says otherwise.
pub const PORT: u16 = 53317;
/// The port this PC answers on, where it is free: one of its own, so that a LocalSend app on this PC, started after
/// Glance's helper, still has its own.
pub const OWN_PORT: u16 = 53320;
/// The ports this PC answers on, the first free of them (`OWN_PORT` first): the firewall lets devices on other
/// networks reach these alone (see `phone::open_firewall` in Glance), not the phones' port.
pub const OWN_PORTS: std::ops::RangeInclusive<u16> = OWN_PORT..=OWN_PORT + 9;
/// The protocol's version this PC speaks.
pub const VERSION: &str = "2.1";
const API: &str = "/api/localsend/v2";
/// The most a file may be, and the room left on the drive after all of them.
const MOST_FILE: u64 = 4 << 30;
const ROOM_LEFT: u64 = 1 << 30;
/// The most files one sending may have.
const MOST_FILES: usize = 10_000;
/// The most a request's JSON may be (a sending of many files names them all).
const MOST_JSON: usize = 8 << 20;
/// How long the user is given to answer a device not trusted.
pub const ASKED_FOR: Duration = Duration::from_secs(60);
/// A receiving nothing has come for in this long is given up (what came of it kept, what had not, gone).
const IDLE: Duration = Duration::from_secs(60);
/// How long a connection may wait between one piece and the next.
const QUIET: Duration = Duration::from_secs(30);
/// How long what a sender still sends after its answer (an upload refused before its body was read) is read and let
/// go of before the connection is closed.
const LINGER: Duration = Duration::from_secs(2);
/// Glance is told of a receiving's progress at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// How much of a file is written before it is given to its disk, while more of it comes (see `Giving`).
const GIVEN_EVERY: u64 = 16 << 20;
/// How many devices heard are known at once, and how many of them at one address. (Those paired or added are known
/// however many there are.)
const KNOWN: usize = 512;
const KNOWN_EACH: usize = 16;
/// How many connections are served at once, and how many of them one address may have.
const AT_ONCE: usize = 64;
const AT_ONCE_EACH: usize = 16;

/// A device on the network, as it tells of itself (LocalSend's `info`, and its announcement).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Info {
    pub alias: String,
    pub version: String,
    pub device_model: Option<String>,
    pub device_type: Option<String>,
    pub fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    pub download: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announce: Option<bool>,
    /// It is Glance's (a PC's or a phone's), as it says beside what LocalSend's devices say (which they pass over).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub glance: bool,
    /// Where else it is reached, as Glance's devices say beside the rest (each network's address and the port): a
    /// device added by its address is reached at another once that one no longer answers (see `Added`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<SocketAddr>,
    /// The version of pairing it speaks (see `pair`), as a Glance PC says beside the rest: none, it cannot be paired.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pair: Option<u32>,
    /// This PC as it stays across Glance installed anew (see `pair::machine`), told only to a PC pairing with it and
    /// to those paired, never announced.
    #[serde(skip)]
    pub machine: Option<String>,
}

/// A device known on the network: what it said of itself, where it was, when it was last heard.
#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub fingerprint: String,
    pub alias: String,
    pub model: Option<String>,
    pub kind: Option<String>,
    pub address: IpAddr,
    pub port: u16,
    pub https: bool,
    /// It said it is Glance's (see `Info::glance`).
    pub glance: bool,
    /// It said it can be paired (see `Info::pair`).
    pub pairs: bool,
    #[serde(skip)]
    pub heard: Instant,
    /// It proved it holds the certificate of its fingerprint where it was heard (it presented it, or was reached
    /// pinned to it): what anyone only says of it then moves it nowhere (see `Receiver::heard`).
    #[serde(skip)]
    pub proven: bool,
}

/// Who sends: what they said of themselves, from where, and whether their fingerprint is theirs beyond doubt (they
/// presented its certificate) or only said.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sender {
    pub alias: String,
    pub model: Option<String>,
    pub kind: Option<String>,
    pub fingerprint: String,
    pub verified: bool,
    pub address: IpAddr,
    /// It said it is Glance's (see `Info::glance`).
    #[serde(default)]
    pub glance: bool,
}

/// A file as a sending names it: where the sending is words (a message: see `Receiver::prepare`), its first words
/// too, as they may be shown (at most `WORDS_SHOWN` characters).
#[derive(Clone, Debug, Serialize)]
pub struct Offered {
    pub id: String,
    pub name: String,
    pub size: u64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
}

/// How much of the words a message sends Glance is given to show as it asks.
const WORDS_SHOWN: usize = 200;

/// What Glance is asked: whether to take what a device not trusted sends.
#[derive(Clone, Debug, Serialize)]
pub struct Asked {
    pub from: Sender,
    pub files: Vec<Offered>,
}

/// Glance's answer: whether to take it, and whether to take what that device sends from now on without asking.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Answer {
    pub take: bool,
    #[serde(default)]
    pub trust: bool,
}

/// A file come whole: the name it is kept by in the inbox, the name it came with (to be shown), how large it is.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Came {
    pub file: String,
    pub name: String,
    pub size: u64,
    #[serde(rename = "type")]
    pub kind: String,
}

/// What Glance is told.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// A receiving begun: from whom, what.
    Coming { session: String, from: Sender, files: Vec<Offered> },
    /// How much of it has come.
    Progress { session: String, done: u64, of: u64 },
    /// It is over: the files that came whole (none, where it was cancelled or failed before any did), and why it
    /// ended short, where it did.
    Came { session: String, from: Sender, files: Vec<Came>, short: Option<String> },
    /// The devices seen lately, as they are now, and those added by their addresses (found or not).
    Devices { devices: Vec<Device>, added: Vec<Added> },
    /// Where other devices reach this PC: its port, and each network's address.
    Me { port: u16, addresses: Vec<discover::Address> },
    /// A device asked to be added by its address (see `link::Command::Add`): how that went.
    Added { job: u64, outcome: Adding },
    /// A sending of this PC's: how it goes.
    Sending { job: u64, state: send::State },
    /// A device found nearby that Glance asked to trust (see `link::Command::Trust`): trusted, or why not.
    Trusted { fingerprint: String, why_not: Option<String> },
    /// A PC asks to pair with this one (see `pair`): its digits shown to the user, to be allowed or declined
    /// (`link::Command::PairAnswer`).
    PairAsked { id: String, from: pair::Asker, code: String },
    /// That asking over unanswered (given up, or the time over): its notice taken back.
    PairUnasked { id: String },
    /// A pairing this PC asks for (`link::Command::Pair`): how it goes.
    Pairing { job: u64, state: pair::State },
    /// Someone views this PC, or no longer: Glance to tell its readings (`link::Command::Machine`, `Samples`,
    /// `HistoryDone`) while it is watched.
    Watched { on: bool },
    /// A PC viewed (`link::Command::View`, its fingerprint): its hardware and interval, as it told them.
    Machine { pc: String, info: Value, interval_ms: u64 },
    /// Its samples, oldest first, their times as this PC's clock has them.
    Samples { pc: String, samples: Vec<Value> },
    /// The folders its storage component tells the sizes of, as it told them (told again as they change).
    Folders { pc: String, folders: Value },
    /// What the phone's page of a paired PC answered `job` (`link::Command::Page`): none where it did not, and why where
    /// it was asked ("unreached": it was not reached; "outdated": its Glance has no such page for a PC; "refused": it
    /// does not let this PC view it, or do that).
    Paged { job: u64, pc: String, answer: Option<Value>, why: Option<&'static str> },
    /// How viewing it goes.
    Viewing { pc: String, state: pcs::Viewing },
    /// How a paired PC answered its hello: reached or not (`across`: through a tunnel across networks), whether it lets
    /// this PC view it, its loads where it does, and where it was not reached across networks, why (see
    /// `across::Why`).
    Hello {
        pc: String,
        reached: bool,
        view: bool,
        loads: Option<Value>,
        across: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// What a paired PC found for search `job` (`link::Command::Search`), as it answered.
    Found { job: u64, pc: String, hits: Vec<Value>, total: u64, folders: u64 },
    /// A paired PC searched for `job` that did not answer, and why (`not_reached`, `late`, `refused`, `not_running`,
    /// `elevated`, `index_off`).
    Unsearched { job: u64, pc: String, why: String },
    /// What quick look shows of a file of a paired PC's (`link::Command::Look`), none where it could not be had.
    Looked { job: u64, pc: String, look: Option<Value> },
    /// What fetching `job` takes (`link::Command::Fetch`): how much in all, how many files, how many were not read.
    Listed { job: u64, total: u64, files: u64, skipped: u64 },
    /// How much of it has come.
    Fetching { job: u64, done: u64, of: u64 },
    /// It came whole, and is in the receipt of `session` (`Receipt::fetched` says it is this fetch).
    Fetched { job: u64, session: String },
    /// It did not, nothing of it kept, and why (see `seek::Unfetched`).
    Unfetched { job: u64, why: seek::Unfetched },
    /// What a paired PC's disk organizer shows for disk ask `job` (`link::Command::Disk`), as it answered.
    DiskRead { job: u64, pc: String, answer: Value },
    /// A disk ask that was not answered, and why (`not_reached`, `late`, `refused`, `not_running`, `elevated`,
    /// `index_off`, `too_large`).
    DiskUnread { job: u64, pc: String, why: String },
    /// What a paired PC's history shows for history ask `job` (`link::Command::History`), as it answered.
    HistoryRead { job: u64, pc: String, answer: Value },
    /// A history ask that was not answered, and why (as `DiskUnread` says, or `old`: its Glance older than the route).
    HistoryUnread { job: u64, pc: String, why: String },
    /// A paired PC's sound, its outputs and programs (see `pcs::sound_asked`), as it answered sound ask or set `job`
    /// (`link::Command::Sound`, `SoundSet`), whether this PC may set it among it (`control`).
    SoundRead { job: u64, pc: String, answer: Value },
    /// A sound ask or set that was not answered or not done, and why (as `DiskUnread` says, or `refused`).
    SoundUnread { job: u64, pc: String, why: String },
    /// What plays on a PC viewed and how loud (see `pcs::played`), as each answer of its viewing says (see
    /// `pcs::checked_playing`).
    Playing { pc: String, playing: Value },
    /// Control `job` of a PC viewed (`link::Command::Control`) answered: what plays there after it (its time as this
    /// PC's clock has it), and whether it took it; none, where it was not answered (not reached, refused, replaced by
    /// a newer of its kind, or too many waiting).
    Controlled { job: u64, pc: String, playing: Option<Value>, taken: bool },
}

/// How a device asked to be added by its address went (see `run::Running::add`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Adding {
    /// Added, as the device of `fingerprint`: `known` where it was already, found nearby or added before.
    Added { fingerprint: String, known: bool },
    /// What was given is no address.
    NotAnAddress,
    /// Nothing answered there.
    Unreachable,
    /// Something answered, but not as a LocalSend device does.
    NotLocalSend,
    /// It is this PC.
    Itself,
}

/// What tells Glance and asks it.
pub trait Told: Send + Sync {
    /// Asks the user whether to take what `asked` offers: no answer within `ASKED_FOR` (or no Glance to ask), none.
    fn ask(&self, asked: &Asked) -> Option<Answer>;
    /// The asking going on given up (its device cancelled it): answered as not taken, and taken back from the user.
    fn withdraw(&self);
    fn tell(&self, event: Event);
    /// Asks Glance `question` (what a paired PC asks of its files: see `pcs`), its reply waited for `within` at most.
    fn question(&self, question: &Value, within: Duration) -> Result<Value, Unreplied>;
}

/// Why a question to Glance has no reply: no Glance to ask, or none in the time it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreplied {
    NoGlance,
    Late,
}

/// What this PC keeps for nearby transfer (see `Config::nearby`): what it is called, the devices whose files are
/// taken without asking, and whether others' are asked about or turned away.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Receiving is on.
    pub on: bool,
    /// Sending is wanted while receiving is not on: the helper runs nearby transfer for it, and every sending offered
    /// to this PC is refused.
    pub send: bool,
    /// What this PC was called to others before it had one name (`Config::name`): read once, to become that name, and
    /// not written again.
    #[serde(skip_serializing)]
    pub alias: Option<String>,
    /// What this PC is called, to others as to phones (`Config::name`, put here by `run::kept_of`: not kept here).
    #[serde(skip)]
    pub name: String,
    /// No paired device may control this PC, phone or PC: the remote is off (`Config::remote`, put here by
    /// `run::kept_of`: not kept here).
    #[serde(skip)]
    pub remote_off: bool,
    /// The paired phones (by their ids) whose files the user just said to take without asking (see `trust_proven`):
    /// each one's switch is turned on as this is written (`Phone::files`, by `run::change_kept`: not kept here).
    #[serde(skip)]
    pub phones_direct: Vec<String>,
    pub trusted: Vec<Trusted>,
    /// Devices not trusted are turned away, not asked about.
    pub others_refused: bool,
    /// The devices added by their addresses (see `Added`).
    pub added: Vec<Added>,
    /// The most one file may be, and all of one sending, as the station can hold them (Glance keeps them: none
    /// kept, `MOST_FILE` and no more than the drive holds).
    pub most_file: Option<u64>,
    pub most_sending: Option<u64>,
    /// The Glance PCs paired with this one (see `Paired`, and `docs/multi-pc.md`).
    pub paired: Vec<Paired>,
    /// The PCs removed here that are still to be told so (see `pcs`, and `Receiver::unpair`).
    pub unpaired: Vec<Unpaired>,
    /// What a newer helper kept here that this one does not know of: written back as it was read, so that an older
    /// helper run again (an older Glance put back) never loses it. (Run on 2026-12-02, an older helper dropped the PCs
    /// paired, and each of them, told so, dropped this PC.)
    #[serde(flatten)]
    pub later: serde_json::Map<String, serde_json::Value>,
}

/// A PC removed from those paired here, still to be told so: its certificate's fingerprint, where it was reached,
/// when it was removed (seconds since 1970), and what finds it across networks (see `Paired::meet` and
/// `Paired::machine`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unpaired {
    pub fingerprint: String,
    pub addresses: Vec<SocketAddr>,
    pub at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meet: Option<glance_p2p::meet::Room>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// What a newer helper kept here that this one does not know of, written back as it was read (see `Kept::later`).
    #[serde(flatten)]
    pub later: serde_json::Map<String, serde_json::Value>,
}

/// A Glance PC paired with this one, both confirming the same digits (see `pair`): known by the certificate it
/// presented as it paired, called as it last said, whether it may view this PC (`view_me`), whether it may control
/// what plays here and the volume while it may view it (`control_me`), and whether what it sends is taken without
/// asking (`files`, while receiving is on), since when it is paired and when it last viewed this PC (seconds since
/// 1970, none: 0), and where it was last reached, the address that last answered first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Paired {
    pub fingerprint: String,
    pub alias: String,
    pub view_me: bool,
    pub control_me: bool,
    pub files: bool,
    pub since: u64,
    pub viewed: u64,
    pub addresses: Vec<SocketAddr>,
    /// The PC as it stays across Glance installed anew on it (see `pair::machine`), where it told it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// The certificates the same PC was paired by before Glance was installed anew on it, the latest last: what
    /// showed one of them (a widget, a panel) shows this one now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub was: Vec<String>,
    /// Its room on the introducer, as its hellos tell it: where it is knocked at when none of its addresses answers
    /// (see `across`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meet: Option<glance_p2p::meet::Room>,
    /// What a newer helper kept here that this one does not know of, written back as it was read (see `Kept::later`).
    #[serde(flatten)]
    pub later: serde_json::Map<String, serde_json::Value>,
}

impl Default for Paired {
    fn default() -> Self {
        Paired { fingerprint: String::new(), alias: String::new(), view_me: true, control_me: true, files: true, since: 0, viewed: 0, addresses: Vec::new(), machine: None, was: Vec::new(), meet: None, later: Default::default() }
    }
}

impl Paired {
    /// Whether it may control what plays here and the volume: it may view this PC, and control it.
    pub fn controls_me(&self) -> bool {
        self.view_me && self.control_me
    }
}

/// A device whose files are taken without asking: known by the certificate it presented (a device is only ever
/// trusted so: a fingerprint only said may be anyone's who heard it announced).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trusted {
    pub fingerprint: String,
    pub alias: String,
    pub kind: Option<String>,
    /// When it last sent, and since when it is trusted (seconds since 1970; none known: 0).
    pub last: u64,
    pub since: u64,
    /// The paired phone that told its certificate, over what it is paired by (see `/v1/nearby/trust` in main): it is
    /// trusted while that phone is paired, and no longer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    /// It said it is Glance's (see `Info::glance`), as it was trusted.
    pub glance: bool,
    /// What a newer helper kept here that this one does not know of, written back as it was read (see `Kept::later`).
    #[serde(flatten)]
    pub later: serde_json::Map<String, serde_json::Value>,
}

/// A device added by its address, where it is not found nearby (on another network, as across a campus): known by its
/// certificate (as it proved holding it when it was added, or as it said, where it speaks plain HTTP), told of this PC
/// now and then (see `run::Running::reach_added`), and reached at the addresses it was added by or told, the one that
/// last answered first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Added {
    pub fingerprint: String,
    pub alias: String,
    pub model: Option<String>,
    pub kind: Option<String>,
    pub glance: bool,
    pub https: bool,
    pub addresses: Vec<SocketAddr>,
    /// When it was added (seconds since 1970).
    pub since: u64,
    /// What a newer helper kept here that this one does not know of, written back as it was read (see `Kept::later`).
    #[serde(flatten)]
    pub later: serde_json::Map<String, serde_json::Value>,
}

/// The most addresses a device added is kept with.
const MOST_ADDRESSES: usize = 8;

/// `addresses` as a device reached at `first` (it answered there), and told of `others`, keeps them: `first` first,
/// then the others, then those known before, each once, `MOST_ADDRESSES` at most (no `first`: those known before
/// first, then the others). Whether they changed.
fn reached_first(addresses: &mut Vec<SocketAddr>, first: Option<SocketAddr>, others: &[SocketAddr]) -> bool {
    let known = addresses.clone();
    let mut now = Vec::new();
    let order: Vec<&SocketAddr> = match &first {
        Some(first) => std::iter::once(first).chain(others).chain(&known).collect(),
        None => known.iter().chain(others).collect(),
    };
    for address in order {
        if !now.contains(address) {
            now.push(*address);
        }
    }
    now.truncate(MOST_ADDRESSES);
    let changed = now != *addresses;
    *addresses = now;
    changed
}

impl Added {
    /// Reached at `first` (it answered there), and told at `others` too: `first` first, then the others, then those
    /// known before, each once, `MOST_ADDRESSES` at most. Whether that changed what is kept.
    pub fn reached_at(&mut self, first: SocketAddr, others: &[SocketAddr]) -> bool {
        reached_first(&mut self.addresses, Some(first), others)
    }
}

impl Kept {
    /// Whether what `sender` sends is taken without asking: it presented the certificate of a PC paired whose files are
    /// taken so, or of a device trusted. A paired PC's switch alone decides for it: one kept among the devices trusted
    /// too (as versions to 0.5.10 kept each paired PC that sent) is not taken for that.
    pub fn trusts(&self, sender: &Sender) -> bool {
        sender.verified
            && match self.paired_with(&sender.fingerprint) {
                Some(paired) => paired.files,
                None => self.trusted.iter().any(|trusted| trusted.fingerprint.eq_ignore_ascii_case(&sender.fingerprint)),
            }
    }

    /// The PC of `fingerprint` paired no longer, and nothing of what it was paired by trusted either (see `trusts`): it
    /// is asked about from now on as any device is.
    pub fn unpair(&mut self, fingerprint: &str) {
        let Some(at) = self.paired.iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(fingerprint)) else { return };
        let gone = self.paired.remove(at);
        self.trusted.retain(|trusted| !gone.certificates().any(|was| was.eq_ignore_ascii_case(&trusted.fingerprint)));
    }

    /// No certificate a paired PC has, or was paired by before, trusted as a device's: the PC's switch alone says whether
    /// what it sends is taken without asking, and one it no longer has is asked about as any device is.
    /// Whether any was.
    pub fn trust_none_paired(&mut self) -> bool {
        let Kept { trusted, paired, .. } = self;
        let before = trusted.len();
        trusted.retain(|trusted| !paired.iter().flat_map(Paired::certificates).any(|known| known.eq_ignore_ascii_case(&trusted.fingerprint)));
        trusted.len() != before
    }

    /// Whether nearby transfer runs: receiving, wanted to send alone (see `send`), or for the PCs paired (and those
    /// still to be told they no longer are).
    pub fn runs(&self) -> bool {
        self.on || self.send || !self.paired.is_empty() || !self.unpaired.is_empty()
    }

    /// The PC paired with this one by the certificate of `fingerprint`, if it is.
    pub fn paired_with(&self, fingerprint: &str) -> Option<&Paired> {
        self.paired.iter().find(|paired| paired.fingerprint.eq_ignore_ascii_case(fingerprint))
    }

    /// Whether the PC of `fingerprint` may control this one: paired, let do so (see `Paired::controls_me`), and the
    /// remote on.
    pub fn controlled_by(&self, fingerprint: &str) -> bool {
        !self.remote_off && self.paired_with(fingerprint).is_some_and(Paired::controls_me)
    }

    /// The PC of `fingerprint`, called `alias`, reached at `at` (the first where it answered, the others where it is
    /// told to be), the same PC as it stays across Glance installed anew on it as `machine` says (where it told it),
    /// paired from now on: trusted no longer (being paired holds that), by this certificate nor by one it had, paired before, its switches and when it last
    /// viewed this PC kept. Paired before by another certificate as the same PC (Glance installed anew there), that
    /// pairing is this one now: its switches kept, and the certificate it was paired by kept among those it `was`.
    pub fn pair(&mut self, fingerprint: &str, alias: &str, at: &[SocketAddr], machine: Option<&str>) {
        // (Removed before and not yet told so: told now, the removal would undo this pairing on the other PC.)
        self.unpaired.retain(|unpaired| !unpaired.fingerprint.eq_ignore_ascii_case(fingerprint));
        let was = self.paired.iter().position(|paired| paired.fingerprint.eq_ignore_ascii_case(fingerprint)).map(|at| self.paired.remove(at));
        // (Its pairings of before by the certificates it no longer has, the latest last. None of them is told it is
        // removed: no PC holds those certificates any longer.)
        let mut before = Vec::new();
        if let Some(machine) = machine {
            let mut index = 0;
            while index < self.paired.len() {
                if self.paired[index].machine.as_deref() == Some(machine) {
                    before.push(self.paired.remove(index));
                } else {
                    index += 1;
                }
            }
        }
        let latest = before.iter().max_by_key(|before| before.since).cloned();
        let mut certificates: Vec<String> = Vec::new();
        let known = was.iter().chain(&before).flat_map(|paired| paired.was.iter()).chain(before.iter().map(|before| &before.fingerprint));
        for certificate in known {
            if !certificate.eq_ignore_ascii_case(fingerprint) && !certificates.iter().any(|kept| kept.eq_ignore_ascii_case(certificate)) {
                certificates.push(certificate.to_ascii_uppercase());
            }
        }
        // (Added by its address, it is kept paired with them, its addresses known.)
        let added = self.added.iter().position(|added| added.fingerprint.eq_ignore_ascii_case(fingerprint)).map(|at| self.added.remove(at));
        let kept = was.or(latest).unwrap_or_default();
        let mut paired = Paired { fingerprint: fingerprint.to_ascii_uppercase(), alias: alias.to_string(), since: seconds(), machine: machine.map(str::to_string).or(kept.machine.clone()), was: certificates, ..kept };
        if let Some(added) = added.filter(|added| !added.addresses.is_empty()) {
            paired.reached_at(Some(added.addresses[0]), &added.addresses[1..]);
        }
        if let Some((first, others)) = at.split_first() {
            paired.reached_at(Some(*first), others);
        }
        self.paired.push(paired);
        self.trust_none_paired();
    }
}

impl Paired {
    /// The certificates it is known by (their fingerprints): its own, then those it was paired by before.
    fn certificates(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.fingerprint).chain(&self.was)
    }

    /// Reached at `first`, and told of `others`: kept as a device added by its address keeps them (see
    /// `Added::reached_at`). Reached through a tunnel across networks (no `first`: none of its addresses answered),
    /// those it told are kept after those known. Whether that changed what is kept.
    pub fn reached_at(&mut self, first: Option<SocketAddr>, others: &[SocketAddr]) -> bool {
        reached_first(&mut self.addresses, first, others)
    }
}

impl Kept {

    /// `sender` trusted from now on, where it presented its certificate (else it cannot be: nothing changes); trusted
    /// already, its name and when it last sent kept.
    pub fn trust(&mut self, sender: &Sender) {
        if sender.verified {
            self.trust_proven(&sender.fingerprint, &sender.alias, sender.kind.clone(), sender.glance, true);
        }
    }

    /// `sender`, taken without asking, sent: a device trusted's name and when it last did kept. It is trusted no more
    /// for that than it was (a paired PC is taken by its switch, see `trusts`).
    pub fn sent(&mut self, sender: &Sender) {
        if let Some(trusted) = self.trusted.iter_mut().find(|trusted| trusted.fingerprint.eq_ignore_ascii_case(&sender.fingerprint)) {
            trusted.alias = sender.alias.clone();
            trusted.glance |= sender.glance;
            trusted.last = seconds();
        }
    }

    /// The device that proved it holds the certificate of `fingerprint` (it presented it as it sent, or as this PC
    /// reached it pinned to it), called `alias`, of `kind`, Glance's or not (`glance`), trusted from now on. Trusted
    /// already, its name kept, and, where it `sent`, when it last did. A paired PC's or phone's switch says whether its
    /// files are taken without asking, and is turned on instead.
    pub fn trust_proven(&mut self, fingerprint: &str, alias: &str, kind: Option<String>, glance: bool, sent: bool) {
        if let Some(paired) = self.paired.iter_mut().find(|paired| paired.fingerprint.eq_ignore_ascii_case(fingerprint)) {
            paired.files = true;
            return;
        }
        let now = seconds();
        match self.trusted.iter_mut().find(|trusted| trusted.fingerprint.eq_ignore_ascii_case(fingerprint)) {
            Some(trusted) => {
                trusted.alias = alias.to_string();
                trusted.glance |= glance;
                if sent {
                    trusted.last = now;
                }
                self.phones_direct.extend(trusted.phone.clone());
            }
            None => self.trusted.push(Trusted { fingerprint: fingerprint.to_ascii_uppercase(), alias: alias.to_string(), kind, last: if sent { now } else { 0 }, since: now, phone: None, glance, later: Default::default() }),
        }
    }
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Random hex, `bytes` of it.
fn random(bytes: usize) -> String {
    let mut drawn = vec![0u8; bytes];
    getrandom::getrandom(&mut drawn).expect("random bytes");
    drawn.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `device`, not known yet, may be beside the `devices` known: there is room for it (see `KNOWN`), or it is one
/// `known` to this PC. One that proved itself takes the place of the one heard longest ago that never did.
fn room_for(devices: &mut HashMap<String, Device>, device: &Device, known: impl Fn(&str) -> bool) -> bool {
    devices.retain(|_, device| device.heard.elapsed() < discover::FRESH);
    let counted = counted_as(device.address);
    let there = devices.values().filter(|other| counted_as(other.address) == counted).count();
    if (there < KNOWN_EACH && devices.len() < KNOWN) || known(&device.fingerprint) {
        return true;
    }
    let only_said = |other: &&Device| !other.proven && (there < KNOWN_EACH || counted_as(other.address) == counted) && !known(&other.fingerprint);
    let oldest = device.proven.then(|| devices.values().filter(only_said).min_by_key(|other| other.heard).map(|other| other.fingerprint.clone())).flatten();
    oldest.is_some_and(|oldest| devices.remove(&oldest).is_some())
}

/// Who a caller is counted as, of those answered at once (see `AT_ONCE_EACH`): its address, or over IPv6 its network's
/// (the first 64 bits), for a device is given all the addresses of one.
pub fn counted_as(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) if v6.to_ipv4_mapped().is_none() => IpAddr::V6(std::net::Ipv6Addr::from(u128::from(v6) & !((1u128 << 64) - 1))),
        other => other,
    }
}

/// A name a sending gave a file, as it may be shown: its last part (no folder of the sender's), without what cannot
/// stand in a name, at most 200 characters; nothing left, "file".
pub fn shown_name(given: &str) -> String {
    let kept = shown_part(given.rsplit(['/', '\\']).next().unwrap_or_default());
    if kept.is_empty() { "file".to_string() } else { kept }
}

/// A name a sending gave a file, as it is kept: its place in the folder it was sent in, where it was sent in one
/// ("folder/inner/name", as LocalSend names the files of a folder), each part as a name may be (see `shown_part`), a
/// part that names no folder of its own ("", ".", "..") left out, so that it never reaches out of the folder it is put
/// in. Nothing left, "file".
pub fn shown_path(given: &str) -> String {
    let parts: Vec<String> = given.split(['/', '\\']).map(shown_part).filter(|part| !part.is_empty()).collect();
    if parts.is_empty() { "file".to_string() } else { parts.join("/") }
}

/// One part of a name a sending gave (a file's, or a folder's it is in), without what cannot stand in a name, at most
/// 200 characters: nothing where nothing is left, or it names no folder of its own ("." or "..").
fn shown_part(part: &str) -> String {
    let kept: String = part.chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).take(200).collect();
    let kept = kept.trim().trim_end_matches('.').trim().to_string();
    if kept == "." || kept == ".." { String::new() } else { kept }
}

/// The kind of file a name says (the extension of its last part: letters and digits, at most 8, small).
fn extension(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or_default();
    let after = last.rsplit_once('.').map_or("", |(_, after)| after);
    if after.chars().all(|c| c.is_ascii_alphanumeric()) && after.len() <= 8 {
        after.to_ascii_lowercase()
    } else {
        String::new()
    }
}

/// What a file still being written is called in the inbox, after its number. No file that came whole is called so,
/// whatever its sender named it (see `extension`: letters and digits alone).
const UNFINISHED: &str = ".part~";

/// What a file of a sending is as it comes.
struct Incoming {
    offered: Offered,
    sha256: Option<String>,
    token: String,
    /// Its bytes come so far (while it is being written), or come whole: its name in the inbox.
    done: u64,
    came: Option<String>,
    writing: bool,
    /// It was begun, and the most of it that ever came (it may begin over).
    begun: bool,
    most: u64,
    /// Where it is written as it comes in pieces, each asked of its own (a phone's browser sends so: see `page`).
    pieces: Option<Writing>,
}

/// A receiving: from whom, its files, when it last moved.
struct Session {
    id: String,
    from: Sender,
    files: HashMap<String, Incoming>,
    touched: Instant,
    /// When more of it came than ever had: a file begun over brings nothing new till it is past where it was.
    gained: Instant,
    told: Instant,
    /// The room it takes for what is still to come (let go of as it ends).
    room: Taken,
    /// What came whole of it so far, written down as each file does (none before the first).
    so_far: Option<SoFar>,
}

impl Session {
    fn total(&self) -> u64 {
        self.files.values().map(|file| file.offered.size).sum()
    }

    /// What has come let go of from the room it took.
    fn came_so_far(&mut self) {
        let left = self.total().saturating_sub(self.done());
        self.room.left(left);
    }

    fn done(&self) -> u64 {
        self.files.values().map(|file| if file.came.is_some() { file.offered.size } else { file.done }).sum()
    }

    /// Its file `id` is to come from its start. One begun before may be begun over only within `IDLE` of anything new having
    /// come: one that fails again and again would hold this PC for ever.
    fn begins(&mut self, id: &str) -> Result<(), Refused> {
        let file = self.files.get_mut(id).expect("the file is the session's");
        if file.begun && self.gained.elapsed() > IDLE {
            return Err((403, "nothing new came for too long"));
        }
        if !file.begun {
            file.begun = true;
            self.gained = Instant::now();
        }
        self.touched = Instant::now();
        Ok(())
    }

    /// `done` bytes of its file `id` have come.
    fn reached(&mut self, id: &str, done: u64) {
        let file = self.files.get_mut(id).expect("the file is the session's");
        file.done = done;
        self.touched = Instant::now();
        if done > file.most {
            file.most = done;
            self.gained = self.touched;
        }
    }

    fn whole(&self) -> bool {
        self.files.values().all(|file| file.came.is_some())
    }

    /// Its file `id` come whole, as `name` in `inbox`: written down in `receipts` before its sender is told so (it may
    /// delete its own then, and this helper may end before the sending does). Not written down, the file is gone and
    /// has not come.
    fn came(&mut self, id: &str, name: String, inbox: &Path, receipts: &Path) -> Result<(), Refused> {
        let file = self.files.get_mut(id).expect("the file is the session's");
        let came = Came { file: name, name: file.offered.name.clone(), size: file.offered.size, kind: file.offered.kind.clone() };
        let written = match &mut self.so_far {
            Some(so_far) => so_far.add(&came),
            None => SoFar::begin(receipts, &self.id, &self.from).and_then(|begun| self.so_far.insert(begun).add(&came)),
        };
        if let Err(error) = written {
            crate::journal::note(format!("nearby: what came of {} cannot be written down ({error})", self.id));
            let _ = std::fs::remove_file(inbox.join(&came.file));
            file.done = 0;
            return Err((500, "the file cannot be written down"));
        }
        file.came = Some(came.file);
        Ok(())
    }
}

/// How what is kept for nearby transfer is changed (written to the helper's configuration).
type Keeping = Arc<dyn Fn(&dyn Fn(&mut Kept)) + Send + Sync>;

/// This PC as a receiver: its certificate, what it says of itself (called as its computer is, but where what it keeps
/// names it otherwise: see `me`), what it keeps, where what comes is written, whom it tells.
pub struct Receiver {
    pub own: tls::Own,
    pub info: Info,
    tls: Arc<rustls::ServerConfig>,
    inbox: PathBuf,
    /// Where a receiving that ended is written down (see `Receipt`), for Glance to take in.
    receipts: PathBuf,
    told: Arc<dyn Told>,
    kept: Box<dyn Fn() -> Kept + Send + Sync>,
    keep: Keeping,
    /// The paired PCs whose viewing of this one is being written (see `Receiver::viewed_by`).
    viewing: Arc<Mutex<HashSet<String>>>,
    /// The receiving going on, and whether a device is being asked about (another meanwhile is turned away).
    session: Mutex<Option<Session>>,
    /// The device whose sending the user is being asked about (one at a time).
    asking: Mutex<Option<Sender>>,
    /// The devices heard lately (see `discover`).
    pub devices: Mutex<HashMap<String, Device>>,
    /// Where other devices reach this PC, network by network (see `discover::addresses`), as last looked at.
    addresses: Mutex<Vec<discover::Address>>,
    callers: Mutex<HashMap<IpAddr, usize>>,
    /// The pages of phones paired by the browser that are open, and what is offered them (see `page`).
    pub pages: page::Pages,
    /// The pairing asked of this PC (see `pair`).
    pub pairings: pair::Pairings,
    /// This PC's readings while a paired PC views it (see `pcs`).
    pub mirror: pcs::Mirror,
    /// What plays on this PC and how loud, read and controlled for a paired PC viewing it (see `pcs`).
    pub player: pcs::Player,
    /// The paired PCs whose folder to fetch is being listed (one at a time for each).
    pub listings: pcs::Listings,
    /// The room the receiving and the fetches going take on the inbox's drive.
    pub room: Room,
    /// The receivings over whose receipt could not be written yet (see `write_receipts`).
    unwritten: Mutex<Vec<Unwritten>>,
    /// What was written down of a receiving the helper ended in could not be read as it started: tried again.
    unread: AtomicBool,
    /// This PC across networks: its room on the introducer, the tunnels to and from paired PCs (see `across`).
    pub across: Arc<across::Across>,
}

/// What goes wrong with a request: its status, and what is said of it.
type Refused = (u16, &'static str);

/// The room on the inbox's drive that the receiving and the fetches going take for what they still write: each takes
/// what it will write before it begins (see `Room::take`), and lets it go as it writes it, and as it ends.
#[derive(Clone, Default)]
pub struct Room(Arc<Mutex<u64>>);

/// Room taken: `bytes` still to be written into it.
pub struct Taken {
    room: Room,
    bytes: u64,
}

impl Room {
    /// `bytes` taken, where the drive of `inbox` has them free beyond `ROOM_LEFT` and what is taken already (a drive
    /// whose room cannot be told, as `limits` takes it, has room).
    pub fn take(&self, inbox: &Path, bytes: u64) -> Option<Taken> {
        let mut taken = self.0.lock().unwrap();
        if free_space(inbox).is_some_and(|free| free.saturating_sub(ROOM_LEFT).saturating_sub(*taken) < bytes) {
            return None;
        }
        *taken += bytes;
        Some(Taken { room: self.clone(), bytes })
    }

    /// What is taken now.
    pub fn taken(&self) -> u64 {
        *self.0.lock().unwrap()
    }
}

impl Taken {
    /// `bytes` still to be written: what was written meanwhile let go of (the drive's free room counts it now).
    pub fn left(&mut self, bytes: u64) {
        let mut taken = self.room.0.lock().unwrap();
        *taken = taken.saturating_sub(self.bytes) + bytes;
        self.bytes = bytes;
    }
}

/// The inbox's files (their names, folded) that the receipts in `receipts` name, and what was written down of a sending
/// not over (see `SoFar`): none where any of these could not be read, or the folder listed, or a receipt is broken (see
/// `Receipt::BROKEN`): what it named is not known.
fn named_by_receipts(receipts: &Path) -> Option<std::collections::HashSet<String>> {
    let mut named = std::collections::HashSet::new();
    let entries = match std::fs::read_dir(receipts) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(named),
        Err(_) => return None,
    };
    for entry in entries {
        let path = entry.ok()?.path();
        let receipt = if path.extension().is_some_and(|extension| extension == Receipt::BROKEN) {
            return None;
        } else if path.extension().is_some_and(|extension| extension == "json") {
            Some(serde_json::from_slice::<Receipt>(&std::fs::read(&path).ok()?).ok()?)
        } else if path.extension().is_some_and(|extension| extension == SoFar::KIND) {
            let (receipt, whole) = SoFar::read(&std::fs::read(&path).ok()?);
            if !whole {
                return None;
            }
            receipt
        } else {
            None
        };
        named.extend(receipt.into_iter().flat_map(|receipt| receipt.files).map(|came| came.file.to_lowercase()));
    }
    Some(named)
}

/// The sendings a helper that ended was receiving, over: each written down in `receipts` as they came (see `SoFar`), all
/// but one that is `going`, given the receipt of what came whole of it and is still in `inbox`. (One whose receipt was
/// written, and taken in since, has nothing there.) Those whose receipt cannot be written now are given back, for later, and
/// whether one could not be read now. Glance is `told` of each: it may have looked for what came before its receipt was
/// there.
fn ended_with_the_helper(receipts: &Path, inbox: &Path, told: &dyn Told) -> (Vec<Unwritten>, bool) {
    let (mut unwritten, mut unread) = (Vec::new(), false);
    let entries = match std::fs::read_dir(receipts) {
        Ok(entries) => entries,
        Err(error) => return (unwritten, error.kind() != std::io::ErrorKind::NotFound),
    };
    for path in entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == SoFar::KIND)) {
        // (Its receipt is there: written, and this not taken away after. That one stands as it is, its files by their
        // places in it: some of them may be on the station already.)
        match std::fs::read(path.with_extension("json")) {
            Ok(there) if serde_json::from_slice::<Receipt>(&there).is_ok() => {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                unread = true;
                continue;
            }
        }
        let Ok(read) = std::fs::read(&path) else {
            unread = true;
            continue;
        };
        let (receipt, whole) = SoFar::read(&read);
        // (Part of it may be lost, in a power cut under a version that did not see it onto the disk: what else came is not
        // known, and stays in the inbox while this is there, see `Receipt::BROKEN`. This one is there till that is.)
        if !whole {
            if private::write(&receipts.join(format!("{}-lost.{}", path.file_stem().unwrap_or_default().to_string_lossy(), Receipt::BROKEN)), &read).is_err() {
                unread = true;
                continue;
            }
            crate::journal::note(format!("nearby: what was written down of a sending is broken, what came of it stays in the inbox ({})", path.display()));
        }
        if let Some(mut receipt) = receipt {
            // (One that cannot be looked at now is not gone.)
            receipt.files.retain(|came| std::fs::metadata(inbox.join(&came.file)).map_or_else(|error| error.kind() != std::io::ErrorKind::NotFound, |meta| meta.is_file()));
            crate::journal::note(format!("nearby: the helper ended before the sending of {} did: {} files came", receipt.from.alias, receipt.files.len()));
            if !receipt.files.is_empty() {
                let over = Unwritten { receipt, so_far: path, short: Some("the helper ended".into()) };
                match over.write(receipts) {
                    Ok(()) => told.tell(over.came()),
                    Err(_) => unwritten.push(over),
                }
                continue;
            }
        }
        let _ = std::fs::remove_file(&path);
    }
    (unwritten, unread)
}

/// A receiving over: its receipt, to take the place of what was written down of it as it came (`so_far`), and why it ended
/// before all of it came (`short`).
struct Unwritten {
    receipt: Receipt,
    so_far: PathBuf,
    short: Option<String>,
}

impl Unwritten {
    /// The receipt written into `receipts`, and only then what it takes the place of gone: one of the two always names the
    /// files that came. (A broken one of its own among that: see `Receipt::BROKEN`.)
    fn write(&self, receipts: &Path) -> std::io::Result<()> {
        self.receipt.write(receipts)?;
        let _ = std::fs::remove_file(receipts.join(format!("{}.{}", self.receipt.session, Receipt::BROKEN)));
        let _ = std::fs::remove_file(&self.so_far);
        Ok(())
    }

    /// What Glance is told as its receipt is there.
    fn came(&self) -> Event {
        Event::Came { session: self.receipt.session.clone(), from: self.receipt.from.clone(), files: self.receipt.files.clone(), short: self.short.clone() }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut taken = self.room.0.lock().unwrap();
        *taken = taken.saturating_sub(self.bytes);
    }
}

impl Receiver {
    /// A receiver as `own` (its certificate) and `info` (what it says of itself), writing into `inbox`, telling
    /// `told`, reading what it keeps by `kept` and changing it by `keep`.
    pub fn new(own: tls::Own, across: Arc<across::Across>, mut info: Info, inbox: PathBuf, told: Arc<dyn Told>, kept: impl Fn() -> Kept + Send + Sync + 'static, keep: impl Fn(&dyn Fn(&mut Kept)) + Send + Sync + 'static) -> std::io::Result<Receiver> {
        let tls = own.server().map_err(std::io::Error::other)?;
        info.fingerprint = own.fingerprint.clone();
        info.version = VERSION.into();
        let receipts = Receipt::folder(&inbox);
        let (unwritten, unread) = ended_with_the_helper(&receipts, &inbox, &*told);
        // What a helper that ended was writing will not come whole, and what it wrote with no receipt written for it
        // (a receiving or a fetch cut off before it was) is no one's: gone. Only where every receipt could be read:
        // one that could not (held open meanwhile, or broken) may name what would be taken for no one's.
        // (What is not whole no receipt names.)
        let named = named_by_receipts(&receipts);
        for entry in std::fs::read_dir(&inbox).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let no_ones = name.ends_with(UNFINISHED) || named.as_ref().is_some_and(|named| !named.contains(&name));
            if no_ones && entry.path().is_file() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(Receiver { own, info, tls, inbox, receipts, told, kept: Box::new(kept), keep: Arc::new(keep), viewing: Arc::default(), session: Mutex::new(None), asking: Mutex::new(None), devices: Mutex::default(), addresses: Mutex::default(), callers: Mutex::default(), pages: page::Pages::default(), pairings: pair::Pairings::default(), mirror: pcs::Mirror::default(), player: pcs::Player::default(), listings: pcs::Listings::default(), room: Room::default(), unwritten: Mutex::new(unwritten), unread: AtomicBool::new(unread), across })
    }

    /// Serves what comes to `listener`, a thread to each, for as long as it listens.
    pub fn serve(self: &Arc<Self>, listener: TcpListener) {
        for stream in listener.incoming().flatten() {
            // (Who calls, as its address is: one over IPv4 reaches a listener of both kinds as an IPv6 address that maps
            // it, and is the same device as one heard over IPv4.)
            let Ok(from) = stream.peer_addr().map(|peer| peer.ip().to_canonical()) else { continue };
            let counted = counted_as(from);
            {
                let mut callers = self.callers.lock().unwrap();
                if callers.values().sum::<usize>() >= AT_ONCE || callers.get(&counted).copied().unwrap_or(0) >= AT_ONCE_EACH {
                    continue;
                }
                *callers.entry(counted).or_default() += 1;
            }
            let receiver = self.clone();
            std::thread::spawn(move || {
                if let Err(error) = receiver.connection(stream, from) {
                    // (Not what the other end ended itself, as a newer search does the older one's.)
                    if !matches!(error.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted) {
                        crate::journal::note(format!("nearby: {from}: {error}"));
                    }
                }
                let mut callers = receiver.callers.lock().unwrap();
                if let Some(count) = callers.get_mut(&counted) {
                    *count -= 1;
                    if *count == 0 {
                        callers.remove(&counted);
                    }
                }
            });
        }
    }

    /// One connection: its TLS, then its one request.
    fn connection(&self, stream: TcpStream, from: IpAddr) -> std::io::Result<()> {
        stream.set_read_timeout(Some(QUIET))?;
        stream.set_write_timeout(Some(QUIET))?;
        let tls = rustls::ServerConnection::new(self.tls.clone()).map_err(std::io::Error::other)?;
        let mut stream = rustls::StreamOwned::new(tls, stream);
        // (The handshake first: what certificate the sender presented is known only after it.)
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }
        let verified = stream.conn.peer_certificates().and_then(|certs| certs.first()).map(|cert| tls::fingerprint(cert));
        self.request(&mut stream, from, verified)?;
        stream.conn.send_close_notify();
        let _ = stream.flush();
        // Closed with what the sender sent still unread, the connection would be reset, and the answer lost with it:
        // this side is ended, and what still comes is let go of a while, till the sender closes too.
        let socket = stream.sock;
        socket.shutdown(std::net::Shutdown::Write)?;
        let until = Instant::now() + LINGER;
        let mut sink = vec![0u8; 64 << 10];
        while let Some(left) = until.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) {
            socket.set_read_timeout(Some(left))?;
            match (&socket).read(&mut sink) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        Ok(())
    }

    /// Reads one request from `stream` (from `from`, which presented the certificate of `verified`, if any), does it
    /// and answers.
    pub fn request<S: Read + Write>(&self, stream: &mut S, from: IpAddr, verified: Option<String>) -> std::io::Result<()> {
        let Some(mut head) = http::head(stream, false)? else { return Ok(()) };
        let path = head.path.strip_prefix(API).map(str::to_string);
        let method = head.method.clone();
        // (What Glance PCs paired ask each other: see `pcs`.)
        if let Some(path) = head.path.strip_prefix(pair::API).map(str::to_string) {
            let body = http::Body::of(&mut head, stream, false)?.whole(MOST_JSON)?;
            // (A file fetched goes as it is read, not whole into memory first.)
            if method == "GET" && path == "/fetch/file" {
                return match self.fetched_file(&head, verified.as_deref()) {
                    Ok((file, length, written, pc)) => http::answer_file(stream, file, length, written, || self.may_view(&pc)),
                    Err((status, said)) => http::answer(stream, status, Some(&json!({ "message": said }).to_string())),
                };
            }
            return match self.pcs_asked(&method, &path, &head, &body, from, verified.as_deref()) {
                Ok(Some((200, json))) => http::answer_packed(stream, &head, &json),
                Ok(Some((status, json))) => http::answer(stream, status, Some(&json)),
                Ok(None) => http::answer(stream, 200, None),
                Err((status, said)) => http::answer(stream, status, Some(&json!({ "message": said }).to_string())),
            };
        }
        let answered = match (method.as_str(), path.as_deref()) {
            ("POST", Some("/upload")) => {
                let mut body = http::Body::of(&mut head, stream, false)?;
                let done = self.upload(&head, &mut body, from);
                // (What of the body was not read is not waited for: the connection ends with the answer.)
                drop(body);
                done.map(|()| None)
            }
            (method, Some(path)) => {
                let body = http::Body::of(&mut head, stream, false)?.whole(MOST_JSON)?;
                self.asked(method, path, &head, &body, from, verified)
            }
            _ => Err((404, "no such thing")),
        };
        match answered {
            Ok(Some((status, json))) => http::answer(stream, status, Some(&json)),
            Ok(None) => http::answer(stream, 200, None),
            Err((status, said)) => http::answer(stream, status, Some(&json!({ "message": said }).to_string())),
        }
    }

    /// The most one file offered may be, and all of one sending (none: no more than any): as the station can hold
    /// them (`Kept::most_file`, `Kept::most_sending`), and leaving `ROOM_LEFT` on the drive. An offer beyond either is
    /// refused (403); Glance's app sends no more than they say (see `run::told_to_phones`).
    pub fn limits(&self) -> (u64, Option<u64>) {
        let kept = (self.kept)();
        let file = kept.most_file.map_or(MOST_FILE, |most| most.min(MOST_FILE));
        let drive = free_space(&self.inbox).map(|free| free.saturating_sub(ROOM_LEFT).saturating_sub(self.room.taken()));
        let sending = match (kept.most_sending, drive) {
            (Some(kept), Some(drive)) => Some(kept.min(drive)),
            (kept, drive) => kept.or(drive),
        };
        (file, sending)
    }

    /// What this PC says of itself now: called by its name (`Kept::name`), where that is one (it may be renamed as it
    /// runs: told so from then on), else as it was started.
    pub fn me(&self) -> Info {
        let name = (self.kept)().name;
        let port = self.info.port.unwrap_or(PORT);
        let addresses = self.addresses.lock().unwrap().iter().map(|address| SocketAddr::new(address.address, port)).collect();
        Info { alias: if name.trim().is_empty() { self.info.alias.clone() } else { name }, addresses, ..self.info.clone() }
    }

    /// What this PC says of itself, as an answer to `register` and `info`.
    fn about(&self) -> String {
        let info = &self.me();
        json!({ "alias": info.alias, "version": VERSION, "deviceModel": info.device_model, "deviceType": info.device_type, "fingerprint": info.fingerprint, "download": false, "glance": true, "addresses": info.addresses, "pair": pair::VERSION }).to_string()
    }

    /// Where other devices reach this PC, as looked at now (`discover::addresses`): kept, and Glance told where it
    /// changed.
    pub fn addressed(&self, addresses: Vec<discover::Address>) {
        let changed = {
            let mut kept = self.addresses.lock().unwrap();
            let changed = *kept != addresses;
            *kept = addresses;
            changed
        };
        if changed {
            self.tell_me();
        }
    }

    /// Glance told where other devices reach this PC.
    pub fn tell_me(&self) {
        let addresses = self.addresses.lock().unwrap().clone();
        self.told.tell(Event::Me { port: self.info.port.unwrap_or(PORT), addresses });
    }

    /// Glance told the devices seen lately, and those added by their addresses.
    pub fn tell_devices(&self) {
        // (And the pages open, which may be sent to: see `page`.)
        let devices = [self.devices_now(), self.pages.open().0].concat();
        self.told.tell(Event::Devices { devices, added: self.added() });
    }

    /// The devices added by their addresses (see `Added`), as kept now.
    pub fn added(&self) -> Vec<Added> {
        (self.kept)().added
    }

    /// What is kept of the devices added by their addresses, changed by `change` (Glance told where it changed).
    pub fn change_added(&self, change: &(dyn Fn(&mut Vec<Added>) -> bool + Sync)) {
        let changed = std::sync::atomic::AtomicBool::new(false);
        (self.keep)(&|kept| {
            if change(&mut kept.added) {
                changed.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        if changed.load(std::sync::atomic::Ordering::SeqCst) {
            self.tell_devices();
        }
    }

    fn asked(&self, method: &str, path: &str, head: &http::Head, body: &[u8], from: IpAddr, verified: Option<String>) -> Result<Option<(u16, String)>, Refused> {
        match (method, path) {
            ("GET", "/info") => Ok(Some((200, self.about()))),
            ("POST", "/register") => {
                let info: Info = serde_json::from_slice(body).map_err(|_| (400, "not a device's info"))?;
                self.heard(&info, from, verified.as_deref());
                Ok(Some((200, self.about())))
            }
            ("POST", "/prepare-upload") => self.prepare(body, from, verified).map(Some),
            // A sending cancelled by its device: the one going on (named, or the device's, unnamed: LocalSend's
            // earlier way), or, before any is, the asking about it. Its device's: from its address, and presenting
            // its certificate where it sent presenting one (another device behind the same router has its address).
            // Never a page's, which is known by no address: it cancels its own, signed (see `Receiver::cancelled_by`).
            ("POST", "/cancel") => {
                let id = head.query("sessionId");
                let ours = |sender: &Sender| sender.address == from && page::phone_of(&sender.fingerprint).is_none() && (!sender.verified || verified.as_deref().is_some_and(|presented| presented.eq_ignore_ascii_case(&sender.fingerprint)));
                let mut session = self.session.lock().unwrap();
                if session.as_ref().is_some_and(|session| id.is_none_or(|id| session.id == id) && ours(&session.from)) {
                    let ended = session.take().unwrap();
                    drop(session);
                    self.end(ended, Some("cancelled by the sender".into()));
                } else if id.is_none() {
                    drop(session);
                    // (Taken back while it is still the one asked about: held so, no other is asked about meanwhile.)
                    let asking = self.asking.lock().unwrap();
                    if asking.as_ref().is_some_and(ours) {
                        self.told.withdraw();
                    }
                }
                Ok(None)
            }
            _ => Err((404, "no such thing")),
        }
    }

    /// A device heard of (it registered, or announced itself): known as it says, at the address it spoke from (where
    /// it presented a certificate, by that one's fingerprint, whatever it said). A device known by its certificate (one
    /// added by its address over HTTPS, or one heard proven lately) is moved only by what proves it: what anyone only
    /// says of it, from elsewhere or as speaking otherwise, is not taken (files sent where it was said to be would go to
    /// whoever said so), and said from where it was proven, as it spoke there, keeps it heard.
    pub fn heard(&self, info: &Info, address: IpAddr, verified: Option<&str>) {
        let fingerprint = verified.map_or_else(|| info.fingerprint.to_ascii_uppercase(), str::to_string);
        if fingerprint.is_empty() || fingerprint.eq_ignore_ascii_case(&self.info.fingerprint) {
            return;
        }
        let device = Device {
            fingerprint: fingerprint.clone(),
            alias: shown_name(&info.alias),
            model: info.device_model.clone(),
            kind: info.device_type.clone(),
            address,
            port: info.port.unwrap_or(PORT),
            https: info.protocol.as_deref() != Some("http"),
            glance: info.glance,
            pairs: info.pair.is_some_and(|version| version >= pair::VERSION),
            heard: Instant::now(),
            proven: verified.is_some(),
        };
        let held_added = || self.added().iter().any(|added| added.https && added.fingerprint.eq_ignore_ascii_case(&fingerprint));
        let changed = {
            let mut devices = self.devices.lock().unwrap();
            let was = devices.get(&fingerprint).filter(|was| was.heard.elapsed() < discover::FRESH);
            let mut device = device.clone();
            if !device.proven {
                let there = was.is_some_and(|was| was.proven && was.address == device.address && was.port == device.port && was.https == device.https);
                if !there && (was.is_some_and(|was| was.proven) || held_added()) {
                    return;
                }
                device.proven = there;
            }
            // (Read once, if at all, for however many are looked through.)
            let kept = std::cell::LazyCell::new(|| (self.kept)());
            let known = |fingerprint: &str| {
                kept.paired_with(fingerprint).is_some() || kept.added.iter().any(|added| added.fingerprint.eq_ignore_ascii_case(fingerprint))
            };
            if was.is_none() && !room_for(&mut devices, &device, known) {
                return;
            }
            let was = devices.get(&fingerprint).filter(|was| was.heard.elapsed() < discover::FRESH);
            // (Anything Glance is told of it: what it is called and is, where, whether it can be paired.)
            let told_of = |device: &Device| serde_json::to_value(device).unwrap_or_default();
            let changed = was.is_none_or(|was| told_of(was) != told_of(&device));
            devices.insert(fingerprint.clone(), device);
            changed
        };
        // A device added by its address that proved itself (a certificate presented, or reached pinned to it): kept as
        // reached where it spoke from, and at the addresses it tells of, its name as it says now.
        if verified.is_some() && self.added().iter().any(|added| added.fingerprint.eq_ignore_ascii_case(&fingerprint)) {
            let at = SocketAddr::new(address, device.port);
            self.change_added(&|added| {
                let Some(added) = added.iter_mut().find(|added| added.fingerprint.eq_ignore_ascii_case(&fingerprint)) else { return false };
                let named = added.alias != device.alias || added.model != device.model;
                added.alias = device.alias.clone();
                added.model = device.model.clone();
                added.reached_at(at, &info.addresses) || named
            });
        }
        if changed {
            self.tell_devices();
        }
    }

    /// The devices not heard within `discover::FRESH` let go, Glance told where any were (they are listed no longer,
    /// a device added shown as not answering): looked at now and then.
    pub fn let_go_quiet(&self) {
        let gone = {
            let mut devices = self.devices.lock().unwrap();
            let before = devices.len();
            devices.retain(|_, device| device.heard.elapsed() < discover::FRESH);
            devices.len() != before
        };
        // (A page closed is gone too.)
        let closed = self.pages.open().1;
        if gone || closed {
            self.tell_devices();
        }
    }

    /// The devices heard within `discover::FRESH`, newest first.
    pub fn devices_now(&self) -> Vec<Device> {
        let mut devices = self.devices.lock().unwrap();
        devices.retain(|_, device| device.heard.elapsed() < discover::FRESH);
        let mut now: Vec<Device> = devices.values().cloned().collect();
        now.sort_by_key(|device| std::cmp::Reverse(device.heard));
        now
    }

    /// A sending offered (`prepare-upload`): taken (trusted, or the user says so), a receiving begun and each file's
    /// token given; else why not. A message (LocalSend's way of sending words: one text "file" whose words are given
    /// whole as its preview) is taken as words: nothing of it is uploaded (answered 204), and it is written down for
    /// Glance at once (see `message`).
    fn prepare(&self, body: &[u8], from: IpAddr, verified: Option<String>) -> Result<(u16, String), Refused> {
        let asked: Value = serde_json::from_slice(body).map_err(|_| (400, "not a sending"))?;
        let info: Info = asked.get("info").cloned().and_then(|info| serde_json::from_value(info).ok()).ok_or((400, "no info of the sender"))?;
        let offered = asked.get("files").and_then(Value::as_object).ok_or((400, "no files"))?;
        if offered.len() > MOST_FILES {
            return Err((400, "too many files"));
        }
        let kept = (self.kept)();
        // (Running to send alone, this PC takes nothing.)
        if !kept.on {
            return Err((403, "not receiving"));
        }
        let (most_file, most_sending) = self.limits();
        let message = match (offered.len(), offered.values().next()) {
            (1, Some(file)) if file.get("fileType").and_then(Value::as_str).is_some_and(|kind| kind.starts_with("text/")) => file.get("preview").and_then(Value::as_str).filter(|words| !words.trim().is_empty()).map(str::to_string),
            _ => None,
        };
        let mut files = Vec::new();
        for (id, file) in offered {
            let size = file.get("size").and_then(Value::as_u64).ok_or((400, "a file with no size"))?;
            if size > most_file {
                return Err((403, "a file too large"));
            }
            let name = shown_path(file.get("fileName").and_then(Value::as_str).unwrap_or_default());
            let kind = file.get("fileType").and_then(Value::as_str).unwrap_or("application/octet-stream").chars().take(100).collect();
            let sha256 = file.get("sha256").and_then(Value::as_str).filter(|hash| hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_ascii_lowercase);
            let words = message.as_ref().map(|words| words.chars().take(WORDS_SHOWN).collect());
            files.push((Offered { id: id.chars().take(200).collect(), name, size, kind, words }, sha256));
        }
        if files.is_empty() {
            return Ok((204, String::new()));
        }
        let total = files.iter().try_fold(0u64, |total, (file, _)| total.checked_add(file.size)).ok_or((400, "sizes beyond counting"))?;
        if most_sending.is_some_and(|most| total > most) {
            return Err((403, "no room for them"));
        }
        let sender = Sender {
            alias: shown_name(&info.alias),
            model: info.device_model.clone(),
            kind: info.device_type.clone(),
            fingerprint: verified.clone().unwrap_or_else(|| info.fingerprint.to_ascii_uppercase()),
            verified: verified.is_some(),
            address: from,
            glance: info.glance,
        };
        if sender.fingerprint.is_empty() {
            return Err((400, "no fingerprint"));
        }
        if message.is_none() {
            self.room_for_one()?;
        }
        if !kept.trusts(&sender) {
            let answer = self.asked_about(&sender, &files.iter().map(|(file, _)| file.clone()).collect::<Vec<_>>(), &kept)?;
            if answer.trust && sender.verified {
                (self.keep)(&|kept: &mut Kept| kept.trust(&sender));
            }
        } else {
            (self.keep)(&|kept: &mut Kept| kept.sent(&sender));
        }
        if let Some(words) = message {
            self.message(sender, words)?;
            return Ok((204, String::new()));
        }
        let (id, tokens) = self.begin(sender, files)?;
        Ok((200, json!({ "sessionId": id, "files": tokens }).to_string()))
    }

    /// Room for a receiving: one at a time (another, or one being asked about, turns this away: the sender may try
    /// again), one nothing came for in `IDLE` given up first. (A message is no receiving: it comes whole with its offer.)
    fn room_for_one(&self) -> Result<(), Refused> {
        let mut session = self.session.lock().unwrap();
        if session.as_ref().is_some_and(|going| going.touched.elapsed() > IDLE) {
            let stale = session.take().unwrap();
            drop(session);
            self.end(stale, Some("nothing came for too long".into()));
        } else if session.is_some() {
            return Err((409, "another sending is being received"));
        }
        Ok(())
    }

    /// The user asked whether to take what `sender` offers (`files`), one device at a time, where devices not trusted
    /// are asked about at all (`kept`): taken, with whether to trust it; else why not.
    fn asked_about(&self, sender: &Sender, files: &[Offered], kept: &Kept) -> Result<Answer, Refused> {
        if kept.others_refused {
            return Err((403, "not taken from devices not trusted"));
        }
        {
            let mut asking = self.asking.lock().unwrap();
            if asking.is_some() {
                return Err((409, "another device is being asked about"));
            }
            *asking = Some(sender.clone());
        }
        let answer = self.told.ask(&Asked { from: sender.clone(), files: files.to_vec() });
        *self.asking.lock().unwrap() = None;
        let answer = answer.unwrap_or_default();
        crate::journal::note(format!("nearby: {} ({}) offered {} files: {}", sender.alias, sender.address, files.len(), if answer.take { "taken" } else { "refused" }));
        if !answer.take {
            return Err((403, "refused"));
        }
        Ok(answer)
    }

    /// A receiving begun of `files` from `sender` (Glance told it is coming): its id, and each file's token by its id.
    fn begin(&self, sender: Sender, files: Vec<(Offered, Option<String>)>) -> Result<(String, serde_json::Map<String, Value>), Refused> {
        let id = random(16);
        let mut tokens = serde_json::Map::new();
        let mut incoming = HashMap::new();
        for (offered, sha256) in files {
            let token = random(16);
            tokens.insert(offered.id.clone(), Value::String(token.clone()));
            incoming.insert(offered.id.clone(), Incoming { offered, sha256, token, done: 0, came: None, writing: false, begun: false, most: 0, pieces: None });
        }
        let total = incoming.values().map(|file: &Incoming| file.offered.size).sum();
        let room = self.room.take(&self.inbox, total).ok_or((403, "no room for them"))?;
        let session = Session { id: id.clone(), from: sender.clone(), files: incoming, touched: Instant::now(), gained: Instant::now(), told: Instant::now(), room, so_far: None };
        let offered: Vec<Offered> = session.files.values().map(|file| file.offered.clone()).collect();
        {
            let mut going = self.session.lock().unwrap();
            if going.is_some() {
                return Err((409, "another sending is being received"));
            }
            *going = Some(session);
        }
        self.told.tell(Event::Coming { session: id.clone(), from: sender, files: offered });
        Ok((id, tokens))
    }

    /// One file of the receiving going on (`upload`), as its body comes: written into the inbox, checked to be as
    /// long as it was said to be (and, where its hash was said, to be that), and kept by a name of this PC's.
    fn upload(&self, head: &http::Head, body: &mut impl Read, from: IpAddr) -> Result<(), Refused> {
        let (id, file_id, token) = (head.query("sessionId").unwrap_or_default(), head.query("fileId").unwrap_or_default(), head.query("token").unwrap_or_default());
        let (size, sha256, extension_of) = {
            let mut session = self.session.lock().unwrap();
            let session = session.as_mut().filter(|session| session.id == id).ok_or((403, "no such receiving"))?;
            if session.from.address != from {
                return Err((403, "not from where the sending was offered"));
            }
            let file = session.files.get(file_id).filter(|file| file.token == token).ok_or((403, "no such file"))?;
            if file.writing || file.came.is_some() {
                return Err((409, "that file is coming already"));
            }
            let what = (file.offered.size, file.sha256.clone(), extension(&file.offered.name));
            session.begins(file_id)?;
            session.files.get_mut(file_id).expect("the file is the session's").writing = true;
            what
        };
        let written = self.written(body, size, sha256.as_deref(), &extension_of, id, file_id);
        let mut session = self.session.lock().unwrap();
        let Some(going) = session.as_mut().filter(|session| session.id == id) else {
            // (Cancelled meanwhile: what came goes.)
            if let Ok(name) = written {
                let _ = std::fs::remove_file(self.inbox.join(name));
            }
            return Err((403, "the receiving was cancelled"));
        };
        let file = going.files.get_mut(file_id).expect("the file is the session's");
        file.writing = false;
        match written {
            Ok(name) => {
                going.came(file_id, name, &self.inbox, &self.receipts)?;
                going.touched = Instant::now();
                going.came_so_far();
                if going.whole() {
                    let ended = session.take().unwrap();
                    drop(session);
                    self.end(ended, None);
                }
                Ok(())
            }
            Err(refused) => {
                file.done = 0;
                Err(refused)
            }
        }
    }

    /// A file's body written into the inbox as `<random>.part~`, and, whole, named `<random>.<extension>` and marked as
    /// from the Internet: that name. (Not whole, or not as its hash said, it is gone.)
    fn written(&self, body: &mut impl Read, size: u64, sha256: Option<&str>, extension: &str, session: &str, file_id: &str) -> Result<String, Refused> {
        let mut writing = Writing::begin(&self.inbox)?;
        let mut chunk = vec![0u8; 256 << 10];
        // (What it wrote let go of, its room taken again first: none of it is free twice.)
        let gone = |writing: Writing| {
            self.progressed(session, file_id, 0);
            writing.gone();
        };
        loop {
            let read = match body.read(&mut chunk) {
                Ok(read) => read,
                Err(_) => {
                    gone(writing);
                    return Err((400, "the file did not come whole"));
                }
            };
            if read == 0 {
                break;
            }
            if let Err(refused) = writing.add(&chunk[..read], size) {
                gone(writing);
                return Err(refused);
            }
            self.progressed(session, file_id, writing.done);
        }
        // (Named, or gone where it is not as it was said to be: its room taken again first, let go of as it came.)
        self.progressed(session, file_id, 0);
        writing.whole(size, sha256, extension, &self.inbox)
    }

    /// How far a file has come: kept, and Glance told of the receiving's progress (at most every `PROGRESS_EVERY`).
    fn progressed(&self, session: &str, file_id: &str, done: u64) {
        let mut going = self.session.lock().unwrap();
        let Some(going) = going.as_mut().filter(|going| going.id == session) else { return };
        going.reached(file_id, done);
        going.came_so_far();
        if going.told.elapsed() >= PROGRESS_EVERY {
            going.told = Instant::now();
            self.told.tell(Event::Progress { session: session.to_string(), done: going.done(), of: going.total() });
        }
    }

    /// A receiving over (`short`: why before all of it came): Glance told what came whole.
    fn end(&self, session: Session, short: Option<String>) {
        let mut came = Vec::new();
        for file in session.files.into_values() {
            // (What came of a file in pieces before it ended goes.)
            if let Some(pieces) = file.pieces {
                pieces.gone();
            }
            if let Some(name) = file.came {
                came.push(Came { file: name, name: file.offered.name, size: file.offered.size, kind: file.offered.kind });
            }
        }
        came.sort_by(|a, b| a.name.cmp(&b.name));
        crate::journal::note(format!("nearby: from {} ({}): {} files came{}", session.from.alias, session.from.address, came.len(), short.as_deref().map(|why| format!(", then {why}")).unwrap_or_default()));
        // Written down before Glance is told: what came is Glance's to take in, told or not (it may not be there, or
        // go before it has kept it). Not written now (the drive full), Glance is told so far that the receiving is over,
        // and of what came once it is.
        if let Some(so_far) = session.so_far {
            let receipt = Receipt { session: session.id.clone(), from: session.from.clone(), files: came.clone(), words: Vec::new(), at: seconds(), fetched: None };
            let SoFar { path, out } = so_far;
            drop(out);
            let over = Unwritten { receipt, so_far: path, short: short.clone() };
            if let Err(error) = over.write(&self.receipts) {
                crate::journal::note(format!("nearby: the receipt of {} cannot be written yet ({error})", session.id));
                self.unwritten.lock().unwrap().push(over);
                came.clear();
            }
        }
        self.told.tell(Event::Came { session: session.id, from: session.from, files: came, short });
    }

    /// The receipts that could not be written as their receivings ended, written now where they can be, Glance told of each:
    /// what came is where it came to till then, written down as it came.
    fn write_receipts(&self) {
        let mut unwritten = self.unwritten.lock().unwrap();
        unwritten.retain(|over| {
            let written = over.write(&self.receipts).is_ok();
            if written {
                self.told.tell(over.came());
            }
            !written
        });
    }

    /// The words `from` sent as a message, taken: written down for Glance as a receiving of their own (with no files),
    /// and Glance told so. Not written down, they have not come.
    fn message(&self, from: Sender, words: String) -> Result<(), Refused> {
        let id = random(16);
        crate::journal::note(format!("nearby: from {} ({}): words came", from.alias, from.address));
        let receipt = Receipt { session: id.clone(), from: from.clone(), files: Vec::new(), words: vec![words], at: seconds(), fetched: None };
        if let Err(error) = receipt.write(&self.receipts) {
            crate::journal::note(format!("nearby: the receipt of {id} cannot be written ({error})"));
            return Err((500, "the words cannot be written down"));
        }
        self.told.tell(Event::Came { session: id, from, files: Vec::new(), short: None });
        Ok(())
    }

    /// A receiving nothing has come for in `IDLE`, given up (what came of it is told), and the receipts still to be written:
    /// looked at now and then.
    pub fn expire(&self) {
        self.write_receipts();
        let mut session = self.session.lock().unwrap();
        // (With none going: what one is written down in as it comes is its own.)
        if session.is_none() && self.unread.load(Ordering::Relaxed) {
            let (unwritten, unread) = ended_with_the_helper(&self.receipts, &self.inbox, &*self.told);
            self.unread.store(unread, Ordering::Relaxed);
            self.unwritten.lock().unwrap().extend(unwritten);
        }
        if session.as_ref().is_some_and(|going| going.touched.elapsed() > IDLE && going.files.values().all(|file| !file.writing)) {
            let stale = session.take().unwrap();
            drop(session);
            self.end(stale, Some("nothing came for too long".into()));
        }
    }

    /// The folder what comes is written into.
    #[cfg(test)]
    pub fn inbox(&self) -> &Path {
        &self.inbox
    }
}

/// A file being written into the inbox as it comes: as `<random>.part~` (see `UNFINISHED`), marked as from the Internet before anything of
/// it is written (the mark goes with it as it is renamed: not marked, not kept), its bytes counted and hashed.
struct Writing {
    part: PathBuf,
    stem: String,
    out: std::fs::File,
    done: u64,
    hash: Sha256,
    /// Given to its disk as it comes, once it is long enough to be, and how much of it was asked to be.
    giving: Option<Giving>,
    asked: u64,
}

/// A file given to its disk while it is written, on a thread of its own: what is left to give once it came whole is little,
/// however long the file and slow the disk. (Its sender waits for the answer a while only, Glance ten seconds: a file of some GB held in memory till then took longer, and was told as failed though it came.)
struct Giving {
    ask: SyncSender<()>,
    gives: std::thread::JoinHandle<std::io::Result<()>>,
}

impl Giving {
    fn of(file: &std::fs::File) -> std::io::Result<Giving> {
        let file = file.try_clone()?;
        let (ask, asked) = sync_channel::<()>(0);
        let gives = std::thread::Builder::new().name("glance: gives what comes to the disk".into()).spawn(move || asked.iter().try_for_each(|()| file.sync_data()))?;
        Ok(Giving { ask, gives })
    }

    /// What is written by now to be given: waits for what was asked before (no more is written than the disk takes). False
    /// where the disk did not take it.
    fn ask(&self) -> bool {
        self.ask.send(()).is_ok()
    }

    /// Over, what was asked given, or why it was not.
    fn over(self) -> std::io::Result<()> {
        drop(self.ask);
        self.gives.join().expect("giving to the disk does not panic")
    }
}

impl Writing {
    fn begin(inbox: &Path) -> Result<Writing, Refused> {
        std::fs::create_dir_all(inbox).map_err(|_| (500, "the inbox cannot be made"))?;
        let stem = random(12);
        let part = inbox.join(format!("{stem}{UNFINISHED}"));
        let out = std::fs::OpenOptions::new().write(true).create_new(true).open(&part).map_err(|_| (500, "the file cannot be written"))?;
        let mut zone = part.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        if std::fs::write(PathBuf::from(zone), b"[ZoneTransfer]\r\nZoneId=3\r\n").is_err() {
            drop(out);
            let _ = std::fs::remove_file(&part);
            return Err((500, "the file cannot be marked"));
        }
        Ok(Writing { part, stem, out, done: 0, hash: Sha256::new(), giving: None, asked: 0 })
    }

    /// `bytes` written after what came, of a file said to be `size` long.
    fn add(&mut self, bytes: &[u8], size: u64) -> Result<(), Refused> {
        if self.done + bytes.len() as u64 > size {
            return Err((400, "more came than was said"));
        }
        self.hash.update(bytes);
        self.out.write_all(bytes).map_err(|_| (500, "the file cannot be written"))?;
        self.done += bytes.len() as u64;
        if self.done - self.asked >= GIVEN_EVERY {
            self.asked = self.done;
            let giving = match &mut self.giving {
                Some(giving) => giving,
                none => none.insert(Giving::of(&self.out).map_err(|_| (500, "the file cannot be written"))?),
            };
            if !giving.ask() {
                return Err((500, "the file cannot be written"));
            }
        }
        Ok(())
    }

    /// Kept, where all `size` bytes came (and, where its hash was said, as `sha256` says), as `<random>.<extension>`:
    /// that name. Else gone. (Kept, it is on the disk: whoever sent it may delete its own as soon as it is told so.)
    fn whole(self, size: u64, sha256: Option<&str>, extension: &str, inbox: &Path) -> Result<String, Refused> {
        let Writing { part, stem, out, done, hash, giving, .. } = self;
        let given = giving.map_or(Ok(()), Giving::over);
        let gone = || {
            let _ = std::fs::remove_file(&part);
        };
        if done != size {
            gone();
            return Err((400, "less came than was said"));
        }
        if let Some(said) = sha256 {
            let made: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
            if made != said {
                gone();
                return Err((422, "not what its hash says"));
            }
        }
        let name = if extension.is_empty() { stem } else { format!("{stem}.{extension}") };
        let named = inbox.join(&name);
        let written = given.and_then(|()| out.sync_all());
        drop(out);
        if written.and_then(|()| std::fs::rename(&part, &named)).is_err() {
            gone();
            return Err((500, "the file cannot be kept"));
        }
        Ok(name)
    }

    /// Given up: what was written goes.
    fn gone(self) {
        // (No hand on it left as it goes.)
        let _ = self.giving.map(Giving::over);
        drop(self.out);
        let _ = std::fs::remove_file(&self.part);
    }
}

/// A receiving that ended with files come, or words (a message: see `Receiver::message`), written down for Glance
/// (see `Receiver::end`): Glance takes each file in once (by the session and the file), and deletes the receipt once
/// what it took in is kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub session: String,
    pub from: Sender,
    pub files: Vec<Came>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
    pub at: u64,
    /// What came was fetched from a paired PC (see `seek`), not sent: which fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<Fetched>,
}

/// A fetch a receipt holds what came of: its job (Glance's number for it) and the PC it came from (its fingerprint).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fetched {
    pub job: u64,
    pub pc: String,
}

impl Receipt {
    /// What a receipt found broken ends in (`<session>.broken`: versions before this one's did not see to it that one was on
    /// the disk). What it named stays in the inbox while it is there: which files those are is not known.
    pub const BROKEN: &'static str = "broken";

    /// Written whole into `folder` (as `<session>.json`), or not at all, through a power cut too.
    pub fn write(&self, folder: &Path) -> std::io::Result<()> {
        private::folder(folder)?;
        private::write(&folder.join(format!("{}.json", self.session)), &serde_json::to_vec(self).expect("a receipt is written"))
    }

    /// The folder receipts are written into, beside `inbox`.
    pub fn folder(inbox: &Path) -> PathBuf {
        inbox.with_file_name("receipts")
    }
}

/// What came whole of a sending not over, written down as it comes (`<session>.coming`, beside the receipts, which are
/// Glance's to take in): a line that says it is seen onto the disk (`SEEN_ONTO_DISK`), its receipt with no files, then each
/// file on a line of its own, added after those before it once it is on the disk.
/// Its receipt takes its place as the sending ends, or, where the helper ended first, as one starts again.
struct SoFar {
    path: PathBuf,
    out: std::fs::File,
}

impl SoFar {
    const KIND: &'static str = "coming";
    /// The first line of one each line of which is on the disk before what it says is answered. (Versions before this one's
    /// left it empty and pass over it: of one of theirs a power cut may have taken any part, and nothing shows that.)
    const SEEN_ONTO_DISK: &'static [u8] = b"seen onto the disk";

    fn begin(receipts: &Path, session: &str, from: &Sender) -> std::io::Result<SoFar> {
        std::fs::create_dir_all(receipts)?;
        let path = receipts.join(format!("{session}.{}", SoFar::KIND));
        let receipt = Receipt { session: session.into(), from: from.clone(), files: Vec::new(), words: Vec::new(), at: seconds(), fetched: None };
        private::write(&path, &[SoFar::SEEN_ONTO_DISK, &line(&receipt)].concat())?;
        let out = std::fs::OpenOptions::new().append(true).open(&path).inspect_err(|_| _ = std::fs::remove_file(&path))?;
        Ok(SoFar { path, out })
    }

    /// On the disk with it.
    fn add(&mut self, came: &Came) -> std::io::Result<()> {
        self.out.write_all(&line(came))?;
        self.out.sync_all()
    }

    /// The receipt of what `read` was written down of, none where it does not say whose, and whether all that was ever
    /// answered as received is shown to be in it: it is seen onto the disk, and broken nowhere but in its last line, whose
    /// file was not answered then.
    fn read(read: &[u8]) -> (Option<Receipt>, bool) {
        let mut lines = read.split(|byte| *byte == b'\n');
        let mut whole = lines.next() == Some(SoFar::SEEN_ONTO_DISK);
        let mut lines = lines.peekable();
        let Some(mut receipt) = lines.next().and_then(|first| serde_json::from_slice::<Receipt>(first).ok()) else { return (None, false) };
        while let Some(line) = lines.next() {
            // (Where the power went as the next was written, nothing but zeros may follow one that is whole.)
            let written = line.split(|byte| *byte == 0).next().unwrap_or_default();
            let read = serde_json::from_slice(written).map(|came| receipt.files.push(came));
            whole &= lines.peek().is_none() || (read.is_ok() && written.len() == line.len());
        }
        (Some(receipt), whole)
    }

    fn over(self) {
        drop(self.out);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `written` on a line of its own, begun before it: one that was cut off spoils none but itself.
fn line(written: &impl Serialize) -> Vec<u8> {
    let mut line = vec![b'\n'];
    serde_json::to_writer(&mut line, written).expect("a receipt is written");
    line
}

/// The bytes free to the user on the drive of `folder` (its nearest folder that is there).
fn free_space(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut at = folder;
    while !at.exists() {
        at = at.parent()?;
    }
    let wide: Vec<u16> = at.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(windows::core::PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(test)]
mod tests;
