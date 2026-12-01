//! Another PC's sound (see `docs/multi-pc.md`, step 4): its outputs and its programs' levels, shown on the sound's page
//! beside the panel as this PC's are (see `ui::outputs`), read from that PC while the page is up, and set there where
//! that PC lets this one control what plays and how loud. And what this PC's Glance answers a paired PC asking for its
//! own (the helper asks, having checked the PC asking: see `served`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::disk::Unread;
use crate::audio::{App, Form, Mixer, Output, Via};
use crate::reading::DeviceSample;
use crate::ui::canvas::Picture;

/// How often another PC's sound is asked for while its page is up (its programs' levels moving as they sound), and
/// how long one ask is waited for before another goes (the helper gives up on it before then, and tells so).
const ASKED_EVERY: Duration = Duration::from_millis(250);
const WAITED: Duration = Duration::from_secs(6);
/// How long what was set shows as it was set over what is read of that PC, till its own answer comes.
const SET_SHOWS: Duration = Duration::from_secs(4);
/// How long another PC's sound is kept once its page is no longer up (shown at once as it opens again).
const KEPT_FOR: Duration = Duration::from_secs(60);
/// The most outputs and programs taken from an answer, the longest of their words, the most pictures sent in one
/// answer, and the largest side of one.
const MOST_LISTED: usize = 64;
const MOST_TEXT: usize = 512;
const MOST_PICTURES: usize = 24;
const MOST_SIDE: u32 = 256;

/// Another PC's sound as its page shows it: what was read there (with what was set since over it), how loud each
/// program sounds, its wireless devices' charges (each with its output's container), whether this PC may set it, and
/// whether it could not be read (none read yet).
#[derive(Clone, Default)]
pub struct Heard {
    pub mixer: Mixer,
    pub peaks: HashMap<String, f32>,
    pub devices: Vec<DeviceSample>,
    pub control: bool,
    pub unread: bool,
}

// ---- This PC's, for a paired PC ----

/// This PC's sound as a paired PC is told it (`/sound`): its outputs (each with its wireless device's charge, where its
/// device's is read), the one played on, its programs on it, how loud each sounds, and the pictures of the programs
/// the PC asking has not (`asked.pictured`), as far as they are made (one not made yet is sent as it is asked again).
pub fn served(asked: &Value) -> Value {
    let pictured: HashSet<&str> = asked["pictured"].as_array().map(|keys| keys.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    told(Some(&pictured))
}

/// `set` done on this PC's sound for a paired PC (`/sound/set`: as the helper checked it, the output to play on, which
/// must be one of its outputs, or a program's level or mute), and its sound told after it, with no pictures.
pub fn set_here(set: &Value) -> Value {
    if let Some(output) = set["output"].as_str() {
        if crate::audio::mixer().outputs.iter().any(|known| known.id == output) {
            crate::audio::choose(output);
        }
    } else if let Some(app) = set["app"].as_str() {
        let level = set["level"].as_u64().map(|level| level.min(100) as u8);
        crate::audio::set_app(app, level, set["muted"].as_bool());
    }
    told(None)
}

/// This PC's sound as it is told, with the pictures of its programs not among `pictured` (none sent for none), and where
/// it comes among the others told (see `Order`).
fn told(pictured: Option<&HashSet<&str>>) -> Value {
    static SINCE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static TOLD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let order = Order { since: *SINCE.get_or_init(super::served::now_ms), n: TOLD.fetch_add(1, std::sync::atomic::Ordering::SeqCst) };
    let mixer = crate::audio::mixer();
    let peaks = crate::audio::peaks();
    let devices = crate::devices::latest();
    let outputs: Vec<Value> = mixer
        .outputs
        .iter()
        .map(|output| {
            let charge = crate::devices::in_container(&devices, output.container.as_deref());
            json!({ "id": output.id, "name": output.name, "via": via_told(&output.via), "form": form_told(output.form), "charge": charge })
        })
        .collect();
    let apps: Vec<Value> = mixer.apps.iter().map(|app| json!({ "key": app.key, "name": app.name, "file": app.file, "level": app.level, "muted": app.muted, "sounding": app.sounding, "system": app.system })).collect();
    let peaks: Map<String, Value> = peaks.into_iter().map(|(key, peak)| (key, json!((peak.clamp(0.0, 1.0) * 100.0).round() / 100.0))).collect();
    let mut pictures = Map::new();
    if let Some(pictured) = pictured {
        for app in mixer.apps.iter().filter(|app| !app.system && !pictured.contains(app.key.as_str())) {
            if pictures.len() >= MOST_PICTURES {
                break;
            }
            if let Some(picture) = app.file.as_ref().and_then(|file| crate::station::thumbs::icon(file, crate::ui::view::APP_PIXELS)) {
                pictures.insert(app.key.clone(), json!({ "w": picture.size.0, "h": picture.size.1, "pixels": crate::diagnostics::base64(&picture.pixels) }));
            }
        }
    }
    json!({ "outputs": outputs, "current": mixer.current, "apps": apps, "read": mixer.read, "peaks": peaks, "pictures": pictures, "since": order.since, "n": order.n })
}

/// Where a reading of a PC's sound comes among those it told (each read in turn, as its questions come): when its
/// Glance started (ms since 1970) and how many it told before it since. Its answers may come in another order (a set
/// and the reading asked before it each over a connection of its own): the later reading is the newer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Order {
    since: u64,
    n: u64,
}

impl Order {
    /// Whether it is newer than the one `kept` (none kept, or another Glance's there since: it is).
    fn newer_than(self, kept: Option<Order>) -> bool {
        kept.is_none_or(|kept| kept.since != self.since || self.n > kept.n)
    }
}

fn via_told(via: &Via) -> Value {
    match via {
        Via::Bluetooth => json!("bluetooth"),
        Via::Usb => json!("usb"),
        Via::Card(card) => json!({ "card": card }),
    }
}

fn via_of(via: &Value) -> Option<Via> {
    match via.as_str() {
        Some("bluetooth") => Some(Via::Bluetooth),
        Some("usb") => Some(Via::Usb),
        _ => text(&via["card"]).map(Via::Card),
    }
}

const FORMS: [(Form, &str); 6] = [(Form::Speakers, "speakers"), (Form::Headphones, "headphones"), (Form::Headset, "headset"), (Form::Handset, "handset"), (Form::Screen, "screen"), (Form::Line, "line")];

fn form_told(form: Form) -> &'static str {
    FORMS.iter().find(|(known, _)| *known == form).map_or("speakers", |(_, said)| said)
}

fn form_of(form: &Value) -> Option<Form> {
    FORMS.iter().find(|(_, said)| form.as_str() == Some(said)).map(|(form, _)| *form)
}

/// A text told, at most `MOST_TEXT` long.
fn text(said: &Value) -> Option<String> {
    said.as_str().filter(|said| said.len() <= MOST_TEXT).map(str::to_string)
}

/// Another PC's sound as it answered (`told`, with `control` added by its helper), read and checked: its outputs,
/// programs and peaks (none of it where any of it is not as told), the pictures that came, each `w` × `h` BGRA, and
/// where it comes among its readings.
fn answer_of(answer: &Value) -> Option<(Heard, Vec<(String, (u32, u32), Vec<u8>)>, Order)> {
    let listed = |name: &str| answer[name].as_array().filter(|listed| listed.len() <= MOST_LISTED);
    let mut devices = Vec::new();
    let outputs = listed("outputs")?
        .iter()
        .map(|output| {
            let id = text(&output["id"])?;
            // (A charge matched to its output by a container of its own: what it was matched by there is that PC's.)
            let container = output.get("charge").filter(|charge| !charge.is_null()).map(|charge| -> Option<String> {
                let mut device = serde_json::from_value::<DeviceSample>(charge.clone()).ok()?;
                device.container = Some(id.clone());
                devices.push(device);
                Some(id.clone())
            });
            Some(Output { id: id.clone(), name: text(&output["name"])?, via: via_of(&output["via"])?, form: form_of(&output["form"])?, container: container.flatten() })
        })
        .collect::<Option<Vec<Output>>>()?;
    let apps = listed("apps")?
        .iter()
        .map(|app| {
            let file = match &app["file"] {
                Value::Null => None,
                file => Some(PathBuf::from(text(file)?)),
            };
            let level = app["level"].as_u64().filter(|level| *level <= 100)? as u8;
            Some(App { key: text(&app["key"])?, name: text(&app["name"])?, file, level, muted: app["muted"].as_bool()?, sounding: app["sounding"].as_bool()?, system: app["system"].as_bool()? })
        })
        .collect::<Option<Vec<App>>>()?;
    let current = match &answer["current"] {
        Value::Null => None,
        current => Some(text(current)?),
    };
    let peaks = answer["peaks"].as_object().filter(|peaks| peaks.len() <= MOST_LISTED)?;
    let peaks = peaks.iter().map(|(key, peak)| Some((key.clone(), peak.as_f64().filter(|peak| (0.0..=1.0).contains(peak))? as f32))).collect::<Option<HashMap<String, f32>>>()?;
    let mixer = Mixer { outputs, current, apps, read: answer["read"].as_bool()? };
    let control = answer["control"].as_bool()?;
    let order = Order { since: answer["since"].as_u64()?, n: answer["n"].as_u64()? };
    let pictures = answer["pictures"].as_object().into_iter().flatten().take(MOST_PICTURES).filter_map(|(key, picture)| {
        let size = (picture["w"].as_u64()? as u32, picture["h"].as_u64()? as u32);
        let pixels = picture["pixels"].as_str().and_then(crate::lyrics::base64_decoded)?;
        let fits = (1..=MOST_SIDE).contains(&size.0) && (1..=MOST_SIDE).contains(&size.1) && pixels.len() == size.0 as usize * size.1 as usize * 4;
        fits.then(|| (key.clone(), size, pixels))
    });
    let pictures = pictures.collect();
    Some((Heard { mixer, peaks, devices, control, unread: false }, pictures, order))
}

// ---- Another PC's ----

/// What is set on another PC's sound: the output played on, or a program's level or mute (each where it is said).
#[derive(Clone, Debug, PartialEq)]
enum Set {
    Output(String),
    App { key: String, level: Option<u8>, muted: Option<bool> },
}

impl Set {
    /// As `/sound/set` takes it.
    fn asked(&self) -> Value {
        match self {
            Set::Output(output) => json!({ "output": output }),
            Set::App { key, level: Some(level), .. } => json!({ "app": key, "level": level }),
            Set::App { key, muted, .. } => json!({ "app": key, "muted": muted.unwrap_or(false) }),
        }
    }

    /// `mixer` shown as it will be once it is done (as this PC's own shows it at once: see `audio::set_app`).
    fn over(&self, mixer: &mut Mixer) {
        match self {
            Set::Output(output) => {
                if mixer.current.as_deref() != Some(output) {
                    mixer.current = Some(output.clone());
                    // (The programs are another output's now: read again for it.)
                    mixer.apps.clear();
                    mixer.read = false;
                }
            }
            Set::App { key, level, muted } => {
                if let Some(app) = mixer.apps.iter_mut().find(|app| app.key == *key) {
                    app.level = level.unwrap_or(app.level);
                    app.muted = muted.unwrap_or(app.muted);
                }
            }
        }
    }
}

/// Another PC's sound kept: as it was read last (`read`, and where that reading came among its others), the pictures of
/// its programs, the ask going (its job, and when it went), when it was last answered or not, what was set and not yet
/// answered (each by its job, and when it went), whether its page asked for it lately.
#[derive(Default)]
struct There {
    read: Heard,
    order: Option<Order>,
    pictures: HashMap<String, Picture>,
    asking: Option<(u64, Instant)>,
    answered: Option<Instant>,
    sets: Vec<(u64, Set, Instant)>,
    wanted: Option<Instant>,
}

impl There {
    /// What its page shows: as read, with what was set since over it.
    fn heard(&self) -> Heard {
        let mut heard = self.read.clone();
        for (_, set, _) in &self.sets {
            set.over(&mut heard.mixer);
        }
        heard
    }
}

static THERE: Mutex<Option<HashMap<String, There>>> = Mutex::new(None);

/// What is kept of the paired PC `pc` (by its fingerprint, as the helper names it), acted on.
fn with<T>(pc: &str, act: impl FnOnce(&mut There) -> T) -> T {
    let pc = pc.to_ascii_uppercase();
    let mut all = THERE.lock().unwrap();
    let all = all.get_or_insert_with(HashMap::new);
    // (Another PC's not asked for lately let go of.)
    all.retain(|other, there| *other == pc || there.wanted.is_none_or(|wanted| wanted.elapsed() < KEPT_FOR));
    act(all.entry(pc).or_default())
}

/// The sound of the paired PC `pc` as its page shows it now, asked for again where it is due (`ASKED_EVERY` since it
/// was last answered, none going), while the page asks.
pub fn heard(pc: &str) -> Heard {
    let pictured = with(pc, |there| {
        there.wanted = Some(Instant::now());
        let going = there.asking.is_some_and(|(_, went)| went.elapsed() < WAITED);
        let due = there.answered.is_none_or(|answered| answered.elapsed() >= ASKED_EVERY);
        (!going && due).then(|| {
            let job = crate::nearby::job();
            there.asking = Some((job, Instant::now()));
            (job, there.pictures.keys().cloned().collect::<Vec<String>>())
        })
    });
    if let Some((job, pictured)) = pictured {
        if !crate::nearby::command(&json!({ "kind": "sound", "job": job, "pc": pc, "ask": { "pictured": pictured } })) {
            answered(job, pc, Err(Unread::NotReached));
        }
    }
    with(pc, |there| there.heard())
}

/// The picture of the program `key` of `pc`, where it came.
pub fn picture(pc: &str, key: &str) -> Option<Picture> {
    with(pc, |there| there.pictures.get(key).cloned())
}

/// The output `pc` plays on chosen, where it lets this PC control it: shown at once, asked of it.
pub fn choose(pc: &str, output: &str) {
    set(pc, Set::Output(output.to_string()));
}

/// The program `key` of `pc` made as loud as `level` and muted or not as `muted` (each where it is said), where `pc`
/// lets this PC control it: shown at once, asked of it.
pub fn set_app(pc: &str, key: &str, level: Option<u8>, muted: Option<bool>) {
    if let Some(level) = level {
        set(pc, Set::App { key: key.to_string(), level: Some(level.min(100)), muted: None });
    }
    if let Some(muted) = muted {
        set(pc, Set::App { key: key.to_string(), level: None, muted: Some(muted) });
    }
}

fn set(pc: &str, set: Set) {
    let job = with(pc, |there| {
        let heard = there.heard();
        let changes = match &set {
            Set::Output(output) => heard.mixer.current.as_deref() != Some(output.as_str()) && heard.mixer.outputs.iter().any(|known| known.id == *output),
            Set::App { key, level, muted } => heard.mixer.apps.iter().any(|app| app.key == *key && (level.is_some_and(|level| level != app.level) || muted.is_some_and(|muted| muted != app.muted))),
        };
        (heard.control && changes).then(|| {
            let job = crate::nearby::job();
            there.sets.retain(|(_, went, at)| at.elapsed() < SET_SHOWS && !matches!((went, &set), (Set::App { key: was, level: Some(_), .. }, Set::App { key: now, level: Some(_), .. }) if was == now));
            there.sets.push((job, set.clone(), Instant::now()));
            job
        })
    });
    if let Some(job) = job {
        if !crate::nearby::command(&json!({ "kind": "sound_set", "job": job, "pc": pc, "set": set.asked() })) {
            answered(job, pc, Err(Unread::NotReached));
        }
    }
}

/// The helper told sound ask or set `job` of `pc` answered (`answer`), or not (why): what was read kept (what is set
/// and not yet answered still shown over it), the pictures that came with it kept.
pub fn answered(job: u64, pc: &str, answer: Result<Value, Unread>) {
    let read = answer.ok().and_then(|answer| {
        let read = answer_of(&answer);
        if read.is_none() {
            crate::journal::note(format!("pcs: the sound of {pc} is not understood"));
        }
        read
    });
    with(pc, |there| {
        let asked = there.asking.is_some_and(|(asking, _)| asking == job);
        let set = there.sets.iter().any(|(setting, _, _)| *setting == job);
        if !asked && !set {
            return;
        }
        there.sets.retain(|(setting, _, at)| *setting != job && at.elapsed() < SET_SHOWS);
        if asked {
            there.asking = None;
            there.answered = Some(Instant::now());
        }
        match read {
            Some((heard, pictures, order)) => {
                // (A reading made there before the one kept, its answer come after it: older, not shown.)
                if order.newer_than(there.order) {
                    there.read = heard;
                    there.order = Some(order);
                }
                for (key, size, pixels) in pictures {
                    let mut kept = std::hash::DefaultHasher::new();
                    std::hash::Hash::hash(&(pc, &key, &pixels), &mut kept);
                    there.pictures.insert(key, Picture { key: std::hash::Hasher::finish(&kept), size, pixels: Arc::new(pixels) });
                }
            }
            // (Not read: as it was, said so where nothing was ever read.)
            None if asked => there.read.unread = !there.read.mixer.read,
            None => {}
        }
    });
}

/// The sound of `pc` taken as read (`heard`), nothing asked of it for a while.
#[cfg(test)]
pub(crate) fn pretend(pc: &str, heard: Heard) {
    with(pc, |there| {
        there.read = heard;
        there.asking = Some((0, Instant::now()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer() -> Mixer {
        let output = |id: &str, via: Via, form: Form| Output { id: id.into(), name: format!("Out {id}"), via, form, container: None };
        let app = |key: &str, level: u8, system: bool| App { key: key.into(), name: key.into(), file: (!system).then(|| PathBuf::from(format!("C:\\Apps\\{key}"))), level, muted: false, sounding: true, system };
        Mixer { outputs: vec![output("a", Via::Bluetooth, Form::Headphones), output("b", Via::Card("Realtek(R) Audio".into()), Form::Speakers), output("c", Via::Usb, Form::Line)], current: Some("a".into()), apps: vec![app("player.exe", 80, false), app(crate::audio::SYSTEM, 100, true)], read: true }
    }

    /// Another PC's sound is read as it was told: its outputs (how each is joined and what it is), the one played on,
    /// its programs, how loud each sounds, a wireless output's charge matched to it, and the pictures that came whole.
    /// What is not as told is not taken.
    #[test]
    fn another_pc_s_sound_is_read_as_it_was_told() {
        let told = mixer();
        let outputs: Vec<Value> = told.outputs.iter().map(|output| json!({ "id": output.id, "name": output.name, "via": via_told(&output.via), "form": form_told(output.form), "charge": null })).collect();
        let apps: Vec<Value> = told.apps.iter().map(|app| json!({ "key": app.key, "name": app.name, "file": app.file, "level": app.level, "muted": app.muted, "sounding": app.sounding, "system": app.system })).collect();
        let device = DeviceSample { key: "bt".into(), name: "Buds".into(), kind: crate::reading::DeviceKind::Earbuds, via: crate::reading::DeviceVia::Bluetooth, level: Some(60), charging: false, container: Some("{their container}".into()) };
        let mut answer = json!({ "outputs": outputs, "current": "a", "apps": apps, "read": true, "peaks": { "player.exe": 0.5 }, "control": true, "since": 7, "n": 3, "pictures": { "player.exe": { "w": 2, "h": 1, "pixels": crate::diagnostics::base64(&[1, 2, 3, 4, 5, 6, 7, 8]) }, "torn.exe": { "w": 2, "h": 2, "pixels": crate::diagnostics::base64(&[0; 8]) } } });
        answer["outputs"][0]["charge"] = serde_json::to_value(&device).unwrap();
        let (heard, pictures, order) = answer_of(&answer).expect("read");
        assert_eq!(order, Order { since: 7, n: 3 });
        let mut expected = told.clone();
        expected.outputs[0].container = Some("a".into());
        assert_eq!(heard.mixer, expected);
        assert_eq!((heard.peaks.get("player.exe").copied(), heard.control, heard.unread), (Some(0.5), true, false));
        assert_eq!(heard.devices, vec![DeviceSample { container: Some("a".into()), ..device }]);
        assert_eq!(crate::devices::in_container(&heard.devices, heard.mixer.outputs[0].container.as_deref()).and_then(|device| device.level), Some(60));
        assert_eq!(pictures, vec![("player.exe".to_string(), (2, 1), vec![1, 2, 3, 4, 5, 6, 7, 8])]);
        let wrong = |path: &str, value: Value| {
            let mut wrong = answer.clone();
            *wrong.pointer_mut(path).unwrap() = value;
            answer_of(&wrong).is_none()
        };
        assert!(wrong("/apps/0/level", json!(101)));
        assert!(wrong("/outputs/1/form", json!("trumpet")));
        assert!(wrong("/outputs/1/via", json!({ "card": 1 })));
        assert!(wrong("/peaks/player.exe", json!(1.5)));
        assert!(wrong("/control", json!(null)));
        assert!(wrong("/n", json!(null)));
        assert!(wrong("/apps", json!(vec![json!({}); MOST_LISTED + 1])));
        assert!(wrong("/apps/0/name", json!("x".repeat(MOST_TEXT + 1))));
    }

    /// Of another PC's readings, the one it made last is shown, in whatever order their answers come: a reading asked
    /// before a mute, answered after it, does not show it unmuted. One from its Glance started again is newer.
    #[test]
    fn an_older_reading_come_later_is_not_shown() {
        let pc = "0D".repeat(32);
        let answer = |since: u64, n: u64, muted: bool| {
            let apps: Vec<Value> = mixer().apps.iter().map(|app| json!({ "key": app.key, "name": app.name, "file": app.file, "level": app.level, "muted": app.key == "player.exe" && muted, "sounding": app.sounding, "system": app.system })).collect();
            json!({ "outputs": [], "current": null, "apps": apps, "read": true, "peaks": {}, "control": true, "since": since, "n": n })
        };
        let muted = || with(&pc, |there| there.heard().mixer.apps[0].muted);
        let now = Instant::now();
        with(&pc, |there| {
            there.asking = Some((1, now));
            there.sets.push((2, Set::App { key: "player.exe".into(), level: None, muted: Some(true) }, now));
        });
        answered(2, &pc, Ok(answer(7, 5, true)));
        answered(1, &pc, Ok(answer(7, 4, false)));
        assert!(muted(), "the older reading, come later, not shown");
        with(&pc, |there| there.asking = Some((3, now)));
        answered(3, &pc, Ok(answer(7, 6, false)));
        assert!(!muted(), "a newer one shown");
        with(&pc, |there| there.asking = Some((4, now)));
        answered(4, &pc, Ok(answer(9, 0, true)));
        assert!(muted(), "one of its Glance started again shown");
    }

    /// What is set shows over what was read at once, as it will be, a newer level of a program in place of an older,
    /// the programs of another output read again: as this PC's own sound shows what is set.
    #[test]
    fn what_is_set_shows_over_what_was_read() {
        let mut there = There { read: Heard { mixer: mixer(), control: true, ..Heard::default() }, ..There::default() };
        let now = Instant::now();
        there.sets.push((1, Set::App { key: "player.exe".into(), level: Some(30), muted: None }, now));
        there.sets.push((2, Set::App { key: "player.exe".into(), level: None, muted: Some(true) }, now));
        let heard = there.heard();
        assert_eq!((heard.mixer.apps[0].level, heard.mixer.apps[0].muted), (30, true));
        there.sets.push((3, Set::Output("b".into()), now));
        let heard = there.heard();
        assert_eq!((heard.mixer.current.as_deref(), heard.mixer.apps.len(), heard.mixer.read), (Some("b"), 0, false));
        assert_eq!(Set::App { key: "k".into(), level: Some(4), muted: None }.asked(), json!({ "app": "k", "level": 4 }));
        assert_eq!(Set::App { key: "k".into(), level: None, muted: Some(true) }.asked(), json!({ "app": "k", "muted": true }));
        assert_eq!(Set::Output("b".into()).asked(), json!({ "output": "b" }));
    }

    /// Every form and way of joining told is read back as it was.
    #[test]
    fn forms_and_ways_are_read_back_as_told() {
        for (form, _) in FORMS {
            assert_eq!(form_of(&json!(form_told(form))), Some(form));
        }
        for via in [Via::Bluetooth, Via::Usb, Via::Card("Realtek(R) Audio".into())] {
            assert_eq!(via_of(&via_told(&via)), Some(via.clone()));
        }
    }
}
