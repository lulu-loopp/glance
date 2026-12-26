//! Pairing two Glance PCs (see `docs/multi-pc.md`): both users confirm the same six digits, which are made from the
//! two certificates each side sees and a nonce of each side's, the PC asked committing to its own first (Bluetooth's
//! numeric comparison), so that nobody in between can make the two sides' digits agree but by a one in a million
//! chance, each try showing on the PC asked.
//!
//! This PC asked (`Pairings`): one pairing at a time, held 90 s from its beginning, each step after the first taken
//! only from the certificate that began it, in order. This PC asking (`pair`): the steps, the digits told to Glance,
//! and the user's confirming waited for (`Going`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::send::Breakable;
use super::{send, tls, Event, Refused, Told};

/// The version of pairing this PC speaks (see `Info::pair`).
pub const VERSION: u32 = 1;
/// Where Glance PCs ask each other (see `docs/multi-pc.md`, the channel).
pub const API: &str = "/api/glance/v1";
/// How long a pairing is held from its beginning, done or not.
pub const HELD_FOR: Duration = Duration::from_secs(90);
/// How long the user of the PC asked is given to allow it, from when the digits show.
pub const ANSWER_FOR: Duration = super::ASKED_FOR;
/// How long a step is given to be answered (but a confirm, which waits on the user asked).
const STEP: Duration = Duration::from_secs(10);

/// The six digits both users compare: made from the asker's certificate's fingerprint and the asked one's (each as 64
/// capital hex digits), and the asker's nonce and the asked one's (the bytes themselves).
pub fn code(asker: &str, asked: &str, asker_nonce: &[u8], asked_nonce: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"glance-pair-1");
    hash.update(asker.to_ascii_uppercase().as_bytes());
    hash.update(asked.to_ascii_uppercase().as_bytes());
    hash.update(asker_nonce);
    hash.update(asked_nonce);
    let made = hash.finalize();
    let number = u64::from_be_bytes(made[..8].try_into().expect("eight bytes")) % 1_000_000;
    format!("{number:06}")
}

fn nonce() -> [u8; 32] {
    let mut drawn = [0u8; 32];
    getrandom::getrandom(&mut drawn).expect("random bytes");
    drawn
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

fn hashed(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// This PC as it stays across Glance installed anew (which makes it a certificate anew): Windows' own number for its
/// installation (MachineGuid, made as Windows is installed, or a copy of it prepared to be installed elsewhere is),
/// hashed, so that what it is told carries nothing Windows tells of it to another program. A PC that paired again
/// with this number is taken for the one paired before (see `Kept::pair`). None where Windows does not tell it.
pub fn machine() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY};
    let mut text = [0u16; 64];
    let mut size = (text.len() * 2) as u32;
    let read = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, w!(r"SOFTWARE\Microsoft\Cryptography"), w!("MachineGuid"), RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, None, Some(text.as_mut_ptr().cast()), Some(&mut size)) };
    if read.is_err() {
        return None;
    }
    let guid = String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]);
    let guid = guid.trim().to_ascii_lowercase();
    (!guid.is_empty()).then(|| machine_of(&guid))
}

/// What a PC whose Windows installation is numbered `guid` is told as (see `machine`): 32 capital hex digits.
pub(super) fn machine_of(guid: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"glance-machine-1");
    hash.update(guid.as_bytes());
    hex(&hash.finalize()[..16]).to_ascii_uppercase()
}

/// A machine as another PC told it (see `machine`), where it is one.
pub fn told_machine(said: Option<&Value>) -> Option<String> {
    let said = said?.as_str()?;
    (said.len() == 32 && said.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| said.to_ascii_uppercase())
}

// ---- In turn ----

/// The pairings with each PC and the telling of it that it was removed, in turn: a removal still being told as the two
/// pair anew would undo the pairing on the other. A pairing begun, by either, breaks that telling off, and none begins
/// till the pairing is over (kept, there is no more to tell).
#[derive(Clone, Default)]
pub struct Turns(Arc<Mutex<HashMap<String, Turn>>>);

/// What goes with one PC (by its fingerprint, in capitals): how many pairings, and what breaks the telling off.
#[derive(Default)]
struct Turn {
    pairings: usize,
    telling: Option<Arc<Breakable>>,
}

/// A pairing going with a PC, till it is let go of.
pub struct Pairing(Turns, String);

/// A PC being told that it was removed, till it is let go of.
pub struct Telling(Turns, String, Arc<Breakable>);

impl Turns {
    /// A pairing with the PC of `fingerprint` going from now on, what it was being told broken off.
    pub fn pairing(&self, fingerprint: &str) -> Pairing {
        let fingerprint = fingerprint.to_ascii_uppercase();
        let mut turns = self.0.lock().unwrap();
        let turn = turns.entry(fingerprint.clone()).or_default();
        turn.pairings += 1;
        if let Some(telling) = &turn.telling {
            telling.break_off();
        }
        Pairing(self.clone(), fingerprint)
    }

    /// The PC of `fingerprint` being told of its removal from now on: none where a pairing with it goes, or it is being
    /// told already.
    pub fn telling(&self, fingerprint: &str) -> Option<Telling> {
        let fingerprint = fingerprint.to_ascii_uppercase();
        let mut turns = self.0.lock().unwrap();
        let turn = turns.entry(fingerprint.clone()).or_default();
        if turn.pairings > 0 || turn.telling.is_some() {
            return None;
        }
        let breakable = Arc::new(Breakable::default());
        turn.telling = Some(breakable.clone());
        Some(Telling(self.clone(), fingerprint, breakable))
    }

    fn over(&self, fingerprint: &str, over: impl FnOnce(&mut Turn)) {
        let mut turns = self.0.lock().unwrap();
        let turn = turns.get_mut(fingerprint).expect("held till it is over");
        over(turn);
        if turn.pairings == 0 && turn.telling.is_none() {
            turns.remove(fingerprint);
        }
    }
}

impl Telling {
    /// What breaks it off as a pairing begins.
    pub fn breakable(&self) -> &Breakable {
        &self.2
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.0.over(&self.1, |turn| turn.pairings -= 1);
    }
}

impl Drop for Telling {
    fn drop(&mut self) {
        self.0.over(&self.1, |turn| turn.telling = None);
    }
}

// ---- This PC asked ----

/// The PC asking to pair with this one: the certificate it presented (its fingerprint), what it calls itself, where
/// it asked from, where it is reached (where it asked from at the port it told, then the addresses it told: kept as
/// it is paired, for one never found nearby).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Asker {
    pub fingerprint: String,
    pub alias: String,
    pub address: IpAddr,
    #[serde(skip)]
    pub at: Vec<SocketAddr>,
    /// The PC as it stays across Glance installed anew on it (see `machine`), where it told it.
    #[serde(skip)]
    pub machine: Option<String>,
}

/// A pairing asked of this PC, as it goes: its number, who asks, this PC's nonce, when it began, when its digits
/// showed and what they are (once revealed), the user's answer (once given), and whether the asker confirmed.
struct Asked {
    id: String,
    from: Asker,
    nonce: [u8; 32],
    began: Instant,
    shown: Option<(Instant, String)>,
    allowed: Option<bool>,
    confirmed: bool,
    _turn: Pairing,
}

impl Asked {
    /// Whether the digits show to the user, to be answered (a notice to take back where it ends unanswered).
    fn asking(&self) -> bool {
        self.shown.is_some() && self.allowed.is_none()
    }

    /// Whether it is over by the time: 90 s from its beginning, or its digits shown that long unanswered.
    fn over(&self) -> bool {
        self.began.elapsed() >= HELD_FOR || self.shown.as_ref().is_some_and(|(at, _)| at.elapsed() >= ANSWER_FOR && self.allowed.is_none())
    }
}

/// The pairing asked of this PC, one at a time.
#[derive(Default)]
pub struct Pairings {
    asked: Mutex<Option<Asked>>,
    settled: Condvar,
    /// The pairings going, this PC's own among them.
    pub turns: Turns,
}

impl Pairings {
    /// The pairing going on given up, where it is `id` (any, none said): the user's notice taken back where it showed.
    fn given_up(&self, asked: &mut Option<Asked>, told: &dyn Told) {
        if let Some(gone) = asked.take() {
            if gone.asking() {
                told.tell(Event::PairUnasked { id: gone.id });
            }
        }
        self.settled.notify_all();
    }

    /// The pairing of `id`, where it is the one going on and `fingerprint` began it (else, it is given up: a step out
    /// of its place ends it, as one from another than its asker).
    fn owned<'a>(&self, asked: &'a mut Option<Asked>, fingerprint: &str, id: &str, told: &dyn Told) -> Result<&'a mut Asked, Refused> {
        match asked.as_ref() {
            Some(going) if going.id == id && going.from.fingerprint.eq_ignore_ascii_case(fingerprint) && !going.over() => Ok(asked.as_mut().expect("there")),
            Some(going) if going.id == id => {
                self.given_up(asked, told);
                Err((403, "no such pairing"))
            }
            _ => Err((403, "no such pairing")),
        }
    }

    /// `begin`, from the PC that presented the certificate of `fingerprint` (none presented: refused), called `alias`,
    /// reached at `at`, asking from `address`, the PC `machine` says (where it told it): held (one at a time, one over
    /// given up first), its number and the commitment to this PC's nonce answered, with this PC's name and machine
    /// (`me`, see `machine`).
    #[allow(clippy::too_many_arguments)]
    pub fn begin(&self, fingerprint: Option<&str>, alias: &str, at: Vec<SocketAddr>, address: IpAddr, machine: Option<String>, me: &super::Info, told: &dyn Told) -> Result<Value, Refused> {
        let fingerprint = fingerprint.ok_or((403, "no certificate presented"))?;
        let mut asked = self.asked.lock().unwrap();
        if asked.as_ref().is_some_and(Asked::over) {
            self.given_up(&mut asked, told);
        }
        if asked.is_some() {
            return Err((409, "busy"));
        }
        let going = Asked { id: super::random(16), from: Asker { fingerprint: fingerprint.to_ascii_uppercase(), alias: super::shown_name(alias), address, at, machine }, nonce: nonce(), began: Instant::now(), shown: None, allowed: None, confirmed: false, _turn: self.turns.pairing(fingerprint) };
        let answer = json!({ "id": going.id, "commit": hex(&hashed(&going.nonce)), "alias": me.alias, "machine": me.machine });
        crate::journal::note(format!("nearby: {} ({address}) asks to pair", going.from.alias));
        *asked = Some(going);
        Ok(answer)
    }

    /// `reveal`: the asker's nonce (`nonce`, hex) taken, the digits made (this PC's fingerprint `me`), the user asked
    /// (Glance told `PairAsked`), and this PC's nonce answered. Once only.
    pub fn reveal(&self, fingerprint: Option<&str>, id: &str, nonce: &str, me: &str, told: &dyn Told) -> Result<Value, Refused> {
        let mut asked = self.asked.lock().unwrap();
        let going = self.owned(&mut asked, fingerprint.unwrap_or_default(), id, told)?;
        let theirs = unhex(nonce).filter(|nonce| nonce.len() == 32);
        let (Some(theirs), None) = (theirs, going.shown.as_ref()) else {
            self.given_up(&mut asked, told);
            return Err((403, "not in its place"));
        };
        let code = code(&going.from.fingerprint, me, &theirs, &going.nonce);
        going.shown = Some((Instant::now(), code.clone()));
        told.tell(Event::PairAsked { id: going.id.clone(), from: going.from.clone(), code });
        Ok(json!({ "nonce": hex(&going.nonce) }))
    }

    /// The user's answer to the pairing `id` (Glance's): held for the asker's confirm, or answering the one waiting.
    pub fn answered(&self, id: &str, allow: bool) {
        let mut asked = self.asked.lock().unwrap();
        if let Some(going) = asked.as_mut().filter(|going| going.id == id && going.shown.is_some() && going.allowed.is_none()) {
            going.allowed = Some(allow);
            crate::journal::note(format!("nearby: pairing with {} {}", going.from.alias, if allow { "allowed" } else { "declined" }));
        }
        self.settled.notify_all();
    }

    /// `confirm`: the asker confirmed the digits. Answered once the user has (or the time is over): allowed, the
    /// pairing is over and the asker given (to be kept as paired); else none.
    pub fn confirm(&self, fingerprint: Option<&str>, id: &str, told: &dyn Told) -> Result<Option<Asker>, Refused> {
        let mut asked = self.asked.lock().unwrap();
        let going = self.owned(&mut asked, fingerprint.unwrap_or_default(), id, told)?;
        if going.shown.is_none() || going.confirmed {
            self.given_up(&mut asked, told);
            return Err((403, "not in its place"));
        }
        going.confirmed = true;
        loop {
            let Some(going) = asked.as_ref().filter(|going| going.id == id) else { return Ok(None) };
            match going.allowed {
                Some(allowed) => {
                    let from = going.from.clone();
                    asked.take();
                    self.settled.notify_all();
                    return Ok(allowed.then_some(from));
                }
                None if going.over() => {
                    self.given_up(&mut asked, told);
                    return Ok(None);
                }
                None => {
                    let shown = going.shown.as_ref().map_or(Instant::now(), |(at, _)| *at);
                    let left = (shown + ANSWER_FOR).min(going.began + HELD_FOR).saturating_duration_since(Instant::now());
                    asked = self.settled.wait_timeout(asked, left.max(Duration::from_millis(10))).unwrap().0;
                }
            }
        }
    }

    /// `cancel`: the pairing `id` given up by its asker (its notice taken back).
    pub fn cancel(&self, fingerprint: Option<&str>, id: &str, told: &dyn Told) -> Result<(), Refused> {
        let mut asked = self.asked.lock().unwrap();
        self.owned(&mut asked, fingerprint.unwrap_or_default(), id, told)?;
        self.given_up(&mut asked, told);
        Ok(())
    }

    /// A pairing over by the time given up (its notice taken back): looked at now and then.
    pub fn expire(&self, told: &dyn Told) {
        let mut asked = self.asked.lock().unwrap();
        if asked.as_ref().is_some_and(Asked::over) {
            self.given_up(&mut asked, told);
        }
    }
}

// ---- This PC asking ----

/// How a pairing this PC asks for goes, as Glance is told (see `Event::Pairing`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// The PC is being reached.
    Reaching,
    /// The digits to compare: the user is to confirm them.
    Code { code: String },
    /// Confirmed here: the other PC's user is to allow it.
    Waiting,
    Paired,
    Declined,
    /// It is pairing with another.
    Busy,
    Cancelled,
    Failed { why: String },
}

/// A pairing this PC asks for, as its user has a say in it: confirmed, or cancelled.
#[derive(Default)]
pub struct Going {
    said: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Going {
    pub fn confirm(&self) {
        self.said.lock().unwrap().0 = true;
        self.changed.notify_all();
    }

    pub fn cancel(&self) {
        self.said.lock().unwrap().1 = true;
        self.changed.notify_all();
    }

    pub fn cancelled(&self) -> bool {
        self.said.lock().unwrap().1
    }

    /// Whether the user confirmed (else cancelled, or neither within `most`).
    fn confirmed_within(&self, most: Duration) -> bool {
        let said = self.said.lock().unwrap();
        let (said, _) = self.changed.wait_timeout_while(said, most, |(confirmed, cancelled)| !*confirmed && !*cancelled).unwrap();
        said.0 && !said.1
    }
}

/// The PC paired: where it was reached, what it calls itself, and the PC it is as it stays across Glance installed
/// anew on it (see `machine`), where it told it.
pub type Reached = (SocketAddr, String, Option<String>);

/// Pairs with the PC of `fingerprint` as this PC (`own`, as `me` tells of itself: its name, its port and addresses),
/// reached at the first of `at` that answers:
/// how it goes told by `tell` (the digits for the user to confirm, see `Going`). Paired, where it was reached and
/// what it calls itself (to be kept as paired: told `Paired` once it is, by the caller).
pub fn pair(own: &tls::Own, me: &super::Info, fingerprint: &str, at: &[SocketAddr], going: &Going, tell: &dyn Fn(State)) -> Option<Reached> {
    tell(State::Reaching);
    let ask = |there: SocketAddr, path: &str, body: Value, quiet: Duration| send::ask_pinned(own, there, fingerprint, "POST", &format!("{API}/pair/{path}"), body.to_string().as_bytes(), quiet, quiet, 1 << 16);
    let read = |answer: &[u8]| serde_json::from_slice::<Value>(answer).ok();
    let failed = |why: &str| {
        tell(State::Failed { why: why.into() });
        None
    };
    // Begun at the first address that answers.
    let Some((there, (status, answer))) = at.iter().find_map(|there| ask(*there, "begin", json!({ "alias": me.alias, "port": me.port, "addresses": me.addresses, "machine": me.machine }), STEP).ok().map(|answer| (*there, answer))) else { return failed("not reached") };
    match status {
        200 => {}
        409 => {
            tell(State::Busy);
            return None;
        }
        other => return failed(&format!("begin answered {other}")),
    }
    let begun = read(&answer).unwrap_or_default();
    let text = |answer: &Value, name: &str| answer.get(name).and_then(Value::as_str).map(str::to_string);
    let (Some(id), Some(commit), Some(called)) = (text(&begun, "id"), text(&begun, "commit").and_then(|commit| unhex(&commit)), text(&begun, "alias")) else { return failed("begin answered what is not understood") };
    let cancel = || {
        let _ = ask(there, "cancel", json!({ "id": id }), STEP);
    };
    if going.cancelled() {
        cancel();
        tell(State::Cancelled);
        return None;
    }
    let mine = nonce();
    let revealed = match ask(there, "reveal", json!({ "id": id, "nonce": hex(&mine) }), STEP) {
        Ok((200, answer)) => read(&answer).and_then(|answer| text(&answer, "nonce")).and_then(|nonce| unhex(&nonce)),
        Ok((status, _)) => return failed(&format!("reveal answered {status}")),
        Err(error) => return failed(&error.to_string()),
    };
    // Its nonce what it committed to, or nothing.
    let Some(theirs) = revealed.filter(|theirs| hashed(theirs) == commit) else {
        cancel();
        return failed("its nonce is not the one it committed to");
    };
    tell(State::Code { code: code(&own.fingerprint, fingerprint, &mine, &theirs) });
    if !going.confirmed_within(HELD_FOR) {
        cancel();
        if going.cancelled() {
            tell(State::Cancelled);
            return None;
        }
        return failed("not confirmed in time");
    }
    tell(State::Waiting);
    // (Cancelled while the other's user is asked: the other told, which answers the confirm waiting, not allowed.)
    let done = Mutex::new(false);
    let answered = std::thread::scope(|scope| {
        let watching = scope.spawn(|| {
            let said = going.said.lock().unwrap();
            let said = going.changed.wait_while(said, |(_, cancelled)| !*cancelled && !*done.lock().unwrap()).unwrap();
            if said.1 && !*done.lock().unwrap() {
                drop(said);
                cancel();
            }
        });
        let answered = ask(there, "confirm", json!({ "id": id }), ANSWER_FOR + STEP);
        // (Said under the lock the watcher looks under: it sees it, or is waiting to be woken.)
        {
            let _held = going.said.lock().unwrap();
            *done.lock().unwrap() = true;
        }
        going.changed.notify_all();
        let _ = watching.join();
        answered
    });
    let allowed = match answered {
        Ok((200, answer)) => read(&answer).and_then(|answer| answer.get("allowed").and_then(Value::as_bool)).unwrap_or(false),
        _ if going.cancelled() => {
            tell(State::Cancelled);
            return None;
        }
        Ok((status, _)) => return failed(&format!("confirm answered {status}")),
        Err(error) => return failed(&error.to_string()),
    };
    // (Cancelled here as the other allowed it: the other told to forget it again.)
    if allowed && going.cancelled() {
        let _ = send::ask_pinned(own, there, fingerprint, "POST", &format!("{API}/pair/forget"), b"{}", STEP, STEP, 1 << 16);
        tell(State::Cancelled);
        return None;
    }
    if !allowed {
        tell(if going.cancelled() { State::Cancelled } else { State::Declined });
        return None;
    }
    Some((there, called, told_machine(begun.get("machine"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This PC is told as its machine: Windows' machine GUID read, hashed (never the GUID itself), the same each time,
    /// as another PC takes it (`told_machine`).
    #[test]
    fn tells_this_pcs_machine() {
        let machine = super::machine().expect("Windows keeps a machine GUID");
        assert_eq!(machine.len(), 32);
        assert_eq!(super::told_machine(Some(&serde_json::json!(machine))), Some(machine.clone()));
        assert_eq!(super::machine(), Some(machine));
    }

    /// The digits are six, with leading zeros, the same from the same certificates and nonces, and others where any of
    /// them is another (the asker's and the asked one's not interchangeable).
    #[test]
    fn the_digits_come_from_both_certificates_and_both_nonces() {
        let (a, b) = ("A".repeat(64), "B".repeat(64));
        let (one, two) = ([1u8; 32], [2u8; 32]);
        let made = code(&a, &b, &one, &two);
        assert_eq!(made.len(), 6);
        assert!(made.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(made, code(&a.to_ascii_lowercase(), &b, &one, &two));
        assert_ne!(made, code(&b, &a, &one, &two));
        assert_ne!(made, code(&a, &"C".repeat(64), &one, &two));
        assert_ne!(made, code(&a, &b, &two, &one));
        // (Leading zeros kept: some digits of many begin with one.)
        assert!((0u8..=255).any(|n| code(&a, &b, &[n; 32], &two).starts_with('0')));
    }

    #[test]
    fn hex_is_read_back() {
        assert_eq!(unhex(&hex(&[0, 15, 255])), Some(vec![0, 15, 255]));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }
}
