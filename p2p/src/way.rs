//! Reaching a paired device across networks end to end (see `docs/p2p.md`): the knocker's `reach` (gather, knock,
//! punch, connect) and the owner's `take` (gather, answer, then punch and accept), as the helper and the phone app both
//! do them.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::candidates::{gather, guessed, socket};
use crate::meet::{self, Answer, Knock, Knocked, Room};
use crate::punch::{punch, token, Opening, PUNCH_FOR};
use crate::tunnel::{fingerprint, Identity, Tunnel};

/// How much longer than the knocker the owner punches: its answer reaches the knocker through the introducer, and
/// the knocker begins only then.
const OWNER_LATER: Duration = Duration::from_secs(3);

/// How a punch went through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Through {
    V6,
    V4,
}

/// A paired device reached: the tunnel to it, how, and how many of the two NATs give a new port for each
/// destination.
pub struct Reached {
    pub tunnel: Tunnel,
    pub through: Through,
    pub varies: u8,
}

/// Why a paired device was not reached.
#[derive(Debug, PartialEq)]
pub enum NotReached {
    /// The introducer was not reached, or no socket could be had here.
    Unreached(String),
    /// No owner holds the room: the device is off, or not connected.
    Absent,
    /// The owner did not answer in time.
    NotAnswered,
    /// An answer not sealed by the room's key.
    Unreadable,
    /// The owner turned the knock away (it is not paired with this device there).
    Refused(String),
    /// No punch went through. `varies`: how many of the two NATs give a new outside port for each destination.
    NotThrough { varies: u8 },
    /// The punch went through and the tunnel was not made (a certificate not the one paired, or the path lost).
    Tunnel(String),
}

/// Why a paired device was not reached, as its user is told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The introducer was not reached from here.
    Offline,
    /// The device is not connected to the introducer: off, asleep, or its Glance not running.
    Absent,
    /// It did not take the knock: it no longer has this device paired, or it was busy.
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

impl From<&NotReached> for Why {
    fn from(not: &NotReached) -> Why {
        match not {
            NotReached::Unreached(_) => Why::Offline,
            NotReached::Absent | NotReached::NotAnswered | NotReached::Unreadable => Why::Absent,
            NotReached::Refused(_) => Why::Refused,
            NotReached::NotThrough { .. } | NotReached::Tunnel(_) => Why::Blocked,
        }
    }
}

/// After a device was not reached, how long till it is knocked at again: a little less than the helper's round of
/// hellos (a minute), so that each of them tries again.
pub const AGAIN_AFTER: Duration = Duration::from_secs(50);

/// The tunnels this device made to devices paired with it, each by the fingerprint it is pinned to (in capitals), and
/// where on `127.0.0.1` each of `services` is asked through it. One knock at a time for each device, the others asking
/// meanwhile waiting for it, and one not reached knocked at again no sooner than `AGAIN_AFTER` after.
pub struct Ways {
    base: String,
    me: Identity,
    services: Vec<u8>,
    note: Box<dyn Fn(String) + Send + Sync>,
    ways: Mutex<HashMap<String, Way>>,
    reaching: Mutex<HashMap<String, Reaching>>,
    reached: Condvar,
    /// What was counted (see `meet::count`): each device's each outcome once a run, however often it is knocked at.
    counted: Mutex<HashSet<(String, &'static str)>>,
}

struct Way {
    tunnel: Tunnel,
    ports: Vec<u16>,
}

/// A device being reached, or when it was last not reached and why.
enum Reaching {
    Going,
    NotReached(Instant, Why),
}

impl Ways {
    /// Reaching through the introducer at `base` as `me`, each tunnel carrying `services`, what happens told to `note`.
    pub fn new(base: &str, me: Identity, services: &[u8], note: impl Fn(String) + Send + Sync + 'static) -> Ways {
        Ways { base: base.to_string(), me, services: services.to_vec(), note: Box::new(note), ways: Mutex::default(), reaching: Mutex::default(), reached: Condvar::new(), counted: Mutex::default() }
    }

    /// The ports on `127.0.0.1` each service is asked at through the tunnel made to the device of `pin`, in the order
    /// of the services, where one is open.
    pub fn way_to(&self, pin: &str) -> Option<Vec<u16>> {
        let pin = pin.to_ascii_uppercase();
        let mut ways = self.ways.lock().unwrap();
        match ways.get(&pin) {
            Some(way) if way.tunnel.is_open() => Some(way.ports.clone()),
            Some(_) => {
                ways.remove(&pin);
                None
            }
            None => None,
        }
    }

    /// The ports the device of `pin`, met in one of `rooms` (see `reach`), is asked at across networks (see `way_to`):
    /// through the tunnel made to it, or one made now. Not reached within `AGAIN_AFTER`: why it was not.
    pub fn reach(&self, pin: &str, rooms: &[Room]) -> Result<Vec<u16>, Why> {
        let pin = pin.to_ascii_uppercase();
        let mut reaching = self.reaching.lock().unwrap();
        loop {
            if let Some(ports) = self.way_to(&pin) {
                return Ok(ports);
            }
            match reaching.get(&pin) {
                Some(Reaching::Going) => reaching = self.reached.wait(reaching).unwrap(),
                Some(Reaching::NotReached(when, why)) if when.elapsed() < AGAIN_AFTER => return Err(*why),
                _ => break,
            }
        }
        reaching.insert(pin.clone(), Reaching::Going);
        drop(reaching);
        let began = Instant::now();
        let made = reach(&self.base, rooms, &self.me, &pin).and_then(|reached| {
            let ports = self.services.iter().map(|service| reached.tunnel.forward(*service)).collect::<io::Result<Vec<u16>>>().map_err(|error| NotReached::Tunnel(error.to_string()))?;
            Ok((reached, ports))
        });
        let short = &pin[..pin.len().min(8)];
        let outcome = match made {
            Ok((reached, ports)) => {
                let how = if reached.through == Through::V6 { "v6" } else { "v4" };
                (self.note)(format!("reached {short} over {how} in {} ms", began.elapsed().as_millis()));
                self.count(&pin, how, reached.varies);
                self.ways.lock().unwrap().insert(pin.clone(), Way { tunnel: reached.tunnel, ports: ports.clone() });
                Ok(ports)
            }
            Err(not) => {
                (self.note)(format!("{short} not reached ({not:?})"));
                if let NotReached::NotThrough { varies } = not {
                    self.count(&pin, "none", varies);
                }
                Err(Why::from(&not))
            }
        };
        let mut reaching = self.reaching.lock().unwrap();
        match outcome {
            Ok(_) => reaching.remove(&pin),
            Err(why) => reaching.insert(pin, Reaching::NotReached(Instant::now(), why)),
        };
        self.reached.notify_all();
        outcome
    }

    /// The tunnel made to the device of `pin` closed (it is reached directly again, or no longer paired), and it may
    /// be knocked at again at once.
    pub fn let_go(&self, pin: &str) {
        let pin = pin.to_ascii_uppercase();
        if let Some(way) = self.ways.lock().unwrap().remove(&pin) {
            way.tunnel.close();
        }
        self.reaching.lock().unwrap().remove(&pin);
    }

    /// Outcome `how` of reaching the device of `pin` counted, once a run, on a thread of its own.
    fn count(&self, pin: &str, how: &'static str, varies: u8) {
        if self.counted.lock().unwrap().insert((pin.to_string(), how)) {
            let base = self.base.clone();
            std::thread::spawn(move || meet::count(&base, how, varies));
        }
    }
}

/// Reach the device that keeps `rooms` on the introducer at `base`, knocked at in the first of them it is found in:
/// presenting `me`, taking only the certificate of `pin`.
pub fn reach(base: &str, rooms: &[Room], me: &Identity, pin: &str) -> Result<Reached, NotReached> {
    let socket = socket().map_err(|error| NotReached::Unreached(error.to_string()))?;
    let gathered = gather(&socket);
    let mut answered = None;
    for room in rooms {
        let key = room.key_bytes().ok_or(NotReached::Unreadable)?;
        let knock = Knock::new(&fingerprint(&me.certificate), gathered.candidates.iter().map(ToString::to_string).collect(), gathered.ports.clone());
        match meet::knock(base, room, &knock) {
            Knocked::Answered(answer) => {
                answered = Some((token(&key, &knock.id), answer));
                break;
            }
            // (Not in this room: it may have drawn another since it told it.)
            Knocked::Absent => {}
            Knocked::NotAnswered => return Err(NotReached::NotAnswered),
            Knocked::Unreadable => return Err(NotReached::Unreadable),
            Knocked::Unreached(why) => return Err(NotReached::Unreached(why)),
        }
    }
    let (token, answer) = answered.ok_or(NotReached::Absent)?;
    if let Some(why) = answer.refused {
        return Err(NotReached::Refused(why));
    }
    let peers = with_guesses(parsed(&answer.candidates), &answer.ports);
    let varies = gathered.varies as u8 + answer.varies as u8;
    let path = punch(&socket, &token, &peers, PUNCH_FOR, None).ok_or(NotReached::NotThrough { varies })?;
    let tunnel = Tunnel::connect(socket, path, me, pin).map_err(|error| NotReached::Tunnel(error.to_string()))?;
    Ok(Reached { tunnel, through: if path.is_ipv6() { Through::V6 } else { Through::V4 }, varies })
}

/// A knock taken by its room's owner, answered: the punch and the tunnel still to come (`Taking::tunnel`).
pub struct Taking {
    socket: UdpSocket,
    token: [u8; 16],
    peers: Vec<SocketAddr>,
    me: Identity,
    pin: String,
    /// How many of the two NATs give a new port for each destination.
    varies: u8,
}

/// The owner's answer to `knock` at `room` (the caller took it as from a device paired by `knock.from`), presenting
/// `me`: where this device may be reached, and what makes the tunnel once it is said.
pub fn take(knock: &Knock, room: &Room, me: &Identity) -> io::Result<(Answer, Taking)> {
    let key = room.key_bytes().ok_or_else(|| io::Error::other("not a room's key"))?;
    let socket = socket()?;
    let gathered = gather(&socket);
    let answer = Answer { v: meet::VERSION, id: knock.id.clone(), candidates: gathered.candidates.iter().map(ToString::to_string).collect(), refused: None, varies: gathered.varies, ports: gathered.ports, meet: None };
    let taking = Taking { socket, token: token(&key, &knock.id), peers: with_guesses(parsed(&knock.candidates), &knock.ports), me: me.clone(), pin: knock.from.clone(), varies: answer.varies as u8 + !knock.ports.is_empty() as u8 };
    Ok((answer, taking))
}

impl Taking {
    /// The punch made and the knocker's connection taken: its tunnel, or which of the two did not go through.
    pub fn tunnel(self) -> Result<Tunnel, NotReached> {
        punch(&self.socket, &self.token, &self.peers, PUNCH_FOR + OWNER_LATER, Some(Opening::OWNER)).ok_or(NotReached::NotThrough { varies: self.varies })?;
        Tunnel::accept(self.socket, &self.me, &self.pin).map_err(|error| NotReached::Tunnel(error.to_string()))
    }
}

/// A peer's candidates, and where its NAT gives a new port for each destination (it told the `ports` its STUN servers
/// saw it at), the ports guessed for it after them (see `candidates::guessed`).
fn with_guesses(mut peers: Vec<SocketAddr>, ports: &[u16]) -> Vec<SocketAddr> {
    let guesses = guessed(&peers, ports);
    peers.extend(guesses);
    peers
}

/// The candidates said, those that are addresses.
fn parsed(said: &[String]) -> Vec<SocketAddr> {
    said.iter().filter_map(|at| at.parse().ok()).collect()
}
