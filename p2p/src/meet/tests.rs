use super::*;
use std::sync::Arc;

/// The room and key come from the secret alone, the room is SHA-256 of the owner token, and neither is the secret.
#[test]
fn a_room_is_made_from_its_secret() {
    let secret = Secret::from_hex(&"11".repeat(32)).unwrap();
    let room = secret.room();
    assert_eq!(room, Secret::from_hex(&"11".repeat(32)).unwrap().room());
    assert_eq!(room.room, hex(&Sha256::digest(unhex(&secret.owner_token()).unwrap())));
    assert_ne!(room.key, secret.hex());
    assert_ne!(room.key, secret.owner_token());
    assert_ne!(Secret::draw().room(), room);
}

/// What is sealed for a room is read back with its key and room, and not with another key or as another room's.
#[test]
fn sealed_is_read_only_by_its_room() {
    let room = Secret::draw().room();
    let key = key_of(&room).unwrap();
    let sealed = seal(&key, &room.room, b"candidates");
    assert_eq!(unseal(&key, &room.room, &sealed).as_deref(), Some(&b"candidates"[..]));
    assert_eq!(unseal(&key, "another room", &sealed), None);
    assert_eq!(unseal(&key_of(&Secret::draw().room()).unwrap(), &room.room, &sealed), None);
    let mut bytes = BASE64.decode(&sealed).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    assert_eq!(unseal(&key, &room.room, &BASE64.encode(bytes)), None, "a byte changed on the way");
}

/// A knock is taken once, while fresh, of this version.
#[test]
fn a_knock_is_taken_once_while_fresh() {
    let room = Secret::draw().room();
    let key = key_of(&room).unwrap();
    let mut seen = HashMap::new();
    let knock = Knock::new("ab", vec!["10.0.0.2:5000".into()], vec![]);
    assert_eq!(knock.from, "AB");
    let sealed = seal(&key, &room.room, &serde_json::to_vec(&knock).unwrap());
    assert_eq!(taken(&key, &room, &sealed, &mut seen), Some(knock.clone()));
    assert_eq!(taken(&key, &room, &sealed, &mut seen), None, "the same knock again");
    let old = Knock { at: knock.at - 61_000, ..Knock::new("ab", vec![], vec![]) };
    assert_eq!(taken(&key, &room, &seal(&key, &room.room, &serde_json::to_vec(&old).unwrap()), &mut seen), None, "said 61 s ago");
    let ahead = Knock { at: knock.at + 61_000, ..Knock::new("ab", vec![], vec![]) };
    assert_eq!(taken(&key, &room, &seal(&key, &room.room, &serde_json::to_vec(&ahead).unwrap()), &mut seen), None, "said 61 s ahead");
    let later = Knock { v: 2, ..Knock::new("ab", vec![], vec![]) };
    assert_eq!(taken(&key, &room, &seal(&key, &room.room, &serde_json::to_vec(&later).unwrap()), &mut seen), None, "another version");
}

/// The room one paired PC keeps for another is the one the other knocks at, whatever case the two are told in, and no
/// other pair's, nor the one the other keeps for it.
#[test]
fn two_paired_pcs_draw_the_same_room_between_them() {
    let (lab, study, else_) = (("AB12", "11FF"), ("CD34", "22EE"), ("EF56", "33DD"));
    let kept = Secret::between(lab, study).room();
    assert_eq!(kept, Secret::between(("ab12", "11ff"), ("cd34", "22ee")).room());
    for other in [Secret::between(study, lab), Secret::between(lab, else_), Secret::between(else_, study), Secret::between(("AB12", "11FE"), study), Secret::between(lab, ("CD34", "22EF"))] {
        assert_ne!(kept.room, other.room().room);
        assert_ne!(kept.key, other.room().key);
    }
}

/// Against an introducer running locally (`npx wrangler@4 dev` in glance-private/meet, `GLANCE_MEET` its base):
/// knocked at, the owner is given the knock and the knocker its answer, a room nobody owns is absent, and a second
/// owner takes the room from the first.
#[test]
#[ignore = "needs a local introducer: GLANCE_MEET=http://127.0.0.1:8787"]
fn knocked_at_through_the_introducer() {
    let base = std::env::var("GLANCE_MEET").expect("GLANCE_MEET");
    let secret = Secret::draw();
    let room = secret.room();
    assert_eq!(knock(&base, &room, &Knock::new("AB", vec![], vec![])), Knocked::Absent);

    let stop = Arc::new(AtomicBool::new(false));
    let owner = {
        let (base, secret, stop) = (base.clone(), secret.clone(), stop.clone());
        std::thread::spawn(move || {
            own(&base, &secret, &stop, |knock| Answer { v: VERSION, id: knock.id, candidates: vec![format!("answered {}", knock.candidates[0])], refused: None, varies: false, ports: Vec::new(), meet: None })
        })
    };
    std::thread::sleep(Duration::from_secs(2));
    let asked = Knock::new("AB", vec!["[2001:db8::1]:4000".into()], vec![]);
    match knock(&base, &room, &asked) {
        Knocked::Answered(answer) => assert_eq!(answer.candidates, vec!["answered [2001:db8::1]:4000".to_string()]),
        other => panic!("{other:?}"),
    }
    let wrong = Room { room: room.room.clone(), key: Secret::draw().room().key };
    assert_eq!(knock(&base, &wrong, &Knock::new("AB", vec![], vec![])), Knocked::NotAnswered, "a knock sealed by another key gets no answer");

    let second_stop = Arc::new(AtomicBool::new(false));
    let second = {
        let (base, secret, stop) = (base.clone(), secret.clone(), second_stop.clone());
        std::thread::spawn(move || own(&base, &secret, &stop, |knock| Answer { v: VERSION, id: knock.id, candidates: vec!["second".into()], refused: None, varies: false, ports: Vec::new(), meet: None }))
    };
    assert_eq!(owner.join().unwrap(), Owned::Replaced);
    match knock(&base, &room, &Knock::new("AB", vec![], vec![])) {
        Knocked::Answered(answer) => assert_eq!(answer.candidates, vec!["second".to_string()]),
        other => panic!("{other:?}"),
    }
    second_stop.store(true, Ordering::Relaxed);
    assert_eq!(second.join().unwrap(), Owned::Stopped);
    stop.store(true, Ordering::Relaxed);
}
