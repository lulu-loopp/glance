use super::*;
use crate::disk::made_up::{drive, File, Folder, FILE};
use crate::disk::{Held, Survey};

const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;
const NOW: i64 = 133_800_000_000_000_000;
const OLD: i64 = NOW - 2 * 365 * 864_000_000_000;
/// (A day after the survey: what is shut was written last.)
const NEWER: i64 = NOW + 864_000_000_000;

fn pc() -> Index {
    drive(vec![
        Folder("Windows".into(), vec![File("notepad.exe".into(), MB, NOW, FILE)]),
        Folder(
            "Users".into(),
            vec![Folder(
                "me".into(),
                vec![
                    Folder("Videos".into(), vec![File("a.mp4".into(), 2 * GB, OLD, FILE)]),
                    Folder("Downloads".into(), vec![File("setup.exe".into(), 300 * MB, NOW, FILE), Folder("deep".into(), vec![File("old.zip".into(), 3 * GB / 2, OLD, FILE)])]),
                    Folder("AppData".into(), vec![Folder("Local".into(), vec![File("secret.db".into(), 900 * MB, NEWER, FILE)])]),
                    File(".gitconfig".into(), 5 * MB, NOW, FILE),
                ],
            )],
        ),
    ])
}

fn at(index: &Index, path: &str) -> u32 {
    index.place_of(Path::new(path)).unwrap()
}

/// A file's place, by its folder's path and its name.
fn file_at(index: &Index, folder: &str, name: &str) -> u32 {
    let mut found = None;
    index.each_in(at(index, folder), |place, _| {
        if index.name(place) == std::ffi::OsStr::new(name) {
            found = Some(place);
        }
    });
    found.unwrap()
}

fn ask(focus: &str) -> Ask {
    Ask { pc: None, root: "C:\\".into(), focus: PathBuf::from(focus), after: Vec::new(), filter: Filter::default(), light: None, area: 1_000_000.0, serial: 0 }
}

/// What is shut of `pc()`: AppData and the profile's dotted file.
fn shut_of(index: &Index) -> QuickSet<u32> {
    [at(index, "Users\\me\\AppData"), file_at(index, "Users\\me", ".gitconfig")].into_iter().collect()
}

/// What a paired PC is shown of `focus` for a map of `area`, AppData and the profile's dotted file shut.
fn shown_for(index: &Index, focus: &str, area: f32) -> Shown {
    let shut = shut_of(index);
    let survey = Survey::take(index, "C:\\", &Places::default(), &shut, (100 * GB, 50 * GB), NOW);
    worker::shown(index, &survey, &Ask { area, ..ask(focus) }, &shut)
}

fn shown_of(index: &Index, focus: &str) -> Shown {
    shown_for(index, focus, 1_000_000.0)
}

/// Sent as an answer is (deflated, in base64), and read back.
fn round_trip(shown: &Shown) -> Option<Shown> {
    let (json, _) = sent(shown)?;
    received(&crate::diagnostics::base64(&miniz_oxide::deflate::compress_to_vec(&json, 6)))
}

/// A reading comes back as it went: every node, path, lookup and list (what is shut aside, see below).
#[test]
fn a_reading_comes_back_as_it_went() {
    let index = pc();
    let shown = shown_of(&index, "C:\\Users\\me");
    let back = round_trip(&shown).expect("sound");
    assert_eq!(back.focus, shown.focus);
    assert_eq!(back.crumbs, shown.crumbs);
    assert_eq!(back.paths, shown.paths);
    assert_eq!(back.tree.by_place, shown.tree.by_place);
    assert_eq!(back.tree.rests, shown.tree.rests);
    for ((back, sent), shut) in back.tree.nodes.iter().zip(&shown.tree.nodes).zip(&shown.shut) {
        assert_eq!((&back.name, &back.folded, back.what, &back.children, back.opened), (&sent.name, &sent.folded, sent.what, &sent.children, sent.opened));
        if !shut {
            assert_eq!(back.held, sent.held);
        }
    }
    assert_eq!(back.detail.rows.iter().map(|row| (&row.path, row.bytes)).collect::<Vec<_>>(), shown.detail.rows.iter().map(|row| (&row.path, row.bytes)).collect::<Vec<_>>());
    assert_eq!(back.replaced, run().wrapping_add(shown.replaced));
    // A row whose folder is not drawn keeps its whole path.
    assert!(back.detail.rows.iter().any(|row| row.path == Path::new("C:\\Users\\me\\Downloads\\deep\\old.zip")));
}

/// What is shut tells its name, size and kinds alone: no count of files, no time, no largest. Nothing in it is drawn
/// or listed, and the dotted file is in no list.
#[test]
fn what_is_shut_tells_its_size_and_kinds_alone() {
    let index = pc();
    let shown = shown_of(&index, "C:\\Users\\me");
    let back = round_trip(&shown).unwrap();
    let app_data = back.tree.nodes.iter().position(|node| node.name == "AppData").unwrap();
    assert!(back.shut[app_data]);
    let held = back.tree.nodes[app_data].held;
    assert_eq!((held.bytes, held.files, held.written, held.largest, held.largest_old, held.cloud, held.guarded), (900 * MB, 0, 0, 0, 0, 0, false));
    assert_eq!(held.kinds.iter().sum::<u64>(), 900 * MB);
    assert!(back.tree.nodes[app_data].children.is_empty());
    assert!(!back.tree.nodes.iter().any(|node| node.name == "Local" || node.name == "secret.db"));
    let gitconfig = back.tree.nodes.iter().position(|node| node.name == ".gitconfig").unwrap();
    assert!(back.shut[gitconfig]);
    assert!(!back.detail.rows.iter().any(|row| row.name == ".gitconfig" || row.name == "secret.db"));
}

/// What holds something shut tells of it its size and kinds alone too: the folders above it and the rest it is in
/// count no file of it, no time it was written, no largest file.
#[test]
fn what_holds_what_is_shut_tells_no_more_of_it() {
    let index = pc();
    for focus in ["C:\\Users\\me", "C:\\Users", "C:\\"] {
        let back = round_trip(&shown_of(&index, focus)).unwrap();
        let me = back.tree.nodes.iter().find(|node| node.name == "me").unwrap().held;
        // (Of a.mp4, setup.exe and old.zip: the sizes of all, AppData's and the dotted file's too.)
        assert_eq!((me.files, me.written, me.largest, me.largest_old), (3, NOW, 2 * GB, 2 * GB), "{focus}");
        assert_eq!(me.bytes, 2 * GB + 300 * MB + 3 * GB / 2 + 900 * MB + 5 * MB, "{focus}");
    }
    // The dotted file small beside the rest of the profile: in its folder's rest, which tells only its size.
    let back = round_trip(&shown_for(&index, "C:\\Users\\me", 100.0)).unwrap();
    let me = back.tree.by_place[&at(&index, "Users\\me")];
    let rest = back.tree.rests[&at(&index, "Users\\me")];
    assert_eq!(back.tree.root().unwrap().place, at(&index, "Users\\me"));
    assert!(back.tree.nodes[me].children.contains(&rest));
    let held = back.tree.nodes[rest].held;
    assert_eq!((held.bytes, held.files, held.written, held.largest), (5 * MB, 0, 0, 0));
    // (The Recycle Bin's size alone.)
    let sent = Sent::of(&shown_of(&index, "C:\\"));
    assert_eq!(sent.bin.1, 0);
}

/// A focus asked within what is shut is answered as the folder above it, from its start.
#[test]
fn a_focus_within_what_is_shut_is_the_folder_above_it() {
    let index = pc();
    let shut: QuickSet<u32> = [at(&index, "Users\\me\\AppData")].into_iter().collect();
    let survey = Survey::take(&index, "C:\\", &Places::default(), &shut, (100 * GB, 50 * GB), NOW);
    let within = Ask { after: vec![(1, 1)], ..ask("C:\\Users\\me\\AppData\\Local") };
    let shown = worker::shown(&index, &survey, &within, &shut);
    assert_eq!(shown.focus, Path::new("C:\\Users\\me"));
    assert!(shown.after.is_empty());
    assert_eq!(shown.crumbs.last().unwrap().0, "me");
    assert!(round_trip(&shown).is_some());
    // (The shut folder itself asked: the same.)
    assert_eq!(worker::shown(&index, &survey, &ask("C:\\Users\\me\\AppData"), &shut).focus, Path::new("C:\\Users\\me"));
}

/// A reading not sound is no reading: each way it may not be, refused.
#[test]
fn a_reading_not_sound_is_refused() {
    let index = pc();
    let sound = Sent::of(&shown_of(&index, "C:\\Users\\me"));
    assert!(sound.clone().shown().is_some());
    let with = |change: &dyn Fn(&mut Sent)| {
        let mut sent = sound.clone();
        change(&mut sent);
        sent.shown().is_none()
    };
    let folder = sound.nodes.iter().position(|node| node.children.len() > 1 && node.name != "me").expect("a folder opened below the focus");
    assert!(with(&|sent| sent.nodes.clear()), "no node");
    assert!(with(&|sent| sent.nodes[folder].children[0] = 0), "a child before its node");
    assert!(with(&|sent| {
        let child = sent.nodes[folder].children[0];
        sent.nodes[0].children.push(child);
    }), "a node in two folders");
    assert!(with(&|sent| sent.nodes[folder].children.push(usize::MAX)), "a child out of range");
    for name in ["a\\b", "..", ".", "c:x", ""] {
        assert!(with(&|sent| sent.nodes[folder].name = name.into()), "{name:?}");
    }
    // (A folder holding less than its children: as a survey kept a few seconds shows a file grown since.)
    assert!(!with(&|sent| sent.nodes[0].held.bytes = 1), "holding less than its children");
    let (first, second) = (sound.nodes[0].children[0], sound.nodes[0].children[1]);
    let changes: [(&str, &dyn Fn(&mut Held)); 4] = [
        ("bytes", &|held: &mut Held| held.bytes = u64::MAX),
        ("files", &|held: &mut Held| held.files = u64::MAX),
        ("cloud", &|held: &mut Held| held.cloud = u64::MAX),
        ("a kind", &|held: &mut Held| held.kinds[3] = u64::MAX),
    ];
    for (sum, change) in changes {
        assert!(with(&|sent| {
            change(&mut sent.nodes[first].held);
            sent.nodes[second].held.bytes = sent.nodes[second].held.bytes.max(1);
            sent.nodes[second].held.files = sent.nodes[second].held.files.max(1);
            sent.nodes[second].held.cloud = sent.nodes[second].held.cloud.max(1);
            sent.nodes[second].held.kinds[3] = sent.nodes[second].held.kinds[3].max(1);
        }), "{sum} overflowing");
    }
    assert!(with(&|sent| sent.shut.pop().map_or((), |_| ())), "a list not as long as the nodes");
    assert!(with(&|sent| sent.crumbs[1].1 = PathBuf::from("C:\\Windows")), "crumbs not leading to the focus");
    assert!(with(&|sent| sent.focus = PathBuf::from("C:\\Users")), "the focus off the crumbs");
    assert!(with(&|sent| sent.root = "\\\\server\\share\\".into()), "no drive's root");
    assert!(with(&|sent| sent.detail.rows[0].path = PathBuf::from("C:\\Windows\\notepad.exe")), "a row off the focus");
    assert!(with(&|sent| sent.detail.rows[0].path = PathBuf::from("C:\\Users\\me\\..\\x.zip")), "a row up and out");
    assert!(with(&|sent| sent.area = f32::NAN), "an area not a number");
    let file = sound.nodes.iter().position(|node| matches!(node.what, What::File { .. })).unwrap();
    assert!(with(&|sent| sent.nodes[file].opened = true), "a file opened");
}

/// What inflates to more than a reading may be is none (nothing past the most is made).
#[test]
fn what_inflates_past_the_most_is_none() {
    let packed = miniz_oxide::deflate::compress_to_vec(&vec![b' '; MOST_JSON + 1], 1);
    assert!(received(&crate::diagnostics::base64(&packed)).is_none());
}

/// Asked with the stamp of what it would show, it says it is the same (nothing deflated): else it shows it.
#[test]
fn the_same_reading_is_told_same() {
    let index = pc();
    let shown = shown_of(&index, "C:\\Users\\me");
    let (_, stamp) = sent(&shown).unwrap();
    let answer = answer_of_reading(Vec::new(), Told::Shown(Box::new(shown_of(&index, "C:\\Users\\me"))), None);
    assert_eq!(answer["state"], "shown");
    assert_eq!(answer["stamp"], stamp.as_str());
    let same = answer_of_reading(Vec::new(), Told::Shown(Box::new(shown_of(&index, "C:\\Users\\me"))), Some(&stamp));
    assert_eq!((same["state"].as_str(), same.get("shown")), (Some("same"), None));
    // Read as it came: shown, then the same (only as it was asked: with that stamp).
    match answer_of(&answer, Some("C:\\"), None) {
        Ok(Answer { state: State::Shown(back, told), .. }) => assert_eq!((back.focus.as_path(), told.as_str()), (Path::new("C:\\Users\\me"), stamp.as_str())),
        _ => panic!("shown"),
    }
    assert!(matches!(answer_of(&same, Some("C:\\"), Some(&stamp)), Ok(Answer { state: State::Same, .. })));
    assert_eq!(answer_of(&same, Some("C:\\"), None).err(), Some(Unread::Unreadable), "the same, asked with none");
    assert_eq!(answer_of(&same, Some("C:\\"), Some(&"0".repeat(64))).err(), Some(Unread::Unreadable), "the same as another");
    // (Shown of a drive other than the one asked: not taken.)
    assert_eq!(answer_of(&answer, Some("D:\\"), None).err(), Some(Unread::Unreadable));
}

/// A drive not among those told (a network drive this PC searches, asked by its letter) is nowhere: not read, though
/// search has it.
#[test]
fn a_drive_not_told_is_not_read() {
    let _pretending = crate::pretending();
    crate::search::pretend_drives(Some(vec![("C:\\".into(), "System".into(), pc()), ("Z:\\".into(), "Share".into(), pc())]));
    let told = || vec![json!({ "root": "C:\\", "label": "System", "total": 100, "free": 40, "found": 0, "ready": true, "system": true })];
    let asked = |root: &str| json!({ "root": root, "focus": root, "after": [], "filter": serde_json::to_value(Filter::default()).unwrap(), "light": null, "area": 1_000_000.0 });
    let state = |root: &str| answer_for(told(), &asked(root), &Places::default(), &mut None)["state"].as_str().map(str::to_string);
    let (c, z) = (state("C:\\"), state("Z:\\"));
    crate::search::pretend_drives(None);
    assert_eq!(c.as_deref(), Some("shown"));
    assert_eq!(z.as_deref(), Some("nowhere"));
}

/// The drives told are read by their letters, the system's told apart: one not as told refuses them all.
#[test]
fn drives_are_read_as_told() {
    let drive = |root: &str, system: bool| json!({ "root": root, "label": "Data", "total": 100, "free": 40, "found": 0, "ready": true, "system": system });
    let (drives, system) = drives_of(&json!([drive("D:\\", false), drive("c:\\", true)])).unwrap();
    assert_eq!(drives.iter().map(|drive| drive.root.as_str()).collect::<Vec<_>>(), ["C:\\", "D:\\"]);
    assert_eq!(system.as_deref(), Some("C:\\"));
    assert!(drives_of(&json!([drive("D:\\", false), drive("D:\\", false)])).is_none(), "the same drive twice");
    assert!(drives_of(&json!([drive("\\\\server\\x", false)])).is_none(), "no drive's root");
    assert!(drives_of(&json!([{ "root": "E:\\" }])).is_none(), "not all told");
}
