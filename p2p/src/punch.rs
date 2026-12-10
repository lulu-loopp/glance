//! Both sides sending to each other's candidates at once from one socket (see `docs/p2p.md`, "Candidates and the
//! punch"), till each has heard the other and been told it was heard.
//!
//! A punch is the knock's token (16 bytes, `token`), one byte (0 while the sender has heard nothing of the peer, 1
//! once it has), then 4 random bytes the sender drew for this punch. A packet that does not begin with the token is not
//! taken, nor one with this side's own 4 bytes: its own punch come back to it (to a port guessed for the peer that is
//! its own, both behind one NAT). A side is done once it has heard the peer
//! and the peer has said it heard: it then says so a few times more on the path, so the peer is done too.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::candidates::{canonical, toward};

/// How long the punch is tried.
pub const PUNCH_FOR: Duration = Duration::from_secs(5);
/// How often each candidate is sent to.
const EVERY: Duration = Duration::from_millis(50);
/// After the first path heard over IPv4, how long an IPv6 one is waited for before the IPv4 one is taken.
const SIX_WITHIN: Duration = Duration::from_millis(150);
/// How many times "heard" is said on the path once done.
const LAST_WORDS: usize = 4;

/// The punch's token for a knock: HMAC-SHA256(room key, "glance-punch" ‖ knock id), its first 16 bytes.
pub fn token(key: &[u8; 32], knock: &str) -> [u8; 16] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key length");
    mac.update(b"glance-punch");
    mac.update(knock.as_bytes());
    mac.finalize().into_bytes()[..16].try_into().expect("16 bytes")
}

/// The path to the peer once each side heard the other, None where `within` passed first. The socket's read timeout
/// is left changed.
pub fn punch(socket: &UdpSocket, token: &[u8; 16], peers: &[SocketAddr], within: Duration) -> Option<SocketAddr> {
    let began = Instant::now();
    let mut heard: Vec<(SocketAddr, Instant)> = Vec::new();
    let mut told_heard = false;
    let mut sent = None::<Instant>;
    let mut me = [0u8; 4];
    getrandom::getrandom(&mut me).expect("random bytes");
    let mut buffer = [0u8; 64];
    while began.elapsed() < within {
        let path = chosen(&heard);
        if told_heard {
            if let Some(path) = path {
                let said = said(token, true, me);
                for _ in 0..LAST_WORDS {
                    let _ = socket.send_to(&said, toward(socket, path));
                    std::thread::sleep(Duration::from_millis(10));
                }
                return Some(path);
            }
        }
        if sent.is_none_or(|at| at.elapsed() >= EVERY) {
            let said = said(token, !heard.is_empty(), me);
            for peer in peers {
                let _ = socket.send_to(&said, toward(socket, *peer));
            }
            for (path, _) in &heard {
                if !peers.contains(path) {
                    let _ = socket.send_to(&said, toward(socket, *path));
                }
            }
            sent = Some(Instant::now());
        }
        let _ = socket.set_read_timeout(Some(EVERY.saturating_sub(sent.map_or(Duration::ZERO, |at| at.elapsed())).max(Duration::from_millis(5))));
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
        if length != SAID || buffer[..16] != token[..] || buffer[17..SAID] == me {
            continue;
        }
        let from = canonical(from);
        if !heard.iter().any(|(path, _)| *path == from) {
            heard.push((from, Instant::now()));
            // Heard: say so at once on that path, not at the next round.
            let _ = socket.send_to(&said(token, true, me), toward(socket, from));
        }
        told_heard |= buffer[16] == 1;
    }
    None
}

/// The path taken of those heard: an IPv6 one heard, else the first IPv4 one once `SIX_WITHIN` has passed since it
/// was heard (an IPv6 path heard as well is taken over it), None while waiting.
fn chosen(heard: &[(SocketAddr, Instant)]) -> Option<SocketAddr> {
    if let Some((six, _)) = heard.iter().find(|(path, _)| path.is_ipv6()) {
        return Some(*six);
    }
    heard.first().filter(|(_, when)| when.elapsed() >= SIX_WITHIN).map(|(path, _)| *path)
}

/// How long a punch is.
const SAID: usize = 21;

fn said(token: &[u8; 16], heard: bool, me: [u8; 4]) -> [u8; SAID] {
    let mut said = [0u8; SAID];
    said[..16].copy_from_slice(token);
    said[16] = heard as u8;
    said[17..].copy_from_slice(&me);
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::candidates::socket;

    /// Two sockets on this machine, each given the other's address, each find the other.
    #[test]
    fn two_sockets_punch_to_each_other() {
        let (a, b) = (socket().unwrap(), socket().unwrap());
        let at = |socket: &UdpSocket| SocketAddr::new("127.0.0.1".parse().unwrap(), socket.local_addr().unwrap().port());
        let (to_a, to_b) = (at(&a), at(&b));
        let token = token(&[7; 32], "knock");
        let other = std::thread::spawn(move || punch(&b, &token, &[to_a, "192.0.2.1:9".parse().unwrap()], PUNCH_FOR));
        assert_eq!(punch(&a, &token, &[to_b], PUNCH_FOR), Some(to_b));
        assert_eq!(other.join().unwrap(), Some(to_a));
    }

    /// A peer whose NAT gives a new port for each destination is reached at a port guessed after those its STUN
    /// servers saw, none of its candidates where it is.
    #[test]
    fn a_peer_is_reached_at_a_port_guessed() {
        let (a, b) = (socket().unwrap(), socket().unwrap());
        let at = |socket: &UdpSocket| SocketAddr::new("127.0.0.1".parse().unwrap(), socket.local_addr().unwrap().port());
        let (to_a, to_b) = (at(&a), at(&b));
        // (B as A is told it: seen at two ports three apart, the one it is reached at three past the higher.)
        let seen = [to_b.port() - 6, to_b.port() - 3];
        let told = [SocketAddr::new(to_b.ip(), seen[0])];
        let peers: Vec<SocketAddr> = told.iter().copied().chain(crate::candidates::guessed(&told, &seen)).collect();
        assert!(!told.contains(&to_b) && peers.contains(&to_b));
        // (A token of its own: the other tests' sockets punching at once may be at the ports near.)
        let token = token(&[7; 32], "guessed");
        let other = std::thread::spawn(move || punch(&b, &token, &[to_a], PUNCH_FOR));
        assert_eq!(punch(&a, &token, &peers, PUNCH_FOR), Some(to_b));
        assert_eq!(other.join().unwrap(), Some(to_a));
    }

    /// A side's own punch come back to it is not taken for the peer's: sent to its own port among the peer's, it is
    /// still the peer it finds.
    #[test]
    fn a_sides_own_punch_is_not_heard() {
        let (a, b) = (socket().unwrap(), socket().unwrap());
        let at = |socket: &UdpSocket| SocketAddr::new("127.0.0.1".parse().unwrap(), socket.local_addr().unwrap().port());
        let (to_a, to_b) = (at(&a), at(&b));
        let token = token(&[7; 32], "itself");
        let other = std::thread::spawn(move || punch(&b, &token, &[to_a], PUNCH_FOR));
        assert_eq!(punch(&a, &token, &[to_a, to_b], PUNCH_FOR), Some(to_b));
        assert_eq!(other.join().unwrap(), Some(to_a));
        let alone = socket().unwrap();
        let itself = at(&alone);
        assert_eq!(punch(&alone, &token, &[itself], Duration::from_millis(600)), None);
    }

    /// A peer punching with another knock's token is never heard.
    #[test]
    fn another_token_is_not_heard() {
        let (a, b) = (socket().unwrap(), socket().unwrap());
        let at = |socket: &UdpSocket| SocketAddr::new("127.0.0.1".parse().unwrap(), socket.local_addr().unwrap().port());
        let (to_a, to_b) = (at(&a), at(&b));
        let other = std::thread::spawn(move || punch(&b, &token(&[7; 32], "other"), &[to_a], Duration::from_millis(600)));
        assert_eq!(punch(&a, &token(&[7; 32], "knock"), &[to_b], Duration::from_millis(600)), None);
        assert_eq!(other.join().unwrap(), None);
    }
}
