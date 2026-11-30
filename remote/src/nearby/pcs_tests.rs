//! Two Glance PCs on this PC's loopback: one pairing with the other, and viewing it (see `pair`, `pcs`).

use super::*;
use std::sync::mpsc;

/// A request under `/api/glance/v1` of `both`'s receiver, presenting the sender's certificate where `presenting`: its
/// status and body.
fn asked_as(both: &Both, method: &str, path: &str, body: &[u8], presenting: bool) -> (u16, Value) {
    let config = if presenting { both.sender.client(&both.receiver.own.fingerprint).unwrap() } else { both.sender.client_anonymous(&both.receiver.own.fingerprint) };
    let socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, both.device.port)).unwrap();
    let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(both.device.address.into())).unwrap();
    let mut stream = rustls::StreamOwned::new(tls, socket);
    http::ask(&mut stream, method, &format!("{}{path}", pair::API), "127.0.0.1", body.len() as u64, true).unwrap();
    stream.write_all(body).unwrap();
    stream.flush().unwrap();
    let mut head = http::head(&mut stream, true).unwrap().unwrap();
    let answer = http::Body::of(&mut head, &mut stream, true).unwrap().whole(32 << 20).unwrap();
    (head.status, serde_json::from_slice(&answer).unwrap_or_default())
}

/// What `heard` was told that `pick` picks, waited for up to 5 s.
fn told_that<T>(heard: &Heard, pick: impl Fn(&Event) -> Option<T>) -> Option<T> {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if let Some(found) = heard.events.lock().unwrap().iter().find_map(&pick) {
            return Some(found);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn asked_to_pair(heard: &Heard) -> Option<(String, pair::Asker, String)> {
    told_that(heard, |event| match event {
        Event::PairAsked { id, from, code } => Some((id.clone(), from.clone(), code.clone())),
        _ => None,
    })
}

/// Where the sender says it is reached as it pairs (`pairing`): its port, and an address on another network.
const STUDY_PORT: u16 = 47000;

fn study_elsewhere() -> SocketAddr {
    SocketAddr::from(([10, 9, 8, 7], STUDY_PORT))
}

/// A pairing asked of `both`'s receiver by its sender (as a Glance PC called "Study", reached at `STUDY_PORT` and
/// `study_elsewhere`), on a thread of its own: how it goes, state by state, and what it ends with.
fn pairing(both: &Both, going: Arc<pair::Going>) -> (mpsc::Receiver<pair::State>, std::thread::JoinHandle<Option<pair::Reached>>) {
    let (said, states) = mpsc::channel();
    // (The sender's own certificate, read again where `both` made it.)
    let own = tls::Own::in_folder(&both.sender_folder).unwrap();
    let (fingerprint, at) = (both.receiver.own.fingerprint.clone(), SocketAddr::new(both.device.address, both.device.port));
    let pairing = std::thread::spawn(move || {
        let tell = |state: pair::State| {
            let _ = said.send(state);
        };
        let me = Info { alias: "Study".into(), fingerprint: own.fingerprint.clone(), port: Some(STUDY_PORT), addresses: vec![study_elsewhere()], ..Info::default() };
        pair::pair(&own, &me, &fingerprint, &[at], &going, &tell)
    });
    (states, pairing)
}

/// The state that comes next that is not `Reaching`.
fn next_state(states: &mpsc::Receiver<pair::State>) -> pair::State {
    loop {
        match states.recv_timeout(Duration::from_secs(10)).expect("a state") {
            pair::State::Reaching => continue,
            state => return state,
        }
    }
}

/// Paired with both confirming, in either order: the same digits on both sides, each keeping the other (the PC asked
/// keeps the asker by the certificate it presented, as it calls itself, trusted no longer as a device, reached where
/// it asked from at the port it told, then where else it told, though it never found it nearby), and the PC asked's
/// notice not taken back (it was answered).
#[test]
fn a_pc_is_paired_once_both_confirm_the_same_digits() {
    for allowed_first in [true, false] {
        let both = both(&format!("pair-{allowed_first}"), None, Kept::default());
        both.kept.lock().unwrap().trust(&Sender { alias: "Study".into(), model: None, kind: None, fingerprint: both.sender.fingerprint.clone(), verified: true, address: IpAddr::from([127, 0, 0, 1]), glance: true });
        let going = Arc::new(pair::Going::default());
        let (states, asking) = pairing(&both, going.clone());
        let pair::State::Code { code } = next_state(&states) else { panic!("no digits") };
        let (id, from, theirs) = asked_to_pair(&both.heard).expect("asked");
        assert_eq!(code, theirs);
        assert_eq!((from.fingerprint.as_str(), from.alias.as_str()), (both.sender.fingerprint.as_str(), "Study"));
        if allowed_first {
            both.receiver.pairings.answered(&id, true);
            going.confirm();
        } else {
            going.confirm();
            assert_eq!(next_state(&states), pair::State::Waiting);
            std::thread::sleep(Duration::from_millis(200));
            both.receiver.pairings.answered(&id, true);
        }
        let (at, alias) = asking.join().unwrap().expect("paired");
        assert_eq!((at.port(), alias.as_str()), (both.device.port, "Glance PC"));
        let kept = both.kept.lock().unwrap().clone();
        assert_eq!(kept.paired.iter().map(|paired| (paired.fingerprint.clone(), paired.alias.clone(), paired.view_me, paired.files)).collect::<Vec<_>>(), [(both.sender.fingerprint.clone(), "Study".to_string(), true, true)]);
        assert_eq!(kept.paired[0].addresses, [SocketAddr::from(([127, 0, 0, 1], STUDY_PORT)), study_elsewhere()]);
        assert!(kept.trusted.is_empty());
        assert!(!both.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::PairUnasked { .. })));
    }
}

/// Declined on the PC asked, or cancelled by the asker (before or after confirming), nothing is kept on either side,
/// and the notice is taken back where it was not answered.
#[test]
fn a_pairing_declined_or_cancelled_keeps_nothing() {
    // Declined.
    let both = both("pair-declined", None, Kept::default());
    let going = Arc::new(pair::Going::default());
    let (states, asking) = pairing(&both, going.clone());
    let pair::State::Code { .. } = next_state(&states) else { panic!("no digits") };
    let (id, ..) = asked_to_pair(&both.heard).unwrap();
    going.confirm();
    both.receiver.pairings.answered(&id, false);
    assert!(asking.join().unwrap().is_none());
    assert_eq!(states.try_iter().last(), Some(pair::State::Declined));
    assert!(both.kept.lock().unwrap().paired.is_empty());
    // Cancelled before confirming, then while the user asked thinks.
    for confirmed in [false, true] {
        let both = super::both(&format!("pair-cancelled-{confirmed}"), None, Kept::default());
        let going = Arc::new(pair::Going::default());
        let (states, asking) = pairing(&both, going.clone());
        let pair::State::Code { .. } = next_state(&states) else { panic!("no digits") };
        let (id, ..) = asked_to_pair(&both.heard).unwrap();
        if confirmed {
            going.confirm();
            assert_eq!(next_state(&states), pair::State::Waiting);
            std::thread::sleep(Duration::from_millis(200));
        }
        going.cancel();
        assert!(asking.join().unwrap().is_none());
        assert_eq!(states.try_iter().last(), Some(pair::State::Cancelled));
        assert_eq!(told_that(&both.heard, |event| match event { Event::PairUnasked { id } => Some(id.clone()), _ => None }), Some(id.clone()));
        // (Answered after: nothing.)
        both.receiver.pairings.answered(&id, true);
        assert!(both.kept.lock().unwrap().paired.is_empty());
    }
}

/// One pairing at a time is asked of a PC (another meanwhile is busy), none without a certificate presented or without
/// the port the asker is reached at, and a step out of its place (confirming before the digits showed, or from another
/// certificate) gives the pairing up.
#[test]
fn a_pairing_is_one_at_a_time_and_in_order() {
    let both = both("pair-order", None, Kept::default());
    assert_eq!(asked_as(&both, "POST", "/pair/begin", br#"{"alias":"x","port":47000}"#, false).0, 403);
    // (Not saying where it is reached: not understood.)
    assert_eq!(asked_as(&both, "POST", "/pair/begin", br#"{"alias":"x"}"#, true).0, 400);
    let (status, begun) = asked_as(&both, "POST", "/pair/begin", br#"{"alias":"x","port":47000}"#, true);
    assert_eq!(status, 200);
    assert_eq!(asked_as(&both, "POST", "/pair/begin", br#"{"alias":"y","port":47000}"#, true), (409, json!({ "message": "busy" })));
    let id = begun["id"].as_str().unwrap().to_string();
    // Confirmed before it was revealed: given up, and so not revealed after.
    assert_eq!(asked_as(&both, "POST", "/pair/confirm", json!({ "id": id }).to_string().as_bytes(), true).0, 403);
    assert_eq!(asked_as(&both, "POST", "/pair/reveal", json!({ "id": id, "nonce": "00".repeat(32) }).to_string().as_bytes(), true).0, 403);
    // (Given up, another may begin.)
    let (status, begun) = asked_as(&both, "POST", "/pair/begin", br#"{"alias":"x","port":47000}"#, true);
    assert_eq!(status, 200);
    let id = begun["id"].as_str().unwrap().to_string();
    // Revealed without the certificate it began with: given up.
    assert_eq!(asked_as(&both, "POST", "/pair/reveal", json!({ "id": id, "nonce": "00".repeat(32) }).to_string().as_bytes(), false).0, 403);
    assert!(asked_to_pair(&both.heard).is_none());
    assert_eq!(asked_as(&both, "POST", "/pair/begin", br#"{"alias":"x","port":47000}"#, true).0, 200);
}

/// The readings are for paired PCs alone: a certificate not paired is told so, one paired that may not view this PC
/// is told its hello (that it may not, and no loads) but none of the readings.
#[test]
fn readings_are_asked_only_by_a_pc_paired_that_may_view() {
    let both = both("pcs-who", None, Kept::default());
    assert_eq!(asked_as(&both, "GET", "/hello", b"", true), (403, json!({ "message": "not paired" })));
    assert_eq!(asked_as(&both, "GET", "/panel", b"", false), (403, json!({ "message": "not paired" })));
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[]);
    both.kept.lock().unwrap().paired[0].view_me = false;
    let (status, hello) = asked_as(&both, "GET", "/hello", b"", true);
    assert_eq!((status, hello["view"].as_bool(), hello["loads"].is_null(), hello["pair"].as_u64()), (200, Some(false), true, Some(1)));
    assert_eq!(asked_as(&both, "GET", "/panel", b"", true), (403, json!({ "message": "not allowed" })));
    assert_eq!(asked_as(&both, "GET", "/panel/next?generation=1&from=0", b"", true), (403, json!({ "message": "not allowed" })));
    // (Forgotten by it: not paired from then on.)
    assert_eq!(asked_as(&both, "POST", "/pair/forget", b"{}", true).0, 200);
    assert!(both.kept.lock().unwrap().paired.is_empty());
}

/// A sample as Glance would tell it, taken at `t`.
fn sample(t: u64) -> Value {
    json!({ "t": t, "cpu": 12.0 })
}

/// The first request of a PC viewing has this PC's Glance told it is watched, and waits for its history; the next
/// ones wait for what comes after, answered by the cursor (none older than the last kept, the history's last told
/// again); unasked for 15 s, the mirror is let go of and Glance told, a request of the generation over told to start
/// again.
#[test]
fn a_pc_viewed_answers_from_what_its_glance_tells() {
    let both = both("pcs-mirror", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[]);
    // (No Glance to tell its history: not running.)
    assert_eq!(asked_as(&both, "GET", "/panel", b"", true), (503, json!({ "message": "not running" })));
    // Glance, told it is watched, tells its hardware and history.
    let receiver = both.receiver.clone();
    let heard = both.heard.clone();
    let glance = std::thread::spawn(move || {
        let watched = |heard: &Heard| heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Watched { on: true })).count();
        let before = watched(&heard);
        let until = Instant::now() + Duration::from_secs(5);
        while watched(&heard) == before && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        receiver.mirror.machine(json!({ "cpu_name": "Ryzen" }), 1000);
        receiver.mirror.samples(vec![sample(1_000), sample(2_000)]);
        receiver.mirror.history_done();
    });
    let (status, panel) = asked_as(&both, "GET", "/panel", b"", true);
    glance.join().unwrap();
    assert_eq!(status, 200);
    assert_eq!((panel["info"]["cpu_name"].as_str(), panel["interval_ms"].as_u64(), panel["samples"].as_array().map(Vec::len), panel["next"].as_u64()), (Some("Ryzen"), Some(1000), Some(2), Some(2)));
    let generation = panel["generation"].as_u64().unwrap();
    // What comes after: the history's last told again is not taken, a new one is.
    let receiver = both.receiver.clone();
    let later = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        receiver.mirror.samples(vec![sample(2_000), sample(3_000)]);
    });
    let (status, next) = asked_as(&both, "GET", &format!("/panel/next?generation={generation}&from=2"), b"", true);
    later.join().unwrap();
    assert_eq!((status, next["samples"].as_array().map(|samples| samples.iter().map(|sample| sample["t"].as_u64().unwrap()).collect::<Vec<_>>()), next["next"].as_u64()), (200, Some(vec![3_000]), Some(3)));
    // Nothing comes: an empty list, after a while.
    let began = Instant::now();
    let (_, none) = asked_as(&both, "GET", &format!("/panel/next?generation={generation}&from=3"), b"", true);
    assert!(began.elapsed() >= Duration::from_millis(1500) && none["samples"].as_array().is_some_and(Vec::is_empty));
    // Another generation: started again.
    assert_eq!(asked_as(&both, "GET", &format!("/panel/next?generation={}&from=3", generation + 1), b"", true), (409, json!({ "message": "start again" })));
    // Unasked: let go of, Glance told.
    both.receiver.mirror.quiet(&*both.heard);
    assert!(!both.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::Watched { on: false })), "asked lately");
}

/// The mirror keeps the last 300 s of samples by their times, numbered as they came, none older than the last.
#[test]
fn the_mirror_keeps_the_longest_chart() {
    let mirror = pcs::Mirror::default();
    let heard = Heard::default();
    mirror.quiet(&heard);
    assert!(heard.events.lock().unwrap().is_empty(), "not watched: nothing to let go of");
    // (Told while not watched: not kept.)
    mirror.samples(vec![sample(1)]);
    mirror.testing_watch();
    mirror.samples((0..400).map(|second| sample(second * 1000)).collect());
    mirror.samples(vec![sample(10_000)]);
    let (first, last, next) = mirror.testing_span();
    assert_eq!((first, last, next), (99_000, 399_000, 400));
}

/// Glance on `both`'s PC, as it answers being watched: its hardware and history told, then a sample every 100 ms
/// from `t` on while it is watched (till `stop`).
fn glance_answering(both: &Both, stop: Arc<std::sync::atomic::AtomicBool>) -> std::thread::JoinHandle<()> {
    let (receiver, heard) = (both.receiver.clone(), both.heard.clone());
    std::thread::spawn(move || {
        let mut told = 0;
        let mut t = 10_000;
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            let watched = heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Watched { on: true })).count();
            if watched > told {
                told = watched;
                receiver.mirror.machine(json!({ "cpu_name": "Ryzen" }), 100);
                receiver.mirror.samples(vec![sample(t)]);
                receiver.mirror.history_done();
            }
            t += 100;
            receiver.mirror.samples(vec![sample(t)]);
            std::thread::sleep(Duration::from_millis(100));
        }
    })
}

/// A PC viewing another paired with it is told its hardware, its samples as they come (their times moved to this
/// PC's clock: the same clock here), and that it is reached; removed on one side, both no longer have it paired.
#[test]
fn a_pc_views_another_and_a_removal_reaches_both() {
    let (a, b) = (both("view-a", None, Kept::default()), both("view-b", None, Kept::default()));
    let b_at = SocketAddr::new(b.device.address, b.device.port);
    let a_at = SocketAddr::new(a.device.address, a.device.port);
    a.kept.lock().unwrap().pair(&b.receiver.own.fingerprint, "Lab", &[b_at]);
    b.kept.lock().unwrap().pair(&a.receiver.own.fingerprint, "Study", &[a_at]);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let glance = glance_answering(&b, stop.clone());
    let views = pcs::Views::default();
    let pc = b.receiver.own.fingerprint.clone();
    views.view(&a.receiver, std::slice::from_ref(&pc));
    let machine = told_that(&a.heard, |event| match event { Event::Machine { pc: of, info, interval_ms } if *of == pc => Some((info["cpu_name"].clone(), *interval_ms)), _ => None });
    assert_eq!(machine, Some((json!("Ryzen"), 100)));
    assert!(told_that(&a.heard, |event| matches!(event, Event::Viewing { state: pcs::Viewing::Reached, .. }).then_some(())).is_some());
    // Samples keep coming, each once, in order.
    std::thread::sleep(Duration::from_millis(800));
    let times: Vec<u64> = a.heard.events.lock().unwrap().iter().filter_map(|event| match event { Event::Samples { samples, .. } => Some(samples.iter().map(|sample| sample["t"].as_u64().unwrap()).collect::<Vec<_>>()), _ => None }).flatten().collect();
    assert!(times.len() >= 4, "{times:?}");
    assert!(times.windows(2).all(|two| two[0] < two[1]), "{times:?}");
    views.view(&a.receiver, &[]);
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    glance.join().unwrap();
    // Said hello: reached, and may view.
    a.receiver.hello_all();
    assert_eq!(told_that(&a.heard, |event| match event { Event::Hello { pc: of, reached, view, .. } if *of == pc => Some((*reached, *view)), _ => None }), Some((true, true)));
    // Removed on A: B told, and no longer has A; A keeps nothing to tell, and its Glance is told its devices as it
    // removes the PC and again once the removal is told (whether the helper still runs for a PC changed with each:
    // Glance settles it, see `phone::follow_pcs`).
    let devices_told = |heard: &Heard| heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Devices { .. })).count();
    let before = devices_told(&a.heard);
    a.receiver.unpair(&pc);
    assert!(a.kept.lock().unwrap().paired.is_empty() && a.kept.lock().unwrap().unpaired.is_empty());
    assert!(b.kept.lock().unwrap().paired.is_empty());
    assert_eq!(devices_told(&a.heard) - before, 2);
}

/// A pairing kept on one side alone (the other removed it while it was away, and it was never told) goes once the
/// other answers its hello that it is not paired, but not within 90 s of pairing (the other may not have kept it yet).
/// A viewing stopped while its PC is being asked tells Glance nothing more as the answer comes (here, a connection
/// dropped): a viewing begun in its place is not undone by it.
#[test]
fn a_viewing_stopped_while_asking_tells_nothing_after() {
    let a = both("stopped-a", None, Kept::default());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let pc = "0011223344556677";
    a.kept.lock().unwrap().pair(pc, "Gone", &[listener.local_addr().unwrap()]);
    let views = pcs::Views::default();
    views.view(&a.receiver, &[pc.to_string()]);
    let (held, _) = listener.accept().unwrap();
    views.view(&a.receiver, &[]);
    let told_then = a.heard.events.lock().unwrap().len();
    drop(held);
    drop(listener);
    std::thread::sleep(Duration::from_millis(500));
    let after: Vec<String> = a.heard.events.lock().unwrap()[told_then..].iter().map(|event| format!("{event:?}")).collect();
    assert!(after.iter().all(|event| !event.contains("Viewing")), "{after:?}");
}

/// A PC removed while it could not be told, paired with again before it was: the removal let go of, not told, and the
/// pairing made since kept on both.
#[test]
fn a_removal_not_yet_told_leaves_a_pairing_made_since() {
    let (a, b) = (both("again-a", None, Kept::default()), both("again-b", None, Kept::default()));
    let b_at = SocketAddr::new(b.device.address, b.device.port);
    let a_at = SocketAddr::new(a.device.address, a.device.port);
    let pc = b.receiver.own.fingerprint.clone();
    a.kept.lock().unwrap().unpaired.push(Unpaired { fingerprint: pc.clone(), addresses: vec![b_at], at: seconds() });
    a.kept.lock().unwrap().pair(&pc, "Lab", &[b_at]);
    b.kept.lock().unwrap().pair(&a.receiver.own.fingerprint, "Study", &[a_at]);
    a.receiver.hello_all();
    assert!(a.kept.lock().unwrap().unpaired.is_empty());
    assert_eq!((a.kept.lock().unwrap().paired.len(), b.kept.lock().unwrap().paired.len()), (1, 1));
}

#[test]
fn a_pairing_kept_on_one_side_alone_goes() {
    let (a, b) = (both("alone-a", None, Kept::default()), both("alone-b", None, Kept::default()));
    let b_at = SocketAddr::new(b.device.address, b.device.port);
    a.kept.lock().unwrap().pair(&b.receiver.own.fingerprint, "Lab", &[b_at]);
    a.receiver.hello_all();
    assert_eq!(a.kept.lock().unwrap().paired.len(), 1, "paired just now: kept");
    a.kept.lock().unwrap().paired[0].since -= 120;
    a.receiver.hello_all();
    assert!(a.kept.lock().unwrap().paired.is_empty());
}
