//! Paired devices reached across networks (see `docs/p2p.md`): this PC's room kept on the introducer while nearby
//! transfer runs or a phone's app is paired, each knock of a paired PC or phone answered and its tunnel served, and a
//! paired PC reached at none of its addresses knocked at, the tunnel made to it carrying the nearby channel: a port on
//! `127.0.0.1` its requests are asked at, pinned to its certificate as ever.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use glance_p2p::meet::{self, Answer, Knock, Room, Secret, Told, INTRODUCER};
use glance_p2p::tunnel::{fingerprint, Identity, Tunnel};
use glance_p2p::way::{self, Ways};

pub use glance_p2p::way::Why;

/// The meet secret's file in the helper's folder (64 hex digits), beside the certificate it goes with.
const SECRET: &str = "meet-secret";
/// The most knocks being taken at once (each holds a socket and a thread till its punch is over).
const MOST_TAKING: usize = 8;
/// The service a stream across begins with for the nearby channel, and for the phone channel (see `docs/p2p.md`, "The
/// tunnel").
pub const NEARBY: u8 = 1;
pub const PHONE: u8 = 2;

/// Where a knocker (by its fingerprint) may reach a service: the port on `127.0.0.1`, where it may.
type Allowed = Arc<dyn Fn(&str, u8) -> Option<u16> + Send + Sync>;

/// This PC across networks: its room, the tunnels it made to paired PCs and those paired devices made to it.
pub struct Across {
    secret: Secret,
    /// The room, told to each paired PC in the answer to its hello, and to each paired phone's app sealed.
    pub room: Room,
    me: Identity,
    /// The tunnels made to paired PCs, each carrying the nearby channel.
    ways: Ways,
    /// The tunnels paired devices made to this one, each by its fingerprint: one each, the newest.
    taken: Mutex<HashMap<String, Arc<Tunnel>>>,
    taking: AtomicUsize,
    /// Whether the room is kept already (see `own`).
    owned: AtomicBool,
    /// Who may reach what through a room kept, as `own` was told it.
    allowed: OnceLock<Allowed>,
    /// The rooms kept for one paired PC each (see `meet_paired`), and for one paired phone each (see `meet_phones`).
    between: Mutex<Kept>,
    phones: Mutex<Kept>,
    /// The sendings and fetches going to or from each paired PC (by its fingerprint, in capitals): while any is, the
    /// tunnel it may go through is not closed for the PC being reached directly again (see `spared`).
    using: Mutex<HashMap<String, usize>>,
}

/// Rooms kept beside this PC's own, by their numbers, and what stops each.
type Kept = HashMap<String, Arc<AtomicBool>>;

/// A room to keep for one device: its secret, whose it is (as the log says), and what answers each knock at it.
struct Wanted {
    secret: Secret,
    whose: String,
    answers: Box<dyn FnMut(Knock) -> Answer + Send>,
}

/// The rooms `of` this PC's made those `wanted`: each new one kept from now on, on a thread of its own, those no longer
/// among them let go of. One whose keeping ended otherwise (its place taken) is kept anew the next time it is wanted.
fn keep(across: &Arc<Across>, of: fn(&Across) -> &Mutex<Kept>, wanted: Vec<Wanted>) {
    let mut wanted: HashMap<String, Wanted> = wanted.into_iter().map(|wanted| (wanted.secret.room().room, wanted)).collect();
    let mut kept = of(across).lock().unwrap();
    kept.retain(|room, stop| {
        // (Kept already.)
        let still = wanted.remove(room).is_some();
        if !still {
            stop.store(true, Ordering::Relaxed);
        }
        still
    });
    for (room, Wanted { secret, whose, answers }) in wanted {
        let stop = Arc::new(AtomicBool::new(false));
        kept.insert(room.clone(), stop.clone());
        let across = across.clone();
        std::thread::spawn(move || {
            let owned = meet::own(INTRODUCER, &secret, &stop, answers);
            of(&across).lock().unwrap().retain(|kept, its| *kept != room || !Arc::ptr_eq(its, &stop));
            crate::journal::note(format!("across: the room for {whose} is no longer kept ({owned:?})"));
        });
    }
}

/// A sending or a fetch going to or from a paired PC (see `Across::used_for`), till it is let go of.
pub struct Used<'a>(&'a Across, String);

impl Drop for Used<'_> {
    fn drop(&mut self) {
        let mut using = self.0.using.lock().unwrap();
        if let Some(count) = using.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                using.remove(&self.1);
            }
        }
    }
}

impl Across {
    /// This PC across networks, as `me` (its nearby certificate), its meet secret kept in `folder` (drawn now where none
    /// is kept: the paired devices learn its room as they next ask). One that is there and cannot be read stays: the one
    /// drawn is this run's alone.
    pub fn in_folder(folder: &Path, me: Identity) -> Across {
        let at = folder.join(SECRET);
        let read = super::private::kept(&at);
        let kept = read.as_ref().ok().and_then(|read| read.as_deref()).and_then(|bytes| std::str::from_utf8(bytes).ok()).and_then(|text| Secret::from_hex(text.trim()));
        let secret = kept.unwrap_or_else(|| {
            let drawn = Secret::draw();
            if let Err(error) = read.and_then(|_| super::private::folder(folder)).and_then(|()| super::private::write(&at, drawn.hex().as_bytes())) {
                crate::journal::note(format!("across: the meet secret was not kept ({error})"));
            }
            drawn
        });
        let ways = Ways::new(INTRODUCER, me.clone(), &[NEARBY], |said| crate::journal::note(format!("across: {said}")));
        Across { room: secret.room(), secret, me, ways, taken: Mutex::default(), taking: AtomicUsize::new(0), owned: AtomicBool::new(false), allowed: OnceLock::new(), between: Mutex::default(), phones: Mutex::default(), using: Mutex::default() }
    }

    /// The fingerprint of the certificate this PC presents across networks (its nearby certificate), for a paired
    /// phone to pin.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.me.certificate)
    }

    /// Where the paired PC of `fingerprint` is asked through a tunnel made to it, where one is open.
    pub fn way_to(&self, fingerprint: &str) -> Option<SocketAddr> {
        self.ways.way_to(fingerprint).map(|ports| SocketAddr::from((Ipv4Addr::LOCALHOST, ports[0])))
    }

    /// Where the paired PC of `fingerprint` is asked across networks (see `Ways::reach`): met in the room it `told`,
    /// else in the one it keeps for this PC alone, `machine` and `mine` being its machine and this PC's.
    pub fn reach(&self, fingerprint: &str, told: Option<&Room>, machine: Option<&str>, mine: Option<&str>) -> Result<SocketAddr, Why> {
        let between = machine.zip(mine).map(|(machine, mine)| Secret::between((fingerprint, machine), (&self.fingerprint(), mine)).room());
        let rooms: Vec<Room> = told.cloned().into_iter().chain(between).collect();
        // (Paired before PCs told either, and not said hello since: nowhere to knock.)
        if rooms.is_empty() {
            return Err(Why::Absent);
        }
        self.ways.reach(fingerprint, &rooms).map(|ports| SocketAddr::from((Ipv4Addr::LOCALHOST, ports[0])))
    }

    /// The tunnel made to the paired PC of `fingerprint` closed (it is reached directly again, or no longer paired).
    pub fn let_go(&self, fingerprint: &str) {
        self.ways.let_go(fingerprint);
    }

    /// The tunnel made to the paired PC of `fingerprint`, which is reached directly again, closed, unless something goes
    /// through it still (see `used_for`): then at a later hello.
    pub fn spared(&self, fingerprint: &str) {
        if !self.in_use(fingerprint) {
            self.let_go(fingerprint);
        }
    }

    /// Whether a sending or a fetch goes to or from the paired PC of `fingerprint` (see `used_for`).
    pub fn in_use(&self, fingerprint: &str) -> bool {
        self.using.lock().unwrap().contains_key(&fingerprint.to_ascii_uppercase())
    }

    /// A sending or a fetch going to or from the paired PC of `fingerprint`, for as long as what this gives is held.
    pub fn used_for(&self, fingerprint: &str) -> Used<'_> {
        let fingerprint = fingerprint.to_ascii_uppercase();
        *self.using.lock().unwrap().entry(fingerprint.clone()).or_default() += 1;
        Used(self, fingerprint)
    }

    /// The room kept on the introducer from now on (where it is not already), on a thread of its own, each knock
    /// answered where `allowed` says its knocker (by its fingerprint) may reach one of the services: what comes through
    /// each tunnel goes to the port `allowed` gives its service, asked again for each stream (a device removed meanwhile
    /// reaches nothing). Whether it is from this time on.
    pub fn own(self: &Arc<Self>, allowed: impl Fn(&str, u8) -> Option<u16> + Send + Sync + 'static) -> bool {
        if self.owned.swap(true, Ordering::SeqCst) {
            return false;
        }
        let across = self.clone();
        let allowed: Allowed = self.allowed.get_or_init(|| Arc::new(allowed)).clone();
        std::thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let owned = meet::own(INTRODUCER, &across.secret, &stop, |knock| across.knocked(knock, &across.room, &allowed));
            crate::journal::note(format!("across: the room is no longer kept ({owned:?})"));
        });
        true
    }

    /// Beside this PC's own room (once it is kept, see `own`), one kept for each of the paired PCs `paired` (its
    /// fingerprint and machine), this PC's machine being `mine`: one that never learnt this PC's room, or knows an
    /// earlier one, finds it there (see `Secret::between`). Each takes that PC's knocks alone. Those kept for a PC no
    /// longer among `paired` are let go of.
    pub fn meet_paired(self: &Arc<Self>, mine: &str, paired: &[(String, String)]) {
        let Some(allowed) = self.allowed.get() else { return };
        let me = self.fingerprint();
        let wanted = paired.iter().map(|(fingerprint, machine)| {
            let secret = Secret::between((&me, mine), (fingerprint, machine));
            let (across, allowed, room, only) = (self.clone(), allowed.clone(), secret.room(), fingerprint.to_ascii_uppercase());
            let whose = only[..only.len().min(8)].to_string();
            let answers = move |knock: Knock| {
                if knock.from.eq_ignore_ascii_case(&only) {
                    across.knocked(knock, &room, &allowed)
                } else {
                    Answer::refusing(&knock, "not paired")
                }
            };
            Wanted { secret, whose, answers: Box::new(answers) }
        });
        keep(self, |across| &across.between, wanted.collect());
    }

    /// Beside this PC's own room (once it is kept, see `own`), one kept for each paired phone's app, by the key it is
    /// paired by (`phones`, each with the phone's id): one that never learnt this PC's room asks for it there (see
    /// `meet::introduce`). What it says is sealed by what only the two of them can make: `trusts` (the phone's id, the
    /// certificate it knocks by) says whether it is still paired, its knocks at this PC's room taken by that
    /// certificate from then on. Those kept for a phone no longer among `phones` are let go of.
    pub fn meet_phones(self: &Arc<Self>, phones: &[(String, [u8; 32])], trusts: impl Fn(&str, &str) -> bool + Clone + Send + 'static) {
        if self.allowed.get().is_none() {
            return;
        }
        let wanted = phones.iter().map(|(phone, key)| {
            let (meet, trusts, phone) = (Told { room: self.room.room.clone(), key: self.room.key.clone(), fingerprint: self.fingerprint() }, trusts.clone(), phone.clone());
            let whose = format!("phone {}", &phone[..phone.len().min(8)]);
            let answers = move |knock: Knock| {
                let trusted = trusts(&phone, &knock.from);
                crate::journal::note(format!("across: phone {} {}", &phone[..phone.len().min(8)], if trusted { "told where this PC is met" } else { "asked where this PC is met, and is not paired" }));
                if trusted { Answer::telling(&knock, meet.clone()) } else { Answer::refusing(&knock, "not paired") }
            };
            Wanted { secret: Secret::phone(key), whose, answers: Box::new(answers) }
        });
        keep(self, |across| &across.phones, wanted.collect());
    }

    /// What `knock`, made at `room`, is answered: refused where its knocker may reach none of the services, else where
    /// this PC is reached, the punch and the tunnel then made on a thread of their own.
    fn knocked(self: &Arc<Self>, knock: Knock, room: &Room, allowed: &Allowed) -> Answer {
        let from = knock.from.to_ascii_uppercase();
        if [NEARBY, PHONE].iter().all(|service| allowed(&from, *service).is_none()) {
            return Answer::refusing(&knock, "not paired");
        }
        if self.taking.fetch_add(1, Ordering::SeqCst) >= MOST_TAKING {
            self.taking.fetch_sub(1, Ordering::SeqCst);
            return Answer::refusing(&knock, "busy");
        }
        let (answer, taking) = match way::take(&knock, room, &self.me) {
            Ok(taken) => taken,
            Err(error) => {
                self.taking.fetch_sub(1, Ordering::SeqCst);
                return Answer::refusing(&knock, &error.to_string());
            }
        };
        let (across, allowed) = (self.clone(), allowed.clone());
        std::thread::spawn(move || {
            let tunnel = taking.tunnel();
            across.taking.fetch_sub(1, Ordering::SeqCst);
            let short = from[..from.len().min(8)].to_string();
            let tunnel = match tunnel {
                Ok(tunnel) => Arc::new(tunnel),
                Err(not) => {
                    crate::journal::note(format!("across: {short} knocked, not reached ({not:?})"));
                    return;
                }
            };
            crate::journal::note(format!("across: {short} came through from {}", tunnel.peer()));
            // (A device's newer tunnel takes its older one's place: it knocked again, the older one lost to it.)
            if let Some(older) = across.taken.lock().unwrap().insert(from.clone(), tunnel.clone()) {
                older.close();
            }
            let pin = from.clone();
            tunnel.serve(move |service| allowed(&pin, service));
            across.taken.lock().unwrap().retain(|kept, kept_tunnel| kept != &from || !Arc::ptr_eq(kept_tunnel, &tunnel));
        });
        answer
    }
}
