//! A receiver and a sender, both this module's, on this PC's loopback, over TLS: what a LocalSend device sees of
//! Glance, and Glance of it.

use super::*;
use std::sync::Condvar;

#[path = "cloud_tests.rs"]
mod cloud_tests;
#[path = "page_tests.rs"]
mod page_tests;
#[path = "pcs_tests.rs"]
mod pcs_tests;

/// What Glance would be told, and how it answers when asked: at once, or after the user thought `thinks` (none, where
/// the asking was withdrawn meanwhile).
#[derive(Default)]
struct Heard {
    events: Mutex<Vec<Event>>,
    asked: Mutex<Vec<Asked>>,
    answer: Option<Answer>,
    thinks: Duration,
    withdrawn: (Mutex<bool>, Condvar),
    /// The questions asked, and the reply each is given (none: as with no Glance).
    questions: Mutex<Vec<Value>>,
    reply: Mutex<Option<Result<Value, Unreplied>>>,
    /// How long Glance takes to reply to a question.
    replies_in: Mutex<Duration>,
}

impl Told for Heard {
    fn ask(&self, asked: &Asked) -> Option<Answer> {
        self.asked.lock().unwrap().push(asked.clone());
        let (withdrawn, told) = &self.withdrawn;
        let (withdrawn, _) = told.wait_timeout_while(withdrawn.lock().unwrap(), self.thinks, |withdrawn| !*withdrawn).unwrap();
        if *withdrawn { None } else { self.answer }
    }

    fn withdraw(&self) {
        *self.withdrawn.0.lock().unwrap() = true;
        self.withdrawn.1.notify_all();
    }

    fn tell(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }

    fn question(&self, question: &Value, _: Duration) -> Result<Value, Unreplied> {
        self.questions.lock().unwrap().push(question.clone());
        std::thread::sleep(*self.replies_in.lock().unwrap());
        self.reply.lock().unwrap().clone().unwrap_or(Err(Unreplied::NoGlance))
    }
}

fn folder(name: &str) -> PathBuf {
    let folder = crate::test_path(&format!("nearby-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

struct Both {
    receiver: Arc<Receiver>,
    heard: Arc<Heard>,
    kept: Arc<Mutex<Kept>>,
    sender: tls::Own,
    /// Where the sender's certificate is kept.
    sender_folder: PathBuf,
    me: Info,
    device: Device,
}

/// A receiver answering `answer` when it asks, serving on the loopback; a sender with a certificate of its own.
fn both(name: &str, answer: Option<Answer>, kept: Kept) -> Both {
    thinking(name, answer, Duration::ZERO, kept)
}

/// The same, its user answering after thinking `thinks`.
fn thinking(name: &str, answer: Option<Answer>, thinks: Duration, kept: Kept) -> Both {
    thinking_on(name, answer, thinks, kept, TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap())
}

/// The same, serving on `listener`.
fn thinking_on(name: &str, answer: Option<Answer>, thinks: Duration, kept: Kept, listener: TcpListener) -> Both {
    let dir = folder(name);
    let heard = Arc::new(Heard { answer, thinks, ..Heard::default() });
    let kept = Arc::new(Mutex::new(kept));
    let (reading, keeping) = (kept.clone(), kept.clone());
    let port = listener.local_addr().unwrap().port();
    let info = Info { alias: "Glance PC".into(), device_model: Some("Windows".into()), device_type: Some("desktop".into()), port: Some(port), protocol: Some("https".into()), machine: Some(super::pair::machine_of(name)), ..Info::default() };
    let told: Arc<dyn Told> = heard.clone();
    let own = tls::Own::in_folder(&dir.join("receiver")).unwrap();
    let across = Arc::new(across::Across::in_folder(&dir.join("receiver"), own.identity()));
    let receiver = Arc::new(Receiver::new(own, across, info, dir.join("inbox"), told, move || reading.lock().unwrap().clone(), move |change| change(&mut keeping.lock().unwrap())).unwrap());
    let serving = receiver.clone();
    std::thread::spawn(move || serving.serve(listener));
    let sender_folder = dir.join("sender");
    let sender = tls::Own::in_folder(&sender_folder).unwrap();
    let me = Info { alias: "Galaxy Z Fold6".into(), device_model: Some("Samsung".into()), device_type: Some("mobile".into()), fingerprint: sender.fingerprint.clone(), port: Some(1), ..Info::default() };
    let device = Device { fingerprint: receiver.own.fingerprint.clone(), alias: "Glance PC".into(), model: None, kind: None, address: IpAddr::from([127, 0, 0, 1]), port, https: true, glance: true, pairs: true, heard: Instant::now(), proven: false };
    Both { receiver, heard, kept, sender, sender_folder, me, device }
}

/// Waits for `so`, 10 s at most.
fn till(so: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !so() {
        assert!(Instant::now() < until, "it never came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Files named `names`, each of its own bytes, in a folder of the test's.
/// Files written for sending, each named as it is told (a folder's file by its place in the folder).
fn files(name: &str, contents: &[(&str, &[u8])]) -> Vec<link::Outgoing> {
    let dir = folder(&format!("{name}-files"));
    std::fs::create_dir_all(&dir).unwrap();
    contents.iter().enumerate().map(|(at, (file, bytes))| {
        let path = dir.join(format!("{at}"));
        std::fs::write(&path, bytes).unwrap();
        link::Outgoing::File { path, name: file.to_string() }
    }).collect()
}

fn sent(both: &Both, files: &[link::Outgoing]) -> Vec<send::State> {
    sent_as(both, files, &send::Job::default())
}

/// What a sending of `files`, as `job`, was told to Glance as, state by state.
fn sent_as(both: &Both, files: &[link::Outgoing], job: &send::Job) -> Vec<send::State> {
    let states = Arc::new(Heard::default());
    let told: Arc<dyn Told> = states.clone();
    send::send(&both.sender, &both.me, &both.device, files, 7, &told, job);
    let events = states.events.lock().unwrap();
    events.iter().map(|event| match event {
        Event::Sending { job: 7, state } => state.clone(),
        other => panic!("not a sending's state: {other:?}"),
    }).collect()
}

/// What came, as Glance was told at the end.
fn came(heard: &Heard) -> Option<(Sender, Vec<Came>, Option<String>)> {
    heard.events.lock().unwrap().iter().find_map(|event| match event {
        Event::Came { from, files, short, .. } => Some((from.clone(), files.clone(), short.clone())),
        _ => None,
    })
}

/// A device not trusted is asked about; taken, its files come into the inbox under names of this PC's, whole and
/// marked as from the Internet, Glance told of them by the names they came with; trusted then (by the certificate it
/// presented), it is not asked about again.
#[test]
fn a_sending_asked_about_and_taken_comes_whole() {
    let both = both("taken", Some(Answer { take: true, trust: true }), Kept { on: true, ..Kept::default() });
    // (One of them sent from a folder, named by its place there: it comes by that place, its folder kept.)
    let paths = files("taken", &[("IMG_20261112_143012.jpg", b"a photo's bytes"), ("trip/notes.txt", b"words")]);
    let states = sent(&both, &paths);
    assert_eq!(states.first(), Some(&send::State::Waiting));
    assert_eq!(states.last(), Some(&send::State::Sent));
    let asked = both.heard.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].from.alias, "Galaxy Z Fold6");
    assert!(asked[0].from.verified, "it presented its certificate");
    assert_eq!(asked[0].from.fingerprint, both.sender.fingerprint);
    let (from, files, short) = came(&both.heard).expect("told what came");
    assert_eq!(from.fingerprint, both.sender.fingerprint);
    assert!(short.is_none());
    let mut names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["IMG_20261112_143012.jpg", "trip/notes.txt"]);
    for file in &files {
        assert!(!file.file.contains(['/', '\\']) && file.file != file.name, "named by this PC");
        let path = both.receiver.inbox().join(&file.file);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes, if file.name == "trip/notes.txt" { &b"words"[..] } else { &b"a photo's bytes"[..] });
        let zone = std::fs::read_to_string(format!("{}:Zone.Identifier", path.display())).unwrap();
        assert!(zone.contains("ZoneId=3"));
    }
    assert!(files.iter().any(|file| file.file.ends_with(".jpg")));
    assert!(std::fs::read_dir(both.receiver.inbox()).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().ends_with(UNFINISHED)));
    let kept = both.kept.lock().unwrap().clone();
    assert_eq!(kept.trusted.len(), 1);
    assert_eq!(kept.trusted[0].fingerprint, both.sender.fingerprint);
    // Written down for Glance, whatever it was told.
    let receipts: Vec<Receipt> = std::fs::read_dir(Receipt::folder(both.receiver.inbox())).unwrap().flatten().map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap()).collect();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].files, files);
    // Trusted now: sent again, not asked about.
    assert_eq!(sent(&both, &paths).last(), Some(&send::State::Sent));
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1);
}

/// Turned down (or not answered at all: no Glance), the sender is told it was refused, and nothing comes.
#[test]
fn a_sending_refused_comes_to_nothing() {
    for answer in [Some(Answer { take: false, trust: false }), None] {
        let both = both("refused", answer, Kept { on: true, ..Kept::default() });
        let paths = files("refused", &[("a.jpg", b"x")]);
        assert_eq!(sent(&both, &paths).last(), Some(&send::State::Refused));
        assert!(came(&both.heard).is_none());
        assert!(both.kept.lock().unwrap().trusted.is_empty());
    }
    // Others turned away as the user chose: not even asked.
    let both = both("refused-all", Some(Answer { take: true, trust: true }), Kept { on: true, others_refused: true, ..Kept::default() });
    assert_eq!(sent(&both, &files("refused-all", &[("a.jpg", b"x")])).last(), Some(&send::State::Refused));
    assert!(both.heard.asked.lock().unwrap().is_empty());
}

/// A plain request on a TLS connection that presents no certificate: what a receiver answers, by its status and body.
fn without_certificate(both: &Both, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
    posted(both, path, body, false)
}

/// The same, presenting the sender's certificate where `presenting`.
fn posted(both: &Both, path: &str, body: &[u8], presenting: bool) -> (u16, Vec<u8>) {
    let config = if presenting { both.sender.client(&both.receiver.own.fingerprint).unwrap() } else { both.sender.client_anonymous(&both.receiver.own.fingerprint) };
    let socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, both.device.port)).unwrap();
    let tls = rustls::ClientConnection::new(config, rustls::pki_types::ServerName::IpAddress(both.device.address.into())).unwrap();
    let mut stream = rustls::StreamOwned::new(tls, socket);
    http::ask(&mut stream, "POST", &format!("{API}{path}"), "127.0.0.1", body.len() as u64, true).unwrap();
    stream.write_all(body).unwrap();
    stream.flush().unwrap();
    let mut head = http::head(&mut stream, true).unwrap().unwrap();
    let answer = http::Body::of(&mut head, &mut stream, true).unwrap().whole(1 << 16).unwrap();
    (head.status, answer)
}

/// A device is trusted only by the certificate it presents: one that only says a trusted device's fingerprint
/// (presenting none) is asked about, and, taken with "trust" asked for, is trusted no more for that (it cannot be).
#[test]
fn a_fingerprint_only_said_is_never_trusted() {
    let both = both("claimed", Some(Answer { take: true, trust: true }), Kept { on: true, ..Kept::default() });
    let mut sender = Sender { alias: "Fold".into(), model: None, kind: None, fingerprint: both.sender.fingerprint.clone(), verified: true, address: IpAddr::from([127, 0, 0, 1]), glance: false };
    both.kept.lock().unwrap().trust(&sender);
    let offer = json!({ "info": { "alias": "Fold", "version": "2.1", "fingerprint": both.sender.fingerprint, "deviceType": "mobile" }, "files": { "a": { "id": "a", "fileName": "a.jpg", "size": 1, "fileType": "image/jpeg" } } }).to_string();
    let (status, body) = without_certificate(&both, "/prepare-upload", offer.as_bytes());
    assert_eq!(status, 200, "asked about, and taken");
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1);
    assert!(!both.heard.asked.lock().unwrap()[0].from.verified);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    assert!(answer["sessionId"].is_string() && answer["files"]["a"].is_string());
    // Not trusted by what it only said, though "trust" was answered.
    sender.verified = false;
    let mut kept = Kept::default();
    kept.trust(&sender);
    assert!(kept.trusted.is_empty());
    assert!(!kept.trusts(&sender));
}

/// A file not as its hash said is refused (422) and not kept; one with a token not its own, or for a receiving that is
/// not, is refused (403); a second offer while one is being received waits its turn (409).
#[test]
fn files_not_as_offered_are_refused() {
    let both = both("checked", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let wrong_hash = "0".repeat(64);
    let offer = json!({ "info": { "alias": "Fold", "fingerprint": both.sender.fingerprint }, "files": { "a": { "id": "a", "fileName": "a.jpg", "size": 5, "fileType": "image/jpeg", "sha256": wrong_hash }, "b": { "id": "b", "fileName": "b.jpg", "size": 3, "fileType": "image/jpeg" } } }).to_string();
    let (status, body) = without_certificate(&both, "/prepare-upload", offer.as_bytes());
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    let session = answer["sessionId"].as_str().unwrap();
    let token = answer["files"]["a"].as_str().unwrap();
    assert_eq!(without_certificate(&both, "/prepare-upload", offer.as_bytes()).0, 409);
    assert_eq!(without_certificate(&both, &format!("/upload?sessionId={session}&fileId=a&token=nope"), b"hello").0, 403);
    assert_eq!(without_certificate(&both, &format!("/upload?sessionId=other&fileId=a&token={token}"), b"hello").0, 403);
    assert_eq!(without_certificate(&both, &format!("/upload?sessionId={session}&fileId=a&token={token}"), b"hello").0, 422);
    assert_eq!(std::fs::read_dir(both.receiver.inbox()).unwrap().count(), 0, "nothing kept of it");
    // Cancelled: over, Glance told nothing came.
    assert_eq!(without_certificate(&both, &format!("/cancel?sessionId={session}"), b"").0, 200);
    let (_, files, short) = came(&both.heard).unwrap();
    assert!(files.is_empty() && short.is_some());
}

/// An upload refused before its body is read is still answered: the sender, sending on, reads the refusal (the
/// connection is not reset under it).
#[test]
fn an_upload_refused_unread_is_answered() {
    let both = both("refused-unread", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let offer = json!({ "info": { "alias": "Fold", "fingerprint": both.sender.fingerprint }, "files": { "a": { "id": "a", "fileName": "a.bin", "size": 4 << 20, "fileType": "application/octet-stream" } } }).to_string();
    let answer: Value = serde_json::from_slice(&without_certificate(&both, "/prepare-upload", offer.as_bytes()).1).unwrap();
    let session = answer["sessionId"].as_str().unwrap();
    for _ in 0..5 {
        assert_eq!(without_certificate(&both, &format!("/upload?sessionId={session}&fileId=a&token=nope"), &vec![1u8; 4 << 20]).0, 403);
    }
}

/// The most a sending may be is what the station keeps room for (the drive leaving room too), and what Glance's app is
/// told: an offer of that much is taken, one byte more is refused up front (403), as is a file beyond the most a file
/// may be.
#[test]
fn offers_are_taken_within_the_limits_told() {
    let both = both("limits", None, Kept { on: true, most_file: Some(6), most_sending: Some(10), ..Kept::default() });
    assert_eq!(both.receiver.limits(), (6, Some(10)));
    let offer = |sizes: &[u64]| {
        let files: serde_json::Map<String, Value> = sizes.iter().enumerate().map(|(at, size)| (at.to_string(), json!({ "id": at.to_string(), "fileName": "a.jpg", "size": size, "fileType": "image/jpeg" }))).collect();
        json!({ "info": { "alias": "Fold", "fingerprint": both.sender.fingerprint }, "files": files }).to_string()
    };
    // (Presenting no certificate, it is refused before any asking: the user answers nothing here.)
    assert_eq!(without_certificate(&both, "/prepare-upload", offer(&[6, 5]).as_bytes()).0, 403, "beyond the sending's most");
    assert_eq!(without_certificate(&both, "/prepare-upload", offer(&[7]).as_bytes()).0, 403, "beyond a file's most");
    assert!(both.heard.asked.lock().unwrap().is_empty(), "refused before its user was asked");
    // Within them, it goes on to be asked about (its user answers nothing: refused then, but asked).
    assert_eq!(without_certificate(&both, "/prepare-upload", offer(&[6, 4]).as_bytes()).0, 403);
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1);
}

/// Running to send alone (receiving off), this PC answers who it is but takes nothing, not even from a device trusted,
/// and asks its user nothing.
#[test]
fn not_receiving_takes_nothing() {
    let both = both("not-receiving", Some(Answer { take: true, trust: true }), Kept { send: true, ..Kept::default() });
    (both.receiver.keep)(&|kept: &mut Kept| kept.trusted.push(super::Trusted { fingerprint: both.sender.fingerprint.clone(), ..Default::default() }));
    let offer = json!({ "info": { "alias": "Fold", "fingerprint": both.sender.fingerprint }, "files": { "a": { "id": "a", "fileName": "a.jpg", "size": 1, "fileType": "image/jpeg" } } }).to_string();
    assert_eq!(without_certificate(&both, "/prepare-upload", offer.as_bytes()).0, 403);
    assert!(both.heard.asked.lock().unwrap().is_empty());
    let info = json!({ "alias": "Fold", "version": "2.1", "fingerprint": both.sender.fingerprint, "port": 53317 }).to_string();
    assert_eq!(without_certificate(&both, "/register", info.as_bytes()).0, 200);
}

/// What this PC is called to devices nearby is its one name, as it is now.
#[test]
fn called_by_its_one_name() {
    let both = both("named", None, Kept { name: "书房".into(), ..Kept::default() });
    assert_eq!(both.receiver.me().alias, "书房");
    (both.receiver.keep)(&|kept: &mut Kept| kept.name = String::new());
    assert_eq!(both.receiver.me().alias, "Glance PC", "no name: as it was started");
}

/// A device that registers is known (by the fingerprint it said, presenting no certificate), and told of this PC.
#[test]
fn a_device_registering_is_known_and_answered() {
    let both = both("register", None, Kept::default());
    let info = json!({ "alias": "iPhone 15", "version": "2.1", "deviceModel": "iPhone", "deviceType": "mobile", "fingerprint": "abc123", "port": 53317, "protocol": "https", "download": false }).to_string();
    let (status, body) = without_certificate(&both, "/register", info.as_bytes());
    assert_eq!(status, 200);
    let answer: Info = serde_json::from_slice(&body).unwrap();
    assert_eq!(answer.alias, "Glance PC");
    assert_eq!(answer.fingerprint, both.receiver.own.fingerprint);
    let devices = both.receiver.devices_now();
    assert_eq!(devices.len(), 1);
    assert_eq!((devices[0].alias.as_str(), devices[0].fingerprint.as_str(), devices[0].port), ("iPhone 15", "ABC123", 53317));
    // And this PC registering with another, as it does with one it hears announce itself: told of it back.
    let other = super::send::register(&both.sender, &both.me, IpAddr::from([127, 0, 0, 1]), &Info { port: Some(both.device.port), protocol: Some("https".into()), fingerprint: both.receiver.own.fingerprint.clone(), ..Info::default() }).unwrap();
    assert_eq!(other.alias, "Glance PC");
}

/// A sender talks only to the receiver of the fingerprint it was told: another certificate is not talked to, and the
/// device is not reached there (it may be sent to another way: nothing is told of how the sending ended).
#[test]
fn a_receiver_of_another_certificate_is_not_sent_to() {
    let both = both("pinned", Some(Answer { take: true, trust: false }), Kept::default());
    let mut device = both.device.clone();
    device.fingerprint = "00".repeat(32);
    let states = Arc::new(Heard::default());
    let told: Arc<dyn Told> = states.clone();
    assert!(!send::send(&both.sender, &both.me, &device, &files("pinned", &[("a.jpg", b"x")]), 1, &told, &send::Job::default()));
    let told_states: Vec<Event> = states.events.lock().unwrap().clone();
    assert!(matches!(told_states.as_slice(), [Event::Sending { state: send::State::Waiting, .. }]), "{told_states:?}");
    assert!(both.heard.asked.lock().unwrap().is_empty());
}

/// A device where nothing answers is not reached: nothing is told of how the sending ended (it may go another way). One
/// reached that turns it down has it ended so.
#[test]
fn a_device_not_answering_is_not_reached() {
    let both = both("unreached", Some(Answer { take: false, trust: false }), Kept { on: true, ..Kept::default() });
    let mut away = both.device.clone();
    // (A port where nothing listens: one taken and let go.)
    away.port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let states = Arc::new(Heard::default());
    let told: Arc<dyn Told> = states.clone();
    assert!(!send::send(&both.sender, &both.me, &away, &files("unreached", &[("a.jpg", b"x")]), 1, &told, &send::Job::default()));
    assert!(states.events.lock().unwrap().iter().all(|event| matches!(event, Event::Sending { state: send::State::Waiting, .. })));
    assert!(send::send(&both.sender, &both.me, &both.device, &files("unreached", &[("a.jpg", b"x")]), 2, &told, &send::Job::default()));
    let last = states.events.lock().unwrap().last().cloned();
    assert!(matches!(last, Some(Event::Sending { job: 2, state: send::State::Refused })), "{last:?}");
}

/// A device that takes the connection and says nothing over TLS is not reached, and soon: its handshake is given as
/// long as reaching it, not the time a device's user has to answer (nor may the sending be cancelled meanwhile).
#[test]
fn a_device_silent_on_its_handshake_is_not_reached() {
    let both = both("silent", None, Kept { on: true, ..Kept::default() });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut silent = both.device.clone();
    silent.port = listener.local_addr().unwrap().port();
    // (The connection taken and held, nothing said on it.)
    let held = std::thread::spawn(move || listener.accept().map(|(stream, _)| stream));
    let states = Arc::new(Heard::default());
    let told: Arc<dyn Told> = states.clone();
    let began = std::time::Instant::now();
    assert!(!send::send(&both.sender, &both.me, &silent, &files("silent", &[("a.jpg", b"x")]), 1, &told, &send::Job::default()));
    assert!(began.elapsed() < std::time::Duration::from_secs(10), "{:?}", began.elapsed());
    assert!(states.events.lock().unwrap().iter().all(|event| matches!(event, Event::Sending { state: send::State::Waiting, .. })));
    drop(held.join());
}

/// A device found is trusted only once it proves the certificate it announced: reached pinned to it, it says who it
/// is, and one that holds another (or speaks plain HTTP) proves nothing.
#[test]
fn a_device_found_proves_its_certificate() {
    let both = both("proven", None, Kept::default());
    let info = send::proven(&both.sender, &both.device).unwrap();
    assert_eq!(info.alias, "Glance PC");
    let mut other = both.device.clone();
    other.fingerprint = "00".repeat(32);
    assert!(send::proven(&both.sender, &other).is_err());
    let mut plain = both.device.clone();
    plain.https = false;
    assert!(send::proven(&both.sender, &plain).is_err());
    let mut kept = Kept::default();
    assert!(info.glance, "a Glance PC says it is one");
    kept.trust_proven(&both.device.fingerprint.to_ascii_lowercase(), &info.alias, Some("desktop".into()), info.glance, false);
    assert!(kept.trusted[0].glance);
    let sender = Sender { alias: "Glance PC".into(), model: None, kind: None, fingerprint: both.device.fingerprint.clone(), verified: true, address: both.device.address, glance: true };
    assert!(kept.trusts(&sender));
    assert!(!kept.trusts(&Sender { verified: false, ..sender }), "only on its certificate presented");
}

/// Names a sending gives are shown without any folder of the sender's, nor what cannot stand in a name.
#[test]
fn names_given_are_only_names() {
    assert_eq!(shown_name("../../Windows/evil.exe"), "evil.exe");
    assert_eq!(shown_name("C:\\a\\b.txt"), "b.txt");
    assert_eq!(shown_name("con<>:|?*.jpg"), "con.jpg");
    assert_eq!(shown_name(".."), "file");
    assert_eq!(shown_name("  "), "file");
    // A file of a folder sent keeps its place in it, and never reaches out of the folder it is put in.
    assert_eq!(shown_path("报价资料/图纸/外壳正视图.dwg"), "报价资料/图纸/外壳正视图.dwg");
    assert_eq!(shown_path("../../Windows/./evil.exe"), "Windows/evil.exe");
    assert_eq!(shown_path("C:\\a\\b.txt"), "C/a/b.txt");
    assert_eq!(shown_path("a//b?/ c. /d.txt"), "a/b/c/d.txt");
    assert_eq!(shown_path("../.."), "file");
    assert_eq!(shown_path("一.jpg"), "一.jpg");
    assert_eq!(extension("a.JPG"), "jpg");
    assert_eq!(extension("a.tar.gz"), "gz");
    assert_eq!(extension("a.j p g"), "");
    assert_eq!(extension("noext"), "");
}

/// A sending cancelled while the device's user is asked about it ends at once, cancelled, and the device is told: its
/// asking is taken back from its user.
#[test]
fn a_sending_cancelled_while_its_user_is_asked_is_taken_back() {
    let both = thinking("withdrawn", Some(Answer { take: true, trust: false }), Duration::from_secs(20), Kept { on: true, ..Kept::default() });
    let paths = files("withdrawn", &[("a.jpg", b"x")]);
    let job = Arc::new(send::Job::default());
    let cancelling = job.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        cancelling.cancel();
    });
    let began = Instant::now();
    let states = sent_as(&both, &paths, &job);
    assert_eq!(states.last(), Some(&send::State::Cancelled));
    assert!(began.elapsed() < Duration::from_secs(3), "ended as it was cancelled, not as its user answered");
    // (Told on a connection of its own: looked for a while.)
    let until = Instant::now() + Duration::from_secs(5);
    while !*both.heard.withdrawn.0.lock().unwrap() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(*both.heard.withdrawn.0.lock().unwrap(), "the asking taken back");
    assert!(came(&both.heard).is_none());
}

/// Cancelled before the device is reached, or while it is being reached, nothing of a sending goes to it (words would be
/// in its offer), and no other sending of this PC's to it is taken back.
#[test]
fn a_sending_cancelled_as_its_device_is_reached_is_not_offered() {
    let both = both("cancelled-early", Some(Answer { take: true, trust: true }), Kept { on: true, ..Kept::default() });
    let words = [link::Outgoing::Words { words: "a password".into(), name: "a password.txt".into() }];
    let (_, upload) = three_offered(&both);
    // (Reached through a way that takes a while to open.)
    let slow = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut device = both.device.clone();
    device.port = slow.local_addr().unwrap().port();
    let to = SocketAddr::new(both.device.address, both.device.port);
    std::thread::spawn(move || {
        let (came, _) = slow.accept().unwrap();
        std::thread::sleep(Duration::from_millis(600));
        let there = TcpStream::connect(to).unwrap();
        for (mut from, mut into) in [(came.try_clone().unwrap(), there.try_clone().unwrap()), (there, came)] {
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from, &mut into);
                let _ = into.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    for (device, cancelled_after) in [(&both.device, None), (&device, Some(Duration::from_millis(200)))] {
        let job = Arc::new(send::Job::default());
        match cancelled_after {
            None => job.cancel(),
            Some(after) => {
                let job = job.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(after);
                    job.cancel();
                });
            }
        }
        let states = Arc::new(Heard::default());
        let told: Arc<dyn Told> = states.clone();
        assert!(send::send(&both.sender, &both.me, device, &words, 1, &told, &job));
        assert!(matches!(states.events.lock().unwrap().last(), Some(Event::Sending { state: send::State::Cancelled, .. })));
    }
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1, "asked about the files alone");
    assert!(receipts(&both).is_empty(), "no words came");
    assert_eq!(without_certificate(&both, &upload("a"), b"hello").0, 200, "the files' sending goes on");
}

/// A sending the device took before it was cancelled was sent, and is said to be: words are there once they are answered.
#[test]
fn a_sending_taken_before_it_was_cancelled_was_sent() {
    let dir = folder("cancelled-late");
    let job = Arc::new(send::Job::default());
    let cancelling = job.clone();
    let device = answering(&tls::Own::in_folder(&dir.join("device")).unwrap(), move |_| {
        cancelling.cancel();
        204
    });
    let own = tls::Own::in_folder(&dir.join("sender")).unwrap();
    let me = Info { alias: "Glance PC".into(), fingerprint: own.fingerprint.clone(), port: Some(1), ..Info::default() };
    let states = Arc::new(Heard::default());
    let told: Arc<dyn Told> = states.clone();
    assert!(send::send(&own, &me, &device, &[link::Outgoing::Words { words: "hello".into(), name: "hello.txt".into() }], 1, &told, &job));
    let last = states.events.lock().unwrap().last().cloned();
    assert!(matches!(last, Some(Event::Sending { state: send::State::Sent, .. })), "{last:?}");
}

/// A device (on the loopback, by `own`'s certificate) that asks for the PIN "1234": an offer without it, or with
/// another, turned down at once (401); with it, nothing wanted (204).
fn asking_for_a_pin(own: &tls::Own) -> Device {
    answering(own, |head| if head.query("pin") == Some("1234") { 204 } else { 401 })
}

/// A device (on the loopback, by `own`'s certificate) that answers each request, come whole, with the status `answer`
/// gives by its head.
fn answering(own: &tls::Own, answer: impl Fn(&http::Head) -> u16 + Send + Sync + 'static) -> Device {
    answering_with(own, move |head| (answer(head), None))
}

/// The same, answering with a status and what `answer` says beside it.
fn answering_with(own: &tls::Own, answer: impl Fn(&http::Head) -> (u16, Option<String>) + Send + Sync + 'static) -> Device {
    let answer = Arc::new(answer);
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = own.server().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (config, answer) = (config.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut stream = rustls::StreamOwned::new(rustls::ServerConnection::new(config).unwrap(), stream);
                let Ok(Some(mut head)) = http::head(&mut stream, false) else { return };
                let _ = http::Body::of(&mut head, &mut stream, false).and_then(|body| body.whole(1 << 20));
                let (status, said) = answer(&head);
                let _ = http::answer(&mut stream, status, said.as_deref());
            });
        }
    });
    Device { fingerprint: own.fingerprint.clone(), alias: "iPhone 15".into(), model: None, kind: Some("mobile".into()), address: IpAddr::from([127, 0, 0, 1]), port, https: true, glance: false, pairs: false, heard: Instant::now(), proven: false }
}

/// A device's user may take some of what is offered (LocalSend lets them pick) or none of it (answered as a message shown
/// there is, that nothing is to come): only what was all taken is told as sent.
#[test]
fn what_was_not_taken_is_not_told_as_sent() {
    let both = both("not-taken", None, Kept::default());
    let some = files("not-taken", &[("a.txt", b"one"), ("b.txt", b"two")]);
    let words = || link::Outgoing::Words { words: "hello".into(), name: "text.txt".into() };
    let ends = |device: &Device, things: &[link::Outgoing]| {
        let heard = Arc::new(Heard::default());
        let told: Arc<dyn Told> = heard.clone();
        send::send(&both.sender, &both.receiver.info, device, things, 1, &told, &send::Job::default());
        let last = heard.events.lock().unwrap().iter().rev().find_map(|event| match event { Event::Sending { state, .. } => Some(state.clone()), _ => None });
        last.unwrap()
    };
    let nothing_to_come = answering(&both.sender, |_| 204);
    assert_eq!(ends(&nothing_to_come, &[words()]), send::State::Sent);
    assert_eq!(ends(&nothing_to_come, &some), send::State::Refused);
    assert_eq!(ends(&nothing_to_come, &[words(), some[0].clone()]), send::State::Refused);
    let taking = |tokens: Value| answering_with(&both.sender, move |head| (200, head.path.ends_with("/prepare-upload").then(|| json!({ "sessionId": "s", "files": tokens }).to_string())));
    assert_eq!(ends(&taking(json!({})), &some), send::State::Refused);
    assert_eq!(ends(&taking(json!({ "f1": "t" })), &some), send::State::SentPart { sent: 1, of: 2 });
    assert_eq!(ends(&taking(json!({ "f0": "t", "f1": "t" })), &some), send::State::Sent);
}

/// Gives the PINs in `given`, one each time a PIN is asked for (cancels the sending where none is left), and keeps the
/// states told.
struct Giving {
    job: Arc<send::Job>,
    given: Mutex<Vec<&'static str>>,
    states: Mutex<Vec<send::State>>,
}

impl Told for Giving {
    fn ask(&self, _: &Asked) -> Option<Answer> {
        None
    }

    fn question(&self, _: &Value, _: Duration) -> Result<Value, Unreplied> {
        Err(Unreplied::NoGlance)
    }

    fn withdraw(&self) {}

    fn tell(&self, event: Event) {
        let Event::Sending { state, .. } = event else { return };
        if matches!(state, send::State::Pin { .. }) {
            let mut given = self.given.lock().unwrap();
            if given.is_empty() {
                self.job.cancel();
            } else {
                self.job.give_pin(given.remove(0).to_string());
            }
        }
        self.states.lock().unwrap().push(state);
    }
}

/// A device asking for a PIN is offered again with each one Glance gives: told how many it turned down, then sent
/// with the right one. Cancelled while one is waited for, it ends at once.
#[test]
fn a_pin_asked_for_is_given_and_tried_again() {
    let dir = folder("pin");
    let device = asking_for_a_pin(&tls::Own::in_folder(&dir.join("device")).unwrap());
    let own = tls::Own::in_folder(&dir.join("sender")).unwrap();
    let me = Info { alias: "Glance PC".into(), fingerprint: own.fingerprint.clone(), port: Some(1), ..Info::default() };
    let words = [link::Outgoing::Words { words: "hello".into(), name: "hello.txt".into() }];
    let send_giving = |given: Vec<&'static str>| {
        let job = Arc::new(send::Job::default());
        let giving = Arc::new(Giving { job: job.clone(), given: Mutex::new(given), states: Mutex::default() });
        let told: Arc<dyn Told> = giving.clone();
        send::send(&own, &me, &device, &words, 7, &told, &job);
        let states = giving.states.lock().unwrap().clone();
        states
    };
    assert_eq!(send_giving(vec!["0000", "1234"]), [send::State::Waiting, send::State::Pin { tried: 0 }, send::State::Pin { tried: 1 }, send::State::Sent]);
    let began = Instant::now();
    assert_eq!(send_giving(Vec::new()).last(), Some(&send::State::Cancelled));
    assert!(began.elapsed() < Duration::from_secs(3));
}

/// A file that fails again and again, never further than before, holds the receiving only so long: begun over while something
/// new came lately, then no more, and the receiving is given up as nothing comes. A file not begun yet still is.
#[test]
fn a_file_failing_again_and_again_is_given_up() {
    let both = both("failing", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let (_, upload) = three_offered(&both);
    let session = |change: &dyn Fn(&mut Session)| change(both.receiver.session.lock().unwrap().as_mut().expect("the receiving going on"));
    let long_ago = Instant::now() - IDLE - Duration::from_secs(1);
    session(&|session| session.gained = long_ago);
    assert_eq!(without_certificate(&both, &upload("a"), b"hel").0, 400);
    session(&|session| assert!(session.gained > long_ago));
    assert_eq!(without_certificate(&both, &upload("a"), b"hell").0, 400);
    session(&|session| session.gained = long_ago);
    assert_eq!(without_certificate(&both, &upload("a"), b"hell").0, 403);
    both.receiver.expire();
    session(&|session| session.touched = long_ago);
    both.receiver.expire();
    assert!(both.receiver.session.lock().unwrap().is_none());
    assert_eq!(came(&both.heard).unwrap().2.as_deref(), Some("nothing came for too long"));
}

/// Words sent as a message (one text "file", its words as its preview) are taken as words: asked about as any sending
/// is (Glance shown their first words), answered 204 (nothing to upload), nothing written into the inbox, and written
/// down for Glance as a receiving of their own. From a device trusted they come while another sending is received too.
#[test]
fn words_sent_come_as_words() {
    let both = both("words", Some(Answer { take: true, trust: true }), Kept { on: true, ..Kept::default() });
    let words = "https://example.com/a?b=1";
    let offer = |words: &str| json!({ "info": { "alias": "Galaxy Z Fold6", "version": "2.1", "fingerprint": both.sender.fingerprint, "deviceType": "mobile" }, "files": { "m": { "id": "m", "fileName": "m.txt", "size": words.len(), "fileType": "text/plain", "preview": words } } }).to_string();
    let (status, _) = posted(&both, "/prepare-upload", offer(words).as_bytes(), true);
    assert_eq!(status, 204);
    let asked = both.heard.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].files[0].words.as_deref(), Some(words));
    let (from, files, short) = came(&both.heard).expect("told what came");
    assert_eq!(from.fingerprint, both.sender.fingerprint);
    assert!(files.is_empty() && short.is_none());
    assert!(std::fs::read_dir(both.receiver.inbox()).map_or(true, |mut entries| entries.next().is_none()), "nothing uploaded");
    let receipts = || -> Vec<Receipt> { std::fs::read_dir(Receipt::folder(both.receiver.inbox())).unwrap().flatten().map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap()).collect() };
    let written = receipts();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].words, [words]);
    assert!(written[0].files.is_empty());
    // Trusted now: words sent while files are being received come too, unasked.
    let files_offer = json!({ "info": { "alias": "Galaxy Z Fold6", "version": "2.1", "fingerprint": both.sender.fingerprint, "deviceType": "mobile" }, "files": { "a": { "id": "a", "fileName": "a.jpg", "size": 3, "fileType": "image/jpeg" } } }).to_string();
    assert_eq!(posted(&both, "/prepare-upload", files_offer.as_bytes(), true).0, 200);
    assert_eq!(posted(&both, "/prepare-upload", offer("second").as_bytes(), true).0, 204);
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1);
    assert_eq!(receipts().iter().filter(|receipt| receipt.words == ["second"]).count(), 1);
}

/// Words this PC sends go as LocalSend sends text: alone, a message (taken as words, nothing uploaded, nothing in the
/// inbox); with a file, a text file of their own bytes (UTF-8, nothing before them) beside it, by the name told.
#[test]
fn words_this_pc_sends_go_as_words() {
    let both = both("sending-words", Some(Answer { take: true, trust: true }), Kept { on: true, ..Kept::default() });
    let words = "周四开会 https://example.com/a?b=1";
    let alone = [link::Outgoing::Words { words: words.into(), name: "周四开会.txt".into() }];
    assert_eq!(sent(&both, &alone).last(), Some(&send::State::Sent));
    let receipts = || -> Vec<Receipt> { std::fs::read_dir(Receipt::folder(both.receiver.inbox())).unwrap().flatten().map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap()).collect() };
    let written = receipts();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].words, [words]);
    assert!(written[0].files.is_empty());
    assert!(std::fs::read_dir(both.receiver.inbox()).map_or(true, |entries| entries.flatten().all(|entry| entry.path() == Receipt::folder(both.receiver.inbox()))), "nothing uploaded");
    // With a file: both come as files.
    let mut with = files("sending-words", &[("a.jpg", b"a photo's bytes")]);
    with.push(link::Outgoing::Words { words: words.into(), name: "周四开会.txt".into() });
    assert_eq!(sent(&both, &with).last(), Some(&send::State::Sent));
    let came = receipts().into_iter().find(|receipt| !receipt.files.is_empty()).expect("the files came");
    let text = came.files.iter().find(|file| file.name == "周四开会.txt").expect("the words came as a file");
    assert_eq!(std::fs::read(both.receiver.inbox().join(&text.file)).unwrap(), words.as_bytes());
}

/// A device added by its address, over IPv6 as over IPv4: reached by the address alone, known by the certificate it
/// proved holding (never by what it only says), kept with the address it answered at first, and told of this PC, which
/// it then finds; added again at another address, it is known already, and kept at that one first. This PC's own
/// address, what is no address, an address nothing answers at, and something there that is no LocalSend device are
/// each said so.
#[test]
fn a_device_added_by_its_address_is_kept_and_finds_this_pc() {
    let this = both("add-this", None, Kept { on: true, ..Kept::default() });
    let v6 = TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)).unwrap();
    let there = thinking_on("add-there", None, Duration::ZERO, Kept { on: true, ..Kept::default() }, v6);
    let at_v6 = format!("[::1]:{}", there.device.port);
    let fingerprint = there.receiver.own.fingerprint.clone();
    assert_eq!(this.receiver.add(&at_v6, &[], &send::Job::default()), Some(Adding::Added { fingerprint: fingerprint.clone(), known: false }));
    let kept = this.kept.lock().unwrap().added.clone();
    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].fingerprint.as_str(), kept[0].alias.as_str(), kept[0].https), (fingerprint.as_str(), "Glance PC", true));
    assert_eq!(kept[0].addresses.first(), Some(&at_v6.parse().unwrap()));
    // (Told of this PC: it found it, by the certificate this PC presented.)
    assert!(there.receiver.devices_now().iter().any(|device| device.fingerprint == this.receiver.own.fingerprint && device.address == IpAddr::from(std::net::Ipv6Addr::LOCALHOST)));
    // (Glance was told of it among the devices added.)
    assert!(this.heard.events.lock().unwrap().iter().any(|event| matches!(event, Event::Devices { added, .. } if added.iter().any(|added| added.fingerprint == fingerprint))));

    // Added again, at the address typed without brackets or port, the port looked for as given.
    assert_eq!(this.receiver.add(" ::1 ", &[1, there.device.port], &send::Job::default()), Some(Adding::Added { fingerprint: fingerprint.clone(), known: true }));
    assert_eq!(this.kept.lock().unwrap().added.len(), 1);

    assert_eq!(this.receiver.add(&format!("127.0.0.1:{}", this.device.port), &[], &send::Job::default()), Some(Adding::Itself));
    assert_eq!(this.receiver.add("10.21.140", &[], &send::Job::default()), Some(Adding::NotAnAddress));
    let closed = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let nobody = closed.local_addr().unwrap();
    drop(closed);
    assert_eq!(this.receiver.add(&nobody.to_string(), &[], &send::Job::default()), Some(Adding::Unreachable));
    // (Something that answers every request with a page not found, over plain HTTP: no LocalSend device.)
    let other = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let other_at = other.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in other.incoming().flatten() {
            let mut stream = stream;
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    assert_eq!(this.receiver.add(&other_at.to_string(), &[], &send::Job::default()), Some(Adding::NotLocalSend));
    assert_eq!(this.kept.lock().unwrap().added.len(), 1);
}

/// A device added and gone from where it was reached is reached again at another address it is known at, and kept
/// with that one first.
#[test]
fn a_device_added_is_reached_at_another_address_once_one_no_longer_answers() {
    let this = both("again-this", None, Kept { on: true, ..Kept::default() });
    let there = both("again-there", None, Kept { on: true, ..Kept::default() });
    let fingerprint = there.receiver.own.fingerprint.clone();
    let closed = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let gone: std::net::SocketAddr = closed.local_addr().unwrap();
    drop(closed);
    let reached: std::net::SocketAddr = format!("127.0.0.1:{}", there.device.port).parse().unwrap();
    this.kept.lock().unwrap().added.push(Added { fingerprint: fingerprint.clone(), alias: "Glance PC".into(), https: true, addresses: vec![gone, reached], ..Added::default() });
    let info = Info { fingerprint: fingerprint.clone(), protocol: Some("https".into()), ..Info::default() };
    assert!(!this.receiver.tell_added(&fingerprint, gone, &Info { port: Some(gone.port()), ..info.clone() }));
    assert!(this.receiver.tell_added(&fingerprint, reached, &Info { port: Some(reached.port()), ..info }));
    assert_eq!(this.kept.lock().unwrap().added[0].addresses, [reached, gone]);
    assert!(this.receiver.devices_now().iter().any(|device| device.fingerprint == fingerprint));
}

/// What Glance shows of a device found changes as anything it is told of it does (here, a Glance PC heard first as
/// one that cannot pair, then as one that can: 配对 in place of 信任), not as it is only heard again.
#[test]
fn a_device_found_is_told_again_as_what_it_says_changes() {
    let this = both("told-again", None, Kept { on: true, ..Kept::default() });
    let devices_told = || this.heard.events.lock().unwrap().iter().filter_map(|event| match event { Event::Devices { devices, .. } => devices.iter().find(|device| device.fingerprint == "AB").map(|device| device.pairs), _ => None }).collect::<Vec<_>>();
    let said = Info { alias: "Study".into(), fingerprint: "AB".into(), port: Some(53320), protocol: Some("https".into()), glance: true, ..Info::default() };
    this.receiver.heard(&said, IpAddr::from([10, 0, 0, 7]), None);
    this.receiver.heard(&said, IpAddr::from([10, 0, 0, 7]), None);
    this.receiver.heard(&Info { pair: Some(pair::VERSION), ..said }, IpAddr::from([10, 0, 0, 7]), Some("AB"));
    assert_eq!(devices_told(), [false, true]);
}

/// A device that only says it is one added (no certificate presented, as an older LocalSend registers) changes
/// nothing kept of it: anyone on the network could say so.
#[test]
fn a_device_added_is_not_moved_by_what_another_only_says() {
    let this = both("said-this", None, Kept { on: true, ..Kept::default() });
    let at: std::net::SocketAddr = "10.21.140.12:53320".parse().unwrap();
    this.kept.lock().unwrap().added.push(Added { fingerprint: "AB".into(), alias: "实验室电脑".into(), https: true, addresses: vec![at], ..Added::default() });
    let said = Info { alias: "Someone".into(), fingerprint: "AB".into(), port: Some(53320), ..Info::default() };
    this.receiver.heard(&said, IpAddr::from([10, 9, 9, 9]), None);
    let kept = this.kept.lock().unwrap().added[0].clone();
    assert_eq!((kept.alias.as_str(), kept.addresses.as_slice()), ("实验室电脑", &[at][..]));
    this.receiver.heard(&said, IpAddr::from([10, 9, 9, 9]), Some("AB"));
    assert_eq!(this.kept.lock().unwrap().added[0].addresses.first(), Some(&"10.9.9.9:53320".parse().unwrap()));
}

/// What a device only says (no certificate presented, a multicast announcement, a register with none) does not move
/// a device known by its certificate (one added by its address over HTTPS, or one heard proven lately) to where it is
/// said to be, nor have it sent to over plain HTTP: anyone on the network could say so, and files sent there would
/// go to them. Said from where it was proven, speaking as it did, it keeps it heard.
#[test]
fn what_a_device_only_says_moves_no_device_known_by_its_certificate() {
    let this = both("only-says", None, Kept { on: true, ..Kept::default() });
    let at: std::net::SocketAddr = "10.21.140.12:53320".parse().unwrap();
    this.kept.lock().unwrap().added.push(Added { fingerprint: "AB".into(), alias: "实验室电脑".into(), https: true, addresses: vec![at], ..Added::default() });
    let plain = Info { alias: "实验室电脑".into(), fingerprint: "AB".into(), port: Some(53320), protocol: Some("http".into()), ..Info::default() };
    this.receiver.heard(&plain, IpAddr::from([10, 9, 9, 9]), None);
    assert!(this.receiver.devices_now().iter().all(|device| device.fingerprint != "AB"), "a device added is not sent to where another only says it is");

    // (A device found and proven: heard where it holds its certificate, then only said to be elsewhere, over plain HTTP.)
    let proven = Info { alias: "Pixel 9".into(), fingerprint: "CD".into(), port: Some(53317), protocol: Some("https".into()), ..Info::default() };
    this.receiver.heard(&proven, IpAddr::from([10, 0, 0, 5]), Some("CD"));
    this.receiver.heard(&Info { protocol: Some("http".into()), ..proven.clone() }, IpAddr::from([10, 0, 0, 66]), None);
    this.receiver.heard(&proven, IpAddr::from([10, 0, 0, 66]), None);
    let device = this.receiver.devices_now().into_iter().find(|device| device.fingerprint == "CD").unwrap();
    assert_eq!((device.address, device.https), (IpAddr::from([10, 0, 0, 5]), true));
    // (Said again from where it was proven: heard, and proven still.)
    this.receiver.heard(&Info { alias: "Pixel 9 Pro".into(), ..proven.clone() }, IpAddr::from([10, 0, 0, 5]), None);
    let device = this.receiver.devices_now().into_iter().find(|device| device.fingerprint == "CD").unwrap();
    assert_eq!((device.alias.as_str(), device.proven), ("Pixel 9 Pro", true));
    // (Proven elsewhere: moved.)
    this.receiver.heard(&proven, IpAddr::from([10, 0, 0, 66]), Some("CD"));
    assert_eq!(this.receiver.devices_now().into_iter().find(|device| device.fingerprint == "CD").unwrap().address, IpAddr::from([10, 0, 0, 66]));
    // (A device that never proved itself is known as it says, where it says.)
    let unproven = Info { alias: "LocalSend".into(), fingerprint: "EF".into(), port: Some(53317), ..Info::default() };
    this.receiver.heard(&unproven, IpAddr::from([10, 0, 0, 7]), None);
    this.receiver.heard(&unproven, IpAddr::from([10, 0, 0, 8]), None);
    assert_eq!(this.receiver.devices_now().into_iter().find(|device| device.fingerprint == "EF").unwrap().address, IpAddr::from([10, 0, 0, 8]));
}

/// A LocalSend with encryption off (Dart's plain HTTP server) closes the connection on a TLS greeting rather than
/// answering it: added by its address, it is asked again over plain HTTP, and kept as speaking so.
#[test]
fn a_device_that_speaks_plain_http_is_added_though_it_closes_on_tls() {
    let this = both("plain-this", None, Kept { on: true, ..Kept::default() });
    let plain = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let plain_at = plain.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in plain.incoming().flatten() {
            let mut stream = stream;
            let mut buffer = [0u8; 2048];
            let Ok(read) = stream.read(&mut buffer) else { continue };
            // (A TLS record: not a method it knows, the connection dropped.)
            if read == 0 || buffer[0] == 0x16 {
                continue;
            }
            let body = json!({ "alias": "Old Laptop", "version": "2.0", "fingerprint": "plain-fp", "deviceType": "laptop", "port": plain_at.port(), "protocol": "http" }).to_string();
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            // (Ended as a server does: what of the request is still unread read to its end, so the answer is not lost
            // to a reset.)
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
        }
    });
    let outcome = this.receiver.add(&plain_at.to_string(), &[], &send::Job::default());
    assert_eq!(outcome, Some(Adding::Added { fingerprint: "PLAIN-FP".into(), known: false }));
    let kept = this.kept.lock().unwrap().added.clone();
    assert_eq!((kept.len(), kept[0].https), (1, false));
}

/// An adding given up while the device is tried keeps nothing and tells nothing.
#[test]
fn an_adding_given_up_keeps_nothing() {
    let this = both("given-up-this", None, Kept { on: true, ..Kept::default() });
    let there = both("given-up-there", None, Kept { on: true, ..Kept::default() });
    let going = send::Job::default();
    going.cancel();
    assert_eq!(this.receiver.add(&format!("127.0.0.1:{}", there.device.port), &[], &going), None);
    assert!(this.kept.lock().unwrap().added.is_empty());
    assert!(there.receiver.devices_now().iter().all(|device| device.fingerprint != this.receiver.own.fingerprint));
}

/// However many devices are made up, only so many are known: those of other addresses still are, one that proves itself
/// takes a made up one's place, and those paired or added are always known.
#[test]
fn devices_made_up_are_known_only_so_far() {
    let this = both("made-up", None, Kept { on: true, ..Kept::default() });
    let heard = |fingerprint: &str, address: [u8; 4], proven: bool| this.receiver.heard(&Info { alias: "PC".into(), fingerprint: fingerprint.into(), port: Some(53317), protocol: Some("https".into()), ..Info::default() }, IpAddr::from(address), proven.then_some(fingerprint));
    let known = |fingerprint: &str| this.receiver.devices_now().iter().any(|device| device.fingerprint == fingerprint);
    (0..100).for_each(|at| heard(&format!("A{at}"), [10, 0, 0, 66], false));
    assert_eq!(this.receiver.devices_now().len(), KNOWN_EACH);
    let told = this.heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Devices { .. })).count();
    assert_eq!(told, KNOWN_EACH);
    heard("B", [10, 0, 0, 7], false);
    heard("C", [10, 0, 0, 66], true);
    assert!(known("B") && known("C") && !known("A0"));
    assert_eq!(this.receiver.devices_now().len(), KNOWN_EACH + 1);
    for at in 0..KNOWN {
        heard(&format!("D{at}"), [10, 1, (at / 256) as u8, (at % 256) as u8], false);
    }
    assert_eq!(this.receiver.devices_now().len(), KNOWN);
    heard("E", [10, 2, 0, 1], false);
    assert!(!known("E"));
    this.kept.lock().unwrap().paired.push(super::Paired { fingerprint: "E".into(), ..Default::default() });
    heard("E", [10, 2, 0, 1], false);
    assert!(known("E"));
}

/// A device no longer heard is let go once it has been quiet `discover::FRESH`, and Glance is told so (it lists it no
/// longer, and shows a device added as not answering): nothing else need be heard first.
#[test]
fn a_device_gone_quiet_is_told_gone() {
    let this = both("quiet-this", None, Kept { on: true, ..Kept::default() });
    let heard = |fingerprint: &str| Info { alias: fingerprint.into(), fingerprint: fingerprint.into(), port: Some(53317), ..Info::default() };
    this.receiver.heard(&heard("AB"), IpAddr::from([10, 0, 0, 5]), None);
    this.receiver.heard(&heard("CD"), IpAddr::from([10, 0, 0, 6]), None);
    this.receiver.let_go_quiet();
    let told = || this.heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Devices { .. })).count();
    let before = told();
    this.receiver.devices.lock().unwrap().get_mut("AB").unwrap().heard = Instant::now() - discover::FRESH;
    this.receiver.let_go_quiet();
    assert_eq!(told(), before + 1);
    let last = this.heard.events.lock().unwrap().iter().rev().find_map(|event| match event { Event::Devices { devices, .. } => Some(devices.iter().map(|device| device.fingerprint.clone()).collect::<Vec<_>>()), _ => None }).unwrap();
    assert_eq!(last, ["CD"]);
    // (Nothing more gone: nothing told.)
    this.receiver.let_go_quiet();
    assert_eq!(told(), before + 1);
}

/// A sending from a device that presented its certificate is cancelled only by that device presenting it again: not
/// by another from the same address (behind the same router) presenting none.
#[test]
fn a_proven_sending_is_cancelled_by_its_own_device_alone() {
    let both = both("cancel-proven", None, Kept { on: true, trusted: Vec::new(), ..Kept::default() });
    both.kept.lock().unwrap().trust(&Sender { alias: "Fold".into(), model: None, kind: None, fingerprint: both.sender.fingerprint.clone(), verified: true, address: IpAddr::from([127, 0, 0, 1]), glance: true });
    let offer = json!({ "info": { "alias": "Fold", "fingerprint": both.sender.fingerprint }, "files": { "a": { "id": "a", "fileName": "a.jpg", "size": 3, "fileType": "image/jpeg" } } }).to_string();
    let (status, body) = posted(&both, "/prepare-upload", offer.as_bytes(), true);
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    let session = answer["sessionId"].as_str().unwrap();
    assert_eq!(without_certificate(&both, &format!("/cancel?sessionId={session}"), b"").0, 200);
    assert_eq!(without_certificate(&both, "/cancel", b"").0, 200);
    assert!(came(&both.heard).is_none(), "still going");
    assert_eq!(posted(&both, &format!("/cancel?sessionId={session}"), b"", true).0, 200);
    let (_, files, short) = came(&both.heard).expect("cancelled");
    assert!(files.is_empty() && short.as_deref() == Some("cancelled by the sender"));
}

/// What the receipts name is known only where each could be read: one that could not (here a folder by a receipt's
/// name) leaves what is in the inbox as it is, as does one broken, under either name; none there, nothing named.
#[test]
fn the_inbox_is_cleared_only_by_receipts_all_read() {
    let receipts = crate::test_path("receipts");
    let _ = std::fs::remove_dir_all(&receipts);
    assert_eq!(named_by_receipts(&receipts), Some(Default::default()));
    std::fs::create_dir_all(&receipts).unwrap();
    for broken in ["wrong.json", "wrong.broken"] {
        std::fs::write(receipts.join(broken), b"{").unwrap();
        assert_eq!(named_by_receipts(&receipts), None, "{broken}");
        std::fs::remove_file(receipts.join(broken)).unwrap();
        assert_eq!(named_by_receipts(&receipts), Some(Default::default()));
    }
    std::fs::create_dir_all(receipts.join("held.json")).unwrap();
    assert_eq!(named_by_receipts(&receipts), None);
    std::fs::remove_dir_all(&receipts).unwrap();
}

/// Another receiver on the inbox of `both`, as a helper started again after that one ended where it was.
fn started_again(both: &Both) -> Receiver {
    let own = tls::Own::in_folder(&both.sender_folder).unwrap();
    let across = Arc::new(across::Across::in_folder(&both.sender_folder, own.identity()));
    Receiver::new(own, across, both.receiver.info.clone(), both.receiver.inbox.clone(), both.heard.clone(), Kept::default, |_| {}).unwrap()
}

/// The receipts written, as Glance finds them.
fn receipts(both: &Both) -> Vec<Receipt> {
    let entries = std::fs::read_dir(&both.receiver.receipts).into_iter().flatten().flatten().map(|entry| entry.path());
    entries.filter(|path| path.extension().is_some_and(|extension| extension == "json")).map(|path| serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()).collect()
}

/// Files `a`, `b` and `c` of five bytes offered and taken: the receiving's id and each one's token.
fn three_offered(both: &Both) -> (String, impl Fn(&str) -> String) {
    let file = |id: &str| json!({ "id": id, "fileName": format!("{id}.jpg"), "size": 5, "fileType": "image/jpeg" });
    let offer = json!({ "info": { "alias": "Fold", "fingerprint": both.sender.fingerprint }, "files": { "a": file("a"), "b": file("b"), "c": file("c") } }).to_string();
    let (status, body) = without_certificate(both, "/prepare-upload", offer.as_bytes());
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&body).unwrap();
    let session = answer["sessionId"].as_str().unwrap().to_string();
    let path = session.clone();
    (session, move |id: &str| format!("/upload?sessionId={path}&fileId={id}&token={}", answer["files"][id].as_str().unwrap()))
}

/// A file answered as received is Glance's to take in, however the helper ends: gone before its sending is over, it is
/// found by the helper started again, which writes the receipt of what came whole, and no more of it.
#[test]
fn a_file_answered_as_received_outlives_the_helper() {
    let both = both("outlives", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let (session, upload) = three_offered(&both);
    assert_eq!(without_certificate(&both, &upload("a"), b"hello").0, 200);
    assert_eq!(without_certificate(&both, &upload("b"), b"world").0, 200);
    assert!(receipts(&both).is_empty(), "Glance takes in a sending once it is over");
    // (Ended as it wrote a third down.)
    std::fs::OpenOptions::new().append(true).open(both.receiver.receipts.join(format!("{session}.coming"))).unwrap().write_all(b"\n{\"file\":\"c0").unwrap();
    let _again = started_again(&both);
    let came = receipts(&both);
    assert_eq!(came.len(), 1, "one receipt, of that sending");
    assert_eq!((came[0].session.as_str(), came[0].from.alias.as_str(), came[0].files.len()), (session.as_str(), "Fold", 2));
    for (file, (name, bytes)) in came[0].files.iter().zip([("a.jpg", "hello"), ("b.jpg", "world")]) {
        assert_eq!((file.name.as_str(), std::fs::read_to_string(both.receiver.inbox.join(&file.file)).unwrap().as_str()), (name, bytes));
    }
    // Started once more, there is nothing else to find, and what the receipt names stays.
    let _once_more = started_again(&both);
    assert_eq!((receipts(&both).len(), std::fs::read_dir(both.receiver.inbox()).unwrap().count(), std::fs::read_dir(&both.receiver.receipts).unwrap().count()), (1, 2, 1));
}

/// A sending over leaves its receipt alone, whether all of it came or its sender gave it up.
#[test]
fn a_sending_over_leaves_its_receipt_alone() {
    let both = both("over", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    for (whole, came) in [(true, 3), (false, 1)] {
        let (session, upload) = three_offered(&both);
        for id in ["a", "b", "c"].iter().take(came) {
            assert_eq!(without_certificate(&both, &upload(id), b"hello").0, 200);
        }
        if !whole {
            assert_eq!(without_certificate(&both, &format!("/cancel?sessionId={session}"), b"").0, 200);
        }
        assert!(receipts(&both).iter().any(|receipt| receipt.session == session && receipt.files.len() == came));
    }
    assert_eq!(std::fs::read_dir(&both.receiver.receipts).unwrap().count(), 2);
}

/// The inbox's files, by their names there.
fn in_the_inbox(both: &Both) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(both.receiver.inbox()).unwrap().flatten().map(|entry| entry.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// A receipt that cannot be written as its sending ends (the drive full, here a folder by its name) is written once it can
/// be, Glance told of what came then, as this helper goes on or as the next one does: what came is there meanwhile.
#[test]
fn a_receipt_that_could_not_be_written_is_written_later() {
    let both = both("receipt-later", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let told = |session: &str| both.heard.events.lock().unwrap().iter().filter_map(|event| matches!(event, Event::Came { session: its, .. } if its == session).then(|| if let Event::Came { files, .. } = event { files.len() } else { 0 })).collect::<Vec<_>>();
    for by_the_next in [false, true] {
        let (session, upload) = three_offered(&both);
        let in_its_place = both.receiver.receipts.join(format!("{session}.json"));
        std::fs::create_dir_all(&in_its_place).unwrap();
        for id in ["a", "b", "c"] {
            assert_eq!(without_certificate(&both, &upload(id), b"hello").0, 200);
        }
        both.receiver.expire();
        assert_eq!((told(&session), in_the_inbox(&both).len()), (vec![0], 3), "over, and nothing to take in yet");
        // (Started again while it cannot be written either: nothing of it goes, and that one writes it.)
        let next = by_the_next.then(|| started_again(&both));
        assert_eq!((told(&session), in_the_inbox(&both).len()), (vec![0], 3));
        std::fs::remove_dir(&in_its_place).unwrap();
        next.as_ref().unwrap_or(&both.receiver).expire();
        assert_eq!(told(&session), [0, 3]);
        let written = receipts(&both);
        assert_eq!((written.len(), written[0].session.as_str(), written[0].files.len()), (1, session.as_str(), 3));
        assert!(!both.receiver.receipts.join(format!("{session}.coming")).exists());
        if by_the_next {
            return;
        }
        std::fs::remove_dir_all(both.receiver.inbox()).unwrap();
        std::fs::remove_file(&in_its_place).unwrap();
    }
}

/// A receipt cut short (a power cut, by a version that did not see it onto the disk) takes no file with it as the helper
/// starts again: what was written down as they came gives it anew, and without that what is in the inbox stays, but what
/// was not whole.
#[test]
fn a_receipt_cut_short_takes_no_file_with_it() {
    for as_it_came in [true, false] {
        let both = both("cut-short", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
        let (session, upload) = three_offered(&both);
        assert_eq!(without_certificate(&both, &upload("a"), b"hello").0, 200);
        let (receipt, so_far) = (both.receiver.receipts.join(format!("{session}.json")), both.receiver.receipts.join(format!("{session}.coming")));
        std::fs::write(&receipt, b"{\"session\":\"").unwrap();
        if !as_it_came {
            std::fs::remove_file(&so_far).unwrap();
        }
        let whole = in_the_inbox(&both);
        std::fs::write(both.receiver.inbox().join("0123.part~"), b"hel").unwrap();
        let _again = started_again(&both);
        assert_eq!((in_the_inbox(&both), whole.len()), (whole.clone(), 1), "{as_it_came}");
        if as_it_came {
            assert_eq!((receipts(&both)[0].files.len(), so_far.exists()), (1, false));
        }
    }
}

/// What was written down of a sending as it came, broken by a power cut under a version that did not see it onto the disk:
/// what it names still is given its receipt, and what it may have named stays in the inbox. A receipt written already stands
/// as it is, its files by their places in it, though the station has the first of them.
#[test]
fn a_broken_record_and_a_receipt_written_already_lose_no_file() {
    let both = both("broken-record", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let (session, upload) = three_offered(&both);
    for file in ["a", "b"] {
        assert_eq!(without_certificate(&both, &upload(file), b"hello").0, 200);
    }
    let so_far = both.receiver.receipts.join(format!("{session}.coming"));
    let written = std::fs::read(&so_far).unwrap();
    let mut broken = written[SoFar::SEEN_ONTO_DISK.len()..].to_vec();
    let last = broken.iter().rposition(|byte| *byte == b'\n').unwrap();
    broken[last + 1..].fill(0);
    std::fs::write(&so_far, &broken).unwrap();
    let there = in_the_inbox(&both);
    let _again = started_again(&both);
    assert_eq!((in_the_inbox(&both), receipts(&both)[0].files.len(), so_far.exists()), (there.clone(), 1, false));
    let _again = started_again(&both);
    assert_eq!(in_the_inbox(&both), there, "the next start too");

    // (Both written: the receipt whole, what was written down as they came not taken away after it, the first file moved.)
    std::fs::write(&so_far, &written).unwrap();
    std::fs::remove_file(both.receiver.receipts.join(format!("{session}.json"))).unwrap();
    let _again = started_again(&both);
    let whole = receipts(&both).remove(0);
    assert_eq!(whole.files.len(), 2);
    std::fs::write(&so_far, &written).unwrap();
    std::fs::remove_file(both.receiver.inbox().join(&whole.files[0].file)).unwrap();
    let _again = started_again(&both);
    let now = receipts(&both).remove(0);
    assert_eq!((now.files.len(), &now.files[1].file, so_far.exists()), (2, &whole.files[1].file, false));
}

/// A long file is given to its disk as it comes, the end alone left for when it is whole: it comes as it was sent, and given
/// up it leaves nothing.
/// The same record by a version that did not see it onto the disk, `cut` of it left by a power cut.
fn left_of(both: &Both, session: &str, cut: impl FnOnce(&[u8]) -> usize) -> PathBuf {
    let so_far = both.receiver.receipts.join(format!("{session}.coming"));
    let written = std::fs::read(&so_far).unwrap();
    let lines = &written[written.iter().position(|byte| *byte == b'\n').unwrap()..];
    drop(both.receiver.session.lock().unwrap().take());
    std::fs::write(&so_far, &lines[..cut(lines)]).unwrap();
    so_far
}

/// The power gone as the third was written down: zeros right after the second, which was answered, and stays.
#[test]
fn zeros_after_what_was_answered_do_not_unsay_it() {
    let both = both("zeros-after", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let (session, upload) = three_offered(&both);
    for file in ["a", "b"] {
        assert_eq!(without_certificate(&both, &upload(file), b"hello").0, 200);
    }
    drop(both.receiver.session.lock().unwrap().take());
    let so_far = both.receiver.receipts.join(format!("{session}.coming"));
    let mut written = std::fs::read(&so_far).unwrap();
    written.extend([0; 60]);
    std::fs::write(&so_far, &written).unwrap();
    let there = in_the_inbox(&both);
    let _again = started_again(&both);
    assert_eq!((in_the_inbox(&both), receipts(&both)[0].files.len()), (there, 2));
}

/// Nothing shows a record written by such a version to be whole, however it ends: what it does not name stays in the inbox.
#[test]
fn a_record_that_may_have_lost_its_end_lets_no_file_go() {
    let last = |lines: &[u8]| lines.iter().rposition(|byte| *byte == b'\n').unwrap();
    // (Its last line cut short, gone, and all of it gone.)
    for (cut, named) in [(&(|lines: &[u8]| last(lines) + 9) as &dyn Fn(&[u8]) -> usize, 1), (&last, 1), (&|_| 0, 0)] {
        let both = both("lost-end", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
        let (session, upload) = three_offered(&both);
        for file in ["a", "b"] {
            assert_eq!(without_certificate(&both, &upload(file), b"hello").0, 200);
        }
        let there = in_the_inbox(&both);
        let so_far = left_of(&both, &session, cut);
        for _ in 0..2 {
            let _again = started_again(&both);
            assert_eq!((in_the_inbox(&both), so_far.exists()), (there.clone(), false));
            assert_eq!(receipts(&both).iter().map(|receipt| receipt.files.len()).sum::<usize>(), named);
        }
    }
}

/// A record found broken is itself kept, and no file let go of, till what keeps them is on the disk in its place.
#[test]
fn a_broken_record_stays_till_what_takes_its_place_is_written() {
    let both = both("broken-stays", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let (session, upload) = three_offered(&both);
    for file in ["a", "b"] {
        assert_eq!(without_certificate(&both, &upload(file), b"hello").0, 200);
    }
    let there = in_the_inbox(&both);
    let so_far = left_of(&both, &session, |lines| lines.len() - 5);
    // (A folder is in its way, as the drive full would be.)
    let kept = both.receiver.receipts.join(format!("{session}-lost.broken"));
    std::fs::create_dir(&kept).unwrap();
    let again = started_again(&both);
    again.expire();
    assert_eq!((in_the_inbox(&both), so_far.exists(), receipts(&both).len()), (there.clone(), true, 0));
    std::fs::remove_dir(&kept).unwrap();
    again.expire();
    assert_eq!((in_the_inbox(&both), so_far.exists(), kept.is_file(), receipts(&both)[0].files.len()), (there, false, true, 1));
}

/// What was written down of a sending as it came, held by another program as the helper starts, is given its receipt once it can
/// be read, once: a sending that goes on meanwhile is not taken for one that ended.
#[cfg(windows)]
#[test]
fn a_long_file_is_given_to_the_disk_as_it_comes() {
    let inbox = crate::test_path("nearby-long");
    let _ = std::fs::remove_dir_all(&inbox);
    let piece: Vec<u8> = (0..1u32 << 20).map(|at| (at % 251) as u8).collect();
    let size = 2 * GIVEN_EVERY + 5 * piece.len() as u64;
    let written = |size: u64| {
        let mut writing = Writing::begin(&inbox).unwrap();
        while writing.done < size {
            writing.add(&piece, size).unwrap();
            assert!(writing.done - writing.asked < GIVEN_EVERY, "asked to be given as it comes");
        }
        writing
    };
    let name = written(size).whole(size, None, "bin", &inbox).unwrap();
    let came = std::fs::read(inbox.join(&name)).unwrap();
    assert!(came.len() as u64 == size && came.chunks(piece.len()).all(|came| came == piece));
    written(size).gone();
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 1, "the one that came alone");
}

/// A file its sender named as one half fetched (`film.part`) is a file as any other: come whole, it is there after the
/// helper starts again, and what a helper that ended was writing is not.
#[test]
fn a_file_named_as_a_part_outlives_the_helper() {
    let both = both("named-part", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    assert_eq!(sent(&both, &files("named-part", &[("film.part", b"whole")])).last(), Some(&send::State::Sent));
    let whole = in_the_inbox(&both);
    assert!(whole.len() == 1 && whole[0].ends_with(".part"), "{whole:?}");
    drop(Writing::begin(both.receiver.inbox()).unwrap());
    assert_eq!(in_the_inbox(&both).len(), 2);
    let _again = started_again(&both);
    assert_eq!(in_the_inbox(&both), whole);
}

/// What cannot be written down for Glance is not answered as received: a file (its bytes gone again) nor words.
#[test]
fn what_cannot_be_written_down_is_not_answered_as_received() {
    let both = both("not-written-down", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    std::fs::create_dir_all(both.receiver.receipts.parent().unwrap()).unwrap();
    std::fs::write(&both.receiver.receipts, b"a file where the folder is to be").unwrap();
    let (session, upload) = three_offered(&both);
    assert_eq!(without_certificate(&both, &upload("a"), b"hello").0, 500);
    assert_eq!(std::fs::read_dir(both.receiver.inbox()).unwrap().count(), 0);
    // (Written down the next time it is sent, once that can be.)
    std::fs::remove_file(&both.receiver.receipts).unwrap();
    assert_eq!(without_certificate(&both, &upload("a"), b"hello").0, 200);
    assert_eq!(without_certificate(&both, &format!("/cancel?sessionId={session}"), b"").0, 200);
    assert_eq!(receipts(&both)[0].files.len(), 1);
    std::fs::remove_dir_all(&both.receiver.receipts).unwrap();
    std::fs::write(&both.receiver.receipts, b"again").unwrap();
    assert!(matches!(sent(&both, &[link::Outgoing::Words { words: "hello".into(), name: "a.txt".into() }]).last(), Some(send::State::Failed { .. })));
    assert!(both.receiver.session.lock().unwrap().is_none());
}
