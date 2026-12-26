//! The introducer's client (see `docs/p2p.md`, "The introducer").
//!
//! A device's meet secret makes its room: the owner token it alone tells the introducer, the room's number and the key
//! it tells its paired devices. `own` keeps the room's socket and answers each knock. `knock` asks at another's room.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Where the introducer is.
pub const INTRODUCER: &str = "https://glancepc.com";
/// The version of what is sealed through a room.
pub const VERSION: u32 = 1;
/// How long a knock is taken after it was said, and how long its id is remembered so it is not taken twice.
pub const KNOCK_FRESH: Duration = Duration::from_secs(60);
/// How often the owner says `ping` (also keeping the NAT mappings on the way open).
const PING_EVERY: Duration = Duration::from_secs(45);
/// How long each step of making the room's socket (the connection, each answer waited for) may take.
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// How long the owner waits at most before connecting again.
const RECONNECT_MOST: Duration = Duration::from_secs(60);
/// How long a knock waits for its answer: the introducer gives the owner 10 s.
const KNOCK_WITHIN: Duration = Duration::from_secs(15);

/// A device's meet secret: drawn once, kept by the device, told to no one.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret([u8; 32]);

/// A room as a paired device is told it: its number, and the key what is said through it is sealed with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    /// SHA-256 of the owner token, 64 lowercase hex digits.
    pub room: String,
    /// The room's key, 64 lowercase hex digits.
    pub key: String,
}

impl Secret {
    pub fn draw() -> Secret {
        let mut drawn = [0u8; 32];
        getrandom::getrandom(&mut drawn).expect("random bytes");
        Secret(drawn)
    }

    /// The secret of the room the paired PC `owner` keeps for the paired PC `knocker` alone, each given by its
    /// certificate's fingerprint and its machine (see the helper's `pair::machine`, told only over the channel two PCs
    /// pair and speak by): both draw the same one with nothing said between them, so that two PCs paired before either
    /// told its room, and on two networks since, still meet.
    pub fn between(owner: (&str, &str), knocker: (&str, &str)) -> Secret {
        let said = |(fingerprint, machine): (&str, &str)| (fingerprint.to_ascii_uppercase(), machine.to_ascii_uppercase());
        let (owner, knocker) = (said(owner), said(knocker));
        let key = hmac(b"glance-meet-1 machines", format!("{} {}", owner.1, knocker.1).as_bytes());
        Secret(hmac(&key, format!("glance-meet-1 between {} {}", owner.0, knocker.0).as_bytes()))
    }

    /// The secret of the room a PC keeps for the phone paired with it by `key` (the key they share, see the helper's
    /// `Phone::key`): the phone, which it never told its own room, asks for it there (see `introduce`).
    pub fn phone(key: &[u8; 32]) -> Secret {
        Secret(hmac(key, b"glance-meet-1 phone"))
    }

    pub fn from_hex(text: &str) -> Option<Secret> {
        unhex(text)?.try_into().ok().map(Secret)
    }

    pub fn hex(&self) -> String {
        hex(&self.0)
    }

    /// What proves the room is this device's, told only to the introducer.
    pub fn owner_token(&self) -> String {
        hex(&hmac(&self.0, b"glance-meet-1 owner"))
    }

    /// The room, as told to the devices paired with this one.
    pub fn room(&self) -> Room {
        let token = hmac(&self.0, b"glance-meet-1 owner");
        Room { room: hex(&Sha256::digest(token)), key: hex(&hmac(&self.0, b"glance-meet-1 seal")) }
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

/// Where a PC is met across networks, as it tells a phone paired with it: its room, and the certificate it presents
/// there, by its fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub room: String,
    pub key: String,
    pub fingerprint: String,
}

/// What a knock says, sealed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Knock {
    pub v: u32,
    /// Random, 32 hex digits: the punch is made from it (see `docs/p2p.md`, "Candidates and the punch").
    pub id: String,
    /// When it was said (ms since 1970).
    pub at: u64,
    /// The knocker's certificate fingerprint (64 capital hex digits), as it is paired by.
    pub from: String,
    /// Where the knocker may be reached, best first.
    pub candidates: Vec<String>,
    /// Where its NAT gives a new port for each destination, the IPv4 ports its STUN servers saw it at (see
    /// `candidates::Gathered::ports`): the owner guesses from them. None otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
}

/// What the owner answers a knock, sealed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub v: u32,
    pub id: String,
    #[serde(default)]
    pub candidates: Vec<String>,
    /// Why the knock was not taken (not paired), where it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// The owner's STUN servers saw its socket at different ports (see `candidates::Gathered::varies`): told so that
    /// the knocker counts how the punch went with what both NATs do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub varies: bool,
    /// Where it varies, the IPv4 ports the owner's STUN servers saw it at: the knocker guesses from them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
    /// Asked at the room kept for a phone alone (see `Secret::phone`): where the PC is met.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meet: Option<Told>,
}

impl Room {
    /// The room's key as bytes, where it is one.
    pub fn key_bytes(&self) -> Option<[u8; 32]> {
        key_of(self)
    }
}

impl Answer {
    /// `knock` refused, saying `why`.
    pub fn refusing(knock: &Knock, why: &str) -> Answer {
        Answer { v: VERSION, id: knock.id.clone(), candidates: Vec::new(), refused: Some(why.to_string()), varies: false, ports: Vec::new(), meet: None }
    }

    /// `knock` told where this PC is met.
    pub fn telling(knock: &Knock, meet: Told) -> Answer {
        Answer { v: VERSION, id: knock.id.clone(), candidates: Vec::new(), refused: None, varies: false, ports: Vec::new(), meet: Some(meet) }
    }
}

impl Knock {
    /// A knock said now from `from`, with a new id.
    pub fn new(from: &str, candidates: Vec<String>, ports: Vec<u16>) -> Knock {
        let mut id = [0u8; 16];
        getrandom::getrandom(&mut id).expect("random bytes");
        Knock { v: VERSION, id: hex(&id), at: now_ms(), from: from.to_ascii_uppercase(), candidates, ports }
    }
}

/// How a knock went.
#[derive(Debug, PartialEq)]
pub enum Knocked {
    Answered(Answer),
    /// No owner holds the room: the device is not running Glance, or not connected.
    Absent,
    /// The owner did not answer in time.
    NotAnswered,
    /// An answer not sealed by the room's key, or not to this knock.
    Unreadable,
    /// The introducer was not reached.
    Unreached(String),
}

/// Knock at `room` on the introducer at `base` (`INTRODUCER`, or a local one in tests).
pub fn knock(base: &str, room: &Room, knock: &Knock) -> Knocked {
    let Some(key) = key_of(room) else { return Knocked::Unreadable };
    let sealed = seal(&key, &room.room, &serde_json::to_vec(knock).expect("a knock as JSON"));
    let agent = ureq::AgentBuilder::new().timeout(KNOCK_WITHIN).build();
    let answer = match agent.post(&format!("{base}/meet/v1/room/{}/knock", room.room)).set("Content-Type", "text/plain").send_string(&sealed) {
        Ok(answer) => answer,
        Err(ureq::Error::Status(404, _)) => return Knocked::Absent,
        Err(ureq::Error::Status(504, _)) => return Knocked::NotAnswered,
        Err(error) => return Knocked::Unreached(error.to_string()),
    };
    let Ok(text) = answer.into_string() else { return Knocked::Unreadable };
    match unseal(&key, &room.room, text.trim()).and_then(|plain| serde_json::from_slice::<Answer>(&plain).ok()) {
        Some(answer) if answer.v == VERSION && answer.id == knock.id => Knocked::Answered(answer),
        _ => Knocked::Unreadable,
    }
}

/// Where the PC paired by `key` is met, asked at the room it keeps for this phone (see `Secret::phone`), the phone
/// presenting the certificate of fingerprint `me` from then on: sealed by what the key makes, as only the two can. How
/// the knock went, where it was not told.
pub fn introduce(base: &str, key: &[u8; 32], me: &str) -> Result<Told, Knocked> {
    match knock(base, &Secret::phone(key).room(), &Knock::new(me, Vec::new(), Vec::new())) {
        Knocked::Answered(Answer { meet: Some(meet), .. }) => Ok(meet),
        other => Err(other),
    }
}

/// How a reach went (`"v6"`, `"v4"` or `"none"`, and how many of the two NATs give a new port for each destination),
/// told to the introducer at `base` to be counted, with no room, device or address (see `docs/p2p.md`, "Not reached").
pub fn count(base: &str, how: &str, varies: u8) {
    let said = serde_json::json!({ "v": VERSION, "how": how, "varies": varies }).to_string();
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
    let _ = agent.post(&format!("{base}/meet/v1/count")).set("Content-Type", "application/json").send_string(&said);
}

/// Keep this device's room on the introducer at `base` till `stop`, answering each knock with what `answer` says of it.
/// A knock not sealed by the room's key, said more than `KNOCK_FRESH` ago or ahead, or taken already, is not given to
/// `answer` and gets no answer. A socket lost is made again after 1, 2, 4 up to 60 s. A socket the introducer closed
/// because another owner took the room is not taken back (that owner is this device anew): `own` returns.
pub fn own(base: &str, secret: &Secret, stop: &AtomicBool, mut answer: impl FnMut(Knock) -> Answer) -> Owned {
    let room = secret.room();
    let key = key_of(&room).expect("a room's own key");
    let mut seen: HashMap<String, Instant> = HashMap::new();
    let mut wait = Duration::from_secs(1);
    while !stop.load(Ordering::Relaxed) {
        match connect(base, secret, &room) {
            Some(mut socket) => {
                wait = Duration::from_secs(1);
                match serve(&mut socket, &key, &room, stop, &mut seen, &mut answer) {
                    Served::Replaced => return Owned::Replaced,
                    Served::Stopped => return Owned::Stopped,
                    Served::Lost => {}
                }
            }
            // (Turned away too: the introducer never turns the room's own token away, what stands before it may.)
            None => {}
        }
        let until = Instant::now() + wait;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(200));
        }
        wait = (wait * 2).min(RECONNECT_MOST);
    }
    Owned::Stopped
}

/// Why `own` returned.
#[derive(Debug, PartialEq)]
pub enum Owned {
    Stopped,
    /// Another socket took the room: this device again (two of its helpers, or a restart racing the old socket).
    Replaced,
}

enum Served {
    Stopped,
    Replaced,
    Lost,
}

/// The room's socket made, none where it is not within `CONNECT_WITHIN` for each step: a path that goes silent on the way
/// leaves nothing waited for.
fn connect(base: &str, secret: &Secret, room: &Room) -> Option<WebSocket<MaybeTlsStream<TcpStream>>> {
    use tungstenite::client::IntoClientRequest;
    let url = format!("{}/meet/v1/room/{}", base.replacen("http", "ws", 1), room.room);
    let mut request = url.into_client_request().ok()?;
    request.headers_mut().insert("X-Glance-Owner", secret.owner_token().parse().expect("hex is a header value"));
    let host = request.uri().host()?.trim_matches(['[', ']']).to_string();
    let port = request.uri().port_u16().unwrap_or(if request.uri().scheme_str() == Some("wss") { 443 } else { 80 });
    let stream = (host.as_str(), port).to_socket_addrs().ok()?.find_map(|at| TcpStream::connect_timeout(&at, CONNECT_WITHIN).ok())?;
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(CONNECT_WITHIN)).ok()?;
    stream.set_write_timeout(Some(CONNECT_WITHIN)).ok()?;
    let (socket, _) = tungstenite::client_tls(request, stream).ok()?;
    let read_within = Some(Duration::from_millis(500));
    match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream.set_read_timeout(read_within),
        MaybeTlsStream::Rustls(stream) => stream.get_ref().set_read_timeout(read_within),
        _ => Ok(()),
    }
    .ok()?;
    Some(socket)
}

fn serve(
    socket: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    key: &[u8; 32],
    room: &Room,
    stop: &AtomicBool,
    seen: &mut HashMap<String, Instant>,
    answer: &mut impl FnMut(Knock) -> Answer,
) -> Served {
    let mut pinged = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Served::Stopped;
        }
        if pinged.elapsed() >= PING_EVERY {
            if socket.send(Message::text("ping")).is_err() {
                return Served::Lost;
            }
            pinged = Instant::now();
        }
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error)) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => return Served::Lost,
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Close(Some(frame)) if u16::from(frame.code) == 4001 => return Served::Replaced,
            Message::Close(_) => return Served::Lost,
            _ => continue,
        };
        #[derive(Deserialize)]
        struct Said {
            knock: String,
            sealed: String,
        }
        let Ok(said) = serde_json::from_str::<Said>(text.as_str()) else { continue };
        let Some(knock) = taken(key, room, &said.sealed, seen) else { continue };
        let answered = answer(knock);
        let sealed = seal(key, &room.room, &serde_json::to_vec(&answered).expect("an answer as JSON"));
        let reply = serde_json::json!({ "answer": said.knock, "sealed": sealed }).to_string();
        if socket.send(Message::text(reply)).is_err() {
            return Served::Lost;
        }
    }
}

/// The knock sealed in `sealed`, where it is one to take: sealed by the room's key, of this version, said within
/// `KNOCK_FRESH` of now, its id not taken before within that time.
fn taken(key: &[u8; 32], room: &Room, sealed: &str, seen: &mut HashMap<String, Instant>) -> Option<Knock> {
    let knock: Knock = serde_json::from_slice(&unseal(key, &room.room, sealed)?).ok()?;
    let now = now_ms();
    let fresh = KNOCK_FRESH.as_millis() as u64;
    if knock.v != VERSION || knock.at + fresh < now || knock.at > now + fresh {
        return None;
    }
    seen.retain(|_, when| when.elapsed() < KNOCK_FRESH);
    if seen.insert(knock.id.clone(), Instant::now()).is_some() {
        return None;
    }
    Some(knock)
}

/// `plain` sealed with ChaCha20-Poly1305 under `key`, the room as associated data: base64 of a random 12-byte nonce
/// then the ciphertext.
pub fn seal(key: &[u8; 32], room: &str, plain: &[u8]) -> String {
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut nonce).expect("random bytes");
    let cipher = ChaCha20Poly1305::new(key.into());
    let sealed = cipher.encrypt((&nonce).into(), Payload { msg: plain, aad: room.as_bytes() }).expect("sealing never fails");
    BASE64.encode([nonce.as_slice(), &sealed].concat())
}

/// What `seal` sealed, where it was sealed under `key` for `room`.
pub fn unseal(key: &[u8; 32], room: &str, sealed: &str) -> Option<Vec<u8>> {
    let bytes = BASE64.decode(sealed).ok()?;
    if bytes.len() < 12 + 16 {
        return None;
    }
    let (nonce, body) = bytes.split_at(12);
    ChaCha20Poly1305::new(key.into()).decrypt(nonce.into(), Payload { msg: body, aad: room.as_bytes() }).ok()
}

fn key_of(room: &Room) -> Option<[u8; 32]> {
    unhex(&room.key)?.try_into().ok()
}

fn hmac(key: &[u8], said: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key length");
    mac.update(said);
    mac.finalize().into_bytes().into()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The bytes `text` says in hex, where it does.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests;
