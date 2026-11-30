//! The organizer showing a paired PC's drives (see `docs/multi-pc.md`, step 3): read-only, drawn off screen.

use super::*;
use super::paint::{menu_font, menu_size_font};
use crate::ui::canvas::Canvas;
use crate::disk::act::{Drive, Read};
use crate::disk::made_up::{drive, File, Folder, FILE};
use crate::disk::{Places, QuickSet, Survey};
use crate::search::index::Index;
use crate::ui::gfx::Gfx;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP};

const PC: &str = "4C4142504C4142504C4142504C4142504C4142504C4142504C4142504C414250";
const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;
const NOW: i64 = 133_800_000_000_000_000;

/// The paired PC's drive: its profile's AppData not served (shut).
fn pc_drive() -> Index {
    drive(vec![
        Folder("Windows".into(), vec![File("notepad.exe".into(), MB, NOW, FILE)]),
        Folder(
            "Users".into(),
            vec![Folder(
                "me".into(),
                vec![
                    Folder("Videos".into(), vec![File("a.mp4".into(), 2 * GB, NOW, FILE), File("b.mp4".into(), GB, NOW, FILE)]),
                    Folder("Downloads".into(), vec![File("setup.exe".into(), 300 * MB, NOW, FILE), File("old.zip".into(), 3 * GB / 2, NOW, FILE)]),
                    Folder("AppData".into(), vec![Folder("Local".into(), vec![File("secret.db".into(), 900 * MB, NOW, FILE)])]),
                ],
            )],
        ),
    ])
}

/// A window the organizer is drawn for (never shown), 1180 by 760.
struct Window(HWND);

impl Window {
    fn new() -> Window {
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP, 0, 0, 1180, 760, None, None, None, None) }.unwrap();
        Window(hwnd)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The organizer turned to the paired PC's `C:\Users\me`, as it told its drives and what it shows (AppData shut).
fn viewing(window: &Window, index: &Index) -> Organizer {
    let mut organizer = Organizer::new(window.0, false, Lang::Zh);
    organizer.turn(&Asked { pc: Some(PC.into()), root: Some("C:\\".into()), folder: Some("C:\\Users\\me".into()), place: None });
    let drives = vec![Drive { root: "C:\\".into(), label: "Windows".into(), total: 100 * GB, free: 50 * GB, backing: crate::drives::Backing::Disk, read: Read::Whole }];
    organizer.take_told(Told::Drives { serial: organizer.serial, pc: PC.into(), drives, system: Some("C:\\".into()) });
    let shut: QuickSet<u32> = [index.place_of(Path::new("Users\\me\\AppData")).unwrap()].into_iter().collect();
    let survey = Survey::take(index, "C:\\", &Places::default(), &shut, (100 * GB, 50 * GB), NOW);
    let shown = worker::shown(index, &survey, &organizer.asking(organizer.serial), &shut);
    organizer.take_told(Told::Shown(Box::new(shown)));
    organizer
}

/// The organizer drawn as it is now (a frame's worth of time on).
fn drawn(organizer: &mut Organizer, gfx: &Gfx) {
    let (w, h) = organizer.client();
    gfx.draw_offscreen((w.ceil() as u32, h.ceil() as u32), 1.0, |frame| {
        organizer.paint(frame, Instant::now(), 0.05);
    })
    .unwrap();
}

/// Drawn till what is shown has come in (its reading's fade done).
fn settled(organizer: &mut Organizer, gfx: &Gfx) {
    for _ in 0..12 {
        drawn(organizer, gfx);
    }
}

/// The middle of where `target` was drawn last.
fn middle_of(organizer: &Organizer, target: &Target) -> (f32, f32) {
    let r = organizer.target_rect(target);
    assert!(r.w > 0.0, "{target:?} drawn");
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// A point on the map's block shown as `name`: its middle, or (a folder opened on the map, the blocks in it drawn
/// over it) its name's line.
fn block_named(organizer: &Organizer, name: &str) -> (f32, f32) {
    let placed = organizer.laid.iter().find(|placed| matches!(placed.block.item, Item::Node(node) if placed.shown.tree.nodes[node].name == name)).unwrap_or_else(|| panic!("{name} drawn"));
    let (map, at) = (organizer.map_at, placed.block.at);
    match placed.block.group {
        true => (map.x + at.x + 8.0, map.y + at.y + 6.0),
        false => (map.x + at.x + at.w / 2.0, map.y + at.y + at.h / 2.0),
    }
}

/// Whether anything that would change a drive was drawn (and so could be pressed).
fn changing(organizer: &Organizer) -> Vec<Target> {
    organizer
        .targets
        .iter()
        .map(|(_, target)| target.clone())
        .filter(|target| matches!(target, Target::AddTool(_) | Target::ReleaseTool(_) | Target::RowAdd(_) | Target::RowRelease(_) | Target::AddAll | Target::Commit | Target::UngatherAll | Target::Undo | Target::EmptyNow | Target::ReadDrive | Target::StopReading | Target::PlateAct(_)))
        .filter(|target| *target != Target::PlateAct(PlateAct::Close))
        .collect()
}

/// A paired PC's drives are shown and moved through as this PC's, and nothing that changes them is drawn: no tool on
/// a block or a row (under the pointer, filtered too), no gathering, no dragging. The foot says it is viewed. A
/// system item's card has no buttons, and what it does not show is one block, not entered, its card telling so.
#[test]
fn a_paired_pcs_drives_are_shown_read_only() {
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    assert!(organizer.viewing());
    assert_eq!((organizer.root.as_str(), organizer.focus.as_path()), ("C:\\", Path::new("C:\\Users\\me")));
    assert_eq!(organizer.pc_name(), "Lab");
    assert!(organizer.targets.iter().any(|(_, target)| *target == Target::Pcs), "the picker");
    assert_eq!(changing(&organizer), []);
    // Each block pointed at, each row of the largest files: no tool on any.
    let names: Vec<String> = organizer.laid.iter().filter_map(|placed| match placed.block.item {
        Item::Node(node) if node > 0 => Some(placed.shown.tree.nodes[node].name.clone()),
        _ => None,
    }).collect();
    assert!(names.len() >= 4, "{names:?}");
    for name in &names {
        let (x, y) = block_named(&organizer, name);
        organizer.moved(x, y);
        settled(&mut organizer, &gfx);
        assert_eq!(changing(&organizer), [], "{name}");
    }
    let rows = organizer.shown.as_ref().unwrap().detail.rows.len();
    assert!(rows >= 3);
    for row in 0..rows {
        let (x, y) = middle_of(&organizer, &Target::Row(row));
        organizer.moved(x, y);
        settled(&mut organizer, &gfx);
        assert_eq!(changing(&organizer), [], "row {row}");
    }
    // Filtered (all of them, as this PC's could be gathered): nothing to gather either.
    let (x, y) = middle_of(&organizer, &Target::FilterOld);
    organizer.pressed(x, y, false);
    organizer.released(x, y);
    assert!(organizer.filter.old);
    settled(&mut organizer, &gfx);
    assert_eq!(changing(&organizer), []);
    organizer.pressed(x, y, false);
    organizer.released(x, y);
    // A block pressed and moved off: not dragged.
    let (x, y) = block_named(&organizer, "Videos");
    organizer.moved(x, y);
    settled(&mut organizer, &gfx);
    organizer.pressed(x, y, false);
    organizer.moved(x + 40.0, y + 40.0);
    assert!(organizer.drag.is_none());
    organizer.released(x + 40.0, y + 40.0);
    // What it does not show: one block, its card telling so, not entered.
    let app_data = organizer.shown.as_ref().unwrap().tree.nodes.iter().position(|node| node.name == "AppData").unwrap();
    assert!(organizer.shown.as_ref().unwrap().tree.nodes[app_data].children.is_empty());
    let (x, y) = block_named(&organizer, "AppData");
    organizer.moved(x, y);
    organizer.pressed(x, y, false);
    organizer.released(x, y);
    assert!(matches!(&organizer.plate, Some(Plate { of: PlateOf::Shut { name, file: false }, .. }) if name == "AppData"));
    assert_eq!(organizer.focus, Path::new("C:\\Users\\me"));
    settled(&mut organizer, &gfx);
    assert_eq!(changing(&organizer), [], "the card");
    crate::pcs::pretend_paired(None);
}

/// A right-click: on a file, its menu fetches it or copies its path; on what is not shown (or a folder), its path is
/// copied alone. This PC's own have none.
#[test]
fn a_paired_pcs_file_is_fetched_or_its_path_copied() {
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    let menu_spots = |organizer: &Organizer| organizer.targets.iter().map(|(_, target)| target.clone()).filter(|target| matches!(target, Target::MenuFetch | Target::MenuCopyPath)).collect::<Vec<_>>();
    // A row of the largest files.
    let (x, y) = middle_of(&organizer, &Target::Row(0));
    organizer.moved(x, y);
    settled(&mut organizer, &gfx);
    organizer.right_clicked(x, y);
    let first = organizer.shown.as_ref().unwrap().detail.rows[0].path.clone();
    assert!(matches!(&organizer.menu, Some(Menu { of: MenuOf::Item(item), .. }) if item.file && !item.shut && item.path == first));
    settled(&mut organizer, &gfx);
    assert_eq!(menu_spots(&organizer), [Target::MenuFetch, Target::MenuCopyPath]);
    // What it does not show, and a folder: its path alone.
    for name in ["AppData", "Videos"] {
        organizer.menu = None;
        settled(&mut organizer, &gfx);
        let (x, y) = block_named(&organizer, name);
        organizer.moved(x, y);
        settled(&mut organizer, &gfx);
        organizer.right_clicked(x, y);
        assert!(matches!(&organizer.menu, Some(Menu { of: MenuOf::Item(item), .. }) if !item.file && item.path.ends_with(name)), "{name}");
        settled(&mut organizer, &gfx);
        assert_eq!(menu_spots(&organizer), [Target::MenuCopyPath], "{name}");
    }
    // The picker's menu: this PC, then the paired PC, the one shown marked.
    organizer.menu = None;
    settled(&mut organizer, &gfx);
    let (x, y) = middle_of(&organizer, &Target::Pcs);
    organizer.moved(x, y);
    organizer.pressed(x, y, false);
    organizer.released(x, y);
    assert!(matches!(&organizer.menu, Some(Menu { of: MenuOf::Pcs(pcs), .. }) if *pcs == [None, Some(PC.to_string())]));
    crate::pcs::pretend_paired(None);
}

/// The PCs offered are the paired PCs, but those whose hello reached them and said they do not let this PC view them:
/// one not reached is offered still.
#[test]
fn the_pcs_offered_are_those_that_let_this_pc_view_them() {
    let _pretending = crate::pretending();
    let (open, shut) = ("VIEWABLE-PC-OPEN", "VIEWABLE-PC-SHUT");
    crate::pcs::pretend_paired(Some(vec![
        crate::pcs::Paired { fingerprint: open.into(), alias: "Open".into(), ..Default::default() },
        crate::pcs::Paired { fingerprint: shut.into(), alias: "Shut".into(), ..Default::default() },
    ]));
    assert_eq!(viewable().len(), 2, "no hello yet: each offered");
    crate::pcs::hello_told(shut, crate::pcs::Hello { reached: true, view: false, ..Default::default() });
    crate::pcs::hello_told(open, crate::pcs::Hello { reached: true, view: true, ..Default::default() });
    assert_eq!(viewable(), [(open.to_string(), "Open".to_string())]);
    crate::pcs::hello_told(open, crate::pcs::Hello { reached: false, view: false, ..Default::default() });
    assert_eq!(viewable(), [(open.to_string(), "Open".to_string())], "not reached");
    crate::pcs::pretend_paired(Some(Vec::new()));
    assert!(viewable().is_empty());
    crate::pcs::pretend_paired(None);
}

/// A paired PC that did not answer is drawn as it is till it is asked again (no frame after frame meanwhile), and the
/// drives it told for an ask before the one shown are not taken.
#[test]
fn a_paired_pc_not_answering_waits_and_old_answers_are_not_taken() {
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let mut organizer = Organizer::new(window.0, false, Lang::Zh);
    organizer.pick_pc(Some(PC.into()));
    let old = organizer.serial;
    organizer.ask_drives();
    let drives = vec![Drive { root: "C:\\".into(), label: "Windows".into(), total: 100 * GB, free: 50 * GB, backing: crate::drives::Backing::Disk, read: Read::Whole }];
    organizer.take_told(Told::Drives { serial: old, pc: PC.into(), drives, system: Some("C:\\".into()) });
    assert!(organizer.drives.is_empty() && organizer.root.is_empty() && !organizer.pc_told, "told for the ask before");
    organizer.take_told(Told::Unread { serial: organizer.serial, pc: PC.into(), why: crate::pcs::disk::Unread::NotReached });
    let (w, h) = organizer.client();
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(900) {
        organizer.timers(Instant::now());
        gfx.draw_offscreen((w.ceil() as u32, h.ceil() as u32), 1.0, |frame| {
            organizer.draw(frame, Instant::now());
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(organizer.viewing() && organizer.unread.is_some());
    // (Drawn once more just after it was looked at: next as it is looked at again, not at once.)
    organizer.pcs_at = Instant::now();
    gfx.draw_offscreen((w.ceil() as u32, h.ceil() as u32), 1.0, |frame| {
        assert!(!organizer.draw(frame, Instant::now()), "nothing moving");
    })
    .unwrap();
    assert_eq!(organizer.next_frame, organizer.pcs_at + DRIVES_EVERY);
    crate::pcs::pretend_paired(None);
}

/// The picker's menu is as wide as its longest name needs, with what it says beside it (未连接): none is cut short.
#[test]
fn the_pickers_menu_holds_each_name_whole() {
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    let name = "FOLIO-WIN11-WORKSTATION";
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: name.into(), ..Default::default() }]));
    crate::pcs::hello_told(PC, crate::pcs::Hello { reached: false, view: false, ..Default::default() });
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    let (x, y) = middle_of(&organizer, &Target::Pcs);
    organizer.moved(x, y);
    organizer.pressed(x, y, false);
    organizer.released(x, y);
    settled(&mut organizer, &gfx);
    // (From the menu's left: 4 to the row, 36 past the icon; to its right: 10 between, the words at the right, 16.)
    let mut needs = 0.0;
    gfx.draw_offscreen((10, 10), 1.0, |frame| {
        needs = 4.0 + 36.0 + frame.measure(name, menu_font()) + 10.0 + frame.measure("未连接", menu_size_font()) + 16.0;
    })
    .unwrap();
    assert!(organizer.menu_at.w >= needs, "{} for {needs}", organizer.menu_at.w);
    crate::pcs::pretend_paired(None);
}
