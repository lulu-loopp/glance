//! Paired devices reached across networks (see `docs/p2p.md`): this PC's room kept on the introducer while nearby
//! transfer runs or a phone's app is paired, each knock of a paired PC or phone answered and its tunnel served, and a
//! paired PC reached at none of its addresses knocked at, the tunnel made to it carrying the nearby channel: a port on
//! `127.0.0.1` its requests are asked at, pinned to its certificate as ever.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use glance_p2p::meet::{self, Answer, Knock, Room, Secret, INTRODUCER};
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
}

impl Across {
    /// This PC across networks, as `me` (its nearby certificate), its meet secret kept in `folder` (drawn now where none
    /// is kept: the paired devices learn its room as they next ask).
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
        let ways = Ways::new(INTRODUCER, me.clone(), &[NEARBY], |said| crate::journal::note(format!("across: {said}")));
        Across { room: secret.room(), secret, me, ways, taken: Mutex::default(), taking: AtomicUsize::new(0), owned: AtomicBool::new(false) }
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

    /// Where the paired PC of `fingerprint`, whose room is `room`, is asked across networks (see `Ways::reach`).
    pub fn reach(&self, fingerprint: &str, room: &Room) -> Result<SocketAddr, Why> {
        self.ways.reach(fingerprint, room).map(|ports| SocketAddr::from((Ipv4Addr::LOCALHOST, ports[0])))
    }

    /// The tunnel made to the paired PC of `fingerprint` closed (it is reached directly again, or no longer paired).
    pub fn let_go(&self, fingerprint: &str) {
        self.ways.let_go(fingerprint);
    }

    /// The room kept on the introducer from now on (where it is not already), on a thread of its own, each knock
    /// answered where `allowed` says its knocker (by its fingerprint) may reach one of the services: what comes through
    /// each tunnel goes to the port `allowed` gives its service, asked again for each stream (a device removed meanwhile
    /// reaches nothing).
    pub fn own(self: &Arc<Self>, allowed: impl Fn(&str, u8) -> Option<u16> + Send + Sync + 'static) {
        if self.owned.swap(true, Ordering::SeqCst) {
            return;
        }
        let across = self.clone();
        let allowed: Allowed = Arc::new(allowed);
        std::thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let owned = meet::own(INTRODUCER, &across.secret, &stop, |knock| across.knocked(knock, &allowed));
            crate::journal::note(format!("across: the room is no longer kept ({owned:?})"));
        });
    }

    /// What `knock` is answered: refused where its knocker may reach none of the services, else where this PC is
    /// reached, the punch and the tunnel then made on a thread of their own.
    fn knocked(self: &Arc<Self>, knock: Knock, allowed: &Allowed) -> Answer {
        let from = knock.from.to_ascii_uppercase();
        if [NEARBY, PHONE].iter().all(|service| allowed(&from, *service).is_none()) {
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
