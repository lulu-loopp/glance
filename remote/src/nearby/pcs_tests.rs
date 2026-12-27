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
    pairing_as(both, going, None)
}

/// The same, the sender telling it is the PC `machine` (see `pair::machine`).
fn pairing_as(both: &Both, going: Arc<pair::Going>, machine: Option<String>) -> (mpsc::Receiver<pair::State>, std::thread::JoinHandle<Option<pair::Reached>>) {
    let (said, states) = mpsc::channel();
    // (The sender's own certificate, read again where `both` made it.)
    let own = tls::Own::in_folder(&both.sender_folder).unwrap();
    let (fingerprint, at) = (both.receiver.own.fingerprint.clone(), SocketAddr::new(both.device.address, both.device.port));
    let pairing = std::thread::spawn(move || {
        let tell = |state: pair::State| {
            let _ = said.send(state);
        };
        let me = Info { alias: "Study".into(), fingerprint: own.fingerprint.clone(), port: Some(STUDY_PORT), addresses: vec![study_elsewhere()], machine, ..Info::default() };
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
        let (at, alias, machine) = asking.join().unwrap().expect("paired");
        assert_eq!((at.port(), alias.as_str()), (both.device.port, "Glance PC"));
        assert_eq!(machine, both.receiver.info.machine);
        let kept = both.kept.lock().unwrap().clone();
        assert_eq!(kept.paired.iter().map(|paired| (paired.fingerprint.clone(), paired.alias.clone(), paired.view_me, paired.files)).collect::<Vec<_>>(), [(both.sender.fingerprint.clone(), "Study".to_string(), true, true)]);
        assert_eq!(kept.paired[0].addresses, [SocketAddr::from(([127, 0, 0, 1], STUDY_PORT)), study_elsewhere()]);
        assert!(kept.trusted.is_empty());
        assert!(!both.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::PairUnasked { .. })));
    }
}

/// A PC paired again after Glance was installed anew on it (a certificate of its own anew, the same PC as it tells)
/// takes its pairing of before's place: listed once, its switches as they were, the certificate it was paired by
/// kept among those it was (and not told it is removed: nothing holds it). Another PC, or one paired before PCs told
/// which PC they are, is left as it is.
#[test]
fn a_pc_paired_again_after_glance_is_installed_anew_takes_its_pairings_place() {
    let both = both("pair-again", None, Kept::default());
    let (study, other) = (pair::machine_of("study"), pair::machine_of("other"));
    let (old, older, untold, another) = ("A".repeat(64), "B".repeat(64), "C".repeat(64), "D".repeat(64));
    {
        let mut kept = both.kept.lock().unwrap();
        kept.pair(&older, "Study", &[], Some(&study));
        kept.pair(&old, "Study", &[], Some(&study));
        kept.paired.iter_mut().find(|paired| paired.fingerprint == old).unwrap().view_me = false;
        kept.pair(&untold, "Study", &[], None);
        kept.pair(&another, "Lab", &[], Some(&other));
    }
    // (Paired anew with the PC it was paired with before: the older pairing went into the later one.)
    assert_eq!(both.kept.lock().unwrap().paired_with(&old).unwrap().was, [older.clone()]);
    let going = Arc::new(pair::Going::default());
    let (states, asking) = pairing_as(&both, going.clone(), Some(study.clone()));
    let pair::State::Code { .. } = next_state(&states) else { panic!("no digits") };
    let (id, from, _) = asked_to_pair(&both.heard).expect("asked");
    assert_eq!(from.machine.as_deref(), Some(study.as_str()));
    both.receiver.pairings.answered(&id, true);
    going.confirm();
    asking.join().unwrap().expect("paired");
    let kept = both.kept.lock().unwrap().clone();
    let listed: Vec<(&str, Option<&str>)> = kept.paired.iter().map(|paired| (paired.fingerprint.as_str(), paired.machine.as_deref())).collect();
    assert_eq!(listed, [(untold.as_str(), None), (another.as_str(), Some(other.as_str())), (both.sender.fingerprint.as_str(), Some(study.as_str()))]);
    let again = kept.paired_with(&both.sender.fingerprint).unwrap();
    assert_eq!(again.was, [older, old]);
    assert!(!again.view_me);
    assert!(kept.unpaired.is_empty());
}

/// A PC trusted as a device before it was paired, by the certificate it had then: paired anew by another, neither is
/// trusted, and so for one kept so by an earlier version. A device that is no paired PC's stays trusted.
#[test]
fn no_certificate_a_paired_pc_had_is_trusted() {
    let machine = pair::machine_of("study");
    let (old, new, fold) = ("A".repeat(64), "B".repeat(64), "F".repeat(64));
    let from = |fingerprint: &str| Sender { alias: "Study".into(), model: None, kind: None, fingerprint: fingerprint.into(), verified: true, address: IpAddr::from([127, 0, 0, 1]), glance: true };
    let trusted = |kept: &Kept| kept.trusted.iter().map(|trusted| trusted.fingerprint.clone()).collect::<Vec<_>>();
    let mut kept = Kept::default();
    kept.trust(&from(&fold));
    kept.pair(&old, "Study", &[], Some(&machine));
    // (As versions to 0.5.10 kept it as it sent.)
    kept.trusted.push(Trusted { fingerprint: old.to_ascii_lowercase(), ..Trusted::default() });
    let earlier = kept.clone();
    kept.pair(&new, "Study", &[], Some(&machine));
    assert_eq!((trusted(&kept), kept.trusts(&from(&old)), kept.trusts(&from(&new))), (vec![fold.clone()], false, true));
    // Paired anew by an earlier version, what it left is let go of too.
    let mut left = kept;
    left.trusted = earlier.trusted;
    assert!(left.trusts(&from(&old)));
    assert!(left.trust_none_paired() && !left.trust_none_paired());
    assert_eq!((trusted(&left), left.trusts(&from(&old))), (vec![fold], false));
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

/// Whether a paired PC's files are taken without asking is its switch's to say alone: sent once with it on, it is asked
/// about once it is off, as is one an earlier version kept among the devices trusted. The box ticked as it is asked about
/// turns the switch on. Removed, it is asked about as any device is, however it was kept before.
#[test]
fn a_paired_pcs_files_are_taken_by_its_switch_alone() {
    let both = both("pcs-files-switch", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let paths = files("pcs-files-switch", &[("a.txt", b"a")]);
    let asked = || {
        let before = both.heard.asked.lock().unwrap().len();
        assert_eq!(sent(&both, &paths).last(), Some(&send::State::Sent));
        both.heard.asked.lock().unwrap().len() > before
    };
    let switch = |on: bool| both.kept.lock().unwrap().paired[0].files = on;
    let pc = &both.sender.fingerprint;
    both.kept.lock().unwrap().pair(pc, "Study", &[], None);
    assert!(!asked(), "its switch is on");
    assert!(both.kept.lock().unwrap().trusted.is_empty(), "taken by its switch, not trusted beside it");
    switch(false);
    assert!(asked(), "its switch is off");
    // As a released version kept it: among the devices trusted too.
    both.kept.lock().unwrap().trusted.push(super::Trusted { fingerprint: pc.clone(), ..Default::default() });
    assert!(asked(), "its switch is off still");
    // The box ticked, as `prepare` keeps it.
    let sender = both.heard.asked.lock().unwrap()[0].from.clone();
    (both.receiver.keep)(&|kept: &mut Kept| kept.trust(&sender));
    assert!(both.kept.lock().unwrap().paired[0].files, "the box is its switch");
    assert!(!asked());
    // Removed by it (`/pair/forget`): nothing of its trust is left.
    assert_eq!(asked_as(&both, "POST", "/pair/forget", b"{}", true).0, 200);
    assert!(both.kept.lock().unwrap().trusted.is_empty());
    assert!(asked(), "no longer paired");
    // Removed here.
    both.kept.lock().unwrap().pair(pc, "Study", &[], None);
    both.kept.lock().unwrap().trusted.push(super::Trusted { fingerprint: pc.clone(), ..Default::default() });
    both.receiver.unpair(pc);
    assert!(both.kept.lock().unwrap().trusted.is_empty());
    assert!(asked(), "removed here");
}

/// The readings are for paired PCs alone: a certificate not paired is told so, one paired that may not view this PC
/// is told its hello (that it may not, and no loads) but none of the readings.
#[test]
fn readings_are_asked_only_by_a_pc_paired_that_may_view() {
    let both = both("pcs-who", None, Kept::default());
    assert_eq!(asked_as(&both, "GET", "/hello", b"", true), (403, json!({ "message": "not paired" })));
    assert_eq!(asked_as(&both, "GET", "/panel", b"", false), (403, json!({ "message": "not paired" })));
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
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
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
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

/// A PC viewing is answered while that it views is being written, which is done once at a time however long the disk takes.
#[test]
fn a_pc_viewing_does_not_wait_for_what_is_written_of_it() {
    let both = both("viewed-slowly", None, Kept::default());
    let own = tls::Own::in_folder(&both.sender_folder).unwrap();
    let across = Arc::new(across::Across::in_folder(&both.sender_folder, own.identity()));
    let kept = Arc::new(Mutex::new(Kept::default()));
    kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let paired = kept.lock().unwrap().paired[0].clone();
    let (writes, writing) = std::sync::mpsc::channel();
    let (goes_on, waits) = std::sync::mpsc::channel::<()>();
    let (waits, keeping) = (Mutex::new(waits), kept.clone());
    let receiver = Receiver::new(own, across, both.receiver.info.clone(), both.receiver.inbox.clone(), both.heard.clone(), Kept::default, move |change| {
        writes.send(()).unwrap();
        waits.lock().unwrap().recv().unwrap();
        change(&mut keeping.lock().unwrap());
    })
    .unwrap();
    receiver.viewed_by(&paired);
    receiver.viewed_by(&paired);
    writing.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(kept.lock().unwrap().paired[0].viewed, 0);
    goes_on.send(()).unwrap();
    till(|| kept.lock().unwrap().paired[0].viewed > 0 && receiver.viewing.lock().unwrap().is_empty());
    assert!(writing.try_recv().is_err(), "written once");
    // Once it is written, a later one is again.
    receiver.viewed_by(&paired);
    writing.recv_timeout(Duration::from_secs(10)).unwrap();
    goes_on.send(()).unwrap();
}

/// A PC viewed tells the folders its Glance told with its first answer, and again with a later one only where they
/// changed since the revision the viewer has.
#[test]
fn a_pc_viewed_tells_its_folders_where_they_changed() {
    let both = both("pcs-folders", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let receiver = both.receiver.clone();
    let heard = both.heard.clone();
    let folders = json!([{ "path": r"D:\Projects", "name": "Projects", "held": null, "away": false, "days": [] }]);
    let told = folders.clone();
    let glance = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(5);
        while !heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::Watched { on: true })) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        receiver.mirror.machine(json!({ "cpu_name": "Ryzen" }), 1000);
        receiver.mirror.samples(vec![sample(1_000)]);
        receiver.mirror.folders(told);
        receiver.mirror.history_done();
    });
    let (status, panel) = asked_as(&both, "GET", "/panel", b"", true);
    glance.join().unwrap();
    assert_eq!((status, &panel["folders"], panel["folders_revision"].as_u64()), (200, &folders, Some(1)));
    let generation = panel["generation"].as_u64().unwrap();
    let next = |known: &str| {
        both.receiver.mirror.samples(vec![sample(2_000 + 1_000 * both.receiver.mirror.testing_span().2)]);
        let (_, next) = asked_as(&both, "GET", &format!("/panel/next?generation={generation}&from={}{known}", both.receiver.mirror.testing_span().2 - 1), b"", true);
        next
    };
    // Known already: not told again. Told alike: no other revision.
    both.receiver.mirror.folders(folders.clone());
    let same = next("&folders=1");
    assert_eq!((same.get("folders"), same["folders_revision"].as_u64()), (None, Some(1)));
    // Changed, or asked without the revision known: told.
    let changed = json!([]);
    both.receiver.mirror.folders(changed.clone());
    let more = next("&folders=1");
    assert_eq!((&more["folders"], more["folders_revision"].as_u64()), (&changed, Some(2)));
    assert_eq!(next("")["folders"], changed);
}

/// This PC's clock set back while it is viewed, or within the history Glance tells: its samples go on being told, those
/// before them moved back with the clock.
#[test]
fn the_mirror_goes_on_as_the_clock_is_set_back() {
    let mirror = pcs::Mirror::default();
    mirror.testing_watch();
    mirror.machine(json!({ "cpu_name": "Ryzen" }), 1000);
    let now = pcs::now_ms();
    mirror.samples(vec![sample(now + 599_000), sample(now + 600_000), sample(now - 2_000)]);
    assert_eq!(mirror.testing_span(), (now - 4_000, now - 2_000, 3));
    mirror.samples(vec![sample(now - 1_000), sample(now - 1_000)]);
    assert_eq!(mirror.testing_span(), (now - 4_000, now - 1_000, 4));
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
    a.kept.lock().unwrap().pair(&b.receiver.own.fingerprint, "Lab", &[b_at], None);
    b.kept.lock().unwrap().pair(&a.receiver.own.fingerprint, "Study", &[a_at], None);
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
    // (Paired before it told which PC it is: known so from its hello on, see `Kept::pair`.)
    assert_eq!(a.kept.lock().unwrap().paired_with(&pc).unwrap().machine, b.receiver.info.machine);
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

/// A PC removed is being told so (one of its addresses takes the connection and says nothing) as it is paired with
/// anew: the telling ends there, and both keep the pairing, whichever of the two began it.
#[test]
fn a_pairing_made_anew_stops_a_removal_being_told() {
    for asked_by_the_remover in [true, false] {
        let (a, b) = paired_pair(&format!("anew-{asked_by_the_remover}"));
        let (a, b) = (Arc::new(a), Arc::new(b));
        let (a_id, b_id) = (a.receiver.own.fingerprint.clone(), b.receiver.own.fingerprint.clone());
        let silent = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let b_at = SocketAddr::new(b.device.address, b.device.port);
        a.kept.lock().unwrap().paired[0].addresses = vec![silent.local_addr().unwrap(), b_at];
        let removing = std::thread::spawn({
            let (a, b_id) = (a.clone(), b_id.clone());
            move || a.receiver.unpair(&b_id)
        });
        let (held, _) = silent.accept().unwrap();
        // (Found nearby by the one that asks.)
        let (asker, other, other_id) = if asked_by_the_remover { (&a, &b, &b_id) } else { (&b, &a, &a_id) };
        asker.receiver.heard(&Info { port: Some(other.device.port), ..other.receiver.me() }, other.device.address, Some(other_id));
        let going = Arc::new(pair::Going::default());
        let asking = std::thread::spawn({
            let (asker, going, other_id) = (asker.clone(), going.clone(), other_id.clone());
            move || asker.receiver.pair_with(&other_id, &going, &|_| {})
        });
        let (id, ..) = asked_to_pair(&other.heard).expect("asked");
        other.receiver.pairings.answered(&id, true);
        going.confirm();
        assert!(asking.join().unwrap(), "paired");
        removing.join().unwrap();
        drop(held);
        a.receiver.hello_all();
        let (kept, others) = (a.kept.lock().unwrap().clone(), b.kept.lock().unwrap().clone());
        assert_eq!((kept.paired_with(&b_id).is_some(), others.paired_with(&a_id).is_some(), kept.unpaired.len()), (true, true, 0), "asked by the remover: {asked_by_the_remover}");
    }
}

/// A pairing that comes to nothing leaves the removal before it to be told.
#[test]
fn a_pairing_declined_leaves_the_removal_to_be_told() {
    let (a, b) = paired_pair("anew-declined");
    let pc = b.receiver.own.fingerprint.clone();
    let turn = a.receiver.pairings.turns.pairing(&pc);
    a.receiver.unpair(&pc);
    assert_eq!((a.kept.lock().unwrap().unpaired.len(), b.kept.lock().unwrap().paired.len()), (1, 1), "not told while they pair");
    drop(turn);
    a.receiver.hello_all();
    assert_eq!((a.kept.lock().unwrap().unpaired.len(), b.kept.lock().unwrap().paired.len()), (0, 0));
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
    a.kept.lock().unwrap().pair(pc, "Gone", &[listener.local_addr().unwrap()], None);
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
    a.kept.lock().unwrap().unpaired.push(Unpaired { fingerprint: pc.clone(), addresses: vec![b_at], at: seconds(), ..Unpaired::default() });
    a.kept.lock().unwrap().pair(&pc, "Lab", &[b_at], None);
    b.kept.lock().unwrap().pair(&a.receiver.own.fingerprint, "Study", &[a_at], None);
    a.receiver.hello_all();
    assert!(a.kept.lock().unwrap().unpaired.is_empty());
    assert_eq!((a.kept.lock().unwrap().paired.len(), b.kept.lock().unwrap().paired.len()), (1, 1));
}

#[test]
fn a_pairing_kept_on_one_side_alone_goes() {
    let (a, b) = (both("alone-a", None, Kept::default()), both("alone-b", None, Kept::default()));
    let b_at = SocketAddr::new(b.device.address, b.device.port);
    a.kept.lock().unwrap().pair(&b.receiver.own.fingerprint, "Lab", &[b_at], None);
    a.receiver.hello_all();
    assert_eq!(a.kept.lock().unwrap().paired.len(), 1, "paired just now: kept");
    a.kept.lock().unwrap().paired[0].since -= 120;
    a.receiver.hello_all();
    assert!(a.kept.lock().unwrap().paired.is_empty());
}

// ---- Step 2: what a paired PC may read of this one's files ----

/// A folder of its own for a test, outside AppData (where the temporary folder is, which is not served).
fn served_folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("pcs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// A request of `both`'s receiver for a file fetched (`GET /fetch/file`), presenting the sender's certificate: the
/// stream its answer comes by, after its head (read), and the head.
fn fetching(both: &Both, path: &Path) -> (rustls::StreamOwned<rustls::ClientConnection, TcpStream>, http::Head) {
    let config = both.sender.client(&both.receiver.own.fingerprint).unwrap();
    let socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, both.device.port)).unwrap();
    let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(both.device.address.into())).unwrap();
    let mut stream = rustls::StreamOwned::new(tls, socket);
    let asked = format!("{}/fetch/file?path={}", pair::API, http::escaped(&path.to_string_lossy()));
    http::ask(&mut stream, "GET", &asked, "127.0.0.1", 0, true).unwrap();
    stream.flush().unwrap();
    let head = http::head(&mut stream, true).unwrap().unwrap();
    (stream, head)
}

/// What a paired PC reads of files is for paired PCs that may view this one alone: a certificate not paired is told
/// so, one paired that may not view is not allowed, whatever it asks.
#[test]
fn files_are_asked_only_by_a_pc_paired_that_may_view() {
    let both = both("pcs-files-who", None, Kept::default());
    let folder = served_folder("who");
    std::fs::write(folder.join("a.txt"), b"a").unwrap();
    let path = folder.join("a.txt").to_string_lossy().into_owned();
    let asks = [("POST", "/search", json!({ "typed": "a", "most": 3 })), ("POST", "/look", json!({ "path": path, "side": 400 })), ("POST", "/fetch/list", json!({ "path": path })), ("POST", "/disk", json!({ "root": null }))];
    for (method, route, body) in &asks {
        assert_eq!(asked_as(&both, method, route, body.to_string().as_bytes(), true), (403, json!({ "message": "not paired" })), "{route}");
    }
    assert_eq!(fetching(&both, &folder.join("a.txt")).1.status, 403);
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    both.kept.lock().unwrap().paired[0].view_me = false;
    for (method, route, body) in &asks {
        assert_eq!(asked_as(&both, method, route, body.to_string().as_bytes(), true), (403, json!({ "message": "not allowed" })), "{route}");
    }
    assert_eq!(fetching(&both, &folder.join("a.txt")).1.status, 403);
    assert!(both.heard.questions.lock().unwrap().is_empty(), "Glance is asked nothing for them");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A search is Glance's to answer, asked as it was understood (else 400), its hits in the places not served left out;
/// no reply in time is late, no Glance not running, an elevated Glance refused.
#[test]
fn a_search_is_answered_by_glance_without_what_is_not_served() {
    let both = both("pcs-search", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let folder = served_folder("search");
    let shown = folder.join("report.docx").to_string_lossy().into_owned();
    let hidden = format!(r"{}\dev.weiyi.glance.remote\config.json", std::env::var("APPDATA").unwrap());
    let hit = |path: &str| json!({ "path": path, "name": "x", "folder": false, "marks": [], "rank": 1.0, "size": 1, "written": 0 });
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "hits": [hit(&hidden), hit(&shown)], "total": 2, "folders": 0 })));
    let asked = json!({ "typed": "report", "only": "files", "kinds": ["docx"], "order": { "by": "written", "reversed": true }, "most": 3 });
    let (status, answer) = asked_as(&both, "POST", "/search", asked.to_string().as_bytes(), true);
    assert_eq!((status, answer["hits"].as_array().unwrap().len(), answer["hits"][0]["path"].as_str()), (200, 1, Some(shown.as_str())));
    assert_eq!(both.heard.questions.lock().unwrap()[0], json!({ "search": asked }));
    for wrong in [
        json!({ "typed": " ", "most": 3 }),
        json!({ "typed": "a", "most": 0 }),
        json!({ "typed": "a", "most": 61 }),
        json!({ "typed": "a", "only": "drives", "most": 3 }),
        json!({ "typed": "a", "order": { "by": "colour" }, "most": 3 }),
        json!({ "typed": "a".repeat(1001), "most": 3 }),
    ] {
        assert_eq!(asked_as(&both, "POST", "/search", wrong.to_string().as_bytes(), true).0, 400, "{wrong}");
    }
    let ask = || asked_as(&both, "POST", "/search", asked.to_string().as_bytes(), true);
    *both.heard.reply.lock().unwrap() = Some(Err(Unreplied::Late));
    assert_eq!(ask(), (503, json!({ "message": "late" })));
    *both.heard.reply.lock().unwrap() = None;
    assert_eq!(ask(), (503, json!({ "message": "not running" })));
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "refused": "elevated" })));
    assert_eq!(ask(), (403, json!({ "message": "elevated" })));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A folder is fetched by its listing (its own name first, the files' sizes and times, what was skipped), then each of
/// its files by its path, its bytes with their length and time; a path not served is refused before Glance is asked.
#[test]
fn a_folder_is_fetched_by_its_listing_then_its_files() {
    let both = both("pcs-fetch", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let folder = served_folder("fetch");
    let trip = folder.join("trip");
    std::fs::create_dir_all(trip.join("day 2")).unwrap();
    std::fs::write(trip.join("a.jpg"), b"aaaa").unwrap();
    std::fs::write(trip.join("day 2").join("b.jpg"), b"bb").unwrap();
    let (status, listing) = asked_as(&both, "POST", "/fetch/list", json!({ "path": trip }).to_string().as_bytes(), true);
    assert_eq!((status, listing["root"].as_str(), listing["total"].as_u64(), listing["skipped"].as_u64()), (200, Some("trip"), Some(6), Some(0)));
    let names: Vec<&str> = listing["files"].as_array().unwrap().iter().map(|file| file["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["trip/a.jpg", "trip/day 2/b.jpg"]);

    let (mut stream, mut head) = fetching(&both, &trip.join("day 2").join("b.jpg"));
    assert_eq!((head.status, head.header("glance-written").and_then(|written| written.parse::<u64>().ok())), (200, listing["files"][1]["written"].as_u64()));
    assert_eq!(http::Body::of(&mut head, &mut stream, true).unwrap().whole(1 << 20).unwrap(), b"bb");
    assert_eq!(fetching(&both, &trip.join("gone.jpg")).1.status, 404);
    assert_eq!(fetching(&both, &trip).1.status, 403);

    let key = PathBuf::from(std::env::var("APPDATA").unwrap()).join("dev.weiyi.glance.remote").join("nearby-key.der");
    assert_eq!(fetching(&both, &key).1.status, 400);
    assert_eq!(asked_as(&both, "POST", "/look", json!({ "path": key, "side": 400 }).to_string().as_bytes(), true).0, 400);
    assert_eq!(asked_as(&both, "POST", "/look", json!({ "path": trip.join("a.jpg"), "side": 0 }).to_string().as_bytes(), true).0, 400);
    assert!(both.heard.questions.lock().unwrap().is_empty());
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "name": "a.jpg", "size": 4, "picture": null })));
    assert_eq!(asked_as(&both, "POST", "/look", json!({ "path": trip.join("a.jpg"), "side": 400 }).to_string().as_bytes(), true).0, 200);
    assert_eq!(both.heard.questions.lock().unwrap()[0], json!({ "look": { "path": trip.join("a.jpg"), "side": 400 } }));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A file being fetched stops coming once the PC fetching it may no longer view this one: its answer ends short.
#[test]
fn a_file_stops_coming_once_its_pc_may_not_view() {
    let both = both("pcs-revoked", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let folder = served_folder("revoked");
    let large = folder.join("large.bin");
    std::fs::write(&large, vec![7u8; 24 << 20]).unwrap();
    let (mut stream, mut head) = fetching(&both, &large);
    assert_eq!(head.status, 200);
    let mut body = http::Body::of(&mut head, &mut stream, true).unwrap();
    let mut first = [0u8; 1];
    body.read_exact(&mut first).unwrap();
    both.kept.lock().unwrap().paired[0].view_me = false;
    let mut came = 1u64;
    let mut chunk = vec![0u8; 1 << 16];
    while let Ok(read) = body.read(&mut chunk) {
        if read == 0 {
            break;
        }
        came += read as u64;
    }
    assert!(came < 24 << 20, "{came} bytes came");
    drop(body);
    std::fs::remove_dir_all(&folder).unwrap();
}

// ---- Step 2: this PC asking a paired PC's files ----

/// A and B, each paired with the other.
fn paired_pair(name: &str) -> (Both, Both) {
    let (a, b) = (both(&format!("{name}-a"), None, Kept::default()), both(&format!("{name}-b"), None, Kept::default()));
    let b_at = SocketAddr::new(b.device.address, b.device.port);
    let a_at = SocketAddr::new(a.device.address, a.device.port);
    a.kept.lock().unwrap().pair(&b.receiver.own.fingerprint, "Lab", &[b_at], None);
    b.kept.lock().unwrap().pair(&a.receiver.own.fingerprint, "Study", &[a_at], None);
    (a, b)
}

/// The files in `inbox` (none of them being written).
fn inbox_files(inbox: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(inbox).into_iter().flatten().flatten().filter(|entry| entry.path().is_file()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// A search asked of paired PCs tells what each found, and why one did not answer: one not reached at all, one whose
/// Glance is not running, one whose file index is off.
#[test]
fn a_search_of_paired_pcs_tells_what_each_found_or_why_not() {
    let (a, b) = paired_pair("seek-found");
    let hit = json!({ "path": r"D:\Work\report.docx", "name": "report.docx", "folder": false, "marks": [], "rank": 1.0, "size": 10, "written": 5 });
    *b.heard.reply.lock().unwrap() = Some(Ok(json!({ "hits": [hit], "total": 1, "folders": 0 })));
    let searches = Arc::new(seek::Searches::default());
    let (pc, nowhere) = (b.receiver.own.fingerprint.clone(), "AB".repeat(32));
    let search = json!({ "typed": "report", "most": 3 });
    searches.search(&a.receiver, 1, &[pc.clone(), nowhere.clone()], search.clone());
    let found = told_that(&a.heard, |event| match event { Event::Found { job: 1, pc: of, hits, total, .. } if *of == pc => Some((hits.clone(), *total)), _ => None });
    assert_eq!(found, Some((vec![hit], 1)));
    assert_eq!(b.heard.questions.lock().unwrap()[0], json!({ "search": { "typed": "report", "only": null, "kinds": null, "order": { "by": "match", "reversed": false }, "most": 3 } }));
    let why = |heard: &Heard, job: u64, of: &str| told_that(heard, |event| match event { Event::Unsearched { job: told, pc, why } if *told == job && pc == of => Some(why.clone()), _ => None });
    assert_eq!(why(&a.heard, 1, &nowhere).as_deref(), Some("not_reached"));
    *b.heard.reply.lock().unwrap() = None;
    searches.search(&a.receiver, 2, std::slice::from_ref(&pc), search.clone());
    assert_eq!(why(&a.heard, 2, &pc).as_deref(), Some("not_running"));
    *b.heard.reply.lock().unwrap() = Some(Ok(json!({ "refused": "index off" })));
    searches.search(&a.receiver, 3, std::slice::from_ref(&pc), search);
    assert_eq!(why(&a.heard, 3, &pc).as_deref(), Some("index_off"));
}

/// A PC that takes the connection and never answers is given up 1.5 s after it was asked, everything included; a
/// newer search breaks off the older one at once, which is told nothing after.
#[test]
fn a_search_is_given_up_in_time_and_a_newer_one_replaces_it() {
    let (a, _) = paired_pair("seek-late");
    let silent = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let silent_at = silent.local_addr().unwrap();
    let pc = "CD".repeat(32);
    a.kept.lock().unwrap().pair(&pc, "Silent", &[silent_at], None);
    let searches = Arc::new(seek::Searches::default());
    let search = json!({ "typed": "a", "most": 3 });
    searches.search(&a.receiver, 1, std::slice::from_ref(&pc), search.clone());
    std::thread::sleep(Duration::from_millis(300));
    let asked = Instant::now();
    searches.search(&a.receiver, 2, std::slice::from_ref(&pc), search);
    let late = told_that(&a.heard, |event| match event { Event::Unsearched { job: 2, why, .. } => Some(why.clone()), _ => None });
    let took = asked.elapsed();
    assert_eq!(late.as_deref(), Some("late"));
    assert!(took >= Duration::from_millis(1400) && took < Duration::from_millis(2500), "{took:?}");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!a.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::Unsearched { job: 1, .. } | Event::Found { job: 1, .. })));
    drop(silent);
}

/// A search broken off while its answer is waited for (a newer one asked as the PC's Glance still looks) ends at once:
/// the newer one goes to that PC and is answered.
#[test]
fn a_search_broken_off_while_its_answer_is_awaited_lets_the_newer_go() {
    let (a, b) = paired_pair("seek-awaited");
    *b.heard.reply.lock().unwrap() = Some(Ok(json!({ "hits": [], "total": 0, "folders": 0 })));
    *b.heard.replies_in.lock().unwrap() = Duration::from_millis(700);
    let searches = Arc::new(seek::Searches::default());
    let pc = b.receiver.own.fingerprint.clone();
    let search = json!({ "typed": "a", "most": 3 });
    searches.search(&a.receiver, 1, std::slice::from_ref(&pc), search.clone());
    // (Its answer awaited by then: the connection made, the question with b's Glance.)
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(b.heard.questions.lock().unwrap().len(), 1);
    searches.search(&a.receiver, 2, std::slice::from_ref(&pc), search);
    let found = told_that(&a.heard, |event| matches!(event, Event::Found { job: 2, .. }).then_some(()));
    assert!(found.is_some(), "the newer search was answered: {:?}", a.heard.events.lock().unwrap().len());
    assert_eq!(b.heard.questions.lock().unwrap().len(), 2);
}

/// A folder fetched is listed, then, once Glance says it goes, written whole into the inbox with a receipt that says
/// which fetch it was and names each file by its place in the folder; the room it took is let go of.
#[test]
fn a_folder_is_fetched_whole_into_the_inbox_with_its_receipt() {
    let (a, b) = paired_pair("seek-fetch");
    let folder = served_folder("seek-fetch");
    let trip = folder.join("trip");
    std::fs::create_dir_all(trip.join("day 2")).unwrap();
    std::fs::write(trip.join("a.jpg"), b"aaaa").unwrap();
    std::fs::write(trip.join("day 2").join("b.jpg"), b"bb").unwrap();
    let fetches = Arc::new(seek::Fetches::default());
    let pc = b.receiver.own.fingerprint.clone();
    fetches.fetch(&a.receiver, 7, pc.clone(), trip.to_string_lossy().into_owned());
    let listed = told_that(&a.heard, |event| match event { Event::Listed { job: 7, total, files, skipped } => Some((*total, *files, *skipped)), _ => None });
    assert_eq!(listed, Some((6, 2, 0)));
    assert!(inbox_files(&a.receiver.inbox).is_empty(), "nothing is fetched before it goes");
    fetches.decide(7, true);
    let session = told_that(&a.heard, |event| match event { Event::Fetched { job: 7, session } => Some(session.clone()), _ => None }).expect("fetched");
    let receipt: Receipt = serde_json::from_slice(&std::fs::read(a.receiver.receipts.join(format!("{session}.json"))).unwrap()).unwrap();
    assert_eq!(receipt.fetched, Some(Fetched { job: 7, pc: pc.clone() }));
    assert_eq!((receipt.from.alias.as_str(), receipt.from.fingerprint.as_str()), ("Lab", pc.as_str()));
    let mut came: Vec<(String, Vec<u8>)> = receipt.files.iter().map(|file| (file.name.clone(), std::fs::read(a.receiver.inbox.join(&file.file)).unwrap())).collect();
    came.sort();
    assert_eq!(came, [("trip/a.jpg".to_string(), b"aaaa".to_vec()), ("trip/day 2/b.jpg".to_string(), b"bb".to_vec())]);
    assert_eq!(a.receiver.room.taken(), 0);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A fetch keeps nothing where it does not come whole: stopped once listed, a file changed since it was listed, a
/// file not there, a place not served.
#[test]
fn a_fetch_not_come_whole_keeps_nothing() {
    let (a, b) = paired_pair("seek-short");
    let folder = served_folder("seek-short");
    std::fs::write(folder.join("a.bin"), b"aaaa").unwrap();
    std::fs::write(folder.join("b.bin"), b"bb").unwrap();
    let fetches = Arc::new(seek::Fetches::default());
    let pc = b.receiver.own.fingerprint.clone();
    let unfetched = |job: u64| told_that(&a.heard, |event| match event { Event::Unfetched { job: told, why } if *told == job => Some(*why), _ => None });
    let listed = |job: u64| told_that(&a.heard, |event| matches!(event, Event::Listed { job: told, .. } if *told == job).then_some(()));
    // Stopped once listed.
    fetches.fetch(&a.receiver, 1, pc.clone(), folder.to_string_lossy().into_owned());
    assert!(listed(1).is_some());
    fetches.decide(1, false);
    assert_eq!(unfetched(1), Some(seek::Unfetched::Stopped));
    // A file changed since it was listed: the one fetched before it gone too.
    fetches.fetch(&a.receiver, 2, pc.clone(), folder.to_string_lossy().into_owned());
    assert!(listed(2).is_some());
    std::fs::write(folder.join("b.bin"), b"bbb").unwrap();
    fetches.decide(2, true);
    assert_eq!(unfetched(2), Some(seek::Unfetched::Changed));
    // Not there, not served.
    fetches.fetch(&a.receiver, 3, pc.clone(), folder.join("gone.bin").to_string_lossy().into_owned());
    assert_eq!(unfetched(3), Some(seek::Unfetched::NotThere));
    let key = PathBuf::from(std::env::var("APPDATA").unwrap()).join("dev.weiyi.glance.remote").join("nearby-key.der");
    fetches.fetch(&a.receiver, 4, pc, key.to_string_lossy().into_owned());
    assert_eq!(unfetched(4), Some(seek::Unfetched::CannotBeRead));
    assert!(inbox_files(&a.receiver.inbox).is_empty(), "{:?}", inbox_files(&a.receiver.inbox));
    assert!(inbox_files(&a.receiver.receipts).is_empty());
    assert_eq!(a.receiver.room.taken(), 0);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// What a helper wrote into the inbox that no receipt names (a receiving or a fetch cut off) is gone as one starts
/// again; what a receipt names stays.
#[test]
fn what_no_receipt_names_is_gone_at_start() {
    let both = both("seek-orphans", None, Kept::default());
    let inbox = both.receiver.inbox.clone();
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(inbox.join("kept.jpg"), b"k").unwrap();
    std::fs::write(inbox.join("orphan.jpg"), b"o").unwrap();
    std::fs::write(inbox.join("half.part"), b"h").unwrap();
    let from = Sender { alias: "Lab".into(), model: None, kind: None, fingerprint: "EF".repeat(32), verified: true, address: IpAddr::from([127, 0, 0, 1]), glance: true };
    let came = Came { file: "kept.jpg".into(), name: "kept.jpg".into(), size: 1, kind: "image/jpeg".into() };
    Receipt { session: "s1".into(), from, files: vec![came], words: Vec::new(), at: 0, fetched: None }.write(&both.receiver.receipts).unwrap();
    let info = Info { alias: "Glance PC".into(), ..Info::default() };
    let told: Arc<dyn Told> = both.heard.clone();
    let own = tls::Own::in_folder(&both.sender_folder).unwrap();
    let across = Arc::new(across::Across::in_folder(&both.sender_folder, own.identity()));
    let _again = Receiver::new(own, across, info, inbox.clone(), told, Kept::default, |_| {}).unwrap();
    assert_eq!(inbox_files(&inbox), ["kept.jpg"]);
}

/// Room taken is let go of as what it was taken for is written, and whole as it ends.
#[test]
fn room_taken_is_let_go_of_as_it_is_written() {
    let both = both("seek-room", None, Kept::default());
    let room = Room::default();
    let mut taken = room.take(&both.receiver.inbox, 10).unwrap();
    let other = room.take(&both.receiver.inbox, 5).unwrap();
    assert_eq!(room.taken(), 15);
    taken.left(4);
    assert_eq!(room.taken(), 9);
    drop(taken);
    assert_eq!(room.taken(), 5);
    drop(other);
    assert_eq!(room.taken(), 0);
    assert!(room.take(&both.receiver.inbox, u64::MAX / 2).is_none(), "beyond the drive");
}

/// A look is asked of Glance by where its path really leads, never by a link on the way: one leading into a place not
/// served is refused before Glance is asked.
#[test]
fn a_look_is_asked_by_where_its_path_really_leads() {
    let both = both("pcs-look-real", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let folder = served_folder("look-real");
    std::fs::create_dir_all(folder.join("real")).unwrap();
    std::fs::write(folder.join("real").join("a.txt"), b"a").unwrap();
    let junction = |link: &Path, to: &Path| assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(to).output().unwrap().status.success());
    junction(&folder.join("link"), &folder.join("real"));
    let app_data = PathBuf::from(std::env::var("APPDATA").unwrap());
    // (Taken away however the test ends: left behind, whatever clears the folder may go through it into the user's own.)
    struct Unlinked(std::path::PathBuf);
    impl Drop for Unlinked {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let secret = Unlinked(folder.join("secret"));
    junction(&secret.0, &app_data);
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "name": "a.txt", "size": 1, "picture": null })));
    let look = |path: PathBuf| asked_as(&both, "POST", "/look", json!({ "path": path, "side": 400 }).to_string().as_bytes(), true);
    assert_eq!(look(folder.join("link").join("a.txt")).0, 200);
    assert_eq!(both.heard.questions.lock().unwrap()[0]["look"]["path"].as_str().map(str::to_lowercase), Some(folder.join("real").join("a.txt").to_string_lossy().to_lowercase()));
    let inside = std::fs::read_dir(&app_data).unwrap().flatten().next().unwrap().file_name();
    assert_eq!(look(folder.join("secret").join(&inside)), (403, json!({ "message": "cannot be read" })));
    assert_eq!(look(folder.join("secret")), (403, json!({ "message": "cannot be read" })));
    assert_eq!(both.heard.questions.lock().unwrap().len(), 1);
    std::fs::remove_dir(folder.join("link")).unwrap();
    drop(secret);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A disk ask is Glance's to answer, asked as it was understood (else 400): its drives alone, or a folder of a drive;
/// one too large is 413, an elevated Glance refused.
#[test]
fn a_disk_ask_is_answered_by_glance_as_it_was_understood() {
    let both = both("pcs-disk", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let answer = json!({ "drives": [], "state": "same", "stamp": "a".repeat(64) });
    *both.heard.reply.lock().unwrap() = Some(Ok(answer.clone()));
    let asked = json!({ "root": "c:\\", "focus": "C:\\Users", "after": [[100, 7]], "filter": { "old": true, "least": 0 }, "light": { "extension": "zip" }, "area": 400000.0, "known": "b".repeat(64) });
    let ask = |body: &Value| asked_as(&both, "POST", "/disk", body.to_string().as_bytes(), true);
    assert_eq!(ask(&asked), (200, answer));
    let mut understood = asked.clone();
    understood["root"] = json!("C:\\");
    assert_eq!(both.heard.questions.lock().unwrap()[0], json!({ "disk": understood }));
    assert_eq!(ask(&json!({ "root": null })).0, 200);
    assert_eq!(both.heard.questions.lock().unwrap()[1], json!({ "disk": { "root": null } }));
    let with = |name: &str, value: Value| {
        let mut wrong = asked.clone();
        wrong[name] = value;
        wrong
    };
    // (Its focus is that PC's: where this PC has no such drive, or what it does not serve, it is asked even so.)
    for right in [with("light", json!({ "extension": "" })), with("focus", json!("C:\\Users\\me\\AppData\\Local")), json!({ "root": "Q:\\", "focus": "Q:\\Data", "after": [], "filter": { "old": false, "least": 0 }, "light": null, "area": 1.0, "known": null })] {
        assert_eq!(ask(&right).0, 200, "{right}");
    }
    for wrong in [
        with("root", json!("C:")),
        with("root", json!("\\\\server\\share")),
        with("focus", json!("D:\\Users")),
        with("focus", json!("C:\\Users\\..\\Windows")),
        with("focus", json!("Users")),
        with("after", json!(vec![[1, 1]; 65])),
        with("after", json!([[1, 1u64 << 33]])),
        with("filter", json!({ "old": true })),
        with("light", json!({ "kind": "Secret" })),
        with("light", json!({ "extension": "x".repeat(17) })),
        with("light", json!({ "age": 6 })),
        with("light", json!({ "age": 1, "kind": "Video" })),
        with("area", json!("large")),
        with("known", json!("not a stamp")),
    ] {
        assert_eq!(ask(&wrong).0, 400, "{wrong}");
    }
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "refused": "too large" })));
    assert_eq!(ask(&asked), (413, json!({ "message": "too large" })));
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "refused": "elevated" })));
    assert_eq!(ask(&asked), (403, json!({ "message": "elevated" })));
}

/// A disk ask of a paired PC tells what it answered, or why not. Asks of one PC go one at a time: a newer one breaks
/// off the one going and goes next (an older one waiting let go of, told nothing).
#[test]
fn a_disk_ask_of_a_paired_pc_tells_its_answer_or_why_not() {
    let (a, b) = paired_pair("seek-disk");
    let answer = json!({ "drives": [], "state": "drives" });
    *b.heard.reply.lock().unwrap() = Some(Ok(answer.clone()));
    let disks = Arc::new(seek::Asks::default());
    let pc = b.receiver.own.fingerprint.clone();
    disks.ask(&a.receiver, seek::Newest::Disk, 1, pc.clone(), json!({ "root": null }));
    let read = |job: u64| told_that(&a.heard, |event| match event { Event::DiskRead { job: told, answer, .. } if *told == job => Some(answer.clone()), _ => None });
    assert_eq!(read(1), Some(answer.clone()));
    let unread = |job: u64| told_that(&a.heard, |event| match event { Event::DiskUnread { job: told, why, .. } if *told == job => Some(why.clone()), _ => None });
    *b.heard.reply.lock().unwrap() = Some(Ok(json!({ "refused": "too large" })));
    disks.ask(&a.receiver, seek::Newest::Disk, 2, pc.clone(), json!({ "root": null }));
    assert_eq!(unread(2).as_deref(), Some("too_large"));
    disks.ask(&a.receiver, seek::Newest::Disk, 3, "EF".repeat(32), json!({ "root": null }));
    assert_eq!(unread(3).as_deref(), Some("not_reached"));
    *b.heard.reply.lock().unwrap() = Some(Ok(json!({ "refused": "index off" })));
    disks.ask(&a.receiver, seek::Newest::Disk, 6, pc.clone(), json!({ "root": null }));
    assert_eq!(unread(6).as_deref(), Some("index_off"));
    // A newer ask breaks off the one going: asked of that PC at once (not after the older is answered), the older
    // told nothing.
    *b.heard.reply.lock().unwrap() = Some(Ok(answer.clone()));
    *b.heard.replies_in.lock().unwrap() = Duration::from_millis(1500);
    let before = b.heard.questions.lock().unwrap().len();
    disks.ask(&a.receiver, seek::Newest::Disk, 4, pc.clone(), json!({ "root": null }));
    std::thread::sleep(Duration::from_millis(300));
    disks.ask(&a.receiver, seek::Newest::Disk, 5, pc.clone(), json!({ "root": null }));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(b.heard.questions.lock().unwrap().len(), before + 2, "the newer asked while the older waits");
    assert_eq!(read(5), Some(answer));
    assert!(!a.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::DiskRead { job: 4, .. } | Event::DiskUnread { job: 4, .. })));
}

/// What plays, as a test has it: how it is, the controls done (each taking `takes`, and showing only `shows` after it
/// is done, as a program says it paused a little after it was asked).
struct Stub {
    heard: Mutex<pcs::Heard>,
    done: Mutex<Vec<pcs::Control>>,
    takes: Duration,
    shows: Duration,
    due: Mutex<Option<(Instant, pcs::Heard)>>,
}

impl Stub {
    fn new(takes: Duration, shows: Duration) -> Arc<Stub> {
        let heard = pcs::Heard { title: "Song".into(), artist: "Singer".into(), app: "Player".into(), playing: true, timeline: Some((30.0, 200.0)), seekable: true, players: 1, volume: Some(50), output: Some("Speakers".into()), ..pcs::Heard::default() };
        Arc::new(Stub { heard: Mutex::new(heard), done: Mutex::default(), takes, shows, due: Mutex::default() })
    }
}

impl pcs::Playback for Stub {
    fn heard(&self) -> pcs::Heard {
        let mut due = self.due.lock().unwrap();
        if due.as_ref().is_some_and(|(at, _)| Instant::now() >= *at) {
            *self.heard.lock().unwrap() = due.take().unwrap().1;
        }
        self.heard.lock().unwrap().clone()
    }

    fn act(&self, control: pcs::Control) -> bool {
        std::thread::sleep(self.takes);
        self.done.lock().unwrap().push(control);
        let mut after = self.heard();
        match control {
            pcs::Control::Key(turned @ ("play" | "pause")) => after.playing = turned == "play",
            pcs::Control::Key(_) => after.title = format!("{} after", after.title),
            pcs::Control::Volume(level) => after.volume = Some(level),
            pcs::Control::Muted(muted) => after.muted = muted,
            pcs::Control::Seek(at) => after.timeline = after.timeline.map(|(_, length)| (at, length)),
        }
        *self.due.lock().unwrap() = Some((Instant::now() + self.shows, after));
        true
    }
}

/// What the phone's page here was asked by a paired PC, kept for the test that asks it.
static PAGED: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());

/// Only a PC paired that may view this one asks the phone's page here how this PC is, and only one let control it,
/// with the remote on, does what a phone controlling it does: each as the page takes it, nothing else of the page,
/// answered as the page answers (where else it is reached and nearby transfer left out) with whether it may control
/// this PC.
#[test]
fn the_phone_page_is_asked_only_by_a_pc_that_may_view_this_one_and_done_only_by_one_that_may_control_it() {
    let both = both("pcs-page", None, Kept::default());
    let page: pcs::Page = Box::new(|method, path, body| {
        PAGED.lock().unwrap().push((method.to_string(), path.to_string(), String::from_utf8_lossy(body).into_owned()));
        Ok(json!({ "name": "Study", "lights": true, "nearby": { "port": 1 }, "addresses": ["10.0.0.2"] }))
    });
    assert!(pcs::PAGE.set(page).is_ok(), "set once, here");
    let ask = |body: Value| asked_as(&both, "POST", "/page", body.to_string().as_bytes(), true);
    let state = || ask(json!({ "method": "GET", "path": "/v1/state" }));
    let lights = || ask(json!({ "method": "POST", "path": "/v1/lights", "body": { "on": false } }));
    assert_eq!(state(), (403, json!({ "message": "not paired" })));
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let switched = |view: bool, controls: bool, remote_off: bool| {
        let mut kept = both.kept.lock().unwrap();
        kept.paired[0].view_me = view;
        kept.paired[0].control_me = controls;
        kept.remote_off = remote_off;
    };
    switched(false, true, false);
    assert_eq!(state(), (403, json!({ "message": "not allowed" })));
    for (view, controls, remote_off) in [(false, true, false), (true, false, false), (true, true, true)] {
        switched(view, controls, remote_off);
        assert_eq!(lights(), (403, json!({ "message": "not allowed" })), "{view} {controls} {remote_off}");
    }
    assert!(PAGED.lock().unwrap().is_empty());
    // (Let view it alone: how it is told, with no control.)
    switched(true, false, false);
    let (status, answer) = state();
    assert_eq!((status, answer["name"].as_str(), answer["control"].as_bool()), (200, Some("Study"), Some(false)));
    assert!(answer.get("nearby").is_none() && answer.get("addresses").is_none());
    switched(true, true, false);
    for wrong in [
        json!({ "method": "POST", "path": "/v1/unpair", "body": {} }),
        json!({ "method": "POST", "path": "/v1/nearby/trust", "body": {} }),
        json!({ "method": "POST", "path": "/v1/send/offer", "body": {} }),
        json!({ "method": "GET", "path": "/v1/take/held" }),
        json!({ "method": "GET", "path": "/v1/state", "body": {} }),
        json!({ "method": "POST", "path": "/v1/lights" }),
        json!({ "method": "POST", "path": "/v1/lights", "body": [1] }),
        json!({ "method": "PUT", "path": "/v1/lights", "body": {} }),
        json!({ "path": "/v1/state" }),
    ] {
        assert_eq!(ask(wrong.clone()).0, 400, "{wrong}");
    }
    let (status, answer) = lights();
    assert_eq!((status, answer["lights"].as_bool(), answer["control"].as_bool()), (200, Some(true), Some(true)));
    assert_eq!(*PAGED.lock().unwrap(), [("GET".to_string(), "/v1/state".to_string(), String::new()), ("POST".to_string(), "/v1/lights".to_string(), r#"{"on":false}"#.to_string())]);
}

/// Only a PC paired that may view this one and control it controls what plays here: each control as `/control`
/// takes it, answered once what plays shows it (a pause shown a while after it was asked), with what plays then.
#[test]
fn what_plays_is_controlled_only_by_a_pc_that_may_view_and_control_it() {
    let both = both("pcs-control", None, Kept::default());
    let stub = Stub::new(Duration::ZERO, Duration::from_millis(300));
    both.receiver.player.pretend(stub.clone());
    let control = |body: &str| asked_as(&both, "POST", "/control", body.as_bytes(), true);
    assert_eq!(control(r#"{"do":"pause"}"#), (403, json!({ "message": "not paired" })));
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    for (view, controls) in [(false, true), (true, false), (false, false)] {
        {
            let mut kept = both.kept.lock().unwrap();
            kept.paired[0].view_me = view;
            kept.paired[0].control_me = controls;
        }
        assert_eq!(control(r#"{"do":"pause"}"#), (403, json!({ "message": "not allowed" })), "{view} {controls}");
    }
    assert!(stub.done.lock().unwrap().is_empty());
    {
        let mut kept = both.kept.lock().unwrap();
        kept.paired[0].view_me = true;
        kept.paired[0].control_me = true;
    }
    for wrong in [r#"{"do":"stop"}"#, r#"{"do":"toggle"}"#, r#"{"volume":101}"#, r#"{"volume":-1}"#, r#"{"volume":40,"muted":true}"#, r#"{"seek":-1}"#, r#"{"seek":"10"}"#, r#"{}"#, r#"[]"#] {
        assert_eq!(control(wrong).0, 400, "{wrong}");
    }
    // Paused: answered once it shows (not as it was asked).
    let began = Instant::now();
    let (status, answer) = control(r#"{"do":"pause"}"#);
    assert_eq!((status, answer["taken"].as_bool(), answer["playing"]["playing"].as_bool(), answer["playing"]["control"].as_bool()), (200, Some(true), Some(false), Some(true)));
    assert!(began.elapsed() >= Duration::from_millis(300), "{:?}", began.elapsed());
    for (body, field, value) in [(r#"{"volume":40}"#, "volume", json!(40)), (r#"{"muted":true}"#, "muted", json!(true)), (r#"{"do":"next"}"#, "title", json!("Song after"))] {
        let (status, answer) = control(body);
        assert_eq!((status, &answer["playing"][field]), (200, &value), "{body}");
    }
    let (_, answer) = control(r#"{"seek":120.5}"#);
    assert_eq!(answer["playing"]["timeline"], json!({ "at": 120.5, "length": 200.0, "rate": 1.0, "seekable": true }));
    assert_eq!(*stub.done.lock().unwrap(), [pcs::Control::Key("pause"), pcs::Control::Volume(40), pcs::Control::Muted(true), pcs::Control::Key("next"), pcs::Control::Seek(120.5)]);
}

/// What plays told a PC viewing this one: texts cut, the switches as they are, the time it was read. The PC viewing
/// takes only what it knows of it, each as it should be.
#[test]
fn what_plays_is_told_cut_and_checked_by_the_pc_viewing() {
    let long = "長".repeat(300);
    let heard = pcs::Heard { title: long.clone(), timeline: Some((10.0, 100.0)), volume: Some(30), ..pcs::Heard::default() };
    let told = pcs::played(&heard, false);
    assert_eq!((told["title"].as_str().map(|title| title.chars().count()), told["control"].as_bool(), told["volume"].as_u64()), (Some(pcs::MOST_PLAYING_TEXT), Some(false), Some(30)));
    // Read 500 ms before it was told: here, 500 ms before it came, its own time kept as it was.
    let mut odd = told.clone();
    (odd["t"], odd["age_ms"]) = (json!(10_000), json!(500));
    odd["extra"] = json!("x");
    odd["title"] = json!(long);
    let checked = pcs::checked_playing(&odd, 20_000).unwrap();
    assert_eq!((checked["read"].as_u64(), checked["t"].as_u64(), checked.get("extra"), checked["title"].as_str().map(|title| title.chars().count())), (Some(10_000), Some(19_500), None, Some(pcs::MOST_PLAYING_TEXT)));
    assert_eq!(checked["timeline"]["rate"].as_f64(), Some(1.0));
    // A track not told as one should be: none, what plays kept. A position past the end: at its end. A volume past
    // 100: none.
    odd["timeline"] = json!({ "at": 5.0, "length": -1.0 });
    odd["volume"] = json!(140);
    let checked = pcs::checked_playing(&odd, 0).unwrap();
    assert_eq!((&checked["timeline"], &checked["volume"]), (&Value::Null, &Value::Null));
    odd["timeline"] = json!({ "at": 500.0, "length": 100.0 });
    assert_eq!(pcs::checked_playing(&odd, 0).unwrap()["timeline"]["at"].as_f64(), Some(100.0));
    odd["timeline"] = json!({ "at": 5.0, "length": 100.0, "rate": 2.0 });
    assert_eq!(pcs::checked_playing(&odd, 0).unwrap()["timeline"]["rate"].as_f64(), Some(2.0));
    // A zone past any there is: UTC. A time past what a clock shows: none.
    odd["offset_min"] = json!(i64::MIN);
    assert_eq!(pcs::checked_playing(&odd, 0).unwrap()["offset_min"].as_i64(), Some(0));
    odd["t"] = json!(u64::MAX);
    assert!(pcs::checked_playing(&odd, 0).is_none());
    odd["t"] = json!("soon");
    assert!(pcs::checked_playing(&odd, 0).is_none());
}

/// A PC viewing another is told what plays there with each of its answers.
#[test]
fn a_pc_viewing_another_is_told_what_plays_there() {
    let (a, b) = paired_pair("view-playing");
    let stub = Stub::new(Duration::ZERO, Duration::ZERO);
    b.receiver.player.pretend(stub.clone());
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let glance = glance_answering(&b, stop.clone());
    let views = pcs::Views::default();
    let pc = b.receiver.own.fingerprint.clone();
    views.view(&a.receiver, std::slice::from_ref(&pc));
    let first = told_that(&a.heard, |event| match event { Event::Playing { pc: of, playing } if *of == pc => Some(playing.clone()), _ => None }).expect("told what plays");
    assert_eq!((first["title"].as_str(), first["control"].as_bool(), first["volume"].as_u64(), first["output"].as_str()), (Some("Song"), Some(true), Some(50), Some("Speakers")));
    // Told as it changes, and again while it does not.
    stub.heard.lock().unwrap().playing = false;
    assert!(told_that(&a.heard, |event| matches!(event, Event::Playing { playing, .. } if playing["playing"] == false).then_some(())).is_some());
    std::thread::sleep(Duration::from_millis(800));
    let paused = a.heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Playing { playing, .. } if playing["playing"] == false)).count();
    assert!(paused >= 2, "{paused}");
    // Its switch turned off: told it may not control it.
    b.kept.lock().unwrap().paired[0].control_me = false;
    assert!(told_that(&a.heard, |event| matches!(event, Event::Playing { playing, .. } if playing["control"] == false).then_some(())).is_some());
    views.view(&a.receiver, &[]);
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    glance.join().unwrap();
}

/// The controls of a paired PC go one at a time, in order: one waiting is replaced by a newer of its kind (the volume),
/// told at once it was not done, a key never replaced. Each tells what plays after it.
#[test]
fn controls_of_a_paired_pc_go_one_at_a_time_a_newer_volume_replacing_one_waiting() {
    let (a, b) = paired_pair("seek-control");
    let stub = Stub::new(Duration::from_millis(300), Duration::ZERO);
    b.receiver.player.pretend(stub.clone());
    let controls = Arc::new(seek::Controls::default());
    let pc = b.receiver.own.fingerprint.clone();
    for (job, act) in [(1, json!({ "do": "pause" })), (2, json!({ "volume": 10 })), (3, json!({ "volume": 20 })), (4, json!({ "do": "next" })), (5, json!({ "seek": 100 })), (6, json!({ "do": "previous" })), (7, json!({ "seek": 10 }))] {
        controls.control(&a.receiver, job, pc.clone(), act);
    }
    let controlled = |job: u64| told_that(&a.heard, |event| match event { Event::Controlled { job: told, playing, taken, .. } if *told == job => Some((playing.clone(), *taken)), _ => None });
    assert_eq!(controlled(2), Some((None, false)), "replaced by the newer volume");
    assert!(!a.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::Controlled { job: 5, playing: None, .. })), "kept: a key came between");
    for job in [1, 3, 4, 5, 6, 7] {
        let (playing, taken) = controlled(job).expect("answered");
        assert!(taken && playing.is_some_and(|playing| playing["t"].as_u64().is_some()), "{job}");
    }
    // (A place in the track asked after another key is not moved before it.)
    assert_eq!(*stub.done.lock().unwrap(), [pcs::Control::Key("pause"), pcs::Control::Volume(20), pcs::Control::Key("next"), pcs::Control::Seek(100.0), pcs::Control::Key("previous"), pcs::Control::Seek(10.0)]);
    // One not reached: told it was not done.
    controls.control(&a.receiver, 8, "EF".repeat(32), json!({ "do": "pause" }));
    assert_eq!(controlled(8), Some((None, false)));
}

/// A control waits its turn for the one going before it, and is done only where its PC may still control this one as
/// its turn comes. One that would wait too long is not done (busy).
#[test]
fn a_control_waiting_its_turn_is_not_done_once_its_pc_may_not_control() {
    let both = both("pcs-control-turn", None, Kept::default());
    let stub = Stub::new(Duration::from_millis(600), Duration::ZERO);
    both.receiver.player.pretend(stub.clone());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let both = Arc::new(both);
    let first = {
        let both = both.clone();
        std::thread::spawn(move || asked_as(&both, "POST", "/control", br#"{"do":"next"}"#, true).0)
    };
    std::thread::sleep(Duration::from_millis(150));
    let second = {
        let both = both.clone();
        std::thread::spawn(move || asked_as(&both, "POST", "/control", br#"{"do":"previous"}"#, true))
    };
    std::thread::sleep(Duration::from_millis(150));
    both.kept.lock().unwrap().paired[0].control_me = false;
    assert_eq!(first.join().unwrap(), 200);
    assert_eq!(second.join().unwrap(), (403, json!({ "message": "not allowed" })));
    assert_eq!(*stub.done.lock().unwrap(), [pcs::Control::Key("next")]);
    // One going for longer than a control waits: the next is busy.
    both.kept.lock().unwrap().paired[0].control_me = true;
    let slow = Stub::new(Duration::from_millis(2600), Duration::ZERO);
    both.receiver.player.pretend(slow.clone());
    let first = {
        let both = both.clone();
        std::thread::spawn(move || asked_as(&both, "POST", "/control", br#"{"do":"next"}"#, true).0)
    };
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(asked_as(&both, "POST", "/control", br#"{"volume":5}"#, true), (503, json!({ "message": "busy" })));
    assert_eq!(first.join().unwrap(), 200);
    assert_eq!(*slow.done.lock().unwrap(), [pcs::Control::Key("next")]);
}

/// A place that passes on all that comes to it to `to`, and back: another address of the same PC.
fn relaying(to: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for came in listener.incoming().flatten() {
            let Ok(there) = TcpStream::connect(to) else { continue };
            let (mut came_back, mut there_back) = (came.try_clone().unwrap(), there.try_clone().unwrap());
            let (mut came, mut there) = (came, there);
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut came, &mut there);
                let _ = there.shutdown(std::net::Shutdown::Write);
            });
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut there_back, &mut came_back);
                let _ = came_back.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    at
}

/// A control heard by a PC at one of its addresses, its answer lost, is not asked again at another (one press, one
/// song skipped). What only reads is.
#[test]
fn a_control_heard_is_not_asked_again_at_another_address() {
    let (a, b) = paired_pair("seek-once");
    let stub = Stub::new(Duration::ZERO, Duration::ZERO);
    b.receiver.player.pretend(stub.clone());
    let b_at = SocketAddr::new(b.device.address, b.device.port);
    a.kept.lock().unwrap().paired[0].addresses = vec![relaying(b_at), b_at];
    let pc = b.receiver.own.fingerprint.clone();
    // (Its answer longer than is taken: lost, once it was heard.)
    let asked = |once: bool| seek::ask(&a.receiver, &pc, "POST", "/control", &json!({ "do": "next" }), 16, Instant::now() + Duration::from_secs(3), &send::Breakable::default(), once);
    asked(true);
    assert_eq!(stub.done.lock().unwrap().len(), 1);
    asked(false);
    assert_eq!(stub.done.lock().unwrap().len(), 3);
}

/// A paired PC's sound ask is Glance's to answer, asked as it was understood (the pictures the PC asking has, else
/// 400), and says whether that PC may set it. A PC not let view this one is refused, Glance not asked.
#[test]
fn a_sound_ask_is_answered_by_glance_and_says_whether_it_may_be_set() {
    let both = both("pcs-sound", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    let answer = json!({ "outputs": [], "current": null, "apps": [], "read": true, "peaks": {}, "pictures": {} });
    *both.heard.reply.lock().unwrap() = Some(Ok(answer.clone()));
    let ask = |body: &Value| asked_as(&both, "POST", "/sound", body.to_string().as_bytes(), true);
    let mut told = answer.clone();
    told["control"] = json!(true);
    assert_eq!(ask(&json!({ "pictured": ["chrome.exe", "system"] })), (200, told.clone()));
    assert_eq!(both.heard.questions.lock().unwrap()[0], json!({ "sound": { "pictured": ["chrome.exe", "system"] } }));
    for wrong in [json!({}), json!({ "pictured": "a" }), json!({ "pictured": [1] }), json!({ "pictured": vec!["a"; 257] }), json!({ "pictured": ["x".repeat(1025)] }), json!({ "pictured": [], "more": 1 })] {
        assert_eq!(ask(&wrong).0, 400, "{wrong}");
    }
    assert_eq!(ask(&json!({ "pictured": vec!["a"; 256] })).0, 200);
    both.kept.lock().unwrap().paired[0].control_me = false;
    told["control"] = json!(false);
    assert_eq!(ask(&json!({ "pictured": [] })), (200, told));
    both.kept.lock().unwrap().paired[0].view_me = false;
    let asked = both.heard.questions.lock().unwrap().len();
    assert_eq!(ask(&json!({ "pictured": [] })), (403, json!({ "message": "not allowed" })));
    assert_eq!(both.heard.questions.lock().unwrap().len(), asked);
}

/// A paired PC's sound set is Glance's to do, as it was understood (the output to play on, or one program's level or
/// mute, else 400), and only where that PC may control this one: else refused, Glance not asked.
#[test]
fn a_sound_set_is_done_only_where_this_pc_may_control_it() {
    let both = both("pcs-sound-set", None, Kept::default());
    both.kept.lock().unwrap().pair(&both.sender.fingerprint, "Study", &[], None);
    *both.heard.reply.lock().unwrap() = Some(Ok(json!({ "outputs": [], "apps": [], "read": true })));
    let set = |body: &Value| asked_as(&both, "POST", "/sound/set", body.to_string().as_bytes(), true);
    for (right, question) in [
        (json!({ "app": "chrome.exe", "level": 30 }), json!({ "app": "chrome.exe", "level": 30 })),
        (json!({ "app": "system", "muted": true }), json!({ "app": "system", "muted": true })),
        (json!({ "output": "{0.0.0.00000000}.{abc}" }), json!({ "output": "{0.0.0.00000000}.{abc}" })),
    ] {
        let (status, answer) = set(&right);
        assert_eq!((status, answer["control"].clone()), (200, json!(true)), "{right}");
        assert_eq!(both.heard.questions.lock().unwrap().last().unwrap(), &json!({ "sound_set": question, "pc": both.sender.fingerprint }), "{right}: the PC asking named, for Glance to look at its switches again");
    }
    for wrong in [
        json!({ "app": "chrome.exe" }),
        json!({ "app": "chrome.exe", "level": 101 }),
        json!({ "app": "chrome.exe", "level": -1 }),
        json!({ "app": "chrome.exe", "level": 1, "muted": true }),
        json!({ "app": "", "muted": true }),
        json!({ "app": "x".repeat(1025), "muted": true }),
        json!({ "output": 1 }),
        json!({ "output": "a", "app": "b" }),
        json!({ "volume": 3 }),
    ] {
        assert_eq!(set(&wrong).0, 400, "{wrong}");
    }
    let asked = both.heard.questions.lock().unwrap().len();
    both.kept.lock().unwrap().paired[0].control_me = false;
    assert_eq!(set(&json!({ "app": "chrome.exe", "level": 30 })), (403, json!({ "message": "not allowed" })));
    assert_eq!(both.heard.questions.lock().unwrap().len(), asked);
}

/// Sound asks of a paired PC tell its answer or why not, as disk asks do. Its sound sets go one at a time in turn: one
/// waiting replaced by a newer of the same program's level (told at once it was not done), a mute never replaced;
/// each told the sound after it.
#[test]
fn sound_sets_of_a_paired_pc_go_in_turn_a_newer_level_replacing_one_waiting() {
    let (a, b) = paired_pair("seek-sound");
    let answer = json!({ "outputs": [], "apps": [], "read": true });
    *b.heard.reply.lock().unwrap() = Some(Ok(answer.clone()));
    let pc = b.receiver.own.fingerprint.clone();
    let asks = Arc::new(seek::Asks::default());
    asks.ask(&a.receiver, seek::Newest::Sound, 1, pc.clone(), json!({ "pictured": [] }));
    let read = |job: u64| told_that(&a.heard, |event| match event { Event::SoundRead { job: told, answer, .. } if *told == job => Some(answer.clone()), _ => None });
    let unread = |job: u64| told_that(&a.heard, |event| match event { Event::SoundUnread { job: told, why, .. } if *told == job => Some(why.clone()), _ => None });
    assert_eq!(read(1).map(|answer| answer["control"].clone()), Some(json!(true)));
    asks.ask(&a.receiver, seek::Newest::Sound, 2, "EF".repeat(32), json!({ "pictured": [] }));
    assert_eq!(unread(2).as_deref(), Some("not_reached"));
    *b.heard.replies_in.lock().unwrap() = Duration::from_millis(300);
    let before = b.heard.questions.lock().unwrap().len();
    let controls = Arc::new(seek::Controls::default());
    // (A mute first, never replaced: the levels wait behind it whether it is going yet or not. The last level of a
    // waits behind b's, not replacing a's before it.)
    let sets = [
        (10, json!({ "app": "a", "muted": true })),
        (11, json!({ "app": "a", "level": 10 })),
        (12, json!({ "app": "a", "level": 20 })),
        (13, json!({ "app": "b", "level": 5 })),
        (14, json!({ "app": "a", "level": 30 })),
        (15, json!({ "app": "a", "muted": false })),
    ];
    for (job, set) in sets.iter().cloned() {
        controls.set_sound(&a.receiver, job, pc.clone(), set);
    }
    assert_eq!(unread(11).as_deref(), Some("refused"), "replaced by the newer level of a");
    for job in [10, 12, 13, 14, 15] {
        assert!(read(job).is_some(), "{job}: {:?}", unread(job));
    }
    let done: Vec<Value> = b.heard.questions.lock().unwrap()[before..].to_vec();
    let asked: Vec<Value> = [0, 2, 3, 4, 5].iter().map(|at| json!({ "sound_set": sets[*at].1, "pc": a.receiver.own.fingerprint })).collect();
    assert_eq!(done, asked);
}

/// An ask of a paired PC that does not answer in its time (none newer asked meanwhile) is told late, as a search is:
/// a sound page is not left reading forever.
#[test]
fn an_ask_not_answered_in_time_is_told_late() {
    let (a, _) = paired_pair("seek-sound-late");
    let silent = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let pc = "CD".repeat(32);
    a.kept.lock().unwrap().pair(&pc, "Silent", &[silent.local_addr().unwrap()], None);
    let asks = Arc::new(seek::Asks::default());
    let asked = Instant::now();
    asks.ask(&a.receiver, seek::Newest::Sound, 1, pc, json!({ "pictured": [] }));
    let late = told_that(&a.heard, |event| match event { Event::SoundUnread { job: 1, why, .. } => Some(why.clone()), _ => None });
    let took = asked.elapsed();
    assert_eq!(late.as_deref(), Some("late"));
    assert!(took >= Duration::from_millis(3900) && took < Duration::from_millis(6000), "{took:?}");
    drop(silent);
}

/// A paired PC is sent to though it is not found nearby: at the first of the addresses it is kept with that answers.
#[test]
fn a_paired_pc_not_found_nearby_is_sent_to() {
    let (a, b) = paired_pair("send-paired");
    b.kept.lock().unwrap().on = true;
    let (pc, b_at) = (b.receiver.own.fingerprint.clone(), SocketAddr::new(b.device.address, b.device.port));
    let gone = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
    a.kept.lock().unwrap().paired.iter_mut().for_each(|paired| paired.addresses = vec![gone, b_at]);
    assert!(a.receiver.devices_now().is_empty(), "not found nearby");
    let told: Arc<dyn Told> = a.heard.clone();
    assert!(a.receiver.send_paired(&pc, &files("send-paired", &[("a.txt", b"across the campus")]), 5, &told, &send::Job::default()));
    let last = a.heard.events.lock().unwrap().iter().rev().find_map(|event| match event { Event::Sending { job: 5, state } => Some(state.clone()), _ => None });
    assert_eq!(last, Some(send::State::Sent));
    let (from, came, short) = came(&b.heard).expect("told what came");
    assert_eq!((from.fingerprint, came.len(), short), (a.receiver.own.fingerprint.clone(), 1, None));
}

/// A PC is in use while any sending or fetch goes to or from it, till the last of them is over (its tunnel is spared
/// by this: see the test across networks below).
#[test]
fn a_pc_is_in_use_till_the_last_that_goes_is_over() {
    let both = both("tunnel-used", None, Kept::default());
    let across = &both.receiver.across;
    let (one, other) = (across.used_for("ab"), across.used_for("AB"));
    assert!(across.in_use("Ab"));
    drop(one);
    assert!(across.in_use("ab"));
    drop(other);
    assert!(!across.in_use("ab"));
}

/// Across networks, through the introducer that is live (`cargo test -- --ignored across`): a paired PC's room is learnt
/// from its hello. Reached at none of its addresses, it is knocked at and said hello through the tunnel made to it, the
/// tunnel's port not kept among its addresses. Reached at an address again, its tunnel is let go of.
#[test]
#[ignore]
fn a_paired_pc_reached_at_none_of_its_addresses_is_reached_across_networks() {
    let (a, b) = paired_pair("across");
    let (pc, b_at) = (b.receiver.own.fingerprint.clone(), SocketAddr::new(b.device.address, b.device.port));
    let (port, kept) = (b.device.port, b.kept.clone());
    b.receiver.across.own(move |fingerprint, service| (service == across::NEARBY && kept.lock().unwrap().paired_with(fingerprint).is_some()).then_some(port));
    a.receiver.hello_all();
    assert_eq!(a.kept.lock().unwrap().paired_with(&pc).unwrap().meet, Some(b.receiver.across.room.clone()));
    // (Where nothing answers: a port let go of.)
    let gone = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
    let moved = |addresses: Vec<SocketAddr>| a.kept.lock().unwrap().paired.iter_mut().filter(|paired| paired.fingerprint == pc).for_each(|paired| paired.addresses = addresses.clone());
    moved(vec![gone]);
    // (B's socket on the introducer by now.)
    std::thread::sleep(Duration::from_secs(2));
    a.heard.events.lock().unwrap().clear();
    a.receiver.hello_all();
    let hello = |heard: &Heard| told_that(heard, |event| match event { Event::Hello { pc: of, reached, view, across, why, .. } if *of == pc => Some((*reached, *view, *across, why.clone())), _ => None });
    assert_eq!(hello(&a.heard), Some((true, true, true, None)));
    let way = a.receiver.across.way_to(&pc).expect("a tunnel to B");
    assert!(way.ip().is_loopback() && way != gone);
    let kept = a.kept.lock().unwrap().paired_with(&pc).unwrap().addresses.clone();
    assert_eq!(kept.first(), Some(&gone));
    assert!(!kept.contains(&way), "{kept:?}");
    // What else is asked of B goes through the tunnel too.
    assert_eq!(a.receiver.reached_at(&pc).first(), Some(&way));
    // Files too, whether the tunnel is open already or is made for them.
    b.kept.lock().unwrap().on = true;
    let told: Arc<dyn Told> = a.heard.clone();
    for open in [true, false] {
        if !open {
            a.receiver.across.let_go(&pc);
        }
        assert!(a.receiver.send_paired(&pc, &files("across", &[("a.txt", b"a")]), 5, &told, &send::Job::default()), "open: {open}");
        assert!(matches!(a.heard.events.lock().unwrap().last(), Some(Event::Sending { state: send::State::Sent, .. })));
    }
    // At its address again: said hello there, the tunnel kept while something goes through it, and let go of after.
    moved(vec![b_at]);
    let used = a.receiver.across.used_for(&pc);
    a.receiver.hello_all();
    assert!(a.receiver.across.way_to(&pc).is_some());
    drop(used);
    a.heard.events.lock().unwrap().clear();
    a.receiver.hello_all();
    assert_eq!(hello(&a.heard), Some((true, true, false, None)));
    assert!(a.receiver.across.way_to(&pc).is_none());
}

/// A PC removed while it is not reached is kept to be told so by what finds it later: its addresses and its room, and the
/// machine it is, never the port of a tunnel on this PC. One kept by an earlier version, without them, is read still.
#[test]
fn a_removal_not_told_keeps_where_the_pc_is_found() {
    let (a, b) = paired_pair("removal-kept");
    let pc = b.receiver.own.fingerprint.clone();
    let gone = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
    // (Neither its room nor its machine told yet: nothing is knocked at.)
    a.kept.lock().unwrap().paired[0].addresses = vec![gone];
    let unpaired = Unpaired { fingerprint: pc.clone(), addresses: vec![gone], at: seconds(), meet: Some(b.receiver.across.room.clone()), machine: b.receiver.info.machine.clone(), later: Default::default() };
    let written = serde_json::to_value(&unpaired).unwrap();
    assert_eq!(serde_json::from_value::<Unpaired>(written.clone()).unwrap(), unpaired);
    let mut before = written;
    for new in ["meet", "machine"] {
        before.as_object_mut().unwrap().remove(new).expect("written where it is known");
    }
    assert_eq!(serde_json::from_value::<Unpaired>(before.clone()).unwrap(), Unpaired { meet: None, machine: None, ..unpaired });
    a.receiver.unpair(&pc);
    let kept = a.kept.lock().unwrap().unpaired.clone();
    assert_eq!((kept.len(), kept[0].addresses.as_slice(), kept[0].meet.is_some(), kept[0].machine.is_some()), (1, [gone].as_slice(), false, false));
}

/// Across networks, through the introducer that is live (`cargo test -- --ignored across`): a PC paired that is reached
/// at none of its addresses is told of its removal all the same, whether a tunnel to it is open or none is.
#[test]
#[ignore]
fn a_removal_reaches_a_pc_across_networks() {
    for open in [true, false] {
        let (a, b) = paired_pair("across-removal");
        let (pc, port, kept) = (b.receiver.own.fingerprint.clone(), b.device.port, b.kept.clone());
        b.receiver.across.own(move |fingerprint, service| (service == across::NEARBY && kept.lock().unwrap().paired_with(fingerprint).is_some()).then_some(port));
        a.receiver.hello_all();
        let gone = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
        a.kept.lock().unwrap().paired[0].addresses = vec![gone];
        std::thread::sleep(Duration::from_secs(2));
        if open {
            a.receiver.hello_all();
            assert!(a.receiver.across.way_to(&pc).is_some());
        }
        a.receiver.unpair(&pc);
        assert!(b.kept.lock().unwrap().paired.is_empty(), "told, a tunnel open: {open}");
        assert!(a.kept.lock().unwrap().unpaired.is_empty() && a.receiver.across.way_to(&pc).is_none());
    }
}

/// Two paired PCs neither of which told the other its room (paired before PCs did, and on two networks since) meet in the
/// room each keeps for the other: said hello through the tunnel made there, each learns the other's room by it, and one
/// that drew its room anew is still found.
#[test]
#[ignore]
fn paired_pcs_that_never_told_their_rooms_meet() {
    let (a, b) = paired_pair("unmet");
    let gone = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
    for (one, other) in [(&a, &b), (&b, &a)] {
        let (port, kept) = (one.device.port, one.kept.clone());
        one.receiver.across.own(move |fingerprint, service| (service == across::NEARBY && kept.lock().unwrap().paired_with(fingerprint).is_some()).then_some(port));
        for paired in &mut one.kept.lock().unwrap().paired {
            (paired.addresses, paired.meet, paired.machine) = (vec![gone], None, other.receiver.info.machine.clone());
        }
    }
    let hello = |heard: &Heard| told_that(heard, |event| match event { Event::Hello { reached, across, why, .. } => Some((*reached, *across, why.clone())), _ => None });
    // B has not come to its rooms yet: not met.
    a.receiver.hello_all();
    assert_eq!(hello(&a.heard), Some((false, false, Some("unmet".to_string()))));
    // B says hello: A keeps its room for B since its own hello.
    std::thread::sleep(Duration::from_secs(3));
    b.heard.events.lock().unwrap().clear();
    b.receiver.hello_all();
    assert_eq!(hello(&b.heard), Some((true, true, None)));
    let met = |one: &Both| one.kept.lock().unwrap().paired[0].meet.clone();
    assert_eq!(met(&b), Some(a.receiver.across.room.clone()));
    // A knows a room of B that is no longer B's: found in the one between them, B's room of now learnt.
    a.kept.lock().unwrap().paired[0].meet = Some(glance_p2p::meet::Secret::draw().room());
    a.receiver.across.let_go(&b.receiver.own.fingerprint);
    a.heard.events.lock().unwrap().clear();
    a.receiver.hello_all();
    assert_eq!(hello(&a.heard), Some((true, true, None)));
    assert_eq!(met(&a), Some(b.receiver.across.room.clone()));
}

/// A phone that never learnt this PC's room asks for it at the one made from the key they are paired by, saying the
/// certificate it knocks by: told the room and the certificate this PC presents, that certificate trusted. One no longer
/// paired is refused, and another key finds no room.
#[test]
#[ignore]
fn a_phone_never_told_the_room_asks_for_it() {
    use glance_p2p::meet::{introduce, Knocked, INTRODUCER};
    let b = both("phone-unmet", None, Kept::default());
    let across = b.receiver.across.clone();
    across.own(|_, _| None);
    let (key, gone) = ([5u8; 32].map(|byte| byte ^ super::super::random(16).as_bytes()[0]), [9u8; 32]);
    let heard: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let trusts = heard.clone();
    across.meet_phones(&[("fold".into(), key), ("gone".into(), gone)], move |phone, by| {
        trusts.lock().unwrap().push((phone.to_string(), by.to_string()));
        phone == "fold"
    });
    std::thread::sleep(Duration::from_secs(3));
    let me = "AB".repeat(32);
    let told = introduce(INTRODUCER, &key, &me).unwrap();
    assert_eq!((told.room, told.key, told.fingerprint), (across.room.room.clone(), across.room.key.clone(), across.fingerprint()));
    assert_eq!(*heard.lock().unwrap(), [("fold".to_string(), me.clone())]);
    assert!(matches!(introduce(INTRODUCER, &gone, &me), Err(Knocked::Answered(answer)) if answer.refused.is_some()));
    let mut other = key;
    other[31] ^= 1;
    assert_eq!(introduce(INTRODUCER, &other, &me), Err(Knocked::Absent));
}

/// The same between two machines, each half run on its own (`cargo test -- --ignored across_between`): the owner
/// (`GLANCE_ACROSS_KNOCKER` the knocker's fingerprint, which it pairs) prints `OWNER fingerprint room key` and keeps its
/// room for 120 s. The knocker prints `KNOCKER fingerprint`, waits for that line in the file `GLANCE_ACROSS`, then is
/// reached at none of the owner's addresses: said hello through the tunnel, and asked again through it, each timed.
#[test]
#[ignore]
fn across_between_machines_owner() {
    let Ok(knocker) = std::env::var("GLANCE_ACROSS_KNOCKER") else { return };
    let b = both("across-owner", None, Kept::default());
    b.kept.lock().unwrap().pair(&knocker, "Study", &[], None);
    let (port, kept) = (b.device.port, b.kept.clone());
    b.receiver.across.own(move |fingerprint, service| (service == across::NEARBY && kept.lock().unwrap().paired_with(fingerprint).is_some()).then_some(port));
    println!("OWNER {} {} {}", b.receiver.own.fingerprint, b.receiver.across.room.room, b.receiver.across.room.key);
    std::thread::sleep(Duration::from_secs(120));
}

#[test]
#[ignore]
fn across_between_machines_knocker() {
    let Ok(file) = std::env::var("GLANCE_ACROSS") else { return };
    let a = both("across-knocker", None, Kept::default());
    println!("KNOCKER {}", a.receiver.own.fingerprint);
    let until = Instant::now() + Duration::from_secs(120);
    let said = loop {
        let said = std::fs::read_to_string(&file).unwrap_or_default();
        if let Some(line) = said.lines().find(|line| line.starts_with("OWNER ")) {
            break line.split_whitespace().skip(1).map(str::to_string).collect::<Vec<_>>();
        }
        assert!(Instant::now() < until, "no owner said");
        std::thread::sleep(Duration::from_millis(200));
    };
    let pc = said[0].clone();
    let gone = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
    a.kept.lock().unwrap().pair(&pc, "Lab", &[gone], None);
    a.kept.lock().unwrap().paired.iter_mut().for_each(|paired| paired.meet = Some(glance_p2p::meet::Room { room: said[1].clone(), key: said[2].clone() }));
    let began = Instant::now();
    a.receiver.hello_all();
    let hello = told_that(&a.heard, |event| match event { Event::Hello { pc: of, reached, across, why, .. } if *of == pc => Some((*reached, *across, why.clone())), _ => None });
    println!("hello across: {hello:?} in {} ms", began.elapsed().as_millis());
    assert_eq!(hello, Some((true, true, None)));
    let way = a.receiver.across.way_to(&pc).expect("a tunnel");
    for _ in 0..5 {
        let asked = Instant::now();
        let (status, _) = send::ask_pinned(&a.receiver.own, way, &pc, "GET", &format!("{}/hello", pair::API), b"", Duration::from_secs(10), Duration::from_secs(10), 1 << 16).unwrap();
        println!("hello again: {status} in {} ms", asked.elapsed().as_millis());
    }
}

/// A history ask is taken as it is said, and nothing else: its numbers as numbers a second is (Glance checks what they
/// say together), its readings as short keys, the second picked or none.
#[test]
fn a_history_ask_is_taken_as_it_is_said() {
    let asked = json!({ "from": 1_800_000_000u32, "till": 1_800_000_600u32, "bucket_s": 1, "day_from": 1_799_913_601u32, "strip_s": 240, "lines": ["cpu.celsius"], "picked": null, "over": false });
    assert_eq!(pcs::history_asked(&asked), Some(asked.clone()));
    let mut picked = asked.clone();
    picked["picked"] = json!(1_800_000_100u32);
    assert_eq!(pcs::history_asked(&picked), Some(picked.clone()));
    for (name, value) in [("from", json!(-1)), ("till", json!(5_000_000_000u64)), ("lines", json!(["cpu celsius"])), ("lines", json!([7])), ("picked", json!("now")), ("over", json!(1))] {
        let mut wrong = asked.clone();
        wrong[name] = value;
        assert_eq!(pcs::history_asked(&wrong), None, "{name}");
    }
    let mut more = asked.clone();
    more["path"] = json!("C:\\");
    assert_eq!(pcs::history_asked(&more), None, "something else besides");
    let mut many = asked.clone();
    many["lines"] = json!((0..65).map(|n| format!("k{n}")).collect::<Vec<_>>());
    assert_eq!(pcs::history_asked(&many), None);
}
