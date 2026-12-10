//! Where this device may be reached from one UDP socket (see `docs/p2p.md`, "Candidates and the punch"): its global
//! IPv6 address, the IPv4 address and port a STUN server saw the socket as, its LAN IPv4 address, each with the
//! socket's port where it is the device's own.
//!
//! The socket is dual-stack where the system has IPv6 (`[::]`, IPv4 reached as `::ffff:a.b.c.d`), so one socket
//! punches and carries the tunnel over either. Addresses are said and taken canonical (`a.b.c.d:p`, never mapped).

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The STUN servers asked, the first of each address family to answer taken: answering from the US in 30 ms
/// (Cloudflare, Google) and from China (Xiaomi, Bilibili), measured 2026-12-10.
pub const STUN: &[&str] = &["stun.cloudflare.com:3478", "stun.l.google.com:19302", "stun.miwifi.com:3478", "stun.chat.bilibili.com:3478"];
/// How long the servers are waited on, and how often asked again in that time.
const STUN_WITHIN: Duration = Duration::from_millis(1500);
const STUN_AGAIN: Duration = Duration::from_millis(400);
/// After the first IPv4 answer, how long a second is waited for (two say whether the NAT keeps one port per socket).
const SECOND_WITHIN: Duration = Duration::from_millis(250);
const MAGIC: u32 = 0x2112_A442;

/// A UDP socket for the punch and the tunnel: dual-stack on any port, else IPv4 alone where the system has no IPv6.
pub fn socket() -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let dual = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).and_then(|socket| {
        socket.set_only_v6(false)?;
        socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)).into())?;
        Ok(socket)
    });
    match dual {
        Ok(socket) => Ok(socket.into()),
        Err(_) => UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)),
    }
}

/// `to` as `socket` sends to it: IPv4 mapped where the socket is IPv6.
pub fn toward(socket: &UdpSocket, to: SocketAddr) -> SocketAddr {
    match (socket.local_addr(), to) {
        (Ok(SocketAddr::V6(_)), SocketAddr::V4(four)) => SocketAddr::V6(SocketAddrV6::new(four.ip().to_ipv6_mapped(), four.port(), 0, 0)),
        _ => to,
    }
}

/// `from` as a peer is known by: an IPv4-mapped address as IPv4, no flow or scope kept.
pub fn canonical(from: SocketAddr) -> SocketAddr {
    match from {
        SocketAddr::V6(six) => match six.ip().to_ipv4_mapped() {
            Some(four) => SocketAddr::new(IpAddr::V4(four), six.port()),
            None => SocketAddr::new(IpAddr::V6(*six.ip()), six.port()),
        },
        four => four,
    }
}

/// What was learnt of where the socket is reached.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Gathered {
    /// Best first: global IPv6, IPv4 as STUN saw it, LAN IPv4.
    pub candidates: Vec<SocketAddr>,
    /// Two STUN servers saw the socket at different IPv4 ports: the NAT gives a new port for each destination, and the
    /// port seen is not the one a peer reaches (see `docs/p2p.md`, "Candidates and the punch").
    pub varies: bool,
    /// Where it varies, the IPv4 ports the STUN servers saw, as they answered: told to the peer, which guesses from
    /// them the port it will be reached from (see `guessed`).
    pub ports: Vec<u16>,
}

/// How many ports are guessed for a peer whose NAT gives a new port for each destination.
pub const GUESSED: u16 = 32;

/// Where a peer whose NAT gives a new outside port for each destination may be reached from, beyond `candidates`: at
/// the IPv4 address its STUN servers saw it at (the candidate at one of `ports`), the ports that come after the
/// highest of `ports`, by the smallest step between them (a NAT handing out ports in turn gives the socket's mapping
/// toward this side one of those, its next ones taken meanwhile by whatever else was sent). None where `ports` tells
/// no IPv4 candidate.
pub fn guessed(candidates: &[SocketAddr], ports: &[u16]) -> Vec<SocketAddr> {
    let Some(ip) = candidates.iter().find(|at| at.is_ipv4() && ports.contains(&at.port())).map(SocketAddr::ip) else { return Vec::new() };
    let mut sorted: Vec<u16> = ports.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let highest = *sorted.last().expect("a candidate's port among them");
    let step = sorted.windows(2).map(|two| two[1] - two[0]).min().unwrap_or(1);
    (1..=GUESSED)
        .filter_map(|k| highest.checked_add(step.checked_mul(k)?))
        .map(|port| SocketAddr::new(ip, port))
        .filter(|at| !candidates.contains(at))
        .collect()
}

/// Where `socket` may be reached. Its read timeout is left changed.
pub fn gather(socket: &UdpSocket) -> Gathered {
    let port = socket.local_addr().map(|at| at.port()).unwrap_or(0);
    let dual = matches!(socket.local_addr(), Ok(SocketAddr::V6(_)));
    let servers = resolve(STUN, dual);
    let seen = stun(socket, &servers);
    let mut gathered = Gathered::default();
    let six = seen.iter().map(|(_, at)| *at).find(SocketAddr::is_ipv6).or_else(|| {
        // No STUN server answered over IPv6: the address the system sends from toward the internet, where it is global.
        source(IpAddr::V6("2606:4700:4700::1111".parse().unwrap())).filter(global_v6).map(|ip| SocketAddr::new(ip, port))
    });
    gathered.candidates.extend(six.filter(|_| dual));
    let fours: Vec<SocketAddr> = seen.iter().map(|(_, at)| *at).filter(SocketAddr::is_ipv4).collect();
    gathered.varies = fours.windows(2).any(|pair| pair[0] != pair[1]);
    if gathered.varies {
        gathered.ports = fours.iter().filter(|at| at.ip() == fours[0].ip()).map(SocketAddr::port).collect();
    }
    gathered.candidates.extend(fours.first());
    if let Some(lan) = source(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))) {
        gathered.candidates.push(SocketAddr::new(lan, port));
    }
    let mut kept = Vec::new();
    gathered.candidates.retain(|at| !kept.contains(at) && {
        kept.push(*at);
        true
    });
    gathered
}

/// Global unicast IPv6 (2000::/3).
fn global_v6(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V6(six) if six.segments()[0] & 0xE000 == 0x2000)
}

/// The address the system sends from toward `toward` (no packet is sent).
fn source(toward: IpAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind(SocketAddr::new(if toward.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() }, 0)).ok()?;
    socket.connect((toward, 53)).ok()?;
    socket.local_addr().ok().map(|at| at.ip()).filter(|ip| !ip.is_unspecified())
}

/// The servers' addresses, each server's names looked up at once (a lookup that hangs is left behind), IPv6 ones only
/// where the socket is dual-stack.
fn resolve(servers: &[&str], dual: bool) -> Vec<SocketAddr> {
    let (told, heard) = std::sync::mpsc::channel();
    for server in servers {
        let (told, server) = (told.clone(), server.to_string());
        std::thread::spawn(move || {
            let _ = told.send(server.to_socket_addrs().map(|all| all.collect::<Vec<_>>()).unwrap_or_default());
        });
    }
    drop(told);
    let until = Instant::now() + Duration::from_millis(1500);
    let mut found = Vec::new();
    while let Ok(all) = heard.recv_timeout(until.saturating_duration_since(Instant::now())) {
        found.extend(all.iter().copied().find(SocketAddr::is_ipv4));
        if dual {
            found.extend(all.iter().copied().find(SocketAddr::is_ipv6));
        }
    }
    found
}

/// Binding requests from `socket` to each of `servers`, asked again till answered: what each answering saw the socket
/// as, in the order answered. Done once an IPv6 server has answered (where any was asked) and two IPv4 ones have, or one
/// and `SECOND_WITHIN` after it, or `STUN_WITHIN` has passed. An answer over IPv6 that saw an IPv4 address (a server
/// reached through NAT64) is not taken as IPv6.
fn stun(socket: &UdpSocket, servers: &[SocketAddr]) -> Vec<(SocketAddr, SocketAddr)> {
    let ids: Vec<[u8; 12]> = servers.iter().map(|_| transaction()).collect();
    let mut seen: Vec<(SocketAddr, SocketAddr)> = Vec::new();
    let began = Instant::now();
    let mut asked = None::<Instant>;
    let mut first_four = None::<Instant>;
    let want_six = servers.iter().any(SocketAddr::is_ipv6);
    let mut buffer = [0u8; 576];
    while began.elapsed() < STUN_WITHIN {
        if asked.is_none_or(|at| at.elapsed() >= STUN_AGAIN) {
            for (server, id) in servers.iter().zip(&ids) {
                if !seen.iter().any(|(by, _)| by == server) {
                    let _ = socket.send_to(&request(id), toward(socket, *server));
                }
            }
            asked = Some(Instant::now());
        }
        let fours = seen.iter().filter(|(by, _)| by.is_ipv4()).count();
        let six = seen.iter().any(|(by, at)| by.is_ipv6() && at.is_ipv6());
        let fours_done = fours >= 2 || first_four.is_some_and(|at| at.elapsed() >= SECOND_WITHIN);
        if fours_done && (six || !want_six) {
            break;
        }
        let _ = socket.set_read_timeout(Some(Duration::from_millis(50)));
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
        let from = canonical(from);
        let Some(at) = servers.iter().position(|server| *server == from) else { continue };
        if seen.iter().any(|(by, _)| *by == from) {
            continue;
        }
        if let Some(mapped) = answer(&buffer[..length], &ids[at]) {
            let mapped = canonical(mapped);
            if from.is_ipv4() && first_four.is_none() {
                first_four = Some(Instant::now());
            }
            if from.is_ipv6() && mapped.is_ipv4() {
                continue;
            }
            seen.push((from, mapped));
        }
    }
    seen
}

fn transaction() -> [u8; 12] {
    let mut id = [0u8; 12];
    getrandom::getrandom(&mut id).expect("random bytes");
    id
}

/// A STUN Binding request (RFC 8489) of transaction `id`.
fn request(id: &[u8; 12]) -> [u8; 20] {
    let mut request = [0u8; 20];
    request[..2].copy_from_slice(&0x0001u16.to_be_bytes());
    request[4..8].copy_from_slice(&MAGIC.to_be_bytes());
    request[8..].copy_from_slice(id);
    request
}

/// The address a Binding success response for `id` gives (XOR-MAPPED-ADDRESS, else MAPPED-ADDRESS).
pub(crate) fn answer(message: &[u8], id: &[u8; 12]) -> Option<SocketAddr> {
    if message.len() < 20 || u16::from_be_bytes([message[0], message[1]]) != 0x0101 || message[8..20] != id[..] {
        return None;
    }
    let length = u16::from_be_bytes([message[2], message[3]]) as usize;
    let attributes = message.get(20..20 + length)?;
    let (mut at, mut plain) = (0, None);
    while at + 4 <= attributes.len() {
        let kind = u16::from_be_bytes([attributes[at], attributes[at + 1]]);
        let size = u16::from_be_bytes([attributes[at + 2], attributes[at + 3]]) as usize;
        let value = attributes.get(at + 4..at + 4 + size)?;
        match kind {
            0x0020 => return address(value, Some(id)),
            0x0001 => plain = address(value, None),
            _ => {}
        }
        at += 4 + size.div_ceil(4) * 4;
    }
    plain
}

fn address(value: &[u8], xor: Option<&[u8; 12]>) -> Option<SocketAddr> {
    let family = *value.get(1)?;
    let mut port = u16::from_be_bytes([*value.get(2)?, *value.get(3)?]);
    let magic = MAGIC.to_be_bytes();
    if xor.is_some() {
        port ^= (MAGIC >> 16) as u16;
    }
    match family {
        1 => {
            let mut ip: [u8; 4] = value.get(4..8)?.try_into().ok()?;
            if xor.is_some() {
                ip.iter_mut().zip(magic).for_each(|(byte, key)| *byte ^= key);
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port))
        }
        2 => {
            let mut ip: [u8; 16] = value.get(4..20)?.try_into().ok()?;
            if let Some(id) = xor {
                let key: Vec<u8> = magic.iter().chain(id.iter()).copied().collect();
                ip.iter_mut().zip(key).for_each(|(byte, key)| *byte ^= key);
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(ip)), port))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ports are guessed after the highest seen, by the smallest step between those seen, at the address they were
    /// seen at, none of them a candidate already, and none past the last port. Nothing is guessed without an IPv4
    /// candidate at a port seen.
    #[test]
    fn ports_are_guessed_after_those_seen() {
        let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let candidates = [at("[2001:db8::1]:4000"), at("203.0.113.7:40000"), at("192.168.1.5:4000")];
        let guesses = guessed(&candidates, &[40000, 40004, 40002]);
        assert_eq!(guesses.len(), GUESSED as usize);
        assert_eq!(guesses[0], at("203.0.113.7:40006"));
        assert_eq!(guesses[1], at("203.0.113.7:40008"));
        assert_eq!(*guesses.last().unwrap(), at("203.0.113.7:40068"));
        assert_eq!(guessed(&[at("203.0.113.7:40000"), at("203.0.113.7:40001")], &[40000, 40000])[0], at("203.0.113.7:40002"), "one port seen twice steps by one, past a candidate");
        assert_eq!(guessed(&[at("203.0.113.7:65530")], &[65530, 65532]), [at("203.0.113.7:65534")]);
        assert!(guessed(&candidates, &[50000, 50001]).is_empty());
        assert!(guessed(&candidates, &[]).is_empty());
    }

    /// RFC 5769's IPv4 sample response reads back as 192.0.2.1 port 32853, and only for its own transaction.
    #[test]
    fn an_xor_mapped_address_is_read_back() {
        let id = [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];
        let mut message = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        message.extend_from_slice(&id);
        message.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        assert_eq!(answer(&message, &id), Some("192.0.2.1:32853".parse().unwrap()));
        assert_eq!(answer(&message, &[0; 12]), None);
    }

    /// An IPv4 peer is sent to mapped from a dual-stack socket and known canonical when it answers.
    #[test]
    fn ipv4_is_mapped_on_a_dual_stack_socket() {
        let socket = socket().unwrap();
        let four: SocketAddr = "10.0.0.2:5000".parse().unwrap();
        if socket.local_addr().unwrap().is_ipv6() {
            assert_eq!(toward(&socket, four), "[::ffff:10.0.0.2]:5000".parse::<SocketAddr>().unwrap());
        }
        assert_eq!(canonical("[::ffff:10.0.0.2]:5000".parse().unwrap()), four);
        assert_eq!(canonical("[2001:db8::1]:5000".parse().unwrap()), "[2001:db8::1]:5000".parse::<SocketAddr>().unwrap());
    }
}
