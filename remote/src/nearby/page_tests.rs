//! A page's sending and fetching (see `page`), against a receiver of this PC's loopback.

use super::*;

/// A page's phone, as it sends (see `page`): known by its phone's id, its certificate none.
fn page_sender(phone: &str) -> Sender {
    Sender { alias: "iPhone".into(), model: None, kind: Some("mobile".into()), fingerprint: page::fingerprint(phone), verified: false, address: IpAddr::from([127, 0, 0, 1]), glance: true }
}

fn receipts(both: &Both) -> Vec<Receipt> {
    std::fs::read_dir(Receipt::folder(both.receiver.inbox())).unwrap().flatten().map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).unwrap()).unwrap()).collect()
}

/// How many times Glance was told that a sending came.
fn told_came(heard: &Heard) -> usize {
    heard.events.lock().unwrap().iter().filter(|event| matches!(event, Event::Came { .. })).count()
}

/// What a page sends comes in pieces, each asked of its own, into the inbox as any device's does: whole, marked as
/// from the Internet, told to Glance. Its phone's files taken without asking, it is not asked about. A piece out of
/// its place is refused, an empty one too (but an empty file's), one sent again (its answer lost) taken as come, the
/// last as well once the receiving ended (told once), one from another page refused.
#[test]
fn a_page_sends_in_pieces() {
    let both = both("page-pieces", None, Kept { on: true, ..Kept::default() });
    let photo: Vec<u8> = (0..(page::PIECE + 1000)).map(|at| (at % 251) as u8).collect();
    let files = [("IMG_0001.HEIC".to_string(), photo.len() as u64, "image/heic".to_string()), ("note.txt".to_string(), 5, "text/plain".to_string()), ("empty".to_string(), 0, "".to_string())];
    let (session, ids) = both.receiver.offered_by_page("o1", page_sender("p1"), &files, None, true).unwrap().expect("a receiving begun");
    assert!(both.heard.asked.lock().unwrap().is_empty(), "taken without asking");
    let from = page::fingerprint("p1");
    let (first, rest) = photo.split_at(page::PIECE);
    assert_eq!(both.receiver.piece(&session, &ids[0], &from, page::PIECE as u64, rest), Err((409, "not the piece that comes next")));
    assert_eq!(both.receiver.piece(&session, &ids[0], &from, 0, b""), Err((400, "an empty piece")));
    assert_eq!(both.receiver.piece(&session, &ids[0], &page::fingerprint("another"), 0, first).unwrap_err().0, 403);
    both.receiver.piece(&session, &ids[0], &from, 0, first).unwrap();
    both.receiver.piece(&session, &ids[0], &from, 0, first).unwrap();
    both.receiver.piece(&session, &ids[0], &from, page::PIECE as u64, rest).unwrap();
    both.receiver.piece(&session, &ids[2], &from, 0, b"").unwrap();
    assert!(came(&both.heard).is_none(), "one file still to come");
    both.receiver.piece(&session, &ids[1], &from, 0, b"words").unwrap();
    let (sender, came, short) = came(&both.heard).expect("told what came");
    assert_eq!(sender.fingerprint, from);
    assert!(short.is_none());
    assert_eq!(came.len(), 3);
    let photo_came = came.iter().find(|file| file.name == "IMG_0001.HEIC").expect("the photo came");
    let path = both.receiver.inbox().join(&photo_came.file);
    assert_eq!(std::fs::read(&path).unwrap(), photo);
    let mut zone = path.into_os_string();
    zone.push(":Zone.Identifier");
    assert!(std::fs::read_to_string(PathBuf::from(zone)).unwrap().contains("ZoneId=3"));
    both.receiver.piece(&session, &ids[1], &from, 0, b"words").expect("the last piece sent again, its answer lost");
    assert_eq!(told_came(&both.heard), 1, "told once");
    assert_eq!(both.receiver.piece(&session, &ids[1], &page::fingerprint("another"), 0, b"words").unwrap_err().0, 403, "another page's");
    assert_eq!(both.receiver.piece("other", &ids[1], &from, 0, b"words").unwrap_err().0, 403, "no such receiving");
}

/// A file a page was told came whole is found by the helper started again, as one a device sent.
#[test]
fn a_page_s_file_outlives_the_helper() {
    let both = both("page-outlives", None, Kept { on: true, ..Kept::default() });
    let files = [("a.txt".to_string(), 5, "text/plain".to_string()), ("b.txt".to_string(), 5, "text/plain".to_string())];
    let (session, ids) = both.receiver.offered_by_page("o1", page_sender("p1"), &files, None, true).unwrap().expect("a receiving begun");
    both.receiver.piece(&session, &ids[0], &page::fingerprint("p1"), 0, b"words").unwrap();
    both.receiver.piece(&session, &ids[1], &page::fingerprint("p1"), 0, b"wo").unwrap();
    let _again = started_again(&both);
    let came = receipts(&both);
    assert_eq!((came.len(), came[0].files.len(), came[0].files[0].name.as_str()), (1, 1, "a.txt"));
    assert_eq!(std::fs::read(both.receiver.inbox().join(&came[0].files[0].file)).unwrap(), b"words");
}

/// An offer sent again (its answer lost) is answered as it was: the same receiving, not asked about twice, words not
/// given twice. Another offer is an offer of its own.
#[test]
fn an_offer_sent_again_is_answered_as_it_was() {
    let both = both("page-again", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    let files = [("a.jpg".to_string(), 3, "image/jpeg".to_string())];
    let first = both.receiver.offered_by_page("o1", page_sender("p5"), &files, None, false).unwrap();
    assert_eq!(both.receiver.offered_by_page("o1", page_sender("p5"), &files, None, false).unwrap(), first);
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1, "asked once");
    assert_eq!(both.receiver.offered_by_page("o2", page_sender("p5"), &files, None, false).unwrap_err().0, 409, "another offer, while one is received");
    let (session, ids) = first.expect("begun");
    both.receiver.piece(&session, &ids[0], &page::fingerprint("p5"), 0, b"abc").unwrap();
    assert_eq!(both.receiver.offered_by_page("w1", page_sender("p5"), &[], Some("hello".into()), true), Ok(None));
    assert_eq!(both.receiver.offered_by_page("w1", page_sender("p5"), &[], Some("hello".into()), true), Ok(None));
    assert_eq!(receipts(&both).iter().filter(|receipt| receipt.words == ["hello"]).count(), 1, "the words given once");
}

/// A page whose phone's files are not taken without asking is asked about, never trusted by the answer (it has no
/// certificate to trust). Refused, nothing begins. What it gave up of a file goes.
#[test]
fn a_page_is_asked_about_and_what_it_gives_up_goes() {
    let both = both("page-asked", Some(Answer { take: true, trust: true }), Kept { on: true, ..Kept::default() });
    let files = [("big.mov".to_string(), 10, "video/quicktime".to_string())];
    let (session, ids) = both.receiver.offered_by_page("o1", page_sender("p2"), &files, None, false).unwrap().expect("taken");
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1);
    assert!(!both.kept.lock().unwrap().trusts(&page_sender("p2")), "a page is not trusted");
    both.receiver.piece(&session, &ids[0], &page::fingerprint("p2"), 0, b"12345").unwrap();
    both.receiver.cancelled_by(&session, &page::fingerprint("p2"), "");
    let (_, came, short) = came(&both.heard).expect("told it ended");
    assert!(came.is_empty());
    assert_eq!(short.as_deref(), Some("cancelled by the sender"));
    assert!(std::fs::read_dir(both.receiver.inbox()).unwrap().flatten().all(|entry| entry.path() == Receipt::folder(both.receiver.inbox())), "the piece written went");
    let refusing = super::both("page-refused", Some(Answer { take: false, trust: false }), Kept { on: true, ..Kept::default() });
    assert_eq!(refusing.receiver.offered_by_page("o1", page_sender("p3"), &files, None, false), Err((403, "refused")));
}

/// A page's receiving is cancelled by the page alone, signed: not by a LocalSend device's cancelling, unsigned, from
/// the same address (two phones behind one router's).
#[test]
fn a_page_s_receiving_is_not_cancelled_by_another_device() {
    let both = both("page-not-cancelled", None, Kept { on: true, ..Kept::default() });
    let files = [("a.jpg".to_string(), 3, "image/jpeg".to_string())];
    let (session, ids) = both.receiver.offered_by_page("o1", page_sender("p6"), &files, None, true).unwrap().expect("begun");
    assert_eq!(without_certificate(&both, "/cancel", b"").0, 200);
    assert_eq!(without_certificate(&both, &format!("/cancel?sessionId={session}"), b"").0, 200);
    both.receiver.piece(&session, &ids[0], &page::fingerprint("p6"), 0, b"abc").expect("still going");
    let (_, came, short) = came(&both.heard).expect("came");
    assert!(short.is_none());
    assert_eq!(came.len(), 1);
}

/// A page that gives up its offer while the user is asked about it takes it back at once: refused, nothing begun.
/// Another page cancelling, or a LocalSend device from the same address, takes back nothing of it.
#[test]
fn a_page_takes_back_its_offer_while_its_user_is_asked() {
    let both = Arc::new(thinking("page-take-back", Some(Answer { take: true, trust: false }), Duration::from_secs(10), Kept { on: true, ..Kept::default() }));
    let asking = both.clone();
    let began = Instant::now();
    let offering = std::thread::spawn(move || asking.receiver.offered_by_page("o1", page_sender("p7"), &[("a.jpg".to_string(), 3, "image/jpeg".to_string())], None, false));
    while both.receiver.asking.lock().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(20));
    }
    both.receiver.cancelled_by("", &page::fingerprint("another"), "o1");
    assert_eq!(without_certificate(&both, "/cancel", b"").0, 200);
    std::thread::sleep(Duration::from_millis(300));
    assert!(both.receiver.asking.lock().unwrap().is_some(), "still asked about");
    both.receiver.cancelled_by("", &page::fingerprint("p7"), "o1");
    assert_eq!(offering.join().unwrap(), Err((403, "refused")));
    assert!(began.elapsed() < Duration::from_secs(5), "taken back, not answered by its user");
}

/// Words a page sends come as words: nothing begun, nothing in the inbox.
#[test]
fn words_a_page_sends_come_as_words() {
    let both = both("page-words", None, Kept { on: true, ..Kept::default() });
    assert_eq!(both.receiver.offered_by_page("o1", page_sender("p4"), &[], Some("https://example.com".into()), true), Ok(None));
    let written = receipts(&both);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].words, ["https://example.com"]);
    assert!(written[0].files.is_empty());
}

/// What this PC sends a page waits for the page to fetch it, piece by piece, words as files are: listed with how this
/// PC is, sent once the page says it has all (and no sooner, its last piece fetched again where the answer was lost).
/// A page not open fails at once, one offered another is busy, one turning it down refuses it, one cancelled gives no
/// more of it and is offered no more.
#[test]
fn a_page_fetches_what_this_pc_sends() {
    let both = both("page-fetch", None, Kept { on: true, ..Kept::default() });
    let pages = &both.receiver.pages;
    let heard = Arc::new(Heard::default());
    let told: Arc<dyn Told> = heard.clone();
    let states = |job: u64| -> Vec<send::State> {
        heard.events.lock().unwrap().iter().filter_map(|event| match event {
            Event::Sending { job: of, state } if *of == job => Some(state.clone()),
            _ => None,
        }).collect()
    };
    let bytes = vec![7u8; page::PIECE + 10];
    let paths = files("page-fetch", &[("photo.jpg", &bytes)]);
    pages.offer("closed", 1, &paths, Arc::new(send::Job::default()), told.clone());
    assert!(matches!(states(1).as_slice(), [send::State::Failed { .. }]));
    assert!(pages.seen("f1", "iPhone", IpAddr::from([127, 0, 0, 1])));
    assert!(!pages.seen("f1", "iPhone", IpAddr::from([127, 0, 0, 1])), "open already");
    assert!(pages.open().0.iter().any(|device| device.fingerprint == page::fingerprint("f1")));
    pages.offer("f1", 2, &paths, Arc::new(send::Job::default()), told.clone());
    pages.offer("f1", 3, &paths, Arc::new(send::Job::default()), told.clone());
    assert_eq!(states(3), [send::State::Busy]);
    let offered = pages.offered_to("f1").expect("offered");
    assert_eq!(offered["job"], 2);
    assert_eq!(offered["files"][0]["name"], "photo.jpg");
    assert_eq!(offered["files"][0]["size"], page::PIECE + 10);
    assert_eq!(offered["files"][0]["words"], false);
    assert_eq!(pages.piece_of("f1", 9, 0, 0), Err((404, "no such sending")));
    assert_eq!(pages.piece_of("f1", 2, 0, 0).unwrap().len(), page::PIECE);
    assert_eq!(pages.done("f1", 2), Err((409, "not all of it fetched")));
    assert_eq!(pages.piece_of("f1", 2, 0, page::PIECE as u64).unwrap(), [7u8; 10]);
    assert_eq!(pages.piece_of("f1", 2, 0, page::PIECE as u64).unwrap(), [7u8; 10], "fetched again, its answer lost");
    assert_ne!(states(2).last(), Some(&send::State::Sent), "not sent till the page says it has all");
    pages.done("f1", 2).unwrap();
    pages.done("f1", 2).expect("said again, its answer lost");
    assert_eq!(states(2).first(), Some(&send::State::Waiting));
    assert_eq!(states(2).last(), Some(&send::State::Sent));
    assert_eq!(states(2).iter().filter(|state| **state == send::State::Sent).count(), 1);
    assert!(pages.offered_to("f1").is_none(), "nothing more offered");
    // Words are fetched as a file is: offered till the page has them.
    pages.offer("f1", 4, &[link::Outgoing::Words { words: "héllo".into(), name: "text.txt".into() }], Arc::new(send::Job::default()), told.clone());
    for _ in 0..2 {
        let offered = pages.offered_to("f1").expect("offered till the page has them");
        assert_eq!(offered["files"][0]["words"], true);
        assert_eq!(offered["files"][0]["size"], "héllo".len());
    }
    assert_eq!(pages.piece_of("f1", 4, 0, 0).unwrap(), "héllo".as_bytes());
    pages.done("f1", 4).unwrap();
    assert_eq!(states(4).last(), Some(&send::State::Sent));
    pages.offer("f1", 5, &paths, Arc::new(send::Job::default()), told.clone());
    pages.refused("f1", 5);
    assert_eq!(states(5).last(), Some(&send::State::Refused));
    let going = Arc::new(send::Job::default());
    pages.offer("f1", 6, &paths, going.clone(), told.clone());
    going.cancel();
    assert_eq!(pages.piece_of("f1", 6, 0, 0), Err((410, "the sending was cancelled")));
    pages.expire();
    assert_eq!(states(6).last(), Some(&send::State::Cancelled));
    // Cancelled before the page asks again: not offered it, cancelled then.
    let going = Arc::new(send::Job::default());
    pages.offer("f1", 7, &[link::Outgoing::Words { words: "hush".into(), name: "text.txt".into() }], going.clone(), told.clone());
    going.cancel();
    assert!(pages.offered_to("f1").is_none());
    assert_eq!(states(7).last(), Some(&send::State::Cancelled));
}

/// Callers are counted by their addresses, over IPv6 by their networks': a device holds every address of its /64.
#[test]
fn callers_over_ipv6_are_counted_by_their_network() {
    let one: IpAddr = "2601:40f:4401:1d9e:e908:2a7a:d4b9:7d04".parse().unwrap();
    let other: IpAddr = "2601:40f:4401:1d9e::1".parse().unwrap();
    let elsewhere: IpAddr = "2601:40f:4401:1d9f::1".parse().unwrap();
    assert_eq!(counted_as(one), counted_as(other));
    assert_ne!(counted_as(one), counted_as(elsewhere));
    assert_eq!(counted_as(IpAddr::from([10, 0, 0, 5])), IpAddr::from([10, 0, 0, 5]));
}

/// The same offer sent again while the first is still asked about waits for the first's answer, and is answered as
/// it: one receiving, asked about once.
#[test]
fn an_offer_sent_again_while_asked_about_waits_for_its_answer() {
    let both = Arc::new(thinking("page-again-asked", Some(Answer { take: true, trust: false }), Duration::from_millis(400), Kept { on: true, ..Kept::default() }));
    let files = [("a.jpg".to_string(), 3, "image/jpeg".to_string())];
    let first = { let (both, files) = (both.clone(), files.clone()); std::thread::spawn(move || both.receiver.offered_by_page("o1", page_sender("p8"), &files, None, false)) };
    while both.receiver.asking.lock().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(10));
    }
    let again = both.receiver.offered_by_page("o1", page_sender("p8"), &files, None, false);
    assert_eq!(again, first.join().unwrap());
    assert!(again.unwrap().is_some());
    assert_eq!(both.heard.asked.lock().unwrap().len(), 1);
}

/// What one page's requests sent again are answered by is kept for each of its offers and receivings: another offer
/// of the same phone's (another tab) does not undo it.
#[test]
fn what_a_page_did_is_kept_for_each_offer_and_receiving() {
    let both = both("page-each", None, Kept { on: true, ..Kept::default() });
    let from = page::fingerprint("p9");
    assert_eq!(both.receiver.offered_by_page("w1", page_sender("p9"), &[], Some("one".into()), true), Ok(None));
    assert_eq!(both.receiver.offered_by_page("w2", page_sender("p9"), &[], Some("two".into()), true), Ok(None));
    assert_eq!(both.receiver.offered_by_page("w1", page_sender("p9"), &[], Some("one".into()), true), Ok(None));
    assert_eq!(receipts(&both).iter().filter(|receipt| receipt.words == ["one"]).count(), 1);
    let file = [("a.jpg".to_string(), 3, "image/jpeg".to_string())];
    let (first, ids) = both.receiver.offered_by_page("f1", page_sender("p9"), &file, None, true).unwrap().unwrap();
    both.receiver.piece(&first, &ids[0], &from, 0, b"abc").unwrap();
    let (second, ids) = both.receiver.offered_by_page("f2", page_sender("p9"), &file, None, true).unwrap().unwrap();
    both.receiver.piece(&second, &ids[0], &from, 0, b"abc").unwrap();
    both.receiver.piece(&first, &ids[0], &from, 0, b"abc").expect("the first's last piece, sent again");
}

/// An offer a page takes back before it is asked about is refused when it comes, nothing asked, nothing given.
#[test]
fn an_offer_taken_back_before_it_comes_is_refused() {
    let both = both("page-taken-back", Some(Answer { take: true, trust: false }), Kept { on: true, ..Kept::default() });
    both.receiver.cancelled_by("", &page::fingerprint("p10"), "o1");
    assert_eq!(both.receiver.offered_by_page("o1", page_sender("p10"), &[], Some("late".into()), false), Err((403, "withdrawn")));
    assert!(both.heard.asked.lock().unwrap().is_empty());
    assert_eq!(both.receiver.offered_by_page("o2", page_sender("p10"), &[], Some("another".into()), false), Ok(None));
    assert_eq!(receipts(&both).iter().map(|receipt| receipt.words.clone()).collect::<Vec<_>>(), [["another"]], "the one taken back not given");
}

/// A sending the page says it has all of is not sent where it was cancelled meanwhile: cancelled, and the page told
/// so. Said again once sent, it is answered alike. One never offered, or given up, is no sending.
#[test]
fn a_sending_cancelled_before_the_page_says_it_has_it_is_cancelled() {
    let both = both("page-done-cancelled", None, Kept { on: true, ..Kept::default() });
    let pages = &both.receiver.pages;
    let heard = Arc::new(Heard::default());
    let told: Arc<dyn Told> = heard.clone();
    let last = |job: u64| heard.events.lock().unwrap().iter().rev().find_map(|event| match event {
        Event::Sending { job: of, state } if *of == job => Some(state.clone()),
        _ => None,
    });
    pages.seen("d1", "iPhone", IpAddr::from([127, 0, 0, 1]));
    let words = [link::Outgoing::Words { words: "hi".into(), name: "text.txt".into() }];
    let going = Arc::new(send::Job::default());
    pages.offer("d1", 1, &words, going.clone(), told.clone());
    pages.piece_of("d1", 1, 0, 0).unwrap();
    going.cancel();
    assert_eq!(pages.done("d1", 1), Err((410, "the sending was cancelled")));
    assert_eq!(last(1), Some(send::State::Cancelled));
    assert_eq!(pages.done("d1", 1), Err((404, "no such sending")));
    pages.offer("d1", 2, &words, Arc::new(send::Job::default()), told.clone());
    pages.piece_of("d1", 2, 0, 0).unwrap();
    pages.done("d1", 2).unwrap();
    pages.done("d1", 2).expect("said again");
    assert_eq!(last(2), Some(send::State::Sent));
    assert_eq!(pages.done("d1", 9), Err((404, "no such sending")));
}

/// What this PC sends a paired phone's app it did not reach is held for it, whether or not a page of it is open:
/// told so, and what the app asks for is answered at once while it is held, and waited for while it is not (a hold
/// coming meanwhile answers it then). Fetched as a page fetches, it is sent once the app has it all. Cancelled by
/// Glance, it is given up at once, told so, and the app asking meanwhile hears of nothing.
#[test]
fn what_is_held_for_an_app_waits_for_it_to_ask() {
    let both = both("page-held", None, Kept { on: true, ..Kept::default() });
    let pages = Arc::new(page::Pages::default());
    let heard = Arc::new(Heard::default());
    let told: Arc<dyn Told> = heard.clone();
    let states = |job: u64| -> Vec<send::State> {
        heard.events.lock().unwrap().iter().filter_map(|event| match event {
            Event::Sending { job: of, state } if *of == job => Some(state.clone()),
            _ => None,
        }).collect()
    };
    let paths = files("page-held", &[("photo.jpg", b"a photo")]);
    let began = Instant::now();
    assert!(pages.waited_for("a1", Duration::from_millis(200)).is_none());
    assert!(began.elapsed() >= Duration::from_millis(200), "waited");
    let waiting = { let pages = pages.clone(); std::thread::spawn(move || pages.waited_for("a1", Duration::from_secs(20))) };
    std::thread::sleep(Duration::from_millis(100));
    let began = Instant::now();
    pages.hold("a1", 1, &paths, Arc::new(send::Job::default()), told.clone());
    let offered = waiting.join().unwrap().expect("told as it is held");
    assert!(began.elapsed() < Duration::from_secs(2));
    assert_eq!(offered["job"], 1);
    assert_eq!(offered["files"][0]["name"], "photo.jpg");
    assert_eq!(states(1), [send::State::Held]);
    assert_eq!(pages.waited_for("a1", Duration::from_secs(20)).expect("at once, while held")["job"], 1);
    pages.hold("a1", 2, &paths, Arc::new(send::Job::default()), told.clone());
    assert_eq!(states(2), [send::State::Busy]);
    assert_eq!(pages.piece_of("a1", 1, 0, 0).unwrap(), b"a photo");
    pages.done("a1", 1).unwrap();
    assert_eq!(states(1).last(), Some(&send::State::Sent));
    pages.hold("a1", 3, &paths, Arc::new(send::Job::default()), told.clone());
    let waiting = { let pages = pages.clone(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(100)); pages.cancel(3) }) };
    assert!(pages.offered_to("a1").is_some());
    waiting.join().unwrap();
    assert_eq!(states(3).last(), Some(&send::State::Cancelled));
    assert!(pages.waited_for("a1", Duration::from_millis(50)).is_none(), "nothing held once cancelled");
    drop(both);
}

/// What is offered to a phone is told it in one answer: a sending listed longer than that answer may be is not offered,
/// it fails (the app reads so much at most, see its `Remote.kt`).
#[test]
fn a_sending_listed_too_long_for_one_answer_fails() {
    let pages = page::Pages::default();
    let heard = Arc::new(Heard::default());
    let told: Arc<dyn Told> = heard.clone();
    let long = [link::Outgoing::Words { words: "x".into(), name: "a".repeat(page::LISTED_MOST) }];
    pages.hold("a1", 1, &long, Arc::new(send::Job::default()), told.clone());
    assert!(pages.offered_to("a1").is_none());
    assert!(matches!(heard.events.lock().unwrap().last(), Some(Event::Sending { job: 1, state: send::State::Failed { .. } })));
    let short = [link::Outgoing::Words { words: "x".into(), name: "a".repeat(page::LISTED_MOST / 2) }];
    pages.hold("a1", 2, &short, Arc::new(send::Job::default()), told.clone());
    assert!(pages.offered_to("a1").is_some());
}

/// A phone tells the certificate it receives by: one another phone still paired told is that phone's, not taken from
/// it (a paired phone cannot have what is sent to another held for itself). One no longer paired is let go.
#[test]
fn a_phone_cannot_take_the_certificate_of_another() {
    use crate::config::{Config, Phone};
    let mut config = Config::default();
    config.phones = vec![Phone { id: "a".into(), ..Default::default() }, Phone { id: "b".into(), ..Default::default() }];
    let fingerprint = "AB".repeat(32);
    assert!(run::trust_phone(&mut config, "a", &fingerprint, "Fold", 1));
    assert!(!run::trust_phone(&mut config, "b", &fingerprint, "Pixel", 2));
    assert_eq!(config.nearby.trusted.iter().map(|trusted| trusted.phone.clone()).collect::<Vec<_>>(), [Some("a".to_string())]);
    assert!(run::trust_phone(&mut config, "a", &"CD".repeat(32), "Fold", 3), "its own changed");
    assert!(run::trust_phone(&mut config, "b", &fingerprint, "Pixel", 4), "let go by a");
    config.phones.retain(|phone| phone.id != "b");
    assert!(run::trust_phone(&mut config, "a", &fingerprint, "Fold", 5), "b no longer paired");
    assert!(!run::trust_phone(&mut config, "a", "not hex", "Fold", 6));
}

/// What this PC sends is held for a paired phone's app by the certificate it told (see `run::phone_trusted`), while
/// it is paired, and only an app's: not a page's (it has none), nor a device's trusted otherwise.
#[test]
fn what_is_held_goes_to_the_app_of_the_certificate() {
    use crate::config::{Config, Phone};
    let trusted = |fingerprint: &str, phone: Option<&str>| Trusted { fingerprint: fingerprint.into(), phone: phone.map(str::to_string), ..Default::default() };
    let mut config = Config::default();
    config.nearby.trusted = vec![trusted("AA", Some("app")), trusted("BB", None), trusted("CC", Some("gone")), trusted("DD", Some("web"))];
    config.phones = vec![
        Phone { id: "app".into(), device: Some("Pixel".into()), ..Default::default() },
        Phone { id: "web".into(), device: Some("iPhone".into()), web: true, ..Default::default() },
    ];
    assert_eq!(run::app_of(&config, "aa").as_deref(), Some("app"));
    assert_eq!(run::app_of(&config, "BB"), None);
    assert_eq!(run::app_of(&config, "CC"), None, "no longer paired");
    assert_eq!(run::app_of(&config, "DD"), None, "a page's");
    assert_eq!(run::app_of(&config, "EE"), None);
}
