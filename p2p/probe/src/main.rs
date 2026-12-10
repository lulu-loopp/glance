//! What kind of NAT the network this device is on puts it behind, and what of the internet it reaches: measured before
//! Glance's devices are made to reach each other across networks, to choose how (see `docs/p2p.md`). It changes
//! nothing anywhere: it asks public STUN servers where they see it from, asks the router whether it maps ports (without
//! asking it to map one), and times a few HTTPS sites.
//!
//!     glance-natprobe            the report, as text
//!     glance-natprobe --json     the same, as JSON
//!
//! STUN (RFC 8489): a Binding request answered with the address and port the server saw it come from. Asked from one
//! socket of several servers, the same port seen by all says the NAT maps a socket to one port whoever it talks to
//! (punched through by each side sending to the other's), another port for each says it maps a port per destination
//! (symmetric: the port the other side must aim at is only guessed). Asked of one server from new sockets one after
//! another, the ports seen say how such a NAT gives them out: the socket's own, one after another, or at random.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The STUN servers asked: reachable from China first, then the world's.
const SERVERS: &[&str] = &[
    "stun.miwifi.com:3478",
    "stun.qq.com:3478",
    "stun.chat.bilibili.com:3478",
    "stun.hitv.com:3478",
    "stun.cdnbye.com:3478",
    "stun.douyucdn.cn:18000",
    "stun.cloudflare.com:3478",
    "stun.l.google.com:19302",
    "global.stun.twilio.com:3478",
    "stun.nextcloud.com:3478",
];

/// The sites timed over HTTPS: where a rendezvous could be (Glance's site is on Cloudflare), and the two code hosts.
const SITES: &[&str] = &["https://glancepc.com/api/latest", "https://gitee.com/", "https://github.com/", "https://www.cloudflare.com/cdn-cgi/trace"];

/// How long one STUN request is waited on before it is sent again, and how many times it is sent.
const WAIT: Duration = Duration::from_millis(700);
const TRIES: u32 = 3;
/// How many new sockets ask one server, for how ports are given out.
const SOCKETS: usize = 12;

const MAGIC: u32 = 0x2112_A442;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("punch") {
        punch(args.iter().any(|arg| arg == "--v6"));
        return;
    }
    let json = args.iter().any(|arg| arg == "--json");
    let report = probe();
    if json {
        println!("{}", report.json());
    } else {
        print!("{}", report.text());
    }
}

/// One server's answer to one request: where it saw the request come from, and how long it took.
#[derive(Clone, Copy)]
struct Seen {
    mapped: SocketAddr,
    rtt: Duration,
}

/// A Binding request from `socket` to `server`, sent again till answered or `TRIES` are spent.
fn ask(socket: &UdpSocket, server: SocketAddr) -> Option<Seen> {
    let id: [u8; 12] = std::array::from_fn(|at| (nonce() >> (at % 8 * 8)) as u8 ^ at as u8);
    let mut request = Vec::with_capacity(20);
    request.extend_from_slice(&0x0001u16.to_be_bytes());
    request.extend_from_slice(&0u16.to_be_bytes());
    request.extend_from_slice(&MAGIC.to_be_bytes());
    request.extend_from_slice(&id);
    socket.set_read_timeout(Some(WAIT)).ok()?;
    let mut buffer = [0u8; 1024];
    for _ in 0..TRIES {
        let sent = Instant::now();
        socket.send_to(&request, server).ok()?;
        while let Ok((length, from)) = socket.recv_from(&mut buffer) {
            if from != server {
                continue;
            }
            if let Some(mapped) = answer(&buffer[..length], &id) {
                return Some(Seen { mapped, rtt: sent.elapsed() });
            }
            if sent.elapsed() > WAIT {
                break;
            }
        }
    }
    None
}

/// The address a Binding success response for `id` gives (XOR-MAPPED-ADDRESS, else MAPPED-ADDRESS).
fn answer(message: &[u8], id: &[u8; 12]) -> Option<SocketAddr> {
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

/// An address attribute's value, un-XORed where `xor` gives the transaction it is XORed with.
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

/// A number different each time it is asked for (no randomness needed beyond telling requests apart).
fn nonce() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_nanos() as u64);
    time.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ COUNT.fetch_add(1, Ordering::Relaxed).wrapping_mul(0xD1B5_4A32_D192_ED03)
}

/// What a server's name resolves to: its first IPv4 and first IPv6 address.
fn resolve(server: &str) -> (Option<SocketAddr>, Option<SocketAddr>) {
    let all: Vec<SocketAddr> = server.to_socket_addrs().map(|all| all.collect()).unwrap_or_default();
    (all.iter().copied().find(SocketAddr::is_ipv4), all.iter().copied().find(SocketAddr::is_ipv6))
}

/// The address this device sends from toward `toward` (the system's choice of interface: no packet is sent).
fn source_toward(toward: SocketAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind(if toward.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).ok()?;
    socket.connect(toward).ok()?;
    socket.local_addr().ok().map(|at| at.ip())
}

/// How a NAT maps one socket to the outside, of what several servers saw it as.
#[derive(Debug, PartialEq)]
enum Mapping {
    /// No NAT: the servers saw the socket's own address.
    None,
    /// One outside port whoever it talks to (a cone NAT: both sides sending to each other punch through).
    Independent,
    /// Another outside port for each destination (symmetric).
    PerDestination,
    /// The servers saw different outside addresses (more than one way out: two lines, or a load balancer).
    SeveralAddresses,
    /// Fewer than two servers answered.
    Unknown,
}

/// How a NAT gives out outside ports to new sockets.
#[derive(Debug, PartialEq)]
enum Allocation {
    /// The socket's own port kept.
    Preserved,
    /// One after another, by this much each time (other sockets on the network may take some between).
    Sequential(i32),
    /// No order found.
    Random,
    Unknown,
}

struct Server {
    name: &'static str,
    v4: Option<SocketAddr>,
    v6: Option<SocketAddr>,
    seen_v4: Option<Seen>,
    seen_v6: Option<Seen>,
}

struct Report {
    local_v4: Option<IpAddr>,
    local_v6: Option<IpAddr>,
    servers: Vec<Server>,
    /// The local port of the one socket that asked every server, and what each saw.
    shared_local: Option<u16>,
    shared: Vec<(&'static str, SocketAddr)>,
    mapping: Mapping,
    /// The new sockets' own ports and what one server saw each as.
    sockets: Vec<(u16, u16)>,
    allocation: Allocation,
    /// The default gateway, and what it said to NAT-PMP / PCP's address request (the protocol answering, if any).
    gateway: Option<Ipv4Addr>,
    pmp: Option<String>,
    /// Devices on the network answering SSDP as internet gateways (UPnP IGD), by what they said they are.
    igd: Vec<String>,
    /// A name resolved to an address proxies give out in place of real ones (198.18.0.0/15: Clash's fake IP).
    fake_ip: bool,
    sites: Vec<(&'static str, Result<(u16, Duration), String>)>,
    took: Duration,
}

fn probe() -> Report {
    let began = Instant::now();
    let servers: Vec<Server> = std::thread::scope(|scope| {
        let asked: Vec<_> = SERVERS
            .iter()
            .map(|name| {
                scope.spawn(move || {
                    let (v4, v6) = resolve(name);
                    let seen_v4 = v4.and_then(|to| UdpSocket::bind("0.0.0.0:0").ok().and_then(|socket| ask(&socket, to)));
                    let seen_v6 = v6.and_then(|to| UdpSocket::bind("[::]:0").ok().and_then(|socket| ask(&socket, to)));
                    Server { name, v4, v6, seen_v4, seen_v6 }
                })
            })
            .collect();
        asked.into_iter().map(|asked| asked.join().unwrap()).collect()
    });
    let answering: Vec<&Server> = servers.iter().filter(|server| server.seen_v4.is_some()).collect();
    let local_v4 = answering.first().and_then(|server| source_toward(server.v4?));
    let local_v6 = servers.iter().find(|server| server.seen_v6.is_some()).and_then(|server| source_toward(server.v6?));

    // One socket asking each server in turn (by distinct addresses).
    let mut shared = Vec::new();
    let mut shared_local = None;
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        shared_local = socket.local_addr().ok().map(|at| at.port());
        let mut asked_ips = Vec::new();
        for server in &answering {
            let to = server.v4.unwrap();
            if asked_ips.contains(&to.ip()) {
                continue;
            }
            asked_ips.push(to.ip());
            if let Some(seen) = ask(&socket, to) {
                shared.push((server.name, seen.mapped));
            }
        }
    }
    let mapping = match shared.as_slice() {
        [] | [_] => Mapping::Unknown,
        [first, rest @ ..] if rest.iter().any(|(_, seen)| seen.ip() != first.1.ip()) => Mapping::SeveralAddresses,
        [first, rest @ ..] if rest.iter().all(|(_, seen)| seen.port() == first.1.port()) => {
            if Some(first.1.ip()) == local_v4 && Some(first.1.port()) == shared_local {
                Mapping::None
            } else {
                Mapping::Independent
            }
        }
        _ => Mapping::PerDestination,
    };

    // New sockets one after another, each asking the first server that answered.
    let mut sockets = Vec::new();
    if let Some(to) = answering.first().and_then(|server| server.v4) {
        for _ in 0..SOCKETS {
            let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { continue };
            let Ok(local) = socket.local_addr() else { continue };
            if let Some(seen) = ask(&socket, to) {
                sockets.push((local.port(), seen.mapped.port()));
            }
            drop(socket);
        }
    }
    let allocation = allocation(&sockets);

    let gateway = gateway();
    let pmp = gateway.and_then(nat_pmp);
    let igd = ssdp();
    let fake_ip = SITES.iter().filter_map(|site| site.split('/').nth(2)).any(|host| {
        (host, 443).to_socket_addrs().map(|mut all| all.any(|at| matches!(at.ip(), IpAddr::V4(ip) if ip.octets()[0] == 198 && (ip.octets()[1] & 0xFE) == 18))).unwrap_or(false)
    });
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(8)).build();
    let sites = SITES
        .iter()
        .map(|site| {
            let began = Instant::now();
            let got = match agent.get(site).call() {
                Ok(answer) => Ok((answer.status(), began.elapsed())),
                Err(ureq::Error::Status(status, _)) => Ok((status, began.elapsed())),
                Err(error) => Err(error.to_string()),
            };
            (*site, got)
        })
        .collect();
    Report { local_v4, local_v6, servers, shared_local, shared, mapping, sockets, allocation, gateway, pmp, igd, fake_ip, sites, took: began.elapsed() }
}

/// How the ports seen for new sockets were given out.
fn allocation(sockets: &[(u16, u16)]) -> Allocation {
    if sockets.len() < 4 {
        return Allocation::Unknown;
    }
    if sockets.iter().all(|(local, seen)| local == seen) {
        return Allocation::Preserved;
    }
    let steps: Vec<i32> = sockets.windows(2).map(|pair| pair[1].1 as i32 - pair[0].1 as i32).collect();
    // The step most common, where most steps are it or a few more (another socket on the network took one between).
    let mut counts: Vec<(i32, usize)> = Vec::new();
    for step in &steps {
        match counts.iter_mut().find(|(kept, _)| kept == step) {
            Some((_, count)) => *count += 1,
            None => counts.push((*step, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    let (step, _) = counts[0];
    let near = steps.iter().filter(|&&each| step != 0 && each.signum() == step.signum() && (each - step).abs() <= 3 * step.abs()).count();
    if step != 0 && step.abs() <= 64 && near * 3 >= steps.len() * 2 {
        Allocation::Sequential(step)
    } else {
        Allocation::Random
    }
}

/// The default IPv4 gateway, as the system's routing table names it.
fn gateway() -> Option<Ipv4Addr> {
    if cfg!(windows) {
        let out = std::process::Command::new("route").args(["print", "-4", "0.0.0.0"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines().find_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            (words.len() >= 3 && words[0] == "0.0.0.0" && words[1] == "0.0.0.0").then(|| words[2].parse().ok()).flatten()
        })
    } else {
        // /proc/net/route: the default route's gateway, little-endian hex.
        let table = std::fs::read_to_string("/proc/net/route").ok();
        let from_proc = table.as_deref().and_then(|table| {
            table.lines().skip(1).find_map(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                (words.len() > 2 && words[1] == "00000000").then(|| u32::from_str_radix(words[2], 16).ok().map(|hex| Ipv4Addr::from(hex.to_le_bytes()))).flatten()
            })
        });
        from_proc.or_else(|| {
            let out = std::process::Command::new("ip").args(["route", "show", "default"]).output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let words: Vec<&str> = text.split_whitespace().collect();
            words.iter().position(|word| *word == "via").and_then(|at| words.get(at + 1)?.parse().ok())
        })
    }
}

/// The gateway's answer to NAT-PMP's external address request (opcode 0, port 5351): which protocol answered, and the
/// address it said. A request for an address maps nothing.
fn nat_pmp(gateway: Ipv4Addr) -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(800))).ok()?;
    let mut buffer = [0u8; 64];
    for _ in 0..2 {
        socket.send_to(&[0, 0], (gateway, 5351)).ok()?;
        if let Ok((length, _)) = socket.recv_from(&mut buffer) {
            return Some(match (length, buffer[0]) {
                (12, 0) if buffer[2..4] == [0, 0] => format!("NAT-PMP, external {}", Ipv4Addr::new(buffer[8], buffer[9], buffer[10], buffer[11])),
                (_, 0) => format!("NAT-PMP, result code {}", u16::from_be_bytes([buffer[2], buffer[3]])),
                (_, 2) => "PCP (version 2) answered".to_string(),
                (_, version) => format!("answered, version {version}"),
            });
        }
    }
    None
}

/// What answers an SSDP search for internet gateway devices (UPnP IGD) on the network: each answer's SERVER line.
fn ssdp() -> Vec<String> {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return Vec::new() };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(300)));
    let search = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
    let _ = socket.send_to(search.as_bytes(), "239.255.255.250:1900");
    let mut found = Vec::new();
    let until = Instant::now() + Duration::from_millis(2500);
    let mut buffer = [0u8; 2048];
    while Instant::now() < until {
        if let Ok((length, from)) = socket.recv_from(&mut buffer) {
            let text = String::from_utf8_lossy(&buffer[..length]);
            let server = text.lines().find(|line| line.to_ascii_uppercase().starts_with("SERVER:")).map(|line| line[7..].trim().to_string()).unwrap_or_default();
            let said = format!("{} {}", from.ip(), server);
            if !found.contains(&said) {
                found.push(said);
            }
        }
    }
    found
}

impl Report {
    fn text(&self) -> String {
        let mut out = String::new();
        let ms = |rtt: Duration| rtt.as_millis();
        let _ = writeln!(out, "local IPv4 {}  IPv6 {}", show(self.local_v4), show(self.local_v6));
        let _ = writeln!(out, "\nSTUN servers (IPv4 seen as / ms, IPv6 seen as / ms):");
        for server in &self.servers {
            let v4 = match (server.v4, server.seen_v4) {
                (None, _) => "no IPv4 address".to_string(),
                (Some(_), None) => "no answer".to_string(),
                (Some(_), Some(seen)) => format!("{} / {}", seen.mapped, ms(seen.rtt)),
            };
            let v6 = match (server.v6, server.seen_v6) {
                (None, _) => "-".to_string(),
                (Some(_), None) => "no answer".to_string(),
                (Some(_), Some(seen)) => format!("{} / {}", seen.mapped, ms(seen.rtt)),
            };
            let _ = writeln!(out, "  {:<30} {:<28} {}", server.name, v4, v6);
        }
        let _ = writeln!(out, "\none socket (local port {}) asking each:", self.shared_local.map_or("-".into(), |port| port.to_string()));
        for (name, seen) in &self.shared {
            let _ = writeln!(out, "  {:<30} {}", name, seen);
        }
        let _ = writeln!(out, "mapping: {:?}", self.mapping);
        let _ = writeln!(out, "\nnew sockets asking one server (local -> seen):");
        let _ = writeln!(out, "  {}", self.sockets.iter().map(|(local, seen)| format!("{local}->{seen}")).collect::<Vec<_>>().join("  "));
        let _ = writeln!(out, "allocation: {:?}", self.allocation);
        let _ = writeln!(out, "\ngateway {}  NAT-PMP/PCP: {}", show(self.gateway), self.pmp.as_deref().unwrap_or("no answer"));
        let _ = writeln!(out, "UPnP gateways: {}", if self.igd.is_empty() { "none answered".to_string() } else { self.igd.join(" | ") });
        let _ = writeln!(out, "fake IP (proxy) in DNS: {}", self.fake_ip);
        let _ = writeln!(out, "\nHTTPS:");
        for (site, got) in &self.sites {
            let said = match got {
                Ok((status, took)) => format!("{status} in {} ms", took.as_millis()),
                Err(error) => format!("failed: {error}"),
            };
            let _ = writeln!(out, "  {:<44} {}", site, said);
        }
        let _ = writeln!(out, "\ntook {:.1} s", self.took.as_secs_f32());
        out
    }

    fn json(&self) -> String {
        let quote = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
        let opt = |value: Option<String>| value.map_or("null".to_string(), |value| quote(&value));
        let seen = |seen: Option<Seen>| seen.map_or("null".to_string(), |seen| format!("{{\"mapped\":{},\"ms\":{}}}", quote(&seen.mapped.to_string()), seen.rtt.as_millis()));
        let servers: Vec<String> = self.servers.iter().map(|server| format!("{{\"name\":{},\"v4\":{},\"v6\":{},\"seen_v4\":{},\"seen_v6\":{}}}", quote(server.name), opt(server.v4.map(|at| at.to_string())), opt(server.v6.map(|at| at.to_string())), seen(server.seen_v4), seen(server.seen_v6))).collect();
        let shared: Vec<String> = self.shared.iter().map(|(name, seen)| format!("[{},{}]", quote(name), quote(&seen.to_string()))).collect();
        let sockets: Vec<String> = self.sockets.iter().map(|(local, seen)| format!("[{local},{seen}]")).collect();
        let sites: Vec<String> = self.sites.iter().map(|(site, got)| match got {
            Ok((status, took)) => format!("{{\"site\":{},\"status\":{},\"ms\":{}}}", quote(site), status, took.as_millis()),
            Err(error) => format!("{{\"site\":{},\"error\":{}}}", quote(site), quote(error)),
        }).collect();
        format!(
            "{{\"local_v4\":{},\"local_v6\":{},\"servers\":[{}],\"shared_local\":{},\"shared\":[{}],\"mapping\":{},\"sockets\":[{}],\"allocation\":{},\"gateway\":{},\"pmp\":{},\"igd\":[{}],\"fake_ip\":{},\"sites\":[{}],\"took_ms\":{}}}",
            opt(self.local_v4.map(|ip| ip.to_string())),
            opt(self.local_v6.map(|ip| ip.to_string())),
            servers.join(","),
            self.shared_local.map_or("null".into(), |port| port.to_string()),
            shared.join(","),
            quote(&format!("{:?}", self.mapping)),
            sockets.join(","),
            quote(&format!("{:?}", self.allocation)),
            opt(self.gateway.map(|ip| ip.to_string())),
            opt(self.pmp.clone()),
            self.igd.iter().map(|said| quote(said)).collect::<Vec<_>>().join(","),
            self.fake_ip,
            sites.join(","),
            self.took.as_millis()
        )
    }
}

/// One side of a hole punch, the two sides told each other's address by whoever runs them (no rendezvous yet). It
/// prints `MAPPED <address>` (where a STUN server sees its socket), reads `PEER <address>` from its input, then for
/// `PUNCH_FOR` sends to the peer from that one socket every `PUNCH_EVERY` and answers what comes, printing `GOT` for
/// the first packet from the peer and `RESULT` at the end.
fn punch(v6: bool) {
    const PUNCH_FOR: Duration = Duration::from_secs(10);
    const PUNCH_EVERY: Duration = Duration::from_millis(100);
    let socket = UdpSocket::bind(if v6 { "[::]:0" } else { "0.0.0.0:0" }).expect("a socket");
    let server = SERVERS.iter().find_map(|name| {
        let (four, six) = resolve(name);
        // Over IPv6 a server is only taken where it saw an IPv6 address: one the carrier's NAT64 reaches (whatever
        // prefix its DNS64 gives) sees the IPv4 address the translation gave.
        ask(&socket, if v6 { six } else { four }?).filter(|seen| seen.mapped.is_ipv6() == v6)
    });
    match server {
        Some(seen) => println!("MAPPED {}", seen.mapped),
        None => {
            println!("MAPPED none");
            return;
        }
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).expect("the peer's address");
    let Some(peer) = line.trim().strip_prefix("PEER ").and_then(|at| at.parse::<SocketAddr>().ok()) else {
        println!("RESULT no peer given");
        return;
    };
    socket.set_read_timeout(Some(PUNCH_EVERY)).expect("a timeout");
    let began = Instant::now();
    let (mut sent, mut got, mut first) = (0u32, 0u32, None);
    let mut buffer = [0u8; 256];
    while began.elapsed() < PUNCH_FOR {
        let _ = socket.send_to(format!("glance-punch {sent}").as_bytes(), peer);
        sent += 1;
        let waited = Instant::now();
        while waited.elapsed() < PUNCH_EVERY {
            let Ok((length, from)) = socket.recv_from(&mut buffer) else { break };
            if !buffer[..length].starts_with(b"glance-punch") {
                continue;
            }
            got += 1;
            if first.is_none() {
                first = Some(began.elapsed());
                println!("GOT from {from} after {} ms", began.elapsed().as_millis());
            }
        }
    }
    println!("RESULT sent {sent} got {got} first {}", first.map_or("never".to_string(), |at| format!("{} ms", at.as_millis())));
}

fn show<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or("-".to_string(), |value| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Binding success with an XOR-MAPPED-ADDRESS reads back as the address it was made from (RFC 5769's IPv4
    /// sample: 192.0.2.1 port 32853).
    #[test]
    fn an_xor_mapped_address_is_read_back() {
        let id = [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];
        let mut message = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        message.extend_from_slice(&id);
        message.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        assert_eq!(answer(&message, &id), Some("192.0.2.1:32853".parse().unwrap()));
        let other = [0u8; 12];
        assert_eq!(answer(&message, &other), None, "another transaction's answer is not taken");
    }

    /// Ports kept, given one after another (a few taken between by other sockets), or at random, are told apart.
    #[test]
    fn port_allocation_is_told() {
        assert_eq!(allocation(&[(5000, 5000), (5001, 5001), (5002, 5002), (5003, 5003)]), Allocation::Preserved);
        assert_eq!(allocation(&[(1, 40001), (2, 40002), (3, 40004), (4, 40005), (5, 40006)]), Allocation::Sequential(1));
        assert_eq!(allocation(&[(1, 40001), (2, 1234), (3, 61000), (4, 7), (5, 33333)]), Allocation::Random);
        assert_eq!(allocation(&[(1, 1)]), Allocation::Unknown);
    }
}
