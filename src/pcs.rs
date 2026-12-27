//! Other Glance PCs paired with this one (see `docs/multi-pc.md`), Glance's side: pairing as the user sees it, this
//! PC's readings told to the helper while a paired PC views it, and the readings of the PCs this PC's panels show,
//! each kept apart from this PC's own (nothing of this PC's is touched by them).
//!
//! The helper does the asking (it holds this PC's certificate and the port): what it tells comes by the nearby pipes
//! (see `nearby::heard`), and what it is told goes by them too (`nearby::command`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::panel::History;

pub mod disk;
pub mod history;
mod kept;
pub mod page;
pub mod playback;
pub mod seek;
pub mod served;
pub mod sound;
use crate::reading::{Sample, StaticInfo};
use crate::ui::seen::Seen;

/// The longest chart span the panel draws (as `panel::LONGEST_SPAN`): a PC viewed keeps its samples of it.
const LONGEST_SPAN_MS: u64 = 300_000;
/// The most a line of samples told to the helper may be let grow to (it takes lines of 8 MB).
const MOST_LINE: usize = 4 << 20;

// ---- Pairing ----

/// A PC asking to pair with this one, as the helper tells: the certificate it presented, what it calls itself, where
/// it asks from.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Asker {
    pub fingerprint: String,
    pub alias: String,
    pub address: IpAddr,
}

/// A pairing asked of this PC, its digits shown to the user to allow or decline (see `answer`).
#[derive(Clone, Debug, PartialEq)]
pub struct PairAsked {
    pub id: String,
    pub from: Asker,
    pub code: String,
}

/// How a pairing this PC asks for goes (see `pair`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Pairing {
    Reaching,
    /// The digits to compare: the user confirms them (`confirm`).
    Code { code: String },
    /// Confirmed here: the other PC's user is to allow it.
    Waiting,
    Paired,
    Declined,
    /// The other PC is pairing with another.
    Busy,
    Cancelled,
    Failed { why: String },
}

impl Pairing {
    /// Whether it is over.
    pub fn over(&self) -> bool {
        matches!(self, Pairing::Paired | Pairing::Declined | Pairing::Busy | Pairing::Cancelled | Pairing::Failed { .. })
    }
}

/// A Glance PC paired with this one, as the helper keeps it: its certificate's fingerprint, what it calls itself,
/// whether it may view this PC, whether it may control what plays here and the volume (while it may view it), and
/// whether its files are taken without asking, since when it is paired and when it last viewed this PC (seconds since
/// 1970, none: 0), where it was last reached (the address that last answered first), and the certificates the same PC
/// was paired by before Glance was installed anew on it (see `now_of`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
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
    pub was: Vec<String>,
}

impl Default for Paired {
    fn default() -> Self {
        Paired { fingerprint: String::new(), alias: String::new(), view_me: true, control_me: true, files: true, since: 0, viewed: 0, addresses: Vec::new(), was: Vec::new() }
    }
}

/// The PC paired now that was paired by the certificate `pc` before Glance was installed anew on it (the helper keeps
/// the certificates it was paired by, see `Paired::was`), where `pc` is no longer paired itself: what showed `pc` (a
/// panel, a widget, the disk organizer) shows that PC from now, as it did before.
pub fn now_of(pc: &str) -> Option<String> {
    let paired = listed();
    if paired.iter().any(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)) {
        return None;
    }
    paired.iter().find(|paired| paired.was.iter().any(|was| was.eq_ignore_ascii_case(pc))).map(|paired| paired.fingerprint.clone())
}

/// The PCs paired with this one, as the helper keeps them, in the order they were paired (read where it keeps them,
/// not asked: none kept, none).
pub fn paired() -> Vec<Paired> {
    read_paired().unwrap_or_default()
}

/// The same. None: what the helper keeps is there and cannot be read now.
fn read_paired() -> Option<Vec<Paired>> {
    let Some(path) = crate::phone::remote_config() else { return Some(Vec::new()) };
    match std::fs::read_to_string(path) {
        Ok(text) => Some(paired_of(Some(&serde_json::from_str(&text).ok()?))),
        Err(error) => (error.kind() == std::io::ErrorKind::NotFound).then(Vec::new),
    }
}

/// The PCs paired, as `paired` reads them in the order the user put them (see `ordered`), read again only where the
/// helper wrote what it keeps since they were last read, or the order changed (each panel's bar asks for them as it is
/// drawn).
pub fn listed() -> Arc<Vec<Paired>> {
    #[cfg(test)]
    if let Some(paired) = PRETENDED.lock().unwrap().clone() {
        return paired;
    }
    static LISTED: Mutex<Option<(Option<SystemTime>, Vec<String>, Arc<Vec<Paired>>)>> = Mutex::new(None);
    let written = crate::phone::phones_written();
    let order = ORDER.lock().unwrap().clone();
    let mut listed = LISTED.lock().unwrap();
    match &*listed {
        Some((read, read_in, paired)) if *read == written && *read_in == order => paired.clone(),
        _ => {
            // (Not to be read now, they are as they were last read, and read again as they are next asked for: taken for
            // none, what is known of each, its history too, would be let go of.)
            let Some(mut paired) = read_paired() else { return listed.as_ref().map(|(.., paired)| paired.clone()).unwrap_or_default() };
            ordered(&mut paired, &order);
            let paired = Arc::new(paired);
            forget_unlisted(&paired);
            *listed = Some((written, order, paired.clone()));
            paired
        }
    }
}

/// The order the user put the PCs paired in, by their fingerprints (see `Settings::pcs_order`).
static ORDER: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The PCs paired listed from now in the order `settings` keep.
pub fn follow_settings(settings: &crate::settings::Settings) {
    *ORDER.lock().unwrap() = settings.pcs_order.clone();
}

/// `paired` put in the order of `order` (fingerprints, case aside): those in it first as it has them, the rest after
/// in the order they were. A PC paired anew since Glance was installed anew on it keeps the place its certificate before
/// had (see `Paired::was`).
pub fn ordered(paired: &mut [Paired], order: &[String]) {
    let place = |fingerprint: &str| order.iter().position(|at| at.eq_ignore_ascii_case(fingerprint));
    paired.sort_by_key(|pc| place(&pc.fingerprint).or_else(|| pc.was.iter().filter_map(|was| place(was)).min()).unwrap_or(usize::MAX));
}

/// The PCs paired in the order the user put them, as kept now.
pub fn order() -> Vec<String> {
    ORDER.lock().unwrap().clone()
}

/// The PCs paired taken to be these (see `pretend_paired`).
#[cfg(test)]
static PRETENDED: Mutex<Option<Arc<Vec<Paired>>>> = Mutex::new(None);

/// The PCs paired taken to be `paired` (none: as the helper keeps them again), for a test (under `pretending`).
#[cfg(test)]
pub fn pretend_paired(paired: Option<Vec<Paired>>) {
    *PRETENDED.lock().unwrap() = paired.map(Arc::new);
}

/// What is known of PCs no longer `paired` let go of (removed here or by them), their histories with it.
fn forget_unlisted(paired: &[Paired]) {
    let mut machines = MACHINES.lock().unwrap();
    let known = machines.len();
    machines.retain(|pc, _| paired.iter().any(|paired| paired.fingerprint.eq_ignore_ascii_case(pc)));
    if machines.len() != known {
        kept::changed();
    }
}

/// What this PC is called, as nearby transfer tells the others.
pub fn own_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

fn paired_of(config: Option<&Value>) -> Vec<Paired> {
    config.and_then(|config| config.pointer("/nearby/paired")).and_then(|paired| serde_json::from_value(paired.clone()).ok()).unwrap_or_default()
}

/// Whether PCs are kept paired, or removed and still to be told so: the helper runs nearby transfer for them.
pub fn kept_in(config: Option<&Value>) -> bool {
    let listed = |at: &str| config.and_then(|config| config.pointer(at)).and_then(Value::as_array).is_some_and(|list| !list.is_empty());
    listed("/nearby/paired") || listed("/nearby/unpaired")
}

/// Pairing `job` (see `nearby::job`) with the Glance PC of `fingerprint`, found nearby or added by its address: how it
/// goes shown (`nearby::Shown::pairings`). The helper not there, it failed at once.
pub fn pair(job: u64, fingerprint: &str) {
    crate::nearby::change(|shown| {
        shown.pairings.insert(job, Pairing::Reaching);
    });
    if !crate::nearby::command(&json!({ "kind": "pair", "job": job, "fingerprint": fingerprint })) {
        crate::nearby::change(|shown| {
            shown.pairings.insert(job, Pairing::Failed { why: "the helper is not there".into() });
        });
    }
}

/// The digits of pairing `job` confirmed.
pub fn confirm(job: u64) -> bool {
    crate::nearby::command(&json!({ "kind": "pair_confirm", "job": job }))
}

/// Pairing `job` given up (the dialog closed): no longer shown, and cancelled where it goes on.
pub fn give_up(job: u64) {
    let mut going = false;
    crate::nearby::change(|shown| going = shown.pairings.remove(&job).is_some_and(|state| !state.over()));
    if going {
        crate::nearby::cancel(job);
    }
}

/// The user's answer to the pairing `id` asked of this PC.
pub fn answer(id: &str, allow: bool) {
    crate::nearby::change(|shown| shown.pair_asks.retain(|asked| asked.id != id));
    crate::nearby::command(&json!({ "kind": "pair_answer", "id": id, "allow": allow }));
}

/// The paired PC of `fingerprint` removed (here, and told so there): no longer viewed by any panel.
pub fn unpair(fingerprint: &str) -> bool {
    {
        let mut viewed = VIEWED.lock().unwrap();
        viewed.retain(|_, pc| !pc.eq_ignore_ascii_case(fingerprint));
    }
    MACHINES.lock().unwrap().retain(|pc, _| !pc.eq_ignore_ascii_case(fingerprint));
    kept::changed();
    tell_viewed();
    crate::nearby::command(&json!({ "kind": "unpair", "fingerprint": fingerprint }))
}

/// Each paired PC said hello now (the PC list opening): how each answers told as it does (see `Machine::hello`).
pub fn hello() -> bool {
    crate::nearby::command(&json!({ "kind": "hello" }))
}

// ---- This PC viewed ----

/// What the helper was last told of this PC while it is watched: its interval and hardware (as JSON), sent again
/// where either changed, and its folders (see `folders_line`).
struct Telling {
    interval_ms: u64,
    info: String,
    folders: Value,
}

/// While a paired PC views this one: what was told of it. Held while a sample is told, so that the history is told
/// whole before any new sample, and none between.
static WATCHED: Mutex<Option<Telling>> = Mutex::new(None);

/// Whether a paired PC views this one now: what only the panel shows is read each sample meanwhile (see the sampler's
/// `refresh_slow`).
pub fn watched() -> bool {
    WATCHED.lock().unwrap().is_some()
}

/// The helper says a paired PC views this one (`on`), or none does any longer: this PC's hardware, interval and
/// history told it at once where one does, its samples as they come after.
pub fn watch(on: bool) {
    if !on {
        *WATCHED.lock().unwrap() = None;
        return;
    }
    // (The settings read before `WATCHED` is taken: the sampler holds them as it asks whether this PC is watched.)
    let app = crate::app();
    let interval_ms = app.settings.lock().unwrap().interval().as_millis() as u64;
    let info = serde_json::to_string(&*app.info()).expect("the hardware is told");
    let mut watched = WATCHED.lock().unwrap();
    if !crate::nearby::command(&machine_line(&info, interval_ms)) {
        *watched = None;
        return;
    }
    let history = app.controller.history.samples();
    for line in sample_lines(history.iter().map(|sample| &**sample)) {
        crate::nearby::command(&line);
    }
    // (Its folders before its history is whole: the first answer has them.)
    let folders = folders_line();
    crate::nearby::command(&folders);
    crate::nearby::command(&json!({ "kind": "history_done" }));
    *watched = Some(Telling { interval_ms, info, folders });
}

/// What this PC's storage component tells of the folders it is told of, as the helper is told it (see
/// `crate::folders::shown`).
fn folders_line() -> Value {
    json!({ "kind": "folders", "folders": crate::folders::told_today(&crate::folders::shown()) })
}

fn machine_line(info: &str, interval_ms: u64) -> Value {
    json!({ "kind": "machine", "info": serde_json::from_str::<Value>(info).unwrap_or_default(), "interval_ms": interval_ms })
}

/// `samples` told as lines no longer than `MOST_LINE` each (but one sample longer alone).
fn sample_lines<'a>(samples: impl Iterator<Item = &'a Sample>) -> Vec<Value> {
    // (A line's words round its samples, and the comma after each but the last.)
    let round = json!({ "kind": "samples", "samples": [] }).to_string().len();
    let mut lines = Vec::new();
    let (mut line, mut size) = (Vec::new(), round);
    for sample in samples {
        let value = serde_json::to_value(sample).expect("a sample is told");
        let length = value.to_string().len() + usize::from(!line.is_empty());
        if !line.is_empty() && size + length > MOST_LINE {
            lines.push(json!({ "kind": "samples", "samples": std::mem::take(&mut line) }));
            size = round;
        }
        size += length;
        line.push(value);
    }
    if !line.is_empty() {
        lines.push(json!({ "kind": "samples", "samples": line }));
    }
    lines
}

/// A sample this PC read (`sample`, as `info` and `interval_ms` read it), told to the helper while this PC is watched:
/// its interval and hardware told again first where either changed, and its folders where they changed.
pub fn sampled(sample: &Sample, info: &StaticInfo, interval_ms: u64) {
    let mut watched = WATCHED.lock().unwrap();
    let Some(telling) = watched.as_mut() else { return };
    let info = serde_json::to_string(info).expect("the hardware is told");
    if telling.interval_ms != interval_ms || telling.info != info {
        crate::nearby::command(&machine_line(&info, interval_ms));
        telling.interval_ms = interval_ms;
        telling.info = info;
    }
    let folders = folders_line();
    if telling.folders != folders {
        crate::nearby::command(&folders);
        telling.folders = folders;
    }
    for line in sample_lines(std::iter::once(sample)) {
        crate::nearby::command(&line);
    }
}

/// The helper gone: no PC views this one through it, and what it asked of paired PCs' files and drives ends (see
/// `seek::gone`, `disk::gone`, `history::gone`). How each paired PC answered its hello holds no longer: none is said
/// till it is back.
pub fn helper_gone() {
    *WATCHED.lock().unwrap() = None;
    MACHINES.lock().unwrap().values_mut().for_each(|machine| machine.hello = None);
    seek::gone();
    disk::gone();
    history::gone();
}

// ---- The PCs this PC views ----

/// How viewing a paired PC goes, as the helper tells.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Viewing {
    #[default]
    Reaching,
    Reached,
    Lost,
    Unreached,
    Refused { why: String },
    NotRunning,
}

/// How busy a paired PC is, as its hello told (where it lets this PC view it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Loads {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
}

/// How a paired PC last answered its hello: reached or not, whether it lets this PC view it, how busy it is, and, not
/// reached, whether that is because the two networks let no direct connection through (see `docs/p2p.md`), or because it
/// was never met across networks: it is off, or its Glance is too old to be met there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hello {
    pub reached: bool,
    pub view: bool,
    pub loads: Option<Loads>,
    pub blocked: bool,
    pub unmet: bool,
}

/// A paired PC as this PC knows it: its hardware and interval (once it told them), its samples of the longest chart
/// span (this PC's clock), what they have shown, how viewing it goes and when its last sample came, how it last
/// answered its hello, what plays there (see `playback`), and the folders its storage component tells of.
#[derive(Default)]
pub struct Machine {
    pub info: Option<Arc<StaticInfo>>,
    pub interval_ms: u64,
    pub history: Arc<History>,
    pub seen: Seen,
    pub viewing: Viewing,
    pub came: Option<Instant>,
    pub hello: Option<Hello>,
    pub playback: playback::Playback,
    pub folders: Arc<Vec<crate::folders::Folder>>,
}

impl Machine {
    /// Whether its readings are current: viewed, reached, and a sample come within three of its intervals (5 s at
    /// least).
    pub fn current(&self) -> bool {
        let within = Duration::from_millis((self.interval_ms * 3).max(5_000));
        self.viewing == Viewing::Reached && self.came.is_some_and(|came| came.elapsed() < within)
    }

    /// This PC's clock set back to `now` since its last sample came: its samples, told by this PC's clock, are ahead of it,
    /// and those that come would all be older than them. They are moved back with it, the last to as long ago as it came.
    /// Where that is not known (read back as Glance started), those ahead are let go of.
    fn follow_clock(&mut self, now: u64) {
        let Some(last) = self.history.latest().map(|last| last.t).filter(|last| *last > now) else { return };
        match self.came {
            Some(came) => self.history.earlier(last - now.saturating_sub(came.elapsed().as_millis() as u64)),
            None => self.history.until(now),
        }
    }

    /// How many samples of it are kept: its longest chart span's, and some.
    fn keep(&self) -> usize {
        (LONGEST_SPAN_MS / self.interval_ms.max(100)) as usize + 16
    }
}

/// How long a PC shown is waited on before its page says it does not answer.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(3);

/// How the PC a panel shows is, as `machine` knows it (none: nothing known of it yet), shown since `since`, at `now`:
/// one that lets this PC view it, or answers it, said so on its page (with its readings or not); its readings coming,
/// current; its readings come since it was shown and stopped, lost; else with readings of it from before, those, dimmed,
/// till new ones come; with none, being reached. Not answered within `ANSWER_WITHIN`, or not reached, unreached: one
/// that answers its hellos is being reached till viewing it fails, however long its readings take to come (across the
/// Pacific the first took 3 s and it was said not to be reached as they came).
pub fn status(machine: Option<&Machine>, since: Instant, now: Instant) -> crate::ui::view::PcStatus {
    use crate::ui::view::PcStatus;
    let waited = now.saturating_duration_since(since) >= ANSWER_WITHIN;
    let Some(machine) = machine else { return if waited { PcStatus::Unreached } else { PcStatus::Connecting } };
    match machine.viewing {
        Viewing::Refused { .. } => return PcStatus::Refused,
        Viewing::NotRunning => return PcStatus::NotRunning,
        _ => {}
    }
    if machine.current() {
        return PcStatus::Current;
    }
    let waited = waited && !machine.hello.is_some_and(|hello| hello.reached);
    let readings = machine.info.is_some() && machine.history.latest().is_some();
    if readings && machine.came.is_some_and(|came| came >= since) {
        return PcStatus::Lost;
    }
    match (waited || machine.viewing == Viewing::Unreached, readings) {
        (true, _) if machine.hello.is_some_and(|hello| hello.blocked) => PcStatus::Blocked,
        (true, _) if machine.hello.is_some_and(|hello| hello.unmet) => PcStatus::Unmet,
        (true, _) => PcStatus::Unreached,
        (false, true) => PcStatus::Stale,
        (false, false) => PcStatus::Connecting,
    }
}

/// Whether a paired PC is taken for reached, its dot full (see `view::PcDot`): its readings coming; else as it last
/// answered its hello (reached, and letting this PC view it), or as viewing it last went where that came after (see
/// `viewing_told`); nothing known of it, it is.
pub fn reached(machine: Option<&Machine>) -> bool {
    machine.is_none_or(|machine| {
        machine.current()
            || match machine.hello {
                Some(hello) => hello.reached && hello.view,
                None => !matches!(machine.viewing, Viewing::Lost | Viewing::Unreached | Viewing::Refused { .. } | Viewing::NotRunning),
            }
    })
}

/// Whether the paired PC `pc` is taken for one that answers now, whether or not it lets this PC view it (see `reached`):
/// what it may be sent does not wait on that.
pub fn answers(pc: &str) -> bool {
    machine(pc, |machine| machine.hello.map_or_else(|| reached(Some(machine)) || matches!(machine.viewing, Viewing::Refused { .. }), |hello| hello.reached || machine.current())).unwrap_or(true)
}

/// The paired PCs this PC knows, each by its fingerprint (as the helper names it): first, as they were known as Glance
/// last ran (see `kept`), kept as they change from then on. (Those no longer paired go as the PCs paired are read.)
static MACHINES: std::sync::LazyLock<Mutex<HashMap<String, Machine>>> = std::sync::LazyLock::new(|| {
    let dir = crate::settings::local_dir();
    let known = kept::load(&dir);
    let _ = std::thread::Builder::new().name("glance: paired PCs kept".into()).spawn(move || kept::keep(&dir));
    Mutex::new(known)
});

/// What is known of the paired PC `pc` now, as `look` sees it (none known: nothing looked at).
pub fn machine<T>(pc: &str, look: impl FnOnce(&Machine) -> T) -> Option<T> {
    let machines = MACHINES.lock().unwrap();
    machines.iter().find(|(known, _)| known.eq_ignore_ascii_case(pc)).map(|(_, machine)| look(machine))
}

fn changing(pc: &str, change: impl FnOnce(&mut Machine)) {
    {
        let mut machines = MACHINES.lock().unwrap();
        let key = machines.keys().find(|known| known.eq_ignore_ascii_case(pc)).cloned().unwrap_or_else(|| pc.to_string());
        change(machines.entry(key).or_default());
    }
    crate::nearby::told();
}

/// The helper told a PC viewed's hardware and interval (`info`, as that PC's Glance serializes it).
pub fn machine_told(pc: &str, info: Value, interval_ms: u64) {
    match serde_json::from_value::<StaticInfo>(info) {
        Ok(info) => {
            changing(pc, |machine| {
                machine.info = Some(Arc::new(info));
                machine.interval_ms = interval_ms;
            });
            kept::changed();
        }
        Err(error) => crate::journal::note(format!("pcs: the hardware {pc} told is not understood ({error})")),
    }
}

/// The helper told samples of a PC viewed, oldest first: kept (none older than the last kept), what they show taken in.
/// Its readings are current by those kept alone: any other tells nothing of how it is now.
pub fn samples_told(pc: &str, samples: Vec<Value>) {
    let samples: Vec<Sample> = samples.into_iter().filter_map(|sample| serde_json::from_value(sample).map_err(|error| crate::journal::note(format!("pcs: a sample {pc} told is not understood ({error})"))).ok()).collect();
    if samples.is_empty() {
        return;
    }
    changing(pc, |machine| {
        machine.follow_clock(crate::station::now_ms());
        let keep = machine.keep();
        let known = machine.history.latest().map(|last| last.t);
        for sample in samples {
            if machine.history.latest().is_some_and(|last| last.t >= sample.t) {
                continue;
            }
            machine.seen.note(&sample);
            machine.history.push(sample, keep);
        }
        if machine.history.latest().map(|last| last.t) != known {
            machine.came = Some(Instant::now());
        }
    });
    kept::changed();
}

/// The helper told the folders a PC viewed tells of (as its Glance serializes them): kept, as many as one tells of at
/// most.
pub fn folders_told(pc: &str, folders: Value) {
    match serde_json::from_value::<Vec<crate::folders::Folder>>(folders) {
        Ok(mut folders) => {
            folders.truncate(crate::folders::MOST);
            changing(pc, |machine| machine.folders = Arc::new(folders));
            kept::changed();
        }
        Err(error) => crate::journal::note(format!("pcs: the folders {pc} told are not understood ({error})")),
    }
}

/// The helper told how viewing a PC goes.
pub fn viewing_told(pc: &str, state: Viewing) {
    // (Refused as not paired, the helper removed it: so is what this PC knew of it.)
    if matches!(&state, Viewing::Refused { why } if why == "not paired") {
        MACHINES.lock().unwrap().retain(|known, _| !known.eq_ignore_ascii_case(pc));
        kept::changed();
        VIEWED.lock().unwrap().retain(|_, viewed| !viewed.eq_ignore_ascii_case(pc));
        tell_viewed();
        crate::nearby::told();
        return;
    }
    // (Not reached as viewing it last went: what its hello said before is older, but for why it is not reached.)
    let failed = matches!(state, Viewing::Lost | Viewing::Unreached | Viewing::Refused { .. } | Viewing::NotRunning);
    changing(pc, |machine| {
        if failed {
            machine.hello = machine.hello.filter(|hello| state == Viewing::Unreached && !hello.reached && (hello.blocked || hello.unmet));
        }
        machine.viewing = state;
    });
}

/// The helper told how a paired PC answered its hello.
pub fn hello_told(pc: &str, hello: Hello) {
    changing(pc, |machine| machine.hello = Some(hello));
}

/// The PC each panel shows, where it shows another than this one (by the panel's number).
static VIEWED: std::sync::LazyLock<Mutex<HashMap<usize, String>>> = std::sync::LazyLock::new(Mutex::default);

/// Panel `panel` shows `pc` from now (none: this PC): the helper told which PCs are viewed now.
pub fn show(panel: usize, pc: Option<&str>) {
    let viewed_already = {
        let mut viewed = VIEWED.lock().unwrap();
        let was = viewed.get(&panel).cloned();
        let already = pc.is_some_and(|pc| viewed.iter().any(|(other, shown)| *other != panel && shown == pc));
        match pc {
            Some(pc) => viewed.insert(panel, pc.to_string()),
            None => viewed.remove(&panel),
        };
        if was.as_deref() == pc {
            return;
        }
        already
    };
    // (Viewed anew: reached afresh, its samples kept. One another panel views already goes on as it is: the helper
    // views it already, and says nothing anew of it.)
    if let Some(pc) = pc.filter(|_| !viewed_already) {
        changing(pc, |machine| {
            machine.viewing = Viewing::Reaching;
            machine.playback.viewed_anew();
        });
    }
    tell_viewed();
}

/// What stands for a list of the PCs in `VIEWED` (see `warm`).
const WARMED: usize = usize::MAX;

/// The PC lit in a list of the PCs up (none: none lit, this PC lit, or no list up), viewed as if shown: chosen, it shows
/// its readings coming, reached already as the pointer rested on it.
pub fn warm(pc: Option<&str>) {
    show(WARMED, pc);
}

/// The helper told the PCs viewed now (again as it comes: see `nearby::serve`).
pub fn tell_viewed() {
    let mut pcs: Vec<String> = VIEWED.lock().unwrap().values().cloned().collect();
    pcs.sort();
    pcs.dedup();
    crate::nearby::command(&json!({ "kind": "view", "pcs": pcs }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PCs paired are listed in the order the user put them (case aside), those not in it after, as they were.
    #[test]
    fn the_pcs_paired_are_listed_in_the_order_put() {
        let pc = |fingerprint: &str| Paired { fingerprint: fingerprint.into(), ..Default::default() };
        let mut paired = vec![pc("AA"), pc("BB"), pc("CC"), pc("DD")];
        ordered(&mut paired, &["cc".into(), "GONE".into(), "AA".into()]);
        assert_eq!(paired.iter().map(|pc| pc.fingerprint.as_str()).collect::<Vec<_>>(), ["CC", "AA", "BB", "DD"]);
        // (Paired anew by another certificate: in the place of the one before.)
        let mut paired = vec![pc("BB"), Paired { fingerprint: "A2".into(), was: vec!["aa".into()], ..Default::default() }];
        ordered(&mut paired, &["AA".into(), "BB".into()]);
        assert_eq!(paired.iter().map(|pc| pc.fingerprint.as_str()).collect::<Vec<_>>(), ["A2", "BB"]);
    }

    /// A PC whose viewing failed after its hello said it was reached is taken for not reached; a hello after that, as
    /// it says.
    #[test]
    fn what_was_heard_last_of_a_pc_says_whether_it_is_reached() {
        let _pretending = crate::pretending();
        let pc = "HEARD-LAST-PC";
        hello_told(pc, Hello { reached: true, view: true, ..Default::default() });
        assert_eq!(machine(pc, |machine| reached(Some(machine))), Some(true));
        viewing_told(pc, Viewing::Unreached);
        assert_eq!(machine(pc, |machine| reached(Some(machine))), Some(false));
        hello_told(pc, Hello { reached: true, view: true, ..Default::default() });
        assert_eq!(machine(pc, |machine| reached(Some(machine))), Some(true));
        viewing_told(pc, Viewing::Lost);
        assert_eq!(machine(pc, |machine| reached(Some(machine))), Some(false));
    }

    /// A PC no longer paired is let go of with all known of it; one paired is kept.
    #[test]
    fn a_pc_no_longer_paired_is_let_go_of() {
        let _pretending = crate::pretending();
        changing("GONE-PC", |machine| machine.interval_ms = 1000);
        changing("KEPT-PC", |machine| machine.interval_ms = 1000);
        let kept: Vec<Paired> = serde_json::from_value(json!([{ "fingerprint": "kept-pc", "alias": "Kept" }])).unwrap();
        forget_unlisted(&kept);
        assert_eq!((machine("GONE-PC", |_| ()), machine("KEPT-PC", |_| ())), (None, Some(())));
        forget_unlisted(&[]);
    }

    /// A PC paired again after Glance was installed anew on it (as the helper keeps it: the certificates it was paired
    /// by before among those it was) is what showed one of those shows now; one still paired, or never paired, has
    /// none in its place.
    #[test]
    fn a_pc_paired_again_is_shown_in_place_of_its_pairing_before() {
        let _pretending = crate::pretending();
        let paired: Vec<Paired> = serde_json::from_value(json!([
            { "fingerprint": "LAB", "alias": "Lab" },
            { "fingerprint": "STUDY-NOW", "alias": "Study", "was": ["STUDY-FIRST", "STUDY-THEN"] },
        ]))
        .unwrap();
        pretend_paired(Some(paired));
        assert_eq!((now_of("study-first"), now_of("STUDY-THEN")), (Some("STUDY-NOW".to_string()), Some("STUDY-NOW".to_string())));
        assert_eq!((now_of("STUDY-NOW"), now_of("LAB"), now_of("ELSEWHERE")), (None, None, None));
        pretend_paired(None);
    }

    /// A PC another panel shows already, shown in one more, is as it was: the helper views it already and says nothing
    /// anew of it, so it is not being reached again.
    #[test]
    fn a_pc_shown_in_a_second_panel_is_as_it_was() {
        let _pretending = crate::pretending();
        let pc = "SECOND-PANEL-PC";
        show(101, Some(pc));
        changing(pc, |machine| machine.viewing = Viewing::Reached);
        show(102, Some(pc));
        assert_eq!(machine(pc, |machine| machine.viewing.clone()), Some(Viewing::Reached));
        show(101, None);
        show(102, None);
    }

    /// A paired PC beginning to view this one waits on none who holds the settings and asks whether this PC is viewed:
    /// the sampler does so each sample, and the two waited for each other for ever.
    #[test]
    #[cfg(feature = "studio")]
    fn being_viewed_waits_on_none_holding_the_settings() {
        let _pretending = crate::pretending();
        crate::pictured(crate::metrics::Sampler::new().info.clone(), Vec::new());
        let settings = crate::app().settings.lock().unwrap();
        let viewing = std::thread::spawn(|| watch(true));
        std::thread::sleep(Duration::from_millis(100));
        let (tell, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || tell.send(watched()).unwrap());
        let asked = heard.recv_timeout(Duration::from_secs(2));
        drop(settings);
        assert_eq!(asked, Ok(false), "asked whether it is viewed while it began to be");
        viewing.join().unwrap();
    }

    /// The PCs paired are read as the helper keeps them, what is not said of one as a PC paired is (it may view this
    /// PC, and its files are taken); PCs kept, or still to be told they were removed, have nearby transfer run.
    #[test]
    fn the_pcs_paired_are_read_as_the_helper_keeps_them() {
        let config = json!({ "nearby": { "paired": [{ "fingerprint": "AB", "alias": "Lab", "view_me": false }, { "fingerprint": "CD", "alias": "Study" }] } });
        let paired = paired_of(Some(&config));
        assert_eq!(paired.iter().map(|paired| (paired.alias.as_str(), paired.view_me, paired.files)).collect::<Vec<_>>(), [("Lab", false, true), ("Study", true, true)]);
        assert!(kept_in(Some(&config)));
        assert!(kept_in(Some(&json!({ "nearby": { "paired": [], "unpaired": [{ "fingerprint": "AB" }] } }))));
        assert!(!kept_in(Some(&json!({ "nearby": { "paired": [] } }))));
        assert!(!kept_in(None));
    }

    /// Samples are told in lines no longer than a line may be, every sample once, in order.
    #[test]
    fn samples_are_told_in_lines_short_enough() {
        let sample = crate::ui::view::tests::sample(Some(3.2), None, None);
        let one = serde_json::to_value(&sample).unwrap().to_string().len();
        let many: Vec<Sample> = (0..(MOST_LINE / one * 3)).map(|at| Sample { t: at as u64, ..sample.clone() }).collect();
        let lines = sample_lines(many.iter());
        assert!(lines.len() >= 3);
        assert!(lines.iter().all(|line| line.to_string().len() <= MOST_LINE));
        let told: Vec<u64> = lines.iter().flat_map(|line| line["samples"].as_array().unwrap().iter().map(|sample| sample["t"].as_u64().unwrap())).collect();
        assert_eq!(told, (0..many.len() as u64).collect::<Vec<_>>());
    }

    /// Why a PC is not reached, as its hello said, is said still once viewing it failed. The helper gone, what a hello
    /// said holds no longer.
    #[test]
    fn why_a_pc_is_not_reached_outlasts_viewing_it() {
        use crate::ui::view::PcStatus;
        let (pc, long) = ("why-not-reached", Instant::now() - ANSWER_WITHIN);
        let said = || machine(pc, |machine| status(Some(machine), long, Instant::now())).unwrap();
        hello_told(pc, Hello { unmet: true, ..Hello::default() });
        viewing_told(pc, Viewing::Unreached);
        assert_eq!(said(), PcStatus::Unmet);
        // (One that answered, and then is not reached: that it did is older.)
        hello_told(pc, Hello { reached: true, view: true, ..Hello::default() });
        viewing_told(pc, Viewing::Unreached);
        assert_eq!(said(), PcStatus::Unreached);
        // (The helper gone: no hello holds, so the page does not wait on one for good.)
        viewing_told(pc, Viewing::Reaching);
        hello_told(pc, Hello { reached: true, view: true, ..Hello::default() });
        assert_eq!(said(), PcStatus::Connecting);
        helper_gone();
        assert_eq!(said(), PcStatus::Unreached);
        MACHINES.lock().unwrap().remove(pc);
    }

    /// The PC a panel shows: being reached till it answers (`ANSWER_WITHIN`), unreached after; its readings coming,
    /// current; stopped while it was shown, lost; shown again with readings from before, those, dimmed, till new ones
    /// come; refused or not running said so, readings or not. Its dot full while it is taken for reached.
    #[test]
    fn the_pc_shown_is_as_its_readings_and_its_answers_say() {
        use crate::ui::view::PcStatus;
        let shown = Instant::now();
        let later = shown + ANSWER_WITHIN;
        assert_eq!((status(None, shown, shown), status(None, shown, later)), (PcStatus::Connecting, PcStatus::Unreached));
        let base = crate::ui::view::tests::sample(Some(3.2), None, None);
        let mut machine = Machine { interval_ms: 1000, ..Default::default() };
        assert_eq!(status(Some(&machine), shown, shown), PcStatus::Connecting);
        machine.viewing = Viewing::Unreached;
        assert_eq!(status(Some(&machine), shown, shown), PcStatus::Unreached);
        assert!(!reached(Some(&machine)));
        // (Not reached because the two networks let no direct connection through, as its hello said: its page says so.)
        machine.hello = Some(Hello { blocked: true, ..Hello::default() });
        assert_eq!(status(Some(&machine), shown, shown), PcStatus::Blocked);
        // (It answers its hellos, and its readings are on their way: being reached, however long shown.)
        let (viewing, long) = (std::mem::replace(&mut machine.viewing, Viewing::Reaching), shown + ANSWER_WITHIN * 5);
        machine.hello = Some(Hello { reached: true, view: true, ..Hello::default() });
        assert_eq!(status(Some(&machine), shown, long), PcStatus::Connecting);
        machine.hello = None;
        assert_eq!(status(Some(&machine), shown, long), PcStatus::Unreached);
        machine.viewing = viewing;
        machine.hello = Some(Hello { unmet: true, ..Hello::default() });
        assert_eq!(status(Some(&machine), shown, shown), PcStatus::Unmet);
        machine.hello = None;
        // (Its readings come: current, and reached.)
        machine.info = Some(Arc::new(crate::ui::view::tests::info()));
        machine.history.push(base.clone(), 10);
        machine.viewing = Viewing::Reached;
        machine.came = Some(Instant::now());
        assert_eq!(status(Some(&machine), shown, Instant::now()), PcStatus::Current);
        assert!(reached(Some(&machine)));
        // (Stopped: lost, as they came while it was shown; shown again since, from before, dimmed, then unreached.)
        machine.viewing = Viewing::Lost;
        assert_eq!(status(Some(&machine), shown, Instant::now()), PcStatus::Lost);
        let again = Instant::now() + Duration::from_millis(5);
        machine.viewing = Viewing::Reaching;
        assert_eq!(status(Some(&machine), again, again), PcStatus::Stale);
        assert_eq!(status(Some(&machine), again, again + ANSWER_WITHIN), PcStatus::Unreached);
        machine.viewing = Viewing::Refused { why: "not allowed".into() };
        assert_eq!(status(Some(&machine), again, again), PcStatus::Refused);
        machine.viewing = Viewing::NotRunning;
        assert_eq!(status(Some(&machine), again, again), PcStatus::NotRunning);
        // (Its hello said: as it said, while its readings do not come.)
        machine.hello = Some(Hello { reached: true, view: false, ..Hello::default() });
        assert!(!reached(Some(&machine)));
        machine.hello = Some(Hello { reached: true, view: true, ..Hello::default() });
        assert!(reached(Some(&machine)));
        assert!(reached(None));
    }

    /// This PC's clock set back while a PC is viewed: its samples go on coming, those kept moved back with the clock, as
    /// far apart as they were. Those of a run before, ahead of the clock now, are let go of. Samples that tell nothing
    /// new do not make its readings current.
    #[test]
    fn a_clock_set_back_does_not_stop_the_readings() {
        let _pretending = crate::pretending();
        let base = crate::ui::view::tests::sample(Some(3.2), None, None);
        let value = |t: u64| serde_json::to_value(Sample { t, ..base.clone() }).unwrap();
        let now = crate::station::now_ms();
        let times = |pc: &str| machine(pc, |machine| machine.history.samples().iter().map(|sample| sample.t).collect::<Vec<_>>()).unwrap();
        let pc = "TEST-CLOCK-BACK";
        changing(pc, |machine| (machine.interval_ms, machine.viewing) = (1000, Viewing::Reached));
        let ahead = now + 600_000;
        samples_told(pc, vec![value(ahead - 2_000), value(ahead - 1_000)]);
        // (Two seconds go by.)
        changing(pc, |machine| machine.came = machine.came.map(|came| came - Duration::from_secs(2)));
        samples_told(pc, vec![value(now - 1_000), value(now)]);
        let kept = times(pc);
        assert_eq!(kept.len(), 4, "{kept:?}");
        assert_eq!((kept[1] - kept[0], &kept[2..]), (1_000, [now - 1_000, now].as_slice()));
        assert!((now - 2_000..now - 1_000).contains(&kept[1]), "as long ago as it came");
        // (None of these are new: they say nothing of how it is now.)
        changing(pc, |machine| machine.came = None);
        samples_told(pc, vec![value(now - 1_000)]);
        assert!(!machine(pc, Machine::current).unwrap());
        // (Known from before Glance started: when they came is not known.)
        let pc = "TEST-CLOCK-BACK-KEPT";
        changing(pc, |machine| {
            machine.interval_ms = 1000;
            [now - 5_000, now + 600_000].into_iter().for_each(|t| machine.history.push(Sample { t, ..base.clone() }, 10));
        });
        samples_told(pc, vec![value(now)]);
        assert_eq!(times(pc), [now - 5_000, now]);
        ["TEST-CLOCK-BACK", pc].iter().for_each(|pc| drop(MACHINES.lock().unwrap().remove(*pc)));
    }

    /// A PC viewed keeps its samples in order (none older than the last), its longest chart span's, and what they
    /// showed; its readings are current while it is reached and samples come.
    #[test]
    fn a_pc_viewed_keeps_its_samples_apart() {
        let _pretending = crate::pretending();
        let base = crate::ui::view::tests::sample(Some(3.2), None, None);
        let pc = "TEST-KEEPS";
        let value = |t: u64| serde_json::to_value(Sample { t, ..base.clone() }).unwrap();
        changing(pc, |machine| machine.interval_ms = 1000);
        samples_told(pc, (0..400).map(|second| value(second * 1000)).collect());
        samples_told(pc, vec![value(5_000)]);
        let (count, last, current) = machine(pc, |machine| (machine.history.samples().len(), machine.history.latest().map(|sample| sample.t), machine.current())).unwrap();
        assert_eq!((count, last, current), (316, Some(399_000), false));
        viewing_told(pc, Viewing::Reached);
        assert!(machine(pc, Machine::current).unwrap());
        // (Not this PC's: its own history untouched.)
        MACHINES.lock().unwrap().remove(pc);
    }
}
