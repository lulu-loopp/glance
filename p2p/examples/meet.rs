//! Two devices across networks, end to end, through the introducer (see `docs/p2p.md`): for trying it between
//! machines before the helper uses it.
//!
//!     meet cert DIR                          a certificate for this device in DIR, its fingerprint printed
//!     meet own SECRET DIR KNOCKER [BASE]     own the room of SECRET (64 hex digits), take knocks from KNOCKER's
//!                                            fingerprint, carry service 1 to a small HTTP server of this program's
//!     meet knock ROOM KEY DIR OWNER [BASE]   knock, punch, tunnel to OWNER's fingerprint, fetch through the tunnel
//!
//! BASE is the introducer (https://glancepc.com). With GLANCE_P2P_V4 set, a knocker says and tries IPv4 alone (as a
//! network with no IPv6 would).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use glance_p2p::candidates::{gather, socket};
use glance_p2p::meet::{self, Answer, Knock, Knocked, Room, Secret, INTRODUCER};
use glance_p2p::punch::{punch, token, PUNCH_FOR};
use glance_p2p::tunnel::{fingerprint, Identity, Tunnel};

/// How much `/big` sends.
const BIG: usize = 32 << 20;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |at: usize| args.get(at).cloned().unwrap_or_else(|| usage());
    match args.first().map(String::as_str) {
        Some("cert") => cert(&arg(1)),
        Some("own") => own(&arg(1), &arg(2), &arg(3), args.get(4).map_or(INTRODUCER, String::as_str)),
        Some("knock") => knock(Room { room: arg(1), key: arg(2) }, &arg(3), &arg(4), args.get(5).map_or(INTRODUCER, String::as_str)),
        _ => usage(),
    }
}

fn usage() -> ! {
    eprintln!("meet cert DIR | own SECRET DIR KNOCKER [BASE] | knock ROOM KEY DIR OWNER [BASE]");
    std::process::exit(2)
}

fn cert(dir: &str) {
    let made = rcgen::generate_simple_self_signed(vec!["glance".into()]).expect("a certificate");
    std::fs::create_dir_all(dir).expect("the folder");
    std::fs::write(format!("{dir}/cert.der"), made.cert.der()).expect("the certificate written");
    std::fs::write(format!("{dir}/key.der"), made.key_pair.serialize_der()).expect("the key written");
    println!("{}", fingerprint(made.cert.der()));
}

fn identity(dir: &str) -> Identity {
    Identity { certificate: std::fs::read(format!("{dir}/cert.der")).expect("cert.der"), key: std::fs::read(format!("{dir}/key.der")).expect("key.der") }
}

fn own(secret: &str, dir: &str, knocker: &str, base: &str) {
    let secret = Secret::from_hex(secret).expect("a secret of 64 hex digits");
    let room = secret.room();
    let me = identity(dir);
    println!("room {} key {}", room.room, room.key);
    println!("fingerprint {}", fingerprint(&me.certificate));
    let http = serve_http();
    let key: [u8; 32] = unhex(&room.key).try_into().unwrap();
    let stop = AtomicBool::new(false);
    let knocker = knocker.to_ascii_uppercase();
    let owned = meet::own(base, &secret, &stop, |knock: Knock| {
        let began = Instant::now();
        println!("knock {} from {} at {:?}", knock.id, knock.from, knock.candidates);
        if knock.from != knocker {
            return Answer { v: meet::VERSION, id: knock.id, candidates: vec![], refused: Some("not paired".into()) };
        }
        let socket = socket().expect("a socket");
        let gathered = gather(&socket);
        println!("  gathered {:?} varies {} in {} ms", gathered.candidates, gathered.varies, began.elapsed().as_millis());
        let (token, peers, me, knocker) = (token(&key, &knock.id), knock.candidates.iter().filter_map(|at| at.parse().ok()).collect::<Vec<_>>(), me.clone(), knocker.clone());
        std::thread::spawn(move || {
            let Some(path) = punch(&socket, &token, &peers, PUNCH_FOR + Duration::from_secs(3)) else {
                println!("  punch: not through");
                return;
            };
            println!("  punched to {path} in {} ms", began.elapsed().as_millis());
            match Tunnel::accept(socket, &me, &knocker) {
                Ok(tunnel) => {
                    println!("  tunnel from {} in {} ms", tunnel.peer(), began.elapsed().as_millis());
                    tunnel.serve(move |service| (service == 1).then_some(http));
                    println!("  tunnel closed");
                }
                Err(error) => println!("  tunnel: {error}"),
            }
        });
        Answer { v: meet::VERSION, id: knock.id, candidates: gathered.candidates.iter().map(ToString::to_string).collect(), refused: None }
    });
    println!("own: {owned:?}");
}

fn knock(room: Room, dir: &str, owner: &str, base: &str) {
    let me = identity(dir);
    let began = Instant::now();
    let socket = socket().expect("a socket");
    let mut gathered = gather(&socket);
    let v4 = std::env::var_os("GLANCE_P2P_V4").is_some();
    if v4 {
        gathered.candidates.retain(|at| at.is_ipv4());
    }
    println!("gathered {:?} varies {} in {} ms", gathered.candidates, gathered.varies, began.elapsed().as_millis());
    let knock = Knock::new(&fingerprint(&me.certificate), gathered.candidates.iter().map(ToString::to_string).collect());
    let answer = match meet::knock(base, &room, &knock) {
        Knocked::Answered(answer) => answer,
        other => {
            println!("knock: {other:?}");
            return;
        }
    };
    println!("answered {:?} {:?} in {} ms", answer.candidates, answer.refused, began.elapsed().as_millis());
    if answer.refused.is_some() {
        return;
    }
    let key: [u8; 32] = unhex(&room.key).try_into().unwrap();
    let peers: Vec<std::net::SocketAddr> = answer.candidates.iter().filter_map(|at| at.parse().ok()).filter(|at: &std::net::SocketAddr| !v4 || at.is_ipv4()).collect();
    let Some(path) = punch(&socket, &token(&key, &knock.id), &peers, PUNCH_FOR) else {
        println!("punch: not through in {} ms", began.elapsed().as_millis());
        return;
    };
    println!("punched to {path} in {} ms", began.elapsed().as_millis());
    let tunnel = match Tunnel::connect(socket, path, &me, owner) {
        Ok(tunnel) => tunnel,
        Err(error) => {
            println!("tunnel: {error}");
            return;
        }
    };
    println!("tunnel to {} in {} ms", tunnel.peer(), began.elapsed().as_millis());
    let port = tunnel.forward(1).expect("a forwarded port");
    let asked = Instant::now();
    let hello = get(port, "/hello");
    println!("GET /hello: {:?} in {} ms", String::from_utf8_lossy(&hello), asked.elapsed().as_millis());
    let asked = Instant::now();
    let big = get(port, "/big");
    let took = asked.elapsed().as_secs_f64();
    println!("GET /big: {} MB in {:.2} s, {:.1} MB/s", big.len() >> 20, took, big.len() as f64 / took / 1048576.0);
    tunnel.close();
}

/// The body of `path` from the HTTP server at `port` on this machine.
fn get(port: u16, path: &str) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the forwarded port");
    stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    write!(stream, "GET {path} HTTP/1.0\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let head = answer.windows(4).position(|four| four == b"\r\n\r\n").map_or(answer.len(), |at| at + 4);
    answer.split_off(head)
}

/// A small HTTP server on this machine: `/hello` says whose it is, `/big` sends `BIG` bytes.
fn serve_http() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut asked = [0u8; 1024];
                let length = stream.read(&mut asked).unwrap_or(0);
                let asked = String::from_utf8_lossy(&asked[..length]).to_string();
                let body: Vec<u8> = if asked.starts_with("GET /big") {
                    (0..BIG).map(|at| (at % 251) as u8).collect()
                } else {
                    format!("hello from {}", std::env::var("COMPUTERNAME").unwrap_or_else(|_| "this device".into())).into_bytes()
                };
                let _ = write!(stream, "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                let _ = stream.write_all(&body);
            });
        }
    });
    port
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}
