//! What AI tools spent, kept current on a thread of its own while something shows it: read whole as it is first
//! wanted (once the machine has settled after it started, or at once where the user asked for it), then only the
//! files Windows tells were written to (each of the tools' folders watched), the files at work looked at every minute
//! besides (Windows tells of a file kept open as it is written to only now and then), and all of them again every hour
//! (what was missed, and what is no longer kept, let go of). What was read is kept in Glance's local folder now and
//! then. Claude's limits, as Claude Code tells them to its status line where Glance is that (see `statusline`), are read
//! as they are written. The providers' accounts (see `providers`) are read on a thread of their own, each one whose
//! lane is on and whose key is set, every few minutes while what was spent is wanted, and at once as its keys change.

use super::{Ledger, Tool, Usage};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

/// How often the files at work are looked at, and what was spent told again (today's, as a day ends).
const TICK: Duration = Duration::from_secs(60);
/// Files written to within this long are at work.
const AT_WORK_MS: u64 = 30 * 60 * 1000;
/// How often all the records are read again.
const WHOLE: Duration = Duration::from_secs(60 * 60);
/// How often a provider's account is read again, while it is wanted.
const ASKED_EVERY: Duration = Duration::from_secs(5 * 60);
/// How often the providers' thread looks whether one is due.
const ASK_TICK: Duration = Duration::from_secs(60);
/// How long after an account was last read it is read again as soon as someone wants to see it (see `refresh`).
const FRESH: Duration = Duration::from_secs(30);
/// How long after Windows tells a file was written to it is read (what else is written meanwhile read with it).
const GATHER: Duration = Duration::from_secs(2);
/// How often what was read is kept, while more is.
const KEEP: Duration = Duration::from_secs(10 * 60);

/// What the thread hears.
enum Heard {
    /// Asked to look whether it is wanted.
    Look,
    /// Claude Code told its status line Claude's limits.
    Told,
    /// These records of `Tool` were written to.
    Written(Tool, Vec<PathBuf>),
    /// More was written under a folder than Windows kept: all read again.
    Lost,
    /// A folder is watched no more (gone, or it could not be watched): watched again, where it can be, as all are read
    /// again.
    Ended(PathBuf),
    /// How reading a provider's account went.
    Read(Tool, u64, Result<Vec<super::Limit>, super::Failed>),
    /// A provider's key was taken away.
    Unkeyed(Tool),
    /// A provider read by its tool's sign-in here has neither that nor a key now (Antigravity closed, Kimi Code's token
    /// expired): what it last told stands.
    Unsigned(Tool),
    /// An account is no longer asked (Codex signed out of ChatGPT, or signed in with a key alone): how its asking last
    /// failed let go of, what else told of it standing.
    Unasked(Tool),
}

/// What was spent as last read (none: not yet read, or not wanted), and a number that changes as it does (see `stamp`).
static NOW: Mutex<Option<Arc<Usage>>> = Mutex::new(None);
static STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The thread's ear, once it has started.
static EAR: Mutex<Option<Sender<Heard>>> = Mutex::new(None);
/// The providers' thread's ear (see `Asked`).
static ASK: Mutex<Option<Sender<Asked>>> = Mutex::new(None);

/// What the providers' thread is told: to look whether one is due (something that shows them came on or went, their
/// keys changed), or that someone wants to see them now (see `refresh`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Look,
    Fresh,
}

/// What was spent as last read. Asked for, it is shown: its first reading begins now, the machine settled or not.
pub fn usage() -> Option<Arc<Usage>> {
    crate::settle::want(crate::settle::Work::AiUsage);
    NOW.lock().unwrap().clone()
}

/// A number that changes whenever what was spent as last read does: what shows it, read as it is drawn (the AI
/// component's dock), is drawn again as it changes, not drawn from what was kept of it.
pub fn stamp() -> u64 {
    STAMP.load(std::sync::atomic::Ordering::Relaxed)
}

/// What was spent, made up, shown as if it was read (the studio's pictures: see `studio`).
#[cfg(feature = "studio")]
pub fn pretend(usage: Usage) {
    publish(Some(Arc::new(usage)), &mut NOW.lock().unwrap());
}

/// For tests: what was spent as last read is kept in statics, shared by the tests here that tell it and those
/// elsewhere that look at what is drawn of it (see `stamp`): one at a time, each holding this.
#[cfg(test)]
pub(crate) fn told_still() -> std::sync::MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What was spent as last read, as it now is (nothing let go of again: not told again, nothing to draw anew).
fn publish(usage: Option<Arc<Usage>>, held: &mut Option<Arc<Usage>>) {
    if usage.is_none() && held.is_none() {
        return;
    }
    *held = usage;
    STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Asked to look at once whether what was spent is wanted (something that shows it came on or went).
pub fn look_now() {
    if let Some(ear) = &*EAR.lock().unwrap() {
        let _ = ear.send(Heard::Look);
    }
    if let Some(ask) = &*ASK.lock().unwrap() {
        let _ = ask.send(Asked::Look);
    }
}

/// Someone wants to see the accounts' limits as they are now (a source's card opened, the network back): each read
/// longer than `FRESH` ago is read again at once, not when it is next due.
pub fn refresh() {
    if let Some(ask) = &*ASK.lock().unwrap() {
        let _ = ask.send(Asked::Fresh);
    }
}

/// A provider's keys were given or taken away: each provider read again at once (where it is wanted).
pub fn keys_changed() {
    if let Some(ask) = &*ASK.lock().unwrap() {
        let _ = ask.send(Asked::Look);
    }
}

/// Keeps what was spent current while `wanted` says something shows it (looked at again as `look_now` asks), telling
/// `told` as it changes; the providers' accounts too, each whose lane `on` says is on.
pub fn start(wanted: impl Fn() -> bool + Clone + Send + 'static, on: impl Fn(Tool) -> bool + Send + 'static, told: impl Fn() + Send + 'static) {
    start_in(super::roots, wanted, on, told);
}

/// As `start`, with the records where `roots` says (asked again as all are read again).
fn start_in(roots: impl Fn() -> Vec<(Tool, PathBuf)> + Send + 'static, wanted: impl Fn() -> bool + Clone + Send + 'static, on: impl Fn(Tool) -> bool + Send + 'static, told: impl Fn() + Send + 'static) {
    let (ear, heard) = channel();
    *EAR.lock().unwrap() = Some(ear.clone());
    let (ask, asked) = channel();
    *ASK.lock().unwrap() = Some(ask);
    let (providers_wanted, providers_ear) = (wanted.clone(), ear.clone());
    std::thread::Builder::new().name("glance: AI usage".into()).spawn(move || keep(roots, wanted, told, ear, heard)).expect("a thread started");
    std::thread::Builder::new().name("glance: AI providers".into()).spawn(move || ask_providers(providers_wanted, on, providers_ear, asked)).expect("a thread started");
    follow_the_network();
}

/// Whether Windows last told this PC could reach the internet (see `follow_the_network`).
static ONLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The accounts read again at once as the PC can reach the internet again (asked while it could not, they failed, and
/// stood failed till they were next due): Windows tells each change of how far the network reaches.
fn follow_the_network() {
    use windows::Win32::NetworkManagement::IpHelper::NotifyNetworkConnectivityHintChange;
    use windows::Win32::Networking::WinSock::{NetworkConnectivityLevelHintInternetAccess, NL_NETWORK_CONNECTIVITY_HINT};
    unsafe extern "system" fn changed(_: *const core::ffi::c_void, hint: NL_NETWORK_CONNECTIVITY_HINT) {
        let online = hint.ConnectivityLevel == NetworkConnectivityLevelHintInternetAccess;
        if online && !ONLINE.swap(online, std::sync::atomic::Ordering::Relaxed) {
            refresh();
        }
        ONLINE.store(online, std::sync::atomic::Ordering::Relaxed);
    }
    // (Told for as long as Glance runs: the handle is never let go of.)
    let mut handle = HANDLE::default();
    let _ = unsafe { NotifyNetworkConnectivityHintChange(Some(changed), None, false, &mut handle) };
}

/// Whether an account is to be read now: never read, read `ASKED_EVERY` ago or longer, its keys changed since
/// (`last`: how long ago it was read and the hash of the keys it was read with, `hash` theirs now), its lane just
/// switched on (`turned_on`), or someone wanting to see it now (`fresh`) and read `FRESH` ago or longer.
fn due(last: Option<(Duration, u64)>, hash: u64, turned_on: bool, fresh: bool) -> bool {
    match last {
        None => true,
        Some((ago, with)) => ago >= ASKED_EVERY || with != hash || turned_on || (fresh && ago >= FRESH),
    }
}

/// Reads each provider's account whose lane `on` says is on and whose keys are set, while `wanted`, as it is due
/// (`ASKED_EVERY` after it was last read, or at once where its keys changed since), telling `ear` how it went; one
/// whose keys are not set, that they are not (once, till they are). Looks again as `asked` tells it to, or every `ASK_TICK`.
fn ask_providers(wanted: impl Fn() -> bool, on: impl Fn(Tool) -> bool, ear: Sender<Heard>, asked: Receiver<Asked>) {
    use std::hash::{Hash, Hasher};
    // When each was last read, and a hash of the keys it was read with (only in memory).
    let mut read: HashMap<Tool, (Instant, u64)> = HashMap::new();
    // Those whose lanes were on as last looked at (one switched on since is read at once), and whether someone wants
    // to see them now (see `refresh`).
    let mut were_on: std::collections::HashSet<Tool> = std::collections::HashSet::new();
    let mut fresh = false;
    // Those told to have no keys (once each, till they have some again).
    let mut unkeyed: std::collections::HashSet<Tool> = std::collections::HashSet::new();
    loop {
        if wanted() {
            for provider in &super::providers::ALL {
                let tool = provider.tool;
                let Some(sign) = provider.sign() else {
                    if !super::keys::readable() {
                        continue;
                    }
                    read.remove(&tool);
                    let heard = if provider.signs_in() { Heard::Unsigned(tool) } else { Heard::Unkeyed(tool) };
                    if unkeyed.insert(tool) && ear.send(heard).is_err() {
                        return;
                    }
                    continue;
                };
                unkeyed.remove(&tool);
                if !on(tool) {
                    were_on.remove(&tool);
                    continue;
                }
                let turned_on = were_on.insert(tool);
                let mut hash = std::hash::DefaultHasher::new();
                sign.hash(&mut hash);
                let hash = hash.finish();
                if !due(read.get(&tool).map(|(at, with)| (at.elapsed(), *with)), hash, turned_on, fresh) {
                    continue;
                }
                let told = provider.read(&sign, crate::station::now_ms());
                read.insert(tool, (Instant::now(), hash));
                if ear.send(Heard::Read(tool, hash, told)).is_err() {
                    return;
                }
            }
            // Codex's limits, asked of the ChatGPT account it is signed in with (its logs here tell them only as Codex
            // last worked here: see `codex`). Where it cannot be asked, what its logs tell stands: its sign-in expired or
            // ChatGPT not reached, that is told too (a problem the user may set right), signed out nothing is (no
            // problem: the account is not asked).
            let codex_on = on(Tool::Codex);
            let turned_on = codex_on && were_on.insert(Tool::Codex);
            if !codex_on {
                were_on.remove(&Tool::Codex);
            }
            if codex_on {
                if let Some((token, account)) = super::codex::signed_in() {
                    let mut hash = std::hash::DefaultHasher::new();
                    (&token, &account).hash(&mut hash);
                    let hash = hash.finish();
                    if due(read.get(&Tool::Codex).map(|(at, with)| (at.elapsed(), *with)), hash, turned_on, fresh) {
                        let told = super::providers::codex(&token, account.as_deref(), crate::station::now_ms()).map(|limit| vec![limit]);
                        read.insert(Tool::Codex, (Instant::now(), hash));
                        if ear.send(Heard::Read(Tool::Codex, hash, told)).is_err() {
                            return;
                        }
                    }
                } else if read.remove(&Tool::Codex).is_some() && ear.send(Heard::Unasked(Tool::Codex)).is_err() {
                    return;
                }
            }
        }
        fresh = false;
        match asked.recv_timeout(ASK_TICK) {
            Ok(Asked::Fresh) => fresh = true,
            Ok(Asked::Look) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn keep(roots: impl Fn() -> Vec<(Tool, PathBuf)>, wanted: impl Fn() -> bool, told: impl Fn(), ear: Sender<Heard>, heard: Receiver<Heard>) {
    crate::settle::background("AI usage");
    let dir = crate::settings::local_dir();
    let mut ledger: Option<Ledger> = None;
    let mut watched: Vec<PathBuf> = Vec::new();
    loop {
        // (Not wanted: what Windows tells is let go of, all read again as it is.)
        while !wanted() {
            publish(None, &mut NOW.lock().unwrap());
            if heard.recv().is_err() {
                return;
            }
        }
        let ledger = ledger.get_or_insert_with(|| crate::kept::waited(|| Ledger::load(&dir), |error| crate::journal::note(format!("AI usage: what was kept cannot be read yet ({error})"))));
        // (Its folder made, to be watched before the status line first writes in it: what it tells of Claude's limits
        // is taken as the records wait, too.)
        let told_in = super::statusline::folder();
        if !watched.contains(&told_in) && std::fs::create_dir_all(&told_in).is_ok() {
            watched.push(told_in.clone());
            watch(told_in.clone(), ear.clone(), |_| Heard::Told);
        }
        // What was kept of it shown at once (read as Glance last ran), as the records wait for the machine to settle
        // (read since, they may be many: see `settle`), and what the providers' accounts and the status line tell
        // meanwhile with it. Never read before, nothing is shown till something is.
        match ready_in(ledger, || crate::settle::ready(crate::settle::Work::AiUsage), &wanted, &told, &|ledger| keep_in(ledger, &dir), &|ledger| limits_told(ledger, &told_in), &heard) {
            Gated::Ready => {}
            Gated::Unwanted => continue,
            Gated::Ended => return,
        }
        // (Not read since Glance started: what the component shows waits for it, today's said to be being read. Read
        // as the user's programs read, a machine kept busy by them not holding it back, and in the background again once
        // it is told. The first time, it is a month of records.)
        let waited = (!ledger.recorded()).then(|| crate::settle::Waited::begin("AI usage"));
        let roots = roots();
        for (tool, root) in &roots {
            if !watched.contains(root) && root.is_dir() {
                watched.push(root.clone());
                let tool = *tool;
                watch(root.clone(), ear.clone(), move |paths| Heard::Written(tool, paths));
            }
        }
        let now = crate::station::now_ms();
        if ledger.refresh(&roots, now) | limits_told(ledger, &told_in) {
            keep_in(ledger, &dir);
        }
        tell(ledger, now, &told);
        drop(waited);
        let mut kept = Instant::now();
        let whole = Instant::now();
        let mut ticked = Instant::now();
        let mut dirty = false;
        // Till it is not wanted, or an hour on.
        while wanted() && whole.elapsed() < WHOLE {
            let mut written: Vec<(Tool, Vec<PathBuf>)> = Vec::new();
            let (mut lost, mut limits) = (false, false);
            let mut accounts: Vec<Heard> = Vec::new();
            match heard.recv_timeout(TICK.saturating_sub(ticked.elapsed())) {
                Ok(Heard::Look) => continue,
                Ok(Heard::Told) => limits = true,
                Ok(account @ (Heard::Read(..) | Heard::Unkeyed(_) | Heard::Unsigned(_) | Heard::Unasked(_))) => accounts.push(account),
                Ok(Heard::Written(tool, paths)) => written.push((tool, paths)),
                Ok(Heard::Lost) => lost = true,
                Ok(Heard::Ended(root)) => watched.retain(|watched| *watched != root),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // (What else is written meanwhile read with it.)
            if !written.is_empty() {
                let until = Instant::now() + GATHER;
                while let Some(left) = until.checked_duration_since(Instant::now()) {
                    match heard.recv_timeout(left) {
                        Ok(Heard::Written(tool, paths)) => written.push((tool, paths)),
                        Ok(Heard::Lost) => lost = true,
                        Ok(Heard::Ended(root)) => watched.retain(|watched| *watched != root),
                        Ok(Heard::Look) => {}
                        Ok(Heard::Told) => limits = true,
                        Ok(account @ (Heard::Read(..) | Heard::Unkeyed(_) | Heard::Unsigned(_) | Heard::Unasked(_))) => accounts.push(account),
                        Err(_) => break,
                    }
                }
            }
            if lost {
                break;
            }
            let now = crate::station::now_ms();
            let mut changed = limits && limits_told(ledger, &told_in);
            for account in accounts {
                changed |= taken(ledger, account, now);
            }
            for (tool, mut paths) in written {
                paths.sort();
                paths.dedup();
                changed |= ledger.read_paths(tool, &paths, now);
            }
            let tick = ticked.elapsed() >= TICK;
            if tick {
                ticked = Instant::now();
                changed |= ledger.read_recent(&roots, now.saturating_sub(AT_WORK_MS), now);
            }
            dirty |= changed;
            // (Told every minute besides: today's, as a day ends.)
            if changed || tick {
                tell(ledger, now, &told);
            }
            if dirty && kept.elapsed() >= KEEP {
                keep_in(ledger, &dir);
                kept = Instant::now();
                dirty = false;
            }
        }
        if dirty {
            keep_in(ledger, &dir);
        }
    }
}

/// How often it is looked at whether the records may be read, while they wait (see `ready_in`).
const SETTLE_LOOK: Duration = Duration::from_secs(1);

/// How waiting for the records to be read ended (see `ready_in`).
enum Gated {
    Ready,
    /// Nothing shows what was spent any more.
    Unwanted,
    /// What tells it things is gone (Glance ending).
    Ended,
}

/// Waits till the records may be read (`ready`: the machine settled, or the user asked for them), showing what `ledger` kept
/// till then, and taking what `heard` tells of the providers' accounts meanwhile (what it tells of the records is read
/// with all of them as they are, and `kept` as each changes it: the next start shows it so, whatever comes after), and
/// what `limits` takes of the status line (Claude's limits: one small file, read at once and as it is written),
/// unless it is no longer `wanted` or `heard` ends first.
fn ready_in(ledger: &mut Ledger, ready: impl Fn() -> bool, wanted: &impl Fn() -> bool, told: &impl Fn(), kept: &impl Fn(&mut Ledger), limits: &impl Fn(&mut Ledger) -> bool, heard: &Receiver<Heard>) -> Gated {
    if limits(ledger) {
        kept(ledger);
    }
    // (Shown once: every change shown after, the last thing it showed taken away too.)
    let shown = ledger.read_before();
    if shown {
        tell(ledger, crate::station::now_ms(), told);
    }
    while !ready() {
        if !wanted() {
            return Gated::Unwanted;
        }
        let changed = match heard.recv_timeout(SETTLE_LOOK) {
            Ok(account @ (Heard::Read(..) | Heard::Unkeyed(_) | Heard::Unsigned(_) | Heard::Unasked(_))) => taken(ledger, account, crate::station::now_ms()),
            Ok(Heard::Told) => limits(ledger),
            Ok(_) | Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => return Gated::Ended,
        };
        if changed {
            kept(ledger);
            if shown || ledger.read_before() {
                tell(ledger, crate::station::now_ms(), told);
            }
        }
    }
    Gated::Ready
}

/// What the providers' thread told of an account taken into `ledger` at `now`. Whether it changed.
fn taken(ledger: &mut Ledger, account: Heard, now: u64) -> bool {
    match account {
        Heard::Read(tool, key, told) => ledger.read_all(tool, key, told, now),
        Heard::Unkeyed(tool) => ledger.unkeyed(tool),
        Heard::Unsigned(tool) => ledger.unsigned(tool),
        Heard::Unasked(tool) => ledger.unasked(tool),
        _ => false,
    }
}

/// Claude's limits as the status line last kept them in `folder`, taken where they are newer; none kept there (Glance
/// taken out of Claude Code's status line), those it told before no longer kept. Whether they changed.
fn limits_told(ledger: &mut Ledger, folder: &std::path::Path) -> bool {
    match super::statusline::told_in(folder) {
        Some(limit) => ledger.told_limit(limit),
        None => ledger.forget_limit(Tool::Claude, super::statusline::ID),
    }
}

/// What was spent as it stands at `now` told, where it changed.
fn tell(ledger: &Ledger, now: u64, told: &impl Fn()) {
    let usage = ledger.usage(now);
    let mut held = NOW.lock().unwrap();
    // (Only the time it was told at changed: not told again.)
    if held.as_deref().is_some_and(|held| Usage { now: usage.now, ..held.clone() } == usage) {
        return;
    }
    publish(Some(Arc::new(usage)), &mut held);
    drop(held);
    told();
}

/// What was read kept in `dir` (not kept: noted, read afresh as Glance starts).
fn keep_in(ledger: &mut Ledger, dir: &std::path::Path) {
    if let Err(error) = ledger.save(dir) {
        crate::journal::note(format!("AI usage: not kept ({error})"));
    }
}

/// Watches the folder `root` and those in it on a thread of its own, telling `ear` what `heard` makes of the files
/// written to there, till it is gone (told as ended).
fn watch(root: PathBuf, ear: Sender<Heard>, heard: impl Fn(Vec<PathBuf>) -> Heard + Send + 'static) {
    /// FILE_LIST_DIRECTORY.
    const LIST: u32 = 0x1;
    let _ = std::thread::Builder::new().name("glance: AI records watched".into()).spawn(move || {
        let held = unsafe { CreateFileW(&windows::core::HSTRING::from(root.as_os_str()), LIST, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None) };
        let Ok(folder) = held else {
            let _ = ear.send(Heard::Ended(root));
            return;
        };
        // (u64s: the records in it are on 4-byte boundaries.)
        let mut buffer = vec![0u64; 64 * 1024 / 8];
        loop {
            let mut got = 0u32;
            let read = unsafe { ReadDirectoryChangesW(folder, buffer.as_mut_ptr() as *mut _, (buffer.len() * 8) as u32, true, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE, Some(&mut got), None, None) };
            let heard = match read {
                Err(_) => None,
                Ok(()) if got == 0 => Some(Heard::Lost),
                Ok(()) => Some(heard(names(unsafe { std::slice::from_raw_parts(buffer.as_ptr() as *const u8, got as usize) }).into_iter().map(|name| root.join(name)).collect())),
            };
            let Some(heard) = heard else { break };
            if ear.send(heard).is_err() {
                break;
            }
        }
        let _ = ear.send(Heard::Ended(root));
        close(folder);
    });
}

fn close(handle: HANDLE) {
    unsafe {
        let _ = CloseHandle(handle);
    }
}

/// The names (paths from the folder watched) in the records in `bytes`.
fn names(bytes: &[u8]) -> Vec<PathBuf> {
    let mut names = Vec::new();
    let mut at = 0usize;
    while at + size_of::<FILE_NOTIFY_INFORMATION>() <= bytes.len() {
        let record = unsafe { &*(bytes.as_ptr().add(at) as *const FILE_NOTIFY_INFORMATION) };
        let len = record.FileNameLength as usize / 2;
        let start = at + std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
        if start + len * 2 > bytes.len() {
            break;
        }
        let name = unsafe { std::slice::from_raw_parts(bytes.as_ptr().add(start) as *const u16, len) };
        names.push(PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(name)));
        if record.NextEntryOffset == 0 {
            break;
        }
        at += record.NextEntryOffset as usize;
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// An account is read again at once as someone wants to see it (its card opened, the network back) where it was
    /// read `FRESH` ago or longer, and at once as its lane is switched on; else as it is due (`ASKED_EVERY` after it
    /// was read, or its keys changed). (It was read only as it was due: a card opened showed limits up to five minutes
    /// old, and a source switched on showed nothing till then.)
    #[test]
    fn an_account_is_read_again_as_it_is_wanted() {
        let secs = Duration::from_secs;
        // As it was: due by its time, or its keys.
        assert!(due(None, 1, false, false));
        assert!(!due(Some((secs(60), 1)), 1, false, false));
        assert!(due(Some((ASKED_EVERY, 1)), 1, false, false));
        assert!(due(Some((secs(1), 1)), 2, false, false));
        // Wanted now: read again where it was read 30 seconds ago or longer, not where it was read just now.
        assert!(due(Some((secs(60), 1)), 1, false, true));
        assert!(due(Some((FRESH, 1)), 1, false, true));
        assert!(!due(Some((secs(10), 1)), 1, false, true));
        // Switched on: read at once, however lately.
        assert!(due(Some((secs(1), 1)), 1, true, false));
    }

    /// What was spent asked for (to be shown: the AI component's lanes, its dock, its card) has its first reading begin
    /// at once, the machine settled or not (one kept busy would otherwise show it being read for as long as it is).
    /// (Run alone, this process's machine never settled: a test run is never ten seconds idle.)
    #[test]
    fn what_was_spent_asked_for_is_read_at_once() {
        let _ = usage();
        assert!(crate::settle::ready(crate::settle::Work::AiUsage));
    }

    /// While the records wait for the machine to settle, what the providers' accounts answer is taken (a PC kept busy
    /// showed none of it till the AI component was looked at), and a ledger never read shows nothing till they are read;
    /// no longer wanted, or nothing told any more, it stops waiting.
    #[test]
    fn accounts_are_taken_while_the_records_wait() {
        let _told = told_still();
        let (ear, heard) = channel();
        let mut ledger = Ledger::default();
        let looks = std::cell::Cell::new(0);
        let told = std::cell::Cell::new(0);
        ear.send(Heard::Unkeyed(Tool::DeepSeek)).unwrap();
        // (Ready at the third look: the account told before it taken meanwhile.)
        let ready = || {
            looks.set(looks.get() + 1);
            looks.get() >= 3
        };
        let kept = std::cell::Cell::new(0);
        assert!(matches!(ready_in(&mut ledger, ready, &|| true, &|| told.set(told.get() + 1), &|_| kept.set(kept.get() + 1), &|_| false, &heard), Gated::Ready));
        assert!(ledger.unkeyed.contains(&Tool::DeepSeek));
        assert_eq!(told.get(), 0, "never read: nothing shown");
        assert_eq!(kept.get(), 1, "what changed kept for the next start");
        assert!(matches!(ready_in(&mut ledger, || false, &|| false, &|| {}, &|_| {}, &|_| false, &heard), Gated::Unwanted));
        drop(ear);
        assert!(matches!(ready_in(&mut ledger, || false, &|| true, &|| {}, &|_| {}, &|_| false, &heard), Gated::Ended));
    }

    /// While the records wait, what the status line tells of Claude's limits is taken at once and again as it is
    /// written (a PC kept busy showed the week's limit as told the day before), kept and shown, what was spent today
    /// not known till the records are read (it was shown as nothing spent).
    #[test]
    fn claude_limits_are_taken_while_the_records_wait() {
        let _told = told_still();
        // (Moments of a day as a clock tells them: one of the first of 1970 is of no day west of Greenwich.)
        const NOW: u64 = 1_795_003_200_000;
        let (ear, heard) = channel();
        let mut ledger = Ledger::default();
        let written = std::cell::Cell::new(0u64);
        let limits = |ledger: &mut Ledger| {
            written.set(written.get() + 1);
            ledger.told_limit(crate::ai::Limit { tool: Tool::Claude, id: super::super::statusline::ID.into(), name: None, plan: None, windows: vec![crate::ai::Window { minutes: 10080, used: 10.0 + written.get() as f32, resets: None }], balance: None, told: NOW + written.get() })
        };
        ear.send(Heard::Told).unwrap();
        let looks = std::cell::Cell::new(0);
        let ready = || {
            looks.set(looks.get() + 1);
            looks.get() >= 3
        };
        let (told, kept) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        assert!(matches!(ready_in(&mut ledger, ready, &|| true, &|| told.set(told.get() + 1), &|_| kept.set(kept.get() + 1), &limits, &heard), Gated::Ready));
        assert_eq!(written.get(), 2, "read at once, and as written");
        assert_eq!(kept.get(), 2);
        assert!(told.get() >= 1, "shown");
        let usage = ledger.usage(NOW);
        assert_eq!(usage.limits[0].windows[0].used, 12.0);
        assert!(!usage.recorded, "today's spending not known till the records are read");
        ledger.refresh(&[], NOW);
        assert!(ledger.usage(NOW).recorded);
    }

    /// What was spent told anew changes the stamp what shows it is drawn again by (the dock reads it as it is drawn,
    /// and what is drawn of it is kept by that), told again as it was it does not (what is drawn of it is kept).
    #[test]
    fn what_was_spent_told_anew_is_stamped() {
        let _told = told_still();
        let mut ledger = Ledger::default();
        ledger.unkeyed(Tool::DeepSeek);
        // (Moments of a day as a clock tells them: a week before one of the first moments of 1970 is no day's.)
        const NOW: u64 = 1_795_003_200_000;
        let before = stamp();
        tell(&ledger, NOW, &|| {});
        let told = stamp();
        assert!(told > before, "told anew: stamped");
        tell(&ledger, NOW + 1, &|| {});
        assert_eq!(stamp(), told, "only the time it was told at changed: not stamped");
        ledger.unkeyed(Tool::Kimi);
        tell(&ledger, NOW + 2, &|| {});
        assert!(stamp() > told, "changed: stamped");
    }

    /// Claude's limits taken from what the status line kept, where newer than those taken before; what it kept gone
    /// (Glance taken out of Claude Code's status line), no longer kept.
    #[test]
    fn takes_claudes_limits_as_the_status_line_keeps_them() {
        let folder = crate::test_path("limits-told");
        std::fs::create_dir_all(&folder).unwrap();
        let limit = |told| super::super::Limit { tool: Tool::Claude, id: super::super::statusline::ID.into(), name: None, plan: None, windows: vec![super::super::Window { minutes: 300, used: 40.0, resets: None }], balance: None, told };
        let keep = |told| std::fs::write(folder.join(super::super::statusline::LIMITS), serde_json::to_vec(&super::super::statusline::Kept { answered: told, limit: limit(told) }).unwrap()).unwrap();
        let mut ledger = Ledger::default();
        assert!(!limits_told(&mut ledger, &folder));
        keep(5);
        assert!(limits_told(&mut ledger, &folder) && ledger.limits.len() == 1 && ledger.limits[0].told == 5);
        assert!(!limits_told(&mut ledger, &folder));
        std::fs::remove_file(folder.join(super::super::statusline::LIMITS)).unwrap();
        assert!(limits_told(&mut ledger, &folder) && ledger.limits.is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Waits up to five seconds for `done`.
    /// Whether `done` comes true within half a minute, looked at every 50 ms: as soon as it does when it does. (The
    /// watcher reads in the background, behind all else: with every core busy running the other tests, five seconds
    /// were sometimes not enough, and the test failed while it worked.)
    fn soon(done: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        done()
    }

    fn today(usage: &Usage) -> u64 {
        usage.spent_today.iter().map(|(_, _, tokens)| tokens.total()).sum()
    }

    /// Read whole as it is wanted, then what is written as Windows tells it, told each time; nothing told while it is
    /// not wanted, read again as it is wanted again.
    #[test]
    fn keeps_what_was_spent_current_while_it_is_wanted() {
        // (What it tells is told to the tests drawing it too: none of them meanwhile, and it left not wanted, telling
        // nothing more, before they are let go on.)
        let _told = told_still();
        static WANTED: AtomicBool = AtomicBool::new(true);
        static TOLD: AtomicUsize = AtomicUsize::new(0);
        let root = crate::test_path("ai-watch");
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("p").join("s.jsonl");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let line = |id: &str, input: u64| {
            let at = crate::ai::tests::stamp(crate::station::now_ms());
            format!(r#"{{"type":"assistant","sessionId":"s1","requestId":"r{id}","timestamp":"{at}","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":{input},"output_tokens":0}}}}}}"#) + "
"
        };
        let append = |text: String| std::fs::OpenOptions::new().create(true).append(true).open(&file).unwrap().write_all(text.as_bytes()).unwrap();
        append(line("m1", 5));
        crate::settle::want(crate::settle::Work::AiUsage);
        let watched = root.clone();
        // (No provider's account read: a test sends no key of the user's anywhere.)
        start_in(move || vec![(Tool::Claude, watched.clone())], || WANTED.load(Ordering::SeqCst), |_| false, || { TOLD.fetch_add(1, Ordering::SeqCst); });
        assert!(soon(|| usage().is_some_and(|usage| today(&usage) == 5)), "read whole as it is wanted");
        let told = TOLD.load(Ordering::SeqCst);
        append(line("m2", 7));
        assert!(soon(|| usage().is_some_and(|usage| today(&usage) == 12)), "read as Windows tells it was written to");
        assert!(TOLD.load(Ordering::SeqCst) > told);
        WANTED.store(false, Ordering::SeqCst);
        look_now();
        assert!(soon(|| usage().is_none()), "let go of while it is not wanted");
        append(line("m3", 1));
        WANTED.store(true, Ordering::SeqCst);
        look_now();
        assert!(soon(|| usage().is_some_and(|usage| today(&usage) == 13)), "read again as it is wanted again");
        WANTED.store(false, Ordering::SeqCst);
        look_now();
        assert!(soon(|| usage().is_none()));
        let _ = std::fs::remove_dir_all(root);
    }
}
