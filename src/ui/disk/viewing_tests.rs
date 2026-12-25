//! The organizer showing a paired PC's drives (see `docs/multi-pc.md`, step 3): read-only, drawn off screen.

use super::*;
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
    let menu_spots = |organizer: &Organizer| organizer.menu_items(organizer.menu.as_ref().unwrap()).into_iter().map(|(_, target)| target).collect::<Vec<_>>();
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

/// The picker's menu names each PC, one not reached said so under its name, the one shown ticked. Asked for once, and gone
/// as it is done with.
#[test]
fn the_pickers_menu_tells_each_pc() {
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "FOLIO-WIN11-WORKSTATION".into(), ..Default::default() }]));
    crate::pcs::hello_told(PC, crate::pcs::Hello { reached: false, view: false, ..Default::default() });
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    let (x, y) = middle_of(&organizer, &Target::Pcs);
    organizer.moved(x, y);
    organizer.pressed(x, y, false);
    organizer.released(x, y);
    let asked = organizer.take_menu().unwrap();
    let said: Vec<(&str, Option<&str>, bool)> = asked.items.iter().map(|item| (item.label.as_ref(), item.detail.as_deref(), item.checked)).collect();
    assert_eq!(said, [("本机", None, false), ("FOLIO-WIN11-WORKSTATION", Some("未连接"), true)]);
    assert!(asked.button && organizer.take_menu().is_none(), "up already");
    organizer.menu_done(None);
    assert!(organizer.menu.is_none() && organizer.take_menu().is_none());
    crate::pcs::pretend_paired(None);
}

/// A card up has the keys and the wheel to itself: Backspace neither closes it nor goes up a folder behind it, Tab goes
/// round what it asks, and emptying the Recycle Bin starts on calling it off.
#[test]
fn a_card_has_the_keys_to_itself() {
    use crate::ui::settings_window::controls::Keyed;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_ESCAPE, VK_RETURN, VK_TAB};
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    let focus = organizer.focus.clone();
    // (As this PC's, whose cards ask: a paired PC's only tell.)
    organizer.pc = None;
    organizer.plate = Some(Plate { of: PlateOf::Empty, at: (300.0, 300.0), above: false });
    settled(&mut organizer, &gfx);
    assert_eq!(organizer.stops(), [Target::PlateAct(PlateAct::Close), Target::PlateAct(PlateAct::Empty)]);
    assert_eq!(organizer.focus_on.on(), Some(&Target::PlateAct(PlateAct::Close)));
    let to = organizer.scroll_to;
    let over = {
        let area = organizer.list_area();
        (area.x + 20.0, area.y + 20.0)
    };
    organizer.wheel(-1200, over);
    assert_eq!(organizer.scroll_to, to, "the list behind");
    assert_eq!(organizer.key(VK_BACK, false, false), Keyed::Used);
    assert!(organizer.plate.is_some() && organizer.focus == focus);
    organizer.key(VK_TAB, false, false);
    assert_eq!(organizer.focus_on.on(), Some(&Target::PlateAct(PlateAct::Empty)));
    organizer.key(VK_TAB, false, false);
    assert_eq!(organizer.focus_on.on(), Some(&Target::PlateAct(PlateAct::Close)));
    organizer.key(VK_RETURN, false, false);
    assert!(organizer.plate.is_none(), "called off");
    organizer.plate = Some(Plate { of: PlateOf::Empty, at: (300.0, 300.0), above: false });
    assert_eq!(organizer.key(VK_ESCAPE, false, false), Keyed::Used);
    assert!(organizer.plate.is_none());
    crate::pcs::pretend_paired(None);
}

/// The keyboard goes round the page and past it, along the map's blocks and into a folder and back, and along the list.
#[test]
fn the_page_is_used_from_the_keyboard() {
    use crate::ui::settings_window::controls::Keyed;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_APPS, VK_BACK, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP};
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    assert!(organizer.focus_in(false));
    let mut seen = vec![organizer.focus_on.on().cloned().unwrap()];
    while organizer.key(VK_TAB, false, false) == Keyed::Used {
        seen.push(organizer.focus_on.on().cloned().unwrap());
        assert!(seen.len() < 60, "{seen:?}");
    }
    assert_eq!(seen[0], Target::Pcs);
    let place = |target: &Target| seen.iter().position(|one| one == target).unwrap_or_else(|| panic!("{target:?} not come to: {seen:?}"));
    assert!(place(&Target::FilterOld) < place(&Target::Map) && place(&Target::Map) < place(&Target::Tab(Tab::Largest)));
    assert!(place(&Target::Tab(Tab::Ages)) < place(&Target::Row(0)));
    // The map: each block come to, a folder gone into and out of.
    organizer.focus_in(false);
    organizer.focus_on.set(Target::Map, &seen);
    let mut found = None;
    for key in [VK_LEFT, VK_UP, VK_RIGHT, VK_DOWN, VK_RIGHT, VK_DOWN, VK_LEFT, VK_UP, VK_UP].into_iter().cycle().take(80) {
        organizer.key(key, false, false);
        let placed = organizer.laid[organizer.block_selected().unwrap()].clone();
        let about = organizer.about(&placed.shown, &placed.block.item);
        if about.folder && !about.shut && about.info.is_none() && about.path != organizer.focus {
            found = Some(about.path);
            break;
        }
    }
    let folder = found.expect("a folder come to by the arrows");
    let was = organizer.focus.clone();
    organizer.key(VK_RETURN, false, false);
    assert_eq!(organizer.focus, folder);
    organizer.key(VK_BACK, false, false);
    assert_eq!(organizer.focus, was);
    // The list: along its rows, one chosen, its menu.
    settled(&mut organizer, &gfx);
    on_row(&mut organizer, 0);
    organizer.key(VK_DOWN, false, false);
    assert_eq!(organizer.focus_on.on(), Some(&Target::Row(1)));
    organizer.key(VK_RETURN, false, false);
    assert_eq!(organizer.chosen, organizer.shown.as_ref().map(|shown| shown.detail.rows[1].path.clone()));
    organizer.key(VK_APPS, false, false);
    assert!(matches!(&organizer.menu, Some(Menu { of: MenuOf::Item(_), .. })));
    crate::pcs::pretend_paired(None);
}

/// The keyboard on the row at `at` of the largest files.
fn on_row(organizer: &mut Organizer, at: usize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_HOME};
    organizer.keyboard = true;
    organizer.focus_on.set(Target::Row(0), &[]);
    organizer.key(VK_HOME, false, false);
    for _ in 0..at {
        organizer.key(VK_DOWN, false, false);
    }
    assert_eq!(organizer.focus_on.on(), Some(&Target::Row(at)));
}

/// The page read again without the files `gone`, as the drive's index tells once they are deleted.
fn read_without(organizer: &mut Organizer, index: &Index, gone: &[&str]) {
    let shut: QuickSet<u32> = [index.place_of(Path::new("Users\\me\\AppData")).unwrap()].into_iter().collect();
    let survey = Survey::take(index, "C:\\", &Places::default(), &shut, (100 * GB, 50 * GB), NOW);
    let mut shown = worker::shown(index, &survey, &organizer.asking(organizer.serial), &shut);
    shown.detail.rows.retain(|row| !gone.contains(&row.name.as_str()));
    organizer.take_told(Told::Shown(Box::new(shown)));
}

/// The focus is on a file, not on a place in the list: read again, it goes with the file. Another PC's drives shown, or
/// the file gone, it is on nothing, and no key does anything to what is listed there now.
#[test]
fn the_focus_is_on_a_file_not_on_its_place() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DELETE, VK_RETURN};
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    let named = |organizer: &Organizer, at: usize| organizer.shown.as_ref().unwrap().detail.rows[at].name.clone();
    let (first, second) = (named(&organizer, 0), named(&organizer, 1));
    on_row(&mut organizer, 1);
    read_without(&mut organizer, &index, &[&first]);
    assert_eq!(organizer.focus_on.on(), Some(&Target::Row(0)));
    assert_eq!(named(&organizer, 0), second);
    // (Its tool, not drawn on a paired PC's: never a stop, nor what a key does.)
    organizer.focus_on.set(Target::RowRelease(0), &[]);
    assert!(!organizer.stops().iter().any(|stop| matches!(stop, Target::RowRelease(_))));
    read_without(&mut organizer, &index, &[&first, &second]);
    assert!(organizer.focus_on.on().is_none() && organizer.has_focus());
    settled(&mut organizer, &gfx);
    organizer.pc = None;
    organizer.key(VK_DELETE, false, false);
    organizer.key(VK_RETURN, false, false);
    assert!(organizer.gathered.is_empty() && organizer.chosen.is_none());
    organizer.pc = Some(PC.into());
    // Another PC turned to: the same path there is another file.
    read_without(&mut organizer, &index, &[]);
    on_row(&mut organizer, 0);
    organizer.to_pc(None);
    assert!(organizer.focus_on.on().is_none() && organizer.row_on.is_none());
    crate::pcs::pretend_paired(None);
}

/// A thing taken out of what is gathered by the menu of those not shown is the one chosen as it was listed, however what
/// is gathered changed while the menu was up.
#[test]
fn the_menu_takes_out_what_it_lists() {
    let _pretending = crate::pretending();
    let window = Window::new();
    let mut organizer = Organizer::new(window.0, false, Lang::Zh);
    let gathered = |name: &str| Gathered { path: PathBuf::from(format!("C:\\{name}")), name: name.into(), bytes: 1, folder: false, kind: Kind::Other };
    organizer.gathered = ["shown", "a", "b", "c"].map(gathered).to_vec();
    organizer.menu = Some(Menu { of: MenuOf::Gathered(vec![1, 2, 3]), under: Rect::default(), above: true });
    assert_eq!(organizer.take_menu().unwrap().items.len(), 3);
    organizer.gathered.remove(1);
    organizer.menu_done(Some(1));
    let left: Vec<&str> = organizer.gathered.iter().map(|gathered| gathered.name.as_str()).collect();
    assert_eq!(left, ["shown", "c"], "b taken out");
    assert!(organizer.menu.is_none());
}

/// The keyboard's block is its own, not the pointer's: the pointer moved over another, Delete does nothing to that one,
/// first showing where the keyboard is, then queueing what it is on. The menu of it closed, it is on it still.
#[test]
fn the_pointer_does_not_move_the_keyboards_block() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_APPS, VK_DELETE, VK_RIGHT};
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    // (As this PC's: a paired PC's are not queued.)
    organizer.pc = None;
    organizer.keyboard = true;
    organizer.focus_on.set(Target::Map, &[]);
    organizer.key(VK_RIGHT, false, false);
    let mut tries = 0;
    while organizer.focused_about().is_none_or(|about| about.folder || about.why_not.is_some()) {
        organizer.key([VK_RIGHT, windows::Win32::UI::Input::KeyboardAndMouse::VK_DOWN][tries % 2], false, false);
        tries += 1;
        assert!(tries < 20, "a file come to");
    }
    let on = organizer.focused_about().unwrap();
    let selected = organizer.block_selected();
    organizer.key(VK_APPS, false, false);
    assert!(organizer.menu.is_some());
    let _ = organizer.take_menu();
    organizer.menu_done(None);
    assert_eq!(organizer.block_selected(), selected);
    let other = ["a.mp4", "old.zip"].into_iter().find(|name| *name != on.name).unwrap();
    let (x, y) = block_named(&organizer, other);
    organizer.moved(x, y);
    assert!(organizer.hover.is_some() && organizer.hover != selected);
    organizer.key(VK_DELETE, false, false);
    assert!(organizer.gathered.is_empty(), "shown first");
    organizer.key(VK_DELETE, false, false);
    assert_eq!(organizer.gathered.iter().map(|gathered| gathered.path.clone()).collect::<Vec<_>>(), [on.path]);
    // Gone from the map: on nothing, nothing queued.
    organizer.gathered.clear();
    organizer.block_on.as_mut().unwrap().path.push("gone");
    organizer.key(VK_DELETE, false, false);
    assert!(organizer.gathered.is_empty() && organizer.block_selected().is_none());
    crate::pcs::pretend_paired(None);
}

/// One card giving way to the next (the Recycle Bin's to its emptying), then closed: the focus back where it was before
/// the first.
#[test]
fn a_card_after_a_card_gives_the_focus_back() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    organizer.pc = None;
    on_row(&mut organizer, 1);
    let bin = PlateOf::System { info: Some(Info::Bin), name: "bin".into(), path: PathBuf::from("C:\\bin"), bytes: 1, files: 1 };
    organizer.plate = Some(Plate { of: bin, at: (300.0, 300.0), above: false });
    settled(&mut organizer, &gfx);
    organizer.focus_on.set(Target::PlateAct(PlateAct::AskEmpty), &[]);
    organizer.act(Target::PlateAct(PlateAct::AskEmpty));
    settled(&mut organizer, &gfx);
    assert_eq!(organizer.focus_on.on(), Some(&Target::PlateAct(PlateAct::Close)));
    organizer.key(VK_ESCAPE, false, false);
    settled(&mut organizer, &gfx);
    assert_eq!(organizer.focus_on.on(), Some(&Target::Row(1)));
    crate::pcs::pretend_paired(None);
}

/// The page with the keyboard on a block, on a row, and on what emptying the Recycle Bin asks, light and dark (into
/// `target/disk-keys`).
#[cfg(feature = "studio")]
#[test]
#[ignore = "draws on this PC's graphics card, to pictures to be looked at"]
fn draws_the_keyboard_on_the_page() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RIGHT};
    let _pretending = crate::pretending();
    let _device = crate::ui::gfx::held().unwrap();
    let gfx = Gfx::new().unwrap();
    crate::pcs::pretend_paired(Some(vec![crate::pcs::Paired { fingerprint: PC.into(), alias: "Lab".into(), ..Default::default() }]));
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/disk-keys");
    std::fs::create_dir_all(&out).unwrap();
    let window = Window::new();
    let index = pc_drive();
    let mut organizer = viewing(&window, &index);
    settled(&mut organizer, &gfx);
    organizer.focus_in(false);
    for dark in [false, true] {
        organizer.restyle(dark, Lang::Zh);
        for shot in ["block", "row", "card"] {
            match shot {
                "block" => {
                    organizer.focus_on.set(Target::Map, &[]);
                    organizer.key(VK_RIGHT, false, false);
                }
                "row" => {
                    organizer.filter.old = true;
                    organizer.light = Some(Light::Kind(Kind::Video));
                    organizer.focus_on.set(Target::Row(1), &[]);
                    organizer.key(VK_DOWN, false, false);
                }
                _ => {
                    organizer.pc = None;
                    organizer.plate = Some(Plate { of: PlateOf::Empty, at: (400.0, 300.0), above: false });
                }
            }
            settled(&mut organizer, &gfx);
            let (w, h) = organizer.client();
            let pixels = gfx
                .draw_offscreen(((w * 1.5) as u32, (h * 1.5) as u32), 1.5, |frame| {
                    fill(frame, crate::ui::canvas::Color::hex(if dark { 0x202020 } else { 0xF3F3F3 }, 1.0), 0.0, 0.0, w, h, 0.0);
                    organizer.draw(frame, Instant::now());
                })
                .unwrap();
            crate::studio::save_png(&out.join(format!("{shot}-{}.png", if dark { "dark" } else { "light" })), (w * 1.5) as u32, (h * 1.5) as u32, &pixels).unwrap();
            organizer.plate = None;
            organizer.pc = Some(PC.into());
            organizer.filter.old = false;
            organizer.light = None;
            settled(&mut organizer, &gfx);
        }
    }
    crate::pcs::pretend_paired(None);
}
