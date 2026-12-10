use super::*;
use crate::candidates::socket;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

fn identity() -> Identity {
    let made = rcgen::generate_simple_self_signed(vec!["glance".into()]).unwrap();
    Identity { certificate: made.cert.der().to_vec(), key: Key::Pkcs8(made.key_pair.serialize_der()) }
}

/// A service on this machine sending back whatever comes.
fn echo() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 65536];
                while let Ok(length) = stream.read(&mut buffer) {
                    if length == 0 || stream.write_all(&buffer[..length]).is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// The owner's socket, the knocker's, and where the knocker reaches the owner.
fn sockets() -> (UdpSocket, UdpSocket, SocketAddr) {
    let (owner, knocker) = (socket().unwrap(), socket().unwrap());
    let at = SocketAddr::new("127.0.0.1".parse().unwrap(), owner.local_addr().unwrap().port());
    (owner, knocker, at)
}

/// What a connection to `port` sends back of `sent`, all of it.
fn round_trip(port: u16, sent: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let writing = {
        let mut stream = stream.try_clone().unwrap();
        let sent = sent.to_vec();
        std::thread::spawn(move || stream.write_all(&sent).unwrap())
    };
    let mut back = vec![0u8; sent.len()];
    stream.read_exact(&mut back).unwrap();
    writing.join().unwrap();
    back
}

/// Pinned both ways, the knocker's connections to its forwarded port reach the owner's service, two at once, a
/// megabyte each, and a service the owner does not serve is closed at once.
#[test]
fn connections_are_carried_to_the_owners_service() {
    let (owner_id, knocker_id) = (identity(), identity());
    let (owner_pin, knocker_pin) = (fingerprint(&owner_id.certificate), fingerprint(&knocker_id.certificate));
    let (owner_socket, knocker_socket, at) = sockets();
    let service = echo();
    std::thread::spawn(move || {
        let tunnel = Tunnel::accept(owner_socket, &owner_id, &knocker_pin).unwrap();
        tunnel.serve(move |asked| (asked == 1).then_some(service));
    });
    let tunnel = Tunnel::connect(knocker_socket, at, &knocker_id, &owner_pin).unwrap();
    assert_eq!(tunnel.peer(), at);
    let port = tunnel.forward(1).unwrap();
    let big: Vec<u8> = (0..1_048_576u32).map(|at| (at * 7 % 251) as u8).collect();
    let (first, second) = (big.clone(), big.iter().rev().copied().collect::<Vec<u8>>());
    let other = {
        let second = second.clone();
        std::thread::spawn(move || round_trip(port, &second))
    };
    assert!(round_trip(port, &first) == first);
    assert!(other.join().unwrap() == second);

    let refused = tunnel.forward(2).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", refused)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = stream.write_all(b"anything");
    let mut buffer = [0u8; 16];
    assert!(matches!(stream.read(&mut buffer), Ok(0) | Err(_)), "a service not served is not carried");
}

/// A knocker pinning another certificate than the owner's never connects, and neither does a knocker the owner does
/// not take.
#[test]
fn only_the_pinned_certificates_connect() {
    let (owner_id, knocker_id) = (identity(), identity());
    let owner_pin = fingerprint(&owner_id.certificate);
    let (owner_socket, knocker_socket, at) = sockets();
    let other_pin = fingerprint(&identity().certificate);
    let owner = std::thread::spawn(move || Tunnel::accept(owner_socket, &owner_id, &other_pin).map(|_| ()));
    // In TLS 1.3 the client may finish before the server has checked its certificate: what it is told of that is not
    // the point here, what the owner took is.
    let _ = Tunnel::connect(knocker_socket, at, &knocker_id, &owner_pin);
    assert!(owner.join().unwrap().is_err(), "the owner takes no certificate but the one pinned");

    let (owner_id, knocker_id) = (identity(), identity());
    let knocker_pin = fingerprint(&knocker_id.certificate);
    let (owner_socket, knocker_socket, at) = sockets();
    std::thread::spawn(move || {
        let _ = Tunnel::accept(owner_socket, &owner_id, &knocker_pin);
    });
    assert!(Tunnel::connect(knocker_socket, at, &knocker_id, &fingerprint(&identity().certificate)).is_err(), "the knocker takes no certificate but the one pinned");
}

/// A knocker whose key never leaves what holds it (a phone's key store) connects by asking it to sign, and one whose
/// holder does not sign is not taken.
#[test]
fn a_key_held_elsewhere_signs_the_handshake() {
    fn held(signs: bool) -> Identity {
        let made = rcgen::generate_simple_self_signed(vec!["glance".into()]).unwrap();
        let rng = ring::rand::SystemRandom::new();
        let pair = ring::signature::EcdsaKeyPair::from_pkcs8(&ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING, &made.key_pair.serialize_der(), &rng).unwrap();
        let sign = move |message: &[u8]| signs.then(|| pair.sign(&rng, message).unwrap().as_ref().to_vec());
        Identity { certificate: made.cert.der().to_vec(), key: Key::Held(Arc::new(sign)) }
    }
    for signs in [true, false] {
        let (owner_id, knocker_id) = (identity(), held(signs));
        let (owner_pin, knocker_pin) = (fingerprint(&owner_id.certificate), fingerprint(&knocker_id.certificate));
        let (owner_socket, knocker_socket, at) = sockets();
        let service = echo();
        let owner = std::thread::spawn(move || Tunnel::accept(owner_socket, &owner_id, &knocker_pin));
        let knocker = Tunnel::connect(knocker_socket, at, &knocker_id, &owner_pin);
        let owner = owner.join().unwrap();
        if signs {
            let owner = Arc::new(owner.expect("the owner takes a handshake the held key signed"));
            std::thread::spawn(move || owner.serve(move |asked| (asked == 1).then_some(service)));
            let knocker = knocker.expect("the knocker connects by its held key");
            let port = knocker.forward(1).unwrap();
            assert_eq!(round_trip(port, b"across"), b"across");
        } else {
            assert!(owner.is_err(), "a handshake not signed is not taken");
        }
    }
}
