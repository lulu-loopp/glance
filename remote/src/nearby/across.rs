//! Paired PCs reached across networks (see `docs/p2p.md`): this PC's room kept on the introducer while nearby transfer
//! runs, each knock of a paired PC answered and its tunnel served, and a paired PC reached at none of its addresses
//! knocked at, the tunnel made to it carrying the nearby channel: a port on `127.0.0.1` its requests are asked at,
//! pinned to its certificate as ever.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use glance_p2p::meet::{self, Answer, Knock, Room, Secret, INTRODUCER};
use glance_p2p::tunnel::{Identity, Tunnel};
use glance_p2p::way::{self, NotReached, Through};

/// The meet secret's file in the helper's folder (64 hex digits), beside the certificate it goes with.
const SECRET: &str = "meet-secret";
/// After a PC was not reached, how long till it is knocked at again: a little less than a hello's round
/// (`pcs::HELLO_EVERY`), so that each hello tries again.
const AGAIN_AFTER: Duration = Duration::from_secs(50);
/// The most knocks being taken at once (each holds a socket and a thread till its punch is over).
const MOST_TAKING: usize = 8;
/// The service a stream across begins with for the nearby channel (see `docs/p2p.md`, "The tunnel").
pub const NEARBY: u8 = 1;

/// Why a paired PC was not reached across networks, as Glance is told it (see `Event::Hello`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Glance's server was not reached from here.
    Offline,
    /// The PC is not connected to Glance's server: off, asleep, or its Glance not running.
    Absent,
    /// It did not take the knock: it no longer has this PC paired, or it was busy.
    Refused,
    /// The two networks let no direct connection through.
    Blocked,
}

impl Why {
    pub fn said(self) -> &'static str {
        match self {
            Why::Offline => "offline",
            Why::Absent => "absent",
            Why::Refused => "refused",
            Why::Blocked => "blocked",
        }
    }
}

/// Where a knocker (by its fingerprint) may reach a service: the port on `127.0.0.1`, where it may.
type Allowed = Arc<dyn Fn(&str, u8) -> Option<u16> + Send + Sync>;

/// A tunnel this PC made to a paired PC, and where on `127.0.0.1` the PC's nearby channel is asked through it.
struct Way {
    tunnel: Tunnel,
    at: SocketAddr,
}

/// A PC being reached, or when it was last not reached and why.
enum Reaching {
    Going,
    NotReached(Instant, Why),
}

/// This PC across networks: its room, the tunnels it made to paired PCs and those they made to it.
pub struct Across {
    secret: Secret,
    /// The room, told to each paired PC in the answer to its hello.
    pub room: Room,
    me: Identity,
    /// The tunnels made to paired PCs, each by the fingerprint it is pinned to (in capitals).
    ways: Mutex<HashMap<String, Way>>,
    reaching: Mutex<HashMap<String, Reaching>>,
    reached: Condvar,
    /// The tunnels paired PCs made to this one, each by its fingerprint: one each, the newest.
    taken: Mutex<HashMap<String, Arc<Tunnel>>>,
    taking: AtomicUsize,
    /// What was counted (see `meet::count`): each PC's each outcome once a run, however often its hellos knock.
    counted: Mutex<HashSet<(String, &'static str)>>,
}

impl Across {
    /// This PC across networks, as `me` (its nearby certificate), its meet secret kept in `folder` (drawn now where none
    /// is kept: the paired PCs learn its room with their next hello).
    pub fn in_folder(folder: &Path, me: Identity) -> Across {
        let at = folder.join(SECRET);
        let kept = std::fs::read_to_string(&at).ok().and_then(|text| Secret::from_hex(text.trim()));
        let secret = kept.unwrap_or_else(|| {
            let drawn = Secret::draw();
            if let Err(error) = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&at, drawn.hex())) {
                crate::journal::note(format!("across: the meet secret was not kept ({error})"));
            }
            drawn
        });
        Across { room: secret.room(), secret, me, ways: Mutex::default(), reaching: Mutex::default(), reached: Condvar::new(), taken: Mutex::default(), taking: AtomicUsize::new(0), counted: Mutex::default() }
    }

    /// Where the paired PC of `fingerprint` is asked through a tunnel made to it, where one is open.
    pub fn way_to(&self, fingerprint: &str) -> Option<SocketAddr> {
        let fingerprint = fingerprint.to_ascii_uppercase();
        let mut ways = self.ways.lock().unwrap();
        match ways.get(&fingerprint) {
            Some(way) if way.tunnel.is_open() => Some(way.at),
            Some(_) => {
                ways.remove(&fingerprint);
                None
            }
            None => None,
        }
    }

    /// Where the paired PC of `fingerprint`, whose room is `room`, is asked across networks: through the tunnel made to
    /// it, or one made now (one knock at a time for each PC, the others asking meanwhile waiting for it). Not reached
    /// within `AGAIN_AFTER`, it is not knocked at again till then: why it was not.
    pub fn reach(&self, fingerprint: &str, room: &Room) -> Result<SocketAddr, Why> {
        let fingerprint = fingerprint.to_ascii_uppercase();
        let mut reaching = self.reaching.lock().unwrap();
        loop {
            if let Some(at) = self.way_to(&fingerprint) {
                return Ok(at);
            }
            match reaching.get(&fingerprint) {
                Some(Reaching::Going) => reaching = self.reached.wait(reaching).unwrap(),
                Some(Reaching::NotReached(when, why)) if when.elapsed() < AGAIN_AFTER => return Err(*why),
                _ => break,
            }
        }
        reaching.insert(fingerprint.clone(), Reaching::Going);
        drop(reaching);
        let began = Instant::now();
        let made = way::reach(INTRODUCER, room, &self.me, &fingerprint).and_then(|reached| {
            let at = reached.tunnel.forward(NEARBY).map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, port))).map_err(|error| NotReached::Tunnel(error.to_string()))?;
            Ok((reached, at))
        });
        let short = &fingerprint[..fingerprint.len().min(8)];
        let outcome = match made {
            Ok((reached, at)) => {
                let how = if reached.through == Through::V6 { "v6" } else { "v4" };
                crate::journal::note(format!("across: reached {short} over {how} in {} ms", began.elapsed().as_millis()));
                self.count(&fingerprint, how, 0);
                self.ways.lock().unwrap().insert(fingerprint.clone(), Way { tunnel: reached.tunnel, at });
                Ok(at)
            }
            Err(not) => {
                crate::journal::note(format!("across: {short} not reached ({not:?})"));
                let why = match not {
                    NotReached::Unreached(_) => Why::Offline,
                    NotReached::Absent | NotReached::NotAnswered | NotReached::Unreadable => Why::Absent,
                    NotReached::Refused(_) => Why::Refused,
                    NotReached::NotThrough { varies } => {
                        self.count(&fingerprint, "none", varies);
                        Why::Blocked
                    }
                    NotReached::Tunnel(_) => Why::Blocked,
                };
                Err(why)
            }
        };
        let mut reaching = self.reaching.lock().unwrap();
        match outcome {
            Ok(_) => reaching.remove(&fingerprint),
            Err(why) => reaching.insert(fingerprint, Reaching::NotReached(Instant::now(), why)),
        };
        self.reached.notify_all();
        outcome
    }

    /// The tunnel made to the paired PC of `fingerprint` closed (it is reached directly again, or no longer paired).
    pub fn let_go(&self, fingerprint: &str) {
        let fingerprint = fingerprint.to_ascii_uppercase();
        if let Some(way) = self.ways.lock().unwrap().remove(&fingerprint) {
            way.tunnel.close();
        }
        self.reaching.lock().unwrap().remove(&fingerprint);
    }

    /// Outcome `how` of reaching the PC of `fingerprint` counted, once a run (see `meet::count`), on a thread of its
    /// own.
    fn count(&self, fingerprint: &str, how: &'static str, varies: u8) {
        if self.counted.lock().unwrap().insert((fingerprint.to_string(), how)) {
            std::thread::spawn(move || meet::count(INTRODUCER, how, varies));
        }
    }

    /// The room kept on the introducer from now on, on a thread of its own, each knock answered where `allowed` says
    /// its knocker (by its fingerprint) may reach the nearby channel: what comes through each tunnel goes to the port
    /// `allowed` gives its service, asked again for each stream (a PC removed meanwhile reaches nothing).
    pub fn own(self: &Arc<Self>, allowed: impl Fn(&str, u8) -> Option<u16> + Send + Sync + 'static) {
        let across = self.clone();
        let allowed: Allowed = Arc::new(allowed);
        std::thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let owned = meet::own(INTRODUCER, &across.secret, &stop, |knock| across.knocked(knock, &allowed));
            crate::journal::note(format!("across: the room is no longer kept ({owned:?})"));
        });
    }

    /// What `knock` is answered: refused where its knocker may not reach the nearby channel, else where this PC is
    /// reached, the punch and the tunnel then made on a thread of their own.
    fn knocked(self: &Arc<Self>, knock: Knock, allowed: &Allowed) -> Answer {
        let from = knock.from.to_ascii_uppercase();
        if allowed(&from, NEARBY).is_none() {
            return Answer::refusing(&knock, "not paired");
        }
        if self.taking.fetch_add(1, Ordering::SeqCst) >= MOST_TAKING {
            self.taking.fetch_sub(1, Ordering::SeqCst);
            return Answer::refusing(&knock, "busy");
        }
        let (answer, taking) = match way::take(&knock, &self.room, &self.me) {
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
            let Some(tunnel) = tunnel.map(Arc::new) else {
                crate::journal::note(format!("across: {short} knocked, not through"));
                return;
            };
            crate::journal::note(format!("across: {short} came through from {}", tunnel.peer()));
            // (A PC's newer tunnel takes its older one's place: it knocked again, the older one lost to it.)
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
