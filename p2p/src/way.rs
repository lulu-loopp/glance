//! Reaching a paired device across networks end to end (see `docs/p2p.md`): the knocker's `reach` (gather, knock,
//! punch, connect) and the owner's `take` (gather, answer, then punch and accept), as the helper and the phone app both
//! do them.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use crate::candidates::{gather, socket};
use crate::meet::{self, Answer, Knock, Knocked, Room};
use crate::punch::{punch, token, PUNCH_FOR};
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

/// A paired device reached: the tunnel to it, and how.
pub struct Reached {
    pub tunnel: Tunnel,
    pub through: Through,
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

/// Reach the owner of `room` on the introducer at `base`: presenting `me`, taking only the certificate of `pin`.
pub fn reach(base: &str, room: &Room, me: &Identity, pin: &str) -> Result<Reached, NotReached> {
    let key = room.key_bytes().ok_or(NotReached::Unreadable)?;
    let socket = socket().map_err(|error| NotReached::Unreached(error.to_string()))?;
    let gathered = gather(&socket);
    let knock = Knock::new(&fingerprint(&me.certificate), gathered.candidates.iter().map(ToString::to_string).collect());
    let answer = match meet::knock(base, room, &knock) {
        Knocked::Answered(answer) => answer,
        Knocked::Absent => return Err(NotReached::Absent),
        Knocked::NotAnswered => return Err(NotReached::NotAnswered),
        Knocked::Unreadable => return Err(NotReached::Unreadable),
        Knocked::Unreached(why) => return Err(NotReached::Unreached(why)),
    };
    if let Some(why) = answer.refused {
        return Err(NotReached::Refused(why));
    }
    let peers = parsed(&answer.candidates);
    let path = punch(&socket, &token(&key, &knock.id), &peers, PUNCH_FOR).ok_or(NotReached::NotThrough { varies: gathered.varies as u8 + answer.varies as u8 })?;
    let tunnel = Tunnel::connect(socket, path, me, pin).map_err(|error| NotReached::Tunnel(error.to_string()))?;
    Ok(Reached { tunnel, through: if path.is_ipv6() { Through::V6 } else { Through::V4 } })
}

/// A knock taken by its room's owner, answered: the punch and the tunnel still to come (`Taking::tunnel`).
pub struct Taking {
    socket: UdpSocket,
    token: [u8; 16],
    peers: Vec<SocketAddr>,
    me: Identity,
    pin: String,
}

/// The owner's answer to `knock` at `room` (the caller took it as from a device paired by `knock.from`), presenting
/// `me`: where this device may be reached, and what makes the tunnel once it is said.
pub fn take(knock: &Knock, room: &Room, me: &Identity) -> io::Result<(Answer, Taking)> {
    let key = room.key_bytes().ok_or_else(|| io::Error::other("not a room's key"))?;
    let socket = socket()?;
    let gathered = gather(&socket);
    let answer = Answer { v: meet::VERSION, id: knock.id.clone(), candidates: gathered.candidates.iter().map(ToString::to_string).collect(), refused: None, varies: gathered.varies };
    let taking = Taking { socket, token: token(&key, &knock.id), peers: parsed(&knock.candidates), me: me.clone(), pin: knock.from.clone() };
    Ok((answer, taking))
}

impl Taking {
    /// The punch made and the knocker's connection taken: its tunnel, where both went through.
    pub fn tunnel(self) -> Option<Tunnel> {
        punch(&self.socket, &self.token, &self.peers, PUNCH_FOR + OWNER_LATER)?;
        Tunnel::accept(self.socket, &self.me, &self.pin).ok()
    }
}

/// The candidates said, those that are addresses.
fn parsed(said: &[String]) -> Vec<SocketAddr> {
    said.iter().filter_map(|at| at.parse().ok()).collect()
}
