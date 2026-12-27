//! What Glance PCs paired with each other ask each other (see `docs/multi-pc.md`, the channel): pairing's steps, a
//! hello now and then, and the readings of the PC viewed, under `/api/glance/v1` on the nearby listener.
//!
//! The PC viewed keeps a mirror of its Glance's readings (`Mirror`) while someone views it, Glance telling it its
//! history and then each sample. The PC viewing asks for them again and again (`view`), its Glance told what comes.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use serde_json::{json, Value};

use super::pair::{self, API};
use super::{fetch, http, send, Event, Receiver, Refused, Told, Unreplied};

/// How long the readings of the longest chart are (the panel's), kept in the mirror.
const KEPT_FOR_MS: u64 = 300_000;
/// How long a request for more readings waits for one to come.
const NEXT_WAITS: Duration = Duration::from_secs(2);
/// How long a first request waits for Glance's history.
const HISTORY_WAITS: Duration = Duration::from_secs(2);
/// No request for this long, the mirror is let go of.
const UNWATCHED_AFTER: Duration = Duration::from_secs(15);
/// The most an answer of readings may be.
const MOST_ANSWER: usize = 32 << 20;
/// The most a line to Glance of samples is let grow to.
const MOST_LINE: usize = 4 << 20;
/// How often each paired PC is said hello.
pub const HELLO_EVERY: Duration = Duration::from_secs(60);
/// How long a removed PC is still told it was.
const TOLD_FOR: u64 = 30 * 24 * 3600;
/// How long after a request failed the PC viewed is asked again (reached before), and after it refused.
const AGAIN_LOST: Duration = Duration::from_secs(2);
const AGAIN_REFUSED: Duration = Duration::from_secs(10);
/// How long a request is given to be reached and answered, and to answer what waits.
const QUIET: Duration = Duration::from_secs(10);
/// How long the whole of a panel's answer is given (all of its readings, the first time, at most `MOST_ANSWER`).
const WHOLE_ANSWER: Duration = Duration::from_secs(60);
/// How long Glance is given to search for a paired PC (what it found by then is answered), and to make what quick look
/// shows of a file (see `docs/multi-pc.md`, step 2).
const SEARCH_FOR: Duration = Duration::from_millis(1200);
const LOOK_FOR: Duration = Duration::from_secs(5);
/// How long Glance is given to answer a disk ask (a drive surveyed, if it must be).
const DISK_FOR: Duration = Duration::from_secs(15);
/// How long a sound ask or set waits for Glance (the outputs and programs read, or one set and read again).
const SOUND_FOR: Duration = Duration::from_secs(3);
/// How long Glance is given to answer a history ask (what it kept read, the range summed up), and the most readings
/// one may choose and the longest key of one taken.
const HISTORY_FOR: Duration = Duration::from_secs(5);
const MOST_LINES: usize = 64;
const MOST_LINE_KEY: usize = 64;
/// The most programs a sound ask may say it has the pictures of, and the longest program key or output id taken.
const MOST_PICTURED: usize = 256;
const MOST_SOUND_KEY: usize = 1024;
/// The most ranks a folder may be shown past, and the longest extension that may light the map.
const MOST_AFTER: usize = 64;
const MOST_EXTENSION: usize = 16;
/// The most names a search may ask for, words it may type, kinds of file it may name, and the largest side of a
/// preview it may ask for.
const MOST_FOUND: u64 = 60;
const MOST_TYPED: usize = 1000;
const MOST_KINDS: usize = 64;
const MOST_SIDE: u64 = 1600;

pub(super) fn now_ms() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

// ---- The PC viewed: its mirror ----

/// What Glance told of its readings while viewed: of one generation (a first request after none begins another), its
/// hardware and interval (`revision` counting how often they were told), its samples numbered as they came (the
/// cursor), whether its history was told whole yet, and its folders (`folders_revision` counting how often they
/// changed).
#[derive(Default)]
struct Mirrored {
    generation: u64,
    watched: bool,
    revision: u64,
    info: Option<Value>,
    interval_ms: u64,
    samples: VecDeque<(u64, u64, Value)>,
    next: u64,
    whole: bool,
    asked: Option<Instant>,
    /// When Glance was told it is watched, this generation.
    told: Option<Instant>,
    folders: Option<Value>,
    folders_revision: u64,
}

impl Mirrored {
    fn last_time(&self) -> Option<u64> {
        self.samples.back().map(|(_, t, _)| *t)
    }

    /// This PC's clock set back to `now` since the last sample was read, and one read at `t` by it now: those kept are
    /// ahead of the clock, and it would be older than them. They are moved back with it, the last to an interval before
    /// `t`.
    fn follow_clock(&mut self, t: u64, now: u64) {
        let Some(last) = self.last_time().filter(|last| t < *last && *last > now) else { return };
        let by = last - t.saturating_sub(self.interval_ms.max(1));
        for (_, t, sample) in &mut self.samples {
            *t = t.saturating_sub(by);
            sample["t"] = json!(*t);
        }
    }
}

/// The readings of this PC as its Glance tells them, kept while someone views it.
#[derive(Default)]
pub struct Mirror {
    kept: Mutex<Mirrored>,
    came: Condvar,
}

impl Mirror {
    /// Someone views: watched where it was not, or where Glance did not tell its history in time when it was told
    /// (Glance told, a new generation), and its history waited for. Its generation, once the history is whole; else
    /// none (Glance did not tell it in time).
    fn wanted(&self, told: &dyn Told) -> Option<u64> {
        let mut kept = self.kept.lock().unwrap();
        kept.asked = Some(Instant::now());
        if !kept.watched || (!kept.whole && kept.told.is_none_or(|at| at.elapsed() >= HISTORY_WAITS)) {
            let generation = kept.generation + 1;
            *kept = Mirrored { generation, watched: true, asked: Some(Instant::now()), told: Some(Instant::now()), ..Mirrored::default() };
            told.tell(Event::Watched { on: true });
        }
        let generation = kept.generation;
        let (kept, _) = self.came.wait_timeout_while(kept, HISTORY_WAITS, |kept| kept.watched && kept.generation == generation && !kept.whole).unwrap();
        (kept.watched && kept.generation == generation && kept.whole).then_some(generation)
    }

    /// Glance told its hardware and interval.
    pub fn machine(&self, info: Value, interval_ms: u64) {
        let mut kept = self.kept.lock().unwrap();
        if kept.watched {
            kept.info = Some(info);
            kept.interval_ms = interval_ms;
            kept.revision += 1;
        }
        self.came.notify_all();
    }

    /// Glance told samples (its history, or one new): each numbered as it comes, none older than the last kept (both
    /// in the history and told new), the last `KEPT_FOR_MS` of them kept.
    pub fn samples(&self, samples: Vec<Value>) {
        let mut kept = self.kept.lock().unwrap();
        if !kept.watched {
            return;
        }
        for sample in samples {
            let Some(t) = sample.get("t").and_then(Value::as_u64) else { continue };
            kept.follow_clock(t, now_ms());
            if kept.last_time().is_some_and(|last| t <= last) {
                continue;
            }
            let cursor = kept.next;
            kept.next += 1;
            kept.samples.push_back((cursor, t, sample));
        }
        while kept.samples.front().is_some_and(|(_, t, _)| kept.last_time().is_some_and(|last| last.saturating_sub(*t) > KEPT_FOR_MS)) {
            kept.samples.pop_front();
        }
        self.came.notify_all();
    }

    /// Glance told its folders: kept, where they changed, as another revision of them.
    pub fn folders(&self, folders: Value) {
        let mut kept = self.kept.lock().unwrap();
        if kept.watched && kept.folders.as_ref() != Some(&folders) {
            kept.folders = Some(folders);
            kept.folders_revision += 1;
        }
    }

    /// Glance's history told whole.
    pub fn history_done(&self) {
        let mut kept = self.kept.lock().unwrap();
        if kept.watched && kept.info.is_some() {
            kept.whole = true;
        }
        self.came.notify_all();
    }

    /// The first answer (see `panel`): the generation's, as it is now.
    fn panel(&self, generation: u64) -> Option<Value> {
        let kept = self.kept.lock().unwrap();
        if !kept.watched || kept.generation != generation {
            return None;
        }
        let samples: Vec<&Value> = kept.samples.iter().map(|(_, _, sample)| sample).collect();
        Some(json!({ "generation": generation, "revision": kept.revision, "next": kept.next, "now": now_ms(), "info": kept.info, "interval_ms": kept.interval_ms, "samples": samples, "folders": kept.folders, "folders_revision": kept.folders_revision }))
    }

    /// The samples of `generation` from cursor `from` on, waited for up to `NEXT_WAITS` (none came: none), and its
    /// folders where they are of another revision than `folders` (that of those the asker has): none at all where the
    /// generation is over (another, or none, now).
    fn next(&self, generation: u64, from: u64, folders: Option<u64>) -> Option<Value> {
        let mut kept = self.kept.lock().unwrap();
        kept.asked = Some(Instant::now());
        let (kept, _) = self.came.wait_timeout_while(kept, NEXT_WAITS, |kept| kept.watched && kept.generation == generation && kept.next <= from).unwrap();
        if !kept.watched || kept.generation != generation {
            return None;
        }
        let samples: Vec<&Value> = kept.samples.iter().filter(|(cursor, _, _)| *cursor >= from).map(|(_, _, sample)| sample).collect();
        let mut answer = json!({ "revision": kept.revision, "next": kept.next, "now": now_ms(), "samples": samples, "folders_revision": kept.folders_revision });
        if folders != Some(kept.folders_revision) {
            answer["folders"] = kept.folders.clone().unwrap_or(Value::Null);
        }
        Some(answer)
    }

    /// No request for `UNWATCHED_AFTER`: let go of, Glance told (looked at now and then).
    pub fn quiet(&self, told: &dyn Told) {
        let mut kept = self.kept.lock().unwrap();
        if kept.watched && kept.asked.is_none_or(|asked| asked.elapsed() >= UNWATCHED_AFTER) {
            let generation = kept.generation;
            *kept = Mirrored { generation, ..Mirrored::default() };
            told.tell(Event::Watched { on: false });
            self.came.notify_all();
        }
    }

    /// Glance gone from the pipes: what it told let go of (its generation over; one viewing again begins another, and
    /// Glance, there again, is told it is watched).
    pub fn gone(&self) {
        let mut kept = self.kept.lock().unwrap();
        let generation = kept.generation;
        *kept = Mirrored { generation, ..Mirrored::default() };
        self.came.notify_all();
    }
}

#[cfg(test)]
impl Mirror {
    /// Watched, as a first request makes it (without waiting for Glance).
    pub fn testing_watch(&self) {
        let mut kept = self.kept.lock().unwrap();
        let generation = kept.generation + 1;
        *kept = Mirrored { generation, watched: true, asked: Some(Instant::now()), ..Mirrored::default() };
    }

    /// The times of the first and last samples kept, and the cursor of the next to come.
    pub fn testing_span(&self) -> (u64, u64, u64) {
        let kept = self.kept.lock().unwrap();
        (kept.samples.front().map_or(0, |(_, t, _)| *t), kept.last_time().unwrap_or_default(), kept.next)
    }
}

// ---- The PC viewed: what plays, read and controlled ----

/// How long what plays, as read, serves the answers asked meanwhile (several PCs viewing, each asking every interval).
const HEARD_SERVES: Duration = Duration::from_millis(300);
/// How long a control waits for its turn (one going before it), at most: then it is not done (its PC no longer waits
/// for it by the time it would be).
const CONTROL_WAITS: Duration = Duration::from_secs(2);
/// How long a control's effect is waited for, and how often what plays is read meanwhile.
const CONTROL_SETTLES: Duration = Duration::from_secs(1);
const CONTROL_LOOKS: Duration = Duration::from_millis(50);
/// The most characters a text of what plays is told with.
pub const MOST_PLAYING_TEXT: usize = 256;
/// The latest time what plays may be told read at (ms since 1970: the last of the year 9999, as far as Windows' dates
/// go).
const MOST_TIME: u64 = 253_402_300_799_999;
/// The farthest into a track a control may move it (seconds: a day).
const MOST_SEEK: f64 = 86_400.0;

// ---- The PC viewed: its remote's page, asked as a phone asks it ----

/// The helper's remote answering a request of the phone's page (`method`, `path`, `body`) as this PC itself asks it
/// (see its `act`): its answer, or why not (with the status).
pub type Page = Box<dyn Fn(&str, &str, &[u8]) -> Result<Value, (u16, String)> + Send + Sync>;

/// The helper's remote, once it is there.
pub static PAGE: std::sync::OnceLock<Page> = std::sync::OnceLock::new();

/// What a phone controlling this PC does on the phone's page, each `POST`ed as the page takes it: its screens, a
/// monitor, its lights and their colours, a laptop's keys, what plays, its power plan, night, its sound, sleep.
const PAGE_CONTROLS: [&str; 10] = ["/v1/screen", "/v1/monitor", "/v1/lights", "/v1/colours", "/v1/keys", "/v1/media", "/v1/power", "/v1/night", "/v1/volume", "/v1/sleep"];

/// What a paired PC asks of the phone's page here (as `/page` takes it: `{ "method", "path", "body" }`): how this PC is
/// (`GET /v1/state`, no body), or one of what a phone controlling it does (`PAGE_CONTROLS`, its body an object), as
/// the method, the path and the body's bytes. Nothing else of the page (pairing, nearby transfer, what a browser sends):
/// none.
pub fn page_asked(body: &Value) -> Option<(String, String, Vec<u8>)> {
    let said = |name: &str| body.get(name).and_then(Value::as_str);
    let (method, path) = (said("method")?, said("path")?);
    let asked = body.get("body").filter(|asked| !asked.is_null());
    let bytes = match (method, asked) {
        ("GET", None) if path == "/v1/state" => Vec::new(),
        ("POST", Some(asked)) if asked.is_object() && PAGE_CONTROLS.contains(&path) => asked.to_string().into_bytes(),
        _ => return None,
    };
    Some((method.to_string(), path.to_string(), bytes))
}

/// What plays on this PC and how loud, as the helper reads it: its title, artist, album and program (each empty where
/// it is not said; all, with nothing playing), whether it plays, how far into its track it is and how long that is
/// (seconds) and how fast it plays (1: as recorded), whether its program lets it be moved along it, how many programs
/// tell Windows what they play, how loud the sound is (0 to 100, where it could be read) and whether it is muted, the
/// output's name, and when it was read (ms since 1970, this PC's clock).
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app: String,
    pub playing: bool,
    pub timeline: Option<(f64, f64)>,
    pub rate: f64,
    pub seekable: bool,
    pub players: u64,
    pub volume: Option<u8>,
    pub muted: bool,
    pub output: Option<String>,
    pub read: u64,
}

impl Default for Heard {
    fn default() -> Heard {
        Heard { title: String::new(), artist: String::new(), album: String::new(), app: String::new(), playing: false, timeline: None, rate: 1.0, seekable: false, players: 0, volume: None, muted: false, output: None, read: now_ms() }
    }
}

/// A control asked of this PC (see `control_asked`): a key (`play`, `pause`: what plays turned so, where it is not
/// already, `previous`, `next`, `player`: the next of the programs that tell Windows what they play), the volume,
/// mute, or a place in the track (seconds). Each done to what plays as it is done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Key(&'static str),
    Volume(u8),
    Muted(bool),
    Seek(f64),
}

/// What plays read, and a control done (whether it was taken).
pub trait Playback: Send + Sync {
    fn heard(&self) -> Heard;
    fn act(&self, control: Control) -> bool;
}

/// This PC's own: what Windows says plays and how loud, and its controls, as a phone's are done.
struct Windows;

impl Playback for Windows {
    fn heard(&self) -> Heard {
        let playing = crate::media::playing();
        let (volume, muted) = crate::actions::volume().map_or((None, false), |(level, muted)| (Some(level), muted));
        let output = crate::actions::output_name();
        let players = crate::media::players().len() as u64;
        match playing {
            Some(playing) => Heard { title: playing.title, artist: playing.artist, album: playing.album, app: playing.app, playing: playing.playing, timeline: playing.timeline, rate: playing.rate, seekable: playing.seekable, players, volume, muted, output, read: now_ms() },
            None => Heard { players, volume, muted, output, ..Heard::default() },
        }
    }

    fn act(&self, control: Control) -> bool {
        // (A key pressed for want of a program taking it, see `media::Asked::Pressed`: as a phone's, night kept.)
        let asked = |key: &str| match crate::media::ask(key) {
            crate::media::Asked::Taken => true,
            crate::media::Asked::Pressed => {
                if let Some(pressed) = KEY_PRESSED.get() {
                    pressed();
                }
                true
            }
            crate::media::Asked::Not => false,
        };
        match control {
            Control::Key("player") => crate::media::follow_next(),
            Control::Key(turned @ ("play" | "pause")) => crate::media::playing().is_some_and(|playing| playing.playing == (turned == "play")) || asked("toggle"),
            Control::Key(key) => asked(key),
            Control::Volume(level) => crate::actions::set_volume(Some(level), None).is_ok(),
            Control::Muted(muted) => crate::actions::set_volume(None, Some(muted)).is_ok(),
            Control::Seek(at) => crate::media::seek(at),
        }
    }
}

/// What is done after a media key was pressed in a paired PC's control (main's: night kept on, the screens it woke put
/// out again).
pub static KEY_PRESSED: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// What plays on this PC, read and controlled for the PCs viewing it: what was read last (serving the answers for
/// `HEARD_SERVES`), one control done at a time.
#[derive(Default)]
pub struct Player {
    last: Mutex<Option<(Instant, Heard)>>,
    one: Mutex<()>,
    #[cfg(test)]
    pretended: Mutex<Option<Arc<dyn Playback>>>,
}

impl Player {
    fn playback(&self) -> Arc<dyn Playback> {
        #[cfg(test)]
        if let Some(pretended) = self.pretended.lock().unwrap().clone() {
            return pretended;
        }
        Arc::new(Windows)
    }

    /// What plays now (as read within `HEARD_SERVES`).
    pub fn heard(&self) -> Heard {
        let mut last = self.last.lock().unwrap();
        if let Some((at, heard)) = last.as_ref().filter(|(at, _)| at.elapsed() < HEARD_SERVES) {
            let _ = at;
            return heard.clone();
        }
        let heard = self.playback().heard();
        *last = Some((Instant::now(), heard.clone()));
        heard
    }

    /// `control` done (one at a time, waiting `CONTROL_WAITS` at most for its turn, and only where it is still
    /// `allowed` then), and what plays read again till it shows it (see `settled`), `CONTROL_SETTLES` at most: whether
    /// it was taken, and what plays then.
    pub fn control(&self, control: &Control, allowed: &dyn Fn() -> bool) -> Result<(bool, Heard), Refused> {
        let began = Instant::now();
        let _one = loop {
            match self.one.try_lock() {
                Ok(one) => break one,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) if began.elapsed() < CONTROL_WAITS => std::thread::sleep(CONTROL_LOOKS),
                Err(std::sync::TryLockError::WouldBlock) => return Err((503, "busy")),
            }
        };
        if !allowed() {
            return Err((403, "not allowed"));
        }
        let playback = self.playback();
        let before = playback.heard();
        // (Again as it is done: what plays may have taken long to read, a switch turned off meanwhile.)
        if !allowed() {
            return Err((403, "not allowed"));
        }
        let taken = playback.act(*control);
        let began = Instant::now();
        let mut now = playback.heard();
        while taken && !settled(control, &before, &now) && began.elapsed() < CONTROL_SETTLES {
            std::thread::sleep(CONTROL_LOOKS);
            now = playback.heard();
        }
        *self.last.lock().unwrap() = Some((Instant::now(), now.clone()));
        Ok((taken, now))
    }
}

#[cfg(test)]
impl Player {
    pub fn pretend(&self, playback: Arc<dyn Playback>) {
        *self.pretended.lock().unwrap() = Some(playback);
        *self.last.lock().unwrap() = None;
    }
}

/// Whether what plays (`now`) shows `control` done, from how it was (`before`): played or paused the other way, another
/// track or program (or back to the start of this one), the volume or mute as asked, the track where it was moved.
fn settled(control: &Control, before: &Heard, now: &Heard) -> bool {
    match *control {
        Control::Key("play") => now.playing,
        Control::Key("pause") => !now.playing,
        Control::Key(_) => (&now.title, &now.app) != (&before.title, &before.app) || now.timeline.zip(before.timeline).is_some_and(|((at, _), (was, _))| at + 1.0 < was),
        Control::Volume(level) => now.volume == Some(level),
        Control::Muted(muted) => now.muted == muted,
        Control::Seek(to) => now.timeline.is_some_and(|(at, _)| (at - to).abs() < 2.0),
    }
}

/// What a history ask says (see `docs/multi-pc.md`, the `/history` route), as Glance is asked it, and nothing else: the
/// range (seconds since the Unix epoch, from, till before), how many seconds a column of its chart holds, the day's
/// strip's first second and the seconds each of its points holds, the readings chosen (by their keys), the second
/// picked (none: the latest), and whether the busiest programs over the range are asked for. Glance checks what they
/// say together. Else none.
pub fn history_asked(body: &Value) -> Option<Value> {
    let asked = body.as_object().filter(|asked| asked.len() == 8)?;
    let number = |name: &str| asked.get(name)?.as_u64().filter(|number| *number <= u32::MAX as u64);
    let lines = asked.get("lines")?.as_array().filter(|lines| lines.len() <= MOST_LINES)?;
    if !lines.iter().all(|key| key.as_str().is_some_and(|key| !key.is_empty() && key.len() <= MOST_LINE_KEY && key.bytes().all(|byte| byte.is_ascii_graphic()))) {
        return None;
    }
    let picked = match asked.get("picked")? {
        Value::Null => Value::Null,
        picked => json!(picked.as_u64().filter(|picked| *picked <= u32::MAX as u64)?),
    };
    Some(json!({
        "from": number("from")?,
        "till": number("till")?,
        "bucket_s": number("bucket_s")?,
        "day_from": number("day_from")?,
        "strip_s": number("strip_s")?,
        "lines": lines,
        "picked": picked,
        "over": asked.get("over")?.as_bool()?,
    }))
}

/// What a sound ask says (as `/sound` takes it, and nothing else): the programs whose pictures the PC asking has
/// already (`pictured`, by their keys), not sent it again. Else none.
pub fn sound_asked(body: &Value) -> Option<Value> {
    let pictured = body.as_object().filter(|asked| asked.len() == 1)?.get("pictured")?.as_array()?;
    let keys = pictured.len() <= MOST_PICTURED && pictured.iter().all(|key| key.as_str().is_some_and(|key| key.len() <= MOST_SOUND_KEY));
    keys.then(|| json!({ "pictured": pictured }))
}

/// What a sound set says (as `/sound/set` takes it, and nothing else): the output to play on (`output`, its id), or a
/// program (`app`, its key) and how loud it is to be (`level`, 0 to 100) or whether it is muted (`muted`). Else none.
pub fn sound_set_asked(body: &Value) -> Option<Value> {
    let asked = body.as_object()?;
    let said = |name: &str| asked.get(name).and_then(Value::as_str).filter(|said| !said.is_empty() && said.len() <= MOST_SOUND_KEY);
    match asked.len() {
        1 => said("output").map(|output| json!({ "output": output })),
        2 => {
            let app = said("app")?;
            match (asked.get("level"), asked.get("muted")) {
                (Some(level), None) => level.as_u64().filter(|level| *level <= 100).map(|level| json!({ "app": app, "level": level })),
                (None, Some(muted)) => muted.as_bool().map(|muted| json!({ "app": app, "muted": muted })),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The control a body asks for (as `/control` takes it): exactly one of `do` (`play`, `pause`, `previous`, `next`, `player`),
/// `volume` (0 to 100), `muted`, `seek` (seconds, from 0 to a day). Else none.
pub fn control_asked(body: &Value) -> Option<Control> {
    let asked = body.as_object().filter(|asked| asked.len() == 1)?;
    let (name, value) = asked.iter().next()?;
    match name.as_str() {
        "do" => ["play", "pause", "previous", "next", "player"].into_iter().find(|key| value.as_str() == Some(key)).map(Control::Key),
        "volume" => value.as_u64().filter(|level| *level <= 100).map(|level| Control::Volume(level as u8)),
        "muted" => value.as_bool().map(Control::Muted),
        "seek" => value.as_f64().filter(|at| at.is_finite() && (0.0..=MOST_SEEK).contains(at)).map(Control::Seek),
        _ => None,
    }
}

/// What plays as a PC viewing this one is told it (see `docs/multi-pc.md`, step 4): when it was read (`t`, this PC's
/// clock) and how long before it is told that was (`age_ms`), texts cut to `MOST_PLAYING_TEXT`, this PC's time zone's
/// offset from UTC, and whether that PC may control it.
pub fn played(heard: &Heard, control: bool) -> Value {
    let cut = |text: &str| text.chars().take(MOST_PLAYING_TEXT).collect::<String>();
    json!({
        "t": heard.read,
        "age_ms": now_ms().saturating_sub(heard.read),
        "title": cut(&heard.title),
        "artist": cut(&heard.artist),
        "album": cut(&heard.album),
        "app": cut(&heard.app),
        "playing": heard.playing,
        "timeline": heard.timeline.map(|(at, length)| json!({ "at": at, "length": length, "rate": heard.rate, "seekable": heard.seekable })),
        "players": heard.players,
        "volume": heard.volume,
        "muted": heard.muted,
        "output": heard.output.as_deref().map(cut),
        "offset_min": offset_min(),
        "control": control,
    })
}

/// How far this PC's time zone is from UTC now (minutes, east positive).
fn offset_min() -> i32 {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
    let ticks = |time: &SYSTEMTIME| {
        let mut file = FILETIME::default();
        let _ = unsafe { SystemTimeToFileTime(time, &mut file) };
        (u64::from(file.dwHighDateTime) << 32 | u64::from(file.dwLowDateTime)) as i64
    };
    let now = (now_ms() + 11_644_473_600_000) * 10_000;
    let file = FILETIME { dwLowDateTime: now as u32, dwHighDateTime: (now >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    // (Hundreds of nanoseconds between them, as whole minutes.)
    ((ticks(&local) - ticks(&utc)) as f64 / 600_000_000.0).round() as i32
}

// ---- The routes ----

/// What a body names, as text.
/// A search a paired PC asks for, as Glance is asked it: what is typed (some, and not too much), only files or only
/// folders or either, the kinds of file a view allows or any, the order, and how many names at most. Else none.
pub fn searched(body: &Value) -> Option<Value> {
    let typed = body.get("typed")?.as_str().filter(|typed| !typed.trim().is_empty() && typed.chars().count() <= MOST_TYPED)?;
    let only = match body.get("only") {
        None | Some(Value::Null) => Value::Null,
        Some(only) => json!(only.as_str().filter(|only| matches!(*only, "files" | "folders"))?),
    };
    let kinds = match body.get("kinds") {
        None | Some(Value::Null) => Value::Null,
        Some(kinds) => {
            let kinds: Vec<&str> = kinds.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
            if kinds.len() > MOST_KINDS || kinds.iter().any(|kind| kind.is_empty() || kind.len() > 16) {
                return None;
            }
            json!(kinds)
        }
    };
    let order = body.get("order").cloned().unwrap_or(Value::Null);
    let by = order.get("by").and_then(Value::as_str).unwrap_or("match");
    if !matches!(by, "match" | "written" | "name" | "size") {
        return None;
    }
    let reversed = order.get("reversed").and_then(Value::as_bool).unwrap_or(false);
    let most = body.get("most")?.as_u64().filter(|most| (1..=MOST_FOUND).contains(most))?;
    Some(json!({ "typed": typed, "only": only, "kinds": kinds, "order": { "by": by, "reversed": reversed }, "most": most }))
}

/// A disk ask a paired PC asks for (see `docs/multi-pc.md`, the `/disk` route), as Glance is asked it: none of a
/// drive (its drives alone), or the folder `focus` (absolute and plain) on the drive at `root`, past at most
/// `MOST_AFTER` ranks in its order, filtered, lit by a kind, an extension or an age, for a map of `area`, what it showed
/// last stamped `known`. Else none.
pub fn disk_asked(body: &Value) -> Option<Value> {
    let root = match body.get("root") {
        None | Some(Value::Null) => return Some(json!({ "root": null })),
        Some(root) => root.as_str()?,
    };
    if root.len() != 3 || !root.as_bytes()[0].is_ascii_alphabetic() || &root[1..] != ":\\" {
        return None;
    }
    // (The focus is of the PC that answers: Glance there moves one shut up to the folder above it.)
    let (_, focus) = fetch::plain_path(body.get("focus")?.as_str()?)?;
    if !focus.to_string_lossy().get(..3).is_some_and(|start| start.eq_ignore_ascii_case(root)) {
        return None;
    }
    let after = body.get("after")?.as_array()?;
    if after.len() > MOST_AFTER || !after.iter().all(|rank| rank.as_array().is_some_and(|pair| pair.len() == 2 && pair[0].is_u64() && pair[1].as_u64().is_some_and(|place| place <= u32::MAX as u64))) {
        return None;
    }
    let filter = body.get("filter")?;
    let (old, least) = (filter.get("old")?.as_bool()?, filter.get("least")?.as_u64()?);
    let light = match body.get("light") {
        None | Some(Value::Null) => Value::Null,
        Some(light) => {
            let light = light.as_object().filter(|light| light.len() == 1)?;
            let (how, what) = light.iter().next()?;
            let sound = match how.as_str() {
                "kind" => what.as_str().is_some_and(|kind| ["Video", "Picture", "Music", "Document", "Archive", "Program", "Game", "System", "Other"].contains(&kind)),
                // (None: the files of the extensions not listed.)
                "extension" => what.as_str().is_some_and(|extension| extension.chars().count() <= MOST_EXTENSION),
                "age" => what.as_u64().is_some_and(|age| age <= 5),
                _ => false,
            };
            if !sound {
                return None;
            }
            json!(light)
        }
    };
    let area = body.get("area")?.as_f64().filter(|area| area.is_finite())?;
    let known = match body.get("known") {
        None | Some(Value::Null) => Value::Null,
        Some(known) => json!(known.as_str().filter(|known| known.len() == 64 && known.bytes().all(|byte| byte.is_ascii_hexdigit()))?),
    };
    Some(json!({ "root": root.to_ascii_uppercase(), "focus": focus, "after": after, "filter": { "old": old, "least": least }, "light": light, "area": area, "known": known }))
}

/// The paired PCs whose folder to fetch is being listed, each by its fingerprint: one listing at a time for each (a
/// folder's listing reads the drive, and is not to be asked over and over at once).
#[derive(Default)]
pub struct Listings(Mutex<std::collections::HashSet<String>>);

/// A listing going for a PC: the PC's own, till it is let go of.
pub struct Listing<'a>(&'a Listings, String);

impl Listings {
    /// A listing for the PC of `fingerprint`, where none goes for it already.
    pub fn one_for(&self, fingerprint: &str) -> Option<Listing<'_>> {
        let fingerprint = fingerprint.to_uppercase();
        self.0.lock().unwrap().insert(fingerprint.clone()).then(|| Listing(self, fingerprint))
    }
}

impl Drop for Listing<'_> {
    fn drop(&mut self) {
        self.0 .0.lock().unwrap().remove(&self.1);
    }
}

fn said<'a>(body: &'a Value, name: &str) -> &'a str {
    body.get(name).and_then(Value::as_str).unwrap_or_default()
}

impl Receiver {
    /// A request under `/api/glance/v1` (`path`, after it), from `from`, which presented the certificate of
    /// `verified`, if any: its answer, as `docs/multi-pc.md` says who may ask what.
    pub(super) fn pcs_asked(&self, method: &str, path: &str, head: &http::Head, body: &[u8], from: IpAddr, verified: Option<&str>) -> Result<Option<(u16, String)>, Refused> {
        let told = &*self.told;
        let json = || serde_json::from_slice::<Value>(body).map_err(|_| (400, "not understood"));
        match (method, path) {
            ("POST", "/pair/begin") => {
                let body = json()?;
                // (Where the asker is reached: where it asks from, at the port it tells, then where else it tells.)
                let port = body.get("port").and_then(Value::as_u64).and_then(|port| u16::try_from(port).ok()).filter(|port| *port != 0).ok_or((400, "not understood"))?;
                let elsewhere: Vec<SocketAddr> = body.get("addresses").and_then(|addresses| serde_json::from_value(addresses.clone()).ok()).unwrap_or_default();
                let at = std::iter::once(SocketAddr::new(from, port)).chain(elsewhere).collect();
                self.pairings.begin(verified, said(&body, "alias"), at, from, pair::told_machine(body.get("machine")), &self.me(), told).map(|answer| Some((200, answer.to_string())))
            }
            ("POST", "/pair/reveal") => {
                let body = json()?;
                self.pairings.reveal(verified, said(&body, "id"), said(&body, "nonce"), &self.own.fingerprint, told).map(|answer| Some((200, answer.to_string())))
            }
            ("POST", "/pair/confirm") => {
                // (Still going till it is kept.)
                let _turn = verified.map(|fingerprint| self.pairings.turns.pairing(fingerprint));
                let allowed = self.pairings.confirm(verified, said(&json()?, "id"), told)?;
                if let Some(asker) = &allowed {
                    // (Where it is reached: where it is found nearby, then where it asked from and told it is. Its hellos
                    // tell where it is since.)
                    let found = self.devices_now().into_iter().find(|device| device.fingerprint.eq_ignore_ascii_case(&asker.fingerprint)).map(|device| SocketAddr::new(device.address, device.port));
                    let at: Vec<SocketAddr> = found.into_iter().chain(asker.at.iter().copied()).collect();
                    (self.keep)(&|kept| kept.pair(&asker.fingerprint, &asker.alias, &at, asker.machine.as_deref()));
                    crate::journal::note(format!("nearby: paired with {} ({})", asker.alias, asker.address));
                    self.tell_devices();
                }
                Ok(Some((200, json!({ "allowed": allowed.is_some() }).to_string())))
            }
            ("POST", "/pair/cancel") => self.pairings.cancel(verified, said(&json()?, "id"), told).map(|()| None),
            _ => {
                let fingerprint = verified.ok_or((403, "not paired"))?;
                let kept = (self.kept)();
                let paired = kept.paired_with(fingerprint).cloned().ok_or((403, "not paired"))?;
                self.paired_asked(method, path, head, body, &paired)
            }
        }
    }

    /// A request of the paired PC `paired`.
    fn paired_asked(&self, method: &str, path: &str, head: &http::Head, body: &[u8], paired: &super::Paired) -> Result<Option<(u16, String)>, Refused> {
        let viewing = |paired: &str| (self.kept)().paired_with(paired).is_some_and(|paired| paired.view_me);
        let json = || serde_json::from_slice::<Value>(body).map_err(|_| (400, "not understood"));
        match (method, path) {
            ("POST", "/pair/forget") => {
                let fingerprint = paired.fingerprint.clone();
                (self.keep)(&|kept| kept.unpair(&fingerprint));
                self.across.let_go(&fingerprint);
                crate::journal::note(format!("nearby: {} removed the pairing", paired.alias));
                self.tell_devices();
                Ok(None)
            }
            ("GET", "/hello") => {
                let loads = paired.view_me.then(crate::reads::read).flatten().map(|figures| json!({ "cpu": figures.pointer("/cpu/load"), "gpu": figures.pointer("/gpu/load") }));
                Ok(Some((200, json!({ "alias": self.me().alias, "pair": pair::VERSION, "view": paired.view_me, "addresses": self.me().addresses, "loads": loads, "machine": self.me().machine, "meet": self.across.room }).to_string())))
            }
            ("GET", "/panel") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                self.viewed_by(paired);
                let generation = self.mirror.wanted(&*self.told).ok_or((503, "not running"))?;
                let mut answer = self.mirror.panel(generation).ok_or((503, "not running"))?;
                answer["playing"] = self.playing_for(&paired.fingerprint);
                // (A switch turned off while it waited, or what plays was read: not answered.)
                if !viewing(&paired.fingerprint) {
                    return Err((403, "not allowed"));
                }
                Ok(Some((200, answer.to_string())))
            }
            ("GET", "/panel/next") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let number = |name: &str| head.query(name).and_then(|value| value.parse::<u64>().ok());
                let (Some(generation), Some(from)) = (number("generation"), number("from")) else { return Err((400, "no cursor")) };
                let mut answer = self.mirror.next(generation, from, number("folders")).ok_or((409, "start again"))?;
                answer["playing"] = self.playing_for(&paired.fingerprint);
                if !viewing(&paired.fingerprint) {
                    return Err((403, "not allowed"));
                }
                self.viewed_by(paired);
                Ok(Some((200, answer.to_string())))
            }
            ("POST", "/control") => {
                if !(self.kept)().controlled_by(&paired.fingerprint) {
                    return Err((403, "not allowed"));
                }
                let control = control_asked(&json()?).ok_or((400, "not understood"))?;
                // (Its switches looked at again as its turn comes: one turned off meanwhile, it is not done.)
                let allowed = || (self.kept)().controlled_by(&paired.fingerprint);
                let (taken, heard) = self.player.control(&control, &allowed)?;
                // (What plays now told only to a PC still let view this one.)
                if !viewing(&paired.fingerprint) {
                    return Err((403, "not allowed"));
                }
                Ok(Some((200, json!({ "taken": taken, "playing": played(&heard, allowed()) }).to_string())))
            }
            ("POST", "/search") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let question = json!({ "search": searched(&json()?).ok_or((400, "not understood"))? });
                self.viewed_by(paired);
                let mut reply = self.replied(&question, SEARCH_FOR, &paired.fingerprint)?;
                // (Nothing of the places not served, however Glance's index holds them.)
                if let Some(hits) = reply.get_mut("hits").and_then(Value::as_array_mut) {
                    hits.retain(|hit| fetch::local_path(said(hit, "path")).is_some());
                }
                Ok(Some((200, reply.to_string())))
            }
            ("POST", "/look") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let body = json()?;
                let path = fetch::local_path(said(&body, "path")).ok_or((400, "not understood"))?;
                let side = body.get("side").and_then(Value::as_u64).filter(|side| (1..=MOST_SIDE).contains(side)).ok_or((400, "not understood"))?;
                self.viewed_by(paired);
                // (Only in the cloud: what is known of it without reading it, Glance not asked.)
                let real = match fetch::look_at(&path)? {
                    fetch::Look::InTheCloud(look) => return Ok(Some((200, look.to_string()))),
                    fetch::Look::At(real) => real,
                };
                let reply = self.replied(&json!({ "look": { "path": real, "side": side } }), LOOK_FOR, &paired.fingerprint)?;
                Ok(Some((200, reply.to_string())))
            }
            ("POST", "/disk") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let question = json!({ "disk": disk_asked(&json()?).ok_or((400, "not understood"))? });
                self.viewed_by(paired);
                let reply = self.replied(&question, DISK_FOR, &paired.fingerprint)?;
                Ok(Some((200, reply.to_string())))
            }
            ("POST", "/history") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let question = json!({ "history": history_asked(&json()?).ok_or((400, "not understood"))? });
                self.viewed_by(paired);
                let reply = self.replied(&question, HISTORY_FOR, &paired.fingerprint)?;
                Ok(Some((200, reply.to_string())))
            }
            // The phone's page here, as a phone paired with this PC asks it (see `page_asked`): how this PC is, for a PC
            // let view it; what it does, for one let control it. Answered as the page answers a phone (where else it is
            // reached, and nearby transfer, left out), with whether it may control this PC.
            ("POST", "/page") => {
                let (method, path, asked) = page_asked(&json()?).ok_or((400, "not understood"))?;
                let controls = method != "GET";
                let allowed = || viewing(&paired.fingerprint) && (!controls || (self.kept)().controlled_by(&paired.fingerprint));
                if !allowed() {
                    return Err((403, "not allowed"));
                }
                let page = PAGE.get().ok_or((503, "not running"))?;
                self.viewed_by(paired);
                let answered = page(&method, &path, &asked);
                if let Err((_, why)) = &answered {
                    crate::journal::note(format!("nearby: {path} {} asked was not done ({why})", paired.alias));
                }
                let mut answer = answered.map_err(|(status, _)| (status, "not done"))?;
                // (A switch turned off while it was done: not answered.)
                if !viewing(&paired.fingerprint) {
                    return Err((403, "not allowed"));
                }
                if let Some(answer) = answer.as_object_mut() {
                    answer.remove("nearby");
                    answer.remove("addresses");
                }
                answer["control"] = json!((self.kept)().controlled_by(&paired.fingerprint));
                Ok(Some((200, answer.to_string())))
            }
            ("POST", "/sound") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let question = json!({ "sound": sound_asked(&json()?).ok_or((400, "not understood"))? });
                self.viewed_by(paired);
                let mut reply = self.replied(&question, SOUND_FOR, &paired.fingerprint)?;
                reply["control"] = json!((self.kept)().controlled_by(&paired.fingerprint));
                Ok(Some((200, reply.to_string())))
            }
            ("POST", "/sound/set") => {
                let allowed = || (self.kept)().controlled_by(&paired.fingerprint);
                if !allowed() {
                    return Err((403, "not allowed"));
                }
                let set = sound_set_asked(&json()?).ok_or((400, "not understood"))?;
                // (Glance looks at its switches again as it comes to it: see its `pcs::served`.)
                let mut reply = self.replied(&json!({ "sound_set": set, "pc": paired.fingerprint }), SOUND_FOR, &paired.fingerprint)?;
                reply["control"] = json!(allowed());
                Ok(Some((200, reply.to_string())))
            }
            ("POST", "/fetch/list") => {
                if !paired.view_me {
                    return Err((403, "not allowed"));
                }
                let path = fetch::local_path(said(&json()?, "path")).ok_or((400, "not understood"))?;
                self.viewed_by(paired);
                let _listing = self.listings.one_for(&paired.fingerprint).ok_or((409, "busy"))?;
                let listing = fetch::listed(&path, fetch::MOST_FILES)?;
                if !viewing(&paired.fingerprint) {
                    return Err((403, "not allowed"));
                }
                let total: u64 = listing.files.iter().map(|file| file.size).sum();
                let files: Vec<Value> = listing.files.into_iter().map(|file| json!({ "name": file.name, "size": file.size, "written": file.written })).collect();
                Ok(Some((200, json!({ "root": listing.root, "files": files, "total": total, "skipped": listing.skipped }).to_string())))
            }
            _ => Err((404, "no such thing")),
        }
    }

    /// The file a paired PC fetches (`GET /fetch/file?path=`, from a PC that presented the certificate of `verified`),
    /// opened, how long it is and when it was written (as `fetch::opened` reads it, for a PC paired that may view this
    /// one), and the PC's fingerprint (see `may_view`).
    pub(super) fn fetched_file(&self, head: &http::Head, verified: Option<&str>) -> Result<(std::fs::File, u64, u64, String), Refused> {
        let paired = (self.kept)().paired_with(verified.ok_or((403, "not paired"))?).cloned().ok_or((403, "not paired"))?;
        if !paired.view_me {
            return Err((403, "not allowed"));
        }
        let path = fetch::local_path(head.query("path").unwrap_or_default()).ok_or((400, "not understood"))?;
        self.viewed_by(&paired);
        let (file, length, written) = fetch::opened(&path)?;
        Ok((file, length, written, paired.fingerprint))
    }

    /// What plays here and how loud, for the paired PC of `fingerprint` (see `played`), as its switches are now.
    fn playing_for(&self, fingerprint: &str) -> Value {
        let controls = (self.kept)().controlled_by(fingerprint);
        played(&self.player.heard(), controls)
    }

    /// Whether the PC of `fingerprint` is still paired and let view this one (what it fetches goes on while it is).
    pub(super) fn may_view(&self, fingerprint: &str) -> bool {
        (self.kept)().paired_with(fingerprint).is_some_and(|paired| paired.view_me)
    }

    /// Glance's reply to `question` of the paired PC `pc`, waited for `within`: none, it is late, or does not run, or
    /// its file index is off (503); Glance runs elevated, or the PC is no longer let view this one, refused (403).
    fn replied(&self, question: &Value, within: Duration, pc: &str) -> Result<Value, Refused> {
        let reply = self.told.question(question, within).map_err(|unreplied| match unreplied {
            Unreplied::Late => (503, "late"),
            Unreplied::NoGlance => (503, "not running"),
        })?;
        if !self.may_view(pc) {
            return Err((403, "not allowed"));
        }
        match said(&reply, "refused") {
            "elevated" => Err((403, "elevated")),
            "busy" | "late" => Err((503, "late")),
            "not allowed" => Err((403, "not allowed")),
            "too large" => Err((413, "too large")),
            "index off" => Err((503, "index off")),
            "not understood" => Err((400, "not understood")),
            _ => Ok(reply),
        }
    }

    /// `paired` views this PC now: kept so (when it last did, written at most once a minute). On a thread of its own: it is
    /// answered meanwhile, however long the disk takes.
    pub(super) fn viewed_by(&self, paired: &super::Paired) {
        let now = super::seconds();
        if now.saturating_sub(paired.viewed) < 60 {
            return;
        }
        let fingerprint = paired.fingerprint.clone();
        if !self.viewing.lock().unwrap().insert(fingerprint.clone()) {
            return;
        }
        let (keep, viewing) = (self.keep.clone(), self.viewing.clone());
        std::thread::spawn(move || {
            keep(&|kept| {
                if let Some(paired) = kept.paired.iter_mut().find(|kept| kept.fingerprint.eq_ignore_ascii_case(&fingerprint)) {
                    paired.viewed = now;
                }
            });
            viewing.lock().unwrap().remove(&fingerprint);
        });
    }

    /// Where the Glance PC of `fingerprint` is reached over HTTPS: through the tunnel made to it across networks, where
    /// one is open, then its addresses (see `addresses_of`).
    pub fn reached_at(&self, fingerprint: &str) -> Vec<SocketAddr> {
        self.across.way_to(fingerprint).into_iter().chain(self.addresses_of(fingerprint)).collect()
    }

    /// Where the paired PC of `fingerprint` is asked across networks (see `across::Across::reach`): why not, where it is
    /// not.
    pub fn reached_across(&self, fingerprint: &str) -> Result<SocketAddr, super::across::Why> {
        let kept = (self.kept)();
        let paired = kept.paired_with(fingerprint).ok_or(super::across::Why::Absent)?;
        self.across.reach(fingerprint, paired.meet.as_ref(), paired.machine.as_deref(), self.info.machine.as_deref())
    }

    /// The addresses of the Glance PC of `fingerprint`: those it was last reached at as paired (the one that last
    /// answered first), then where it is found nearby, then where it was added by its address.
    pub(super) fn addresses_of(&self, fingerprint: &str) -> Vec<SocketAddr> {
        let kept = (self.kept)();
        let mut at: Vec<SocketAddr> = kept.paired_with(fingerprint).map(|paired| paired.addresses.clone()).unwrap_or_default();
        let found = self.devices_now().into_iter().filter(|device| device.fingerprint.eq_ignore_ascii_case(fingerprint) && device.https).map(|device| SocketAddr::new(device.address, device.port));
        let added = kept.added.iter().filter(|added| added.fingerprint.eq_ignore_ascii_case(fingerprint) && added.https).flat_map(|added| added.addresses.clone());
        for there in found.chain(added) {
            if !at.contains(&there) {
                at.push(there);
            }
        }
        at
    }

    /// The paired PC of `fingerprint` reached at `at` (none: through a tunnel across networks, whose port is not kept),
    /// telling of `others`, called `alias`, its room `meet`: kept so (where it changed).
    fn answered_at(&self, fingerprint: &str, at: Option<SocketAddr>, others: &[SocketAddr], alias: Option<&str>, machine: Option<String>, meet: Option<glance_p2p::meet::Room>) {
        let alias = alias.map(super::shown_name);
        let changed = AtomicBool::new(false);
        (self.keep)(&|kept| {
            let Some(paired) = kept.paired.iter_mut().find(|paired| paired.fingerprint.eq_ignore_ascii_case(fingerprint)) else { return };
            let mut moved = paired.reached_at(at, others);
            if let Some(alias) = alias.as_ref().filter(|alias| **alias != paired.alias) {
                paired.alias = alias.clone();
                moved = true;
            }
            // (Paired before PCs told it, it is known so as it answers: paired again after Glance is installed anew
            // there, it is taken for the same PC.)
            if machine.is_some() && machine != paired.machine {
                paired.machine = machine.clone();
                moved = true;
            }
            if meet.is_some() && meet != paired.meet {
                paired.meet = meet.clone();
                moved = true;
            }
            if moved {
                changed.store(true, Ordering::SeqCst);
            }
        });
        if changed.load(Ordering::SeqCst) {
            self.tell_devices();
        }
    }

    /// A paired PC answered `not paired` over a connection pinned to it: removed here too, unless it was paired
    /// within `pair::HELD_FOR` (the other may not have kept the pairing yet).
    fn not_paired_by(&self, fingerprint: &str) -> bool {
        let Some(paired) = (self.kept)().paired_with(fingerprint).cloned() else { return false };
        if super::seconds().saturating_sub(paired.since) < pair::HELD_FOR.as_secs() {
            return false;
        }
        (self.keep)(&|kept| kept.unpair(fingerprint));
        self.across.let_go(fingerprint);
        crate::journal::note(format!("nearby: {} no longer has this PC paired; removed", paired.alias));
        self.tell_devices();
        true
    }

    /// The paired PC of `fingerprint` removed here (Glance's `Unpair`), and told so (now, and with each hello till it
    /// is, see `hello_all`).
    pub fn unpair(&self, fingerprint: &str) {
        let Some(paired) = (self.kept)().paired_with(fingerprint).cloned() else { return };
        let at = self.addresses_of(fingerprint);
        (self.keep)(&|kept| {
            kept.unpair(fingerprint);
            kept.unpaired.retain(|kept| !kept.fingerprint.eq_ignore_ascii_case(fingerprint));
            kept.unpaired.push(super::Unpaired { fingerprint: paired.fingerprint.clone(), addresses: at.clone(), at: super::seconds(), meet: paired.meet.clone(), machine: paired.machine.clone(), later: Default::default() });
        });
        crate::journal::note(format!("nearby: {} removed", paired.alias));
        self.tell_devices();
        self.tell_unpaired();
    }

    /// This PC paired with the PC of `fingerprint` (see `pair::pair`), and the PC kept as paired. Whether they are.
    pub fn pair_with(&self, fingerprint: &str, going: &pair::Going, tell: &dyn Fn(pair::State)) -> bool {
        let _turn = self.pairings.turns.pairing(fingerprint);
        let Some((there, alias, machine)) = pair::pair(&self.own, &self.me(), fingerprint, &self.reached_at(fingerprint), going, tell) else { return false };
        let alias = super::shown_name(&alias);
        (self.keep)(&|kept| kept.pair(fingerprint, &alias, &[there], machine.as_deref()));
        crate::journal::note(format!("nearby: paired with {alias} ({there})"));
        self.tell_devices();
        tell(pair::State::Paired);
        true
    }

    /// The PCs removed here told so, each where it is reached (see `forgotten_by`): let go of once it is, or once it was
    /// removed `TOLD_FOR` ago, Glance told (what the helper runs for changed: see `pcs::kept_in`).
    fn tell_unpaired(&self) {
        let mut let_go = false;
        for gone in (self.kept)().unpaired {
            // (In turn with a pairing with it, which leaves nothing to tell where it is kept: see `pair::Turns`.)
            let Some(telling) = self.pairings.turns.telling(&gone.fingerprint) else { continue };
            if !(self.kept)().unpaired.contains(&gone) {
                continue;
            }
            let told = super::seconds().saturating_sub(gone.at) > TOLD_FOR || self.forgotten_by(&gone, telling.breakable());
            // (Nothing more is asked of it: a tunnel to it goes.)
            self.across.let_go(&gone.fingerprint);
            if told {
                (self.keep)(&|kept| kept.unpaired.retain(|kept| !kept.fingerprint.eq_ignore_ascii_case(&gone.fingerprint)));
                let_go = true;
            }
        }
        if let_go {
            self.tell_devices();
        }
    }

    /// The PC `gone`, removed here, told to forget this one: through the tunnel made to it, where one is open, at each of
    /// its addresses, then across networks, till it answers (at all) or `breakable` is broken off. Whether it answered.
    fn forgotten_by(&self, gone: &super::Unpaired, breakable: &send::Breakable) -> bool {
        let told = |at: SocketAddr| matches!(send::ask_until(&self.own, at, &gone.fingerprint, "POST", &format!("{API}/pair/forget"), b"{}", 1 << 16, Instant::now() + QUIET, breakable), Ok(Ok(_)));
        self.across.way_to(&gone.fingerprint).into_iter().chain(gone.addresses.iter().copied()).any(told)
            || !breakable.broken()
                && self.across.reach(&gone.fingerprint, gone.meet.as_ref(), gone.machine.as_deref(), self.info.machine.as_deref()).is_ok_and(told)
    }

    /// Each paired PC said hello (Glance told how each answered, see `Event::Hello`), and those removed told so. A PC
    /// is asked at its addresses first: where none answers, through the tunnel made to it across networks (made now if
    /// none is open). One that answers at its addresses again has its tunnel let go of.
    pub fn hello_all(&self) {
        let hello = |at: SocketAddr, fingerprint: &str| send::ask_pinned(&self.own, at, fingerprint, "GET", &format!("{API}/hello"), b"", QUIET, QUIET, 1 << 16).ok().map(|answer| (at, answer));
        let paired_now = (self.kept)().paired;
        if let Some(mine) = &self.info.machine {
            let told: Vec<(String, String)> = paired_now.iter().filter_map(|paired| Some((paired.fingerprint.clone(), paired.machine.clone()?))).collect();
            self.across.meet_paired(mine, &told);
        }
        for paired in paired_now {
            let fingerprint = &paired.fingerprint;
            let mut why = None;
            let direct = self.addresses_of(fingerprint).into_iter().find_map(|at| hello(at, fingerprint));
            let across = direct.is_none();
            let answer = match direct {
                Some((at, answer)) => {
                    self.across.spared(fingerprint);
                    Some((Some(at), answer))
                }
                None => match self.reached_across(fingerprint) {
                    Ok(at) => hello(at, fingerprint).map(|(_, answer)| (None, answer)),
                    Err(not) => {
                        // (It never told its room: it may be off, or its Glance too old to meet this PC.)
                        why = Some(if not == super::across::Why::Absent && paired.meet.is_none() { "unmet" } else { not.said() });
                        None
                    }
                },
            };
            let (reached, view, loads) = match answer {
                Some((at, (200, body))) => {
                    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let others: Vec<SocketAddr> = body.get("addresses").and_then(|addresses| serde_json::from_value(addresses.clone()).ok()).unwrap_or_default();
                    let meet = body.get("meet").and_then(|meet| serde_json::from_value(meet.clone()).ok());
                    self.answered_at(fingerprint, at, &others, body.get("alias").and_then(Value::as_str), pair::told_machine(body.get("machine")), meet);
                    (true, body.get("view").and_then(Value::as_bool).unwrap_or(false), body.get("loads").cloned().filter(|loads| !loads.is_null()))
                }
                Some((_, (403, body))) if said(&serde_json::from_slice(&body).unwrap_or_default(), "message") == "not paired" => {
                    if self.not_paired_by(fingerprint) {
                        continue;
                    }
                    (true, false, None)
                }
                Some(_) => (true, false, None),
                None => (false, false, None),
            };
            self.told.tell(Event::Hello { pc: fingerprint.clone(), reached, view, loads, across: reached && across, why: why.map(str::to_string) });
        }
        self.tell_unpaired();
    }
}

// ---- The PC viewing ----

/// How viewing a paired PC goes, as Glance is told (see `Event::Viewing`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Viewing {
    Reaching,
    Reached,
    /// It was reached, and is no longer: asked again and again.
    Lost,
    /// Not reached at any of its addresses.
    Unreached,
    /// It answered that this PC may not view it (`not allowed`, or `not paired`).
    Refused { why: String },
    /// Its Glance does not run.
    NotRunning,
}

/// The PCs viewed now, each by its fingerprint, with what stops its viewing.
#[derive(Default)]
pub struct Views {
    going: Mutex<HashMap<String, Arc<Stop>>>,
}

/// What stops viewing a PC. What its thread tells Glance is told under its lock, and once it is stopped nothing more is:
/// a viewing stopped as an answer comes (as Retry stops it and begins another) says nothing after the one begun in
/// its place.
#[derive(Default)]
struct Stop(Mutex<bool>);

impl Stop {
    fn stop(&self) {
        *self.0.lock().unwrap() = true;
    }

    fn stopped(&self) -> bool {
        *self.0.lock().unwrap()
    }

    /// `tell` done, unless it is stopped.
    fn unless_stopped(&self, tell: impl FnOnce()) {
        let stopped = self.0.lock().unwrap();
        if !*stopped {
            tell();
        }
    }
}

impl Views {
    /// The PCs `pcs` viewed from now (each viewed by a thread of its own, see `view`), the others no longer.
    pub fn view(&self, receiver: &Arc<Receiver>, pcs: &[String]) {
        let mut going = self.going.lock().unwrap();
        going.retain(|pc, stop| {
            let kept = pcs.iter().any(|wanted| wanted.eq_ignore_ascii_case(pc));
            if !kept {
                stop.stop();
            }
            kept
        });
        for pc in pcs {
            if going.keys().any(|going| going.eq_ignore_ascii_case(pc)) {
                continue;
            }
            let stop = Arc::new(Stop::default());
            going.insert(pc.clone(), stop.clone());
            let (receiver, pc) = (receiver.clone(), pc.clone());
            std::thread::spawn(move || view(&receiver, &pc, &stop));
        }
    }
}

/// Samples told to Glance in lines no longer than `MOST_LINE` (one too long alone not told), each sample's time moved
/// by `offset` (ms: how far the PC's clock is behind this one's).
fn tell_samples(told: &dyn Told, pc: &str, samples: Vec<Value>, offset: i64) {
    // (A line's words round its samples, and the comma after each but the last.)
    let round = serde_json::to_string(&Event::Samples { pc: pc.to_string(), samples: Vec::new() }).map_or(0, |line| line.len());
    let mut line: Vec<Value> = Vec::new();
    let mut size = round;
    for mut sample in samples {
        if let Some(t) = sample.get("t").and_then(Value::as_u64) {
            sample["t"] = json!(t.saturating_add_signed(offset));
        }
        let alone = sample.to_string().len();
        // (One too long for a line even alone is none Glance could take: let go of, a gap where it was.)
        if round + alone > MOST_LINE {
            continue;
        }
        let length = alone + usize::from(!line.is_empty());
        if !line.is_empty() && size + length > MOST_LINE {
            told.tell(Event::Samples { pc: pc.to_string(), samples: std::mem::take(&mut line) });
            size = round;
        }
        size += length;
        line.push(sample);
    }
    if !line.is_empty() {
        told.tell(Event::Samples { pc: pc.to_string(), samples: line });
    }
}

/// What plays on a PC viewed, as it told it (see `played`), checked: only what is known of it kept, each as it should
/// be (texts cut to `MOST_PLAYING_TEXT`, numbers whole and in range, a track's position within its length). When it
/// was read is kept as that PC's clock has it (`read`: what was read later is newer, and that PC's clock is shown) and
/// as this PC's (`t`: its answer `came`, ms since 1970, less how old the reading was then: from it the track moves on).
/// None where it is no such thing.
pub fn checked_playing(told: &Value, came: u64) -> Option<Value> {
    let text = |name: &str| told.get(name).and_then(Value::as_str).map(|text| text.chars().take(MOST_PLAYING_TEXT).collect::<String>());
    let read = told.get("t")?.as_u64().filter(|read| *read <= MOST_TIME)?;
    let t = came.saturating_sub(told.get("age_ms").and_then(Value::as_u64).unwrap_or(0).min(60_000));
    // (A track not told as one should be: none told.)
    let timeline = told.get("timeline").and_then(|timeline| {
        let length = timeline.get("length")?.as_f64().filter(|length| length.is_finite() && *length > 0.0 && *length <= MOST_SEEK)?;
        let at = timeline.get("at")?.as_f64().filter(|at| at.is_finite())?.clamp(0.0, length);
        let rate = timeline.get("rate").and_then(Value::as_f64).filter(|rate| rate.is_finite() && *rate > 0.0 && *rate <= 16.0).unwrap_or(1.0);
        Some(json!({ "at": at, "length": length, "rate": rate, "seekable": timeline.get("seekable").and_then(Value::as_bool).unwrap_or(false) }))
    });
    let offset_min = told.get("offset_min").and_then(Value::as_i64).filter(|offset| (-14 * 60..=14 * 60).contains(offset)).unwrap_or(0);
    Some(json!({
        "read": read,
        "t": t,
        "title": text("title").unwrap_or_default(),
        "artist": text("artist").unwrap_or_default(),
        "album": text("album").unwrap_or_default(),
        "app": text("app").unwrap_or_default(),
        "playing": told.get("playing").and_then(Value::as_bool).unwrap_or(false),
        "timeline": timeline,
        "players": told.get("players").and_then(Value::as_u64).unwrap_or(0).min(255),
        "volume": told.get("volume").and_then(Value::as_u64).filter(|level| *level <= 100),
        "muted": told.get("muted").and_then(Value::as_bool).unwrap_or(false),
        "output": text("output"),
        "offset_min": offset_min,
        "control": told.get("control").and_then(Value::as_bool).unwrap_or(false),
    }))
}

/// What a PC viewed answered, read.
enum Answered {
    Read(Value),
    /// Its generation is over: begun again.
    Again,
    Refused(String),
    NotRunning,
    Failed,
}

fn answered(answer: std::io::Result<(u16, Vec<u8>)>) -> Answered {
    match answer {
        Ok((200, body)) => serde_json::from_slice(&body).map_or(Answered::Failed, Answered::Read),
        Ok((409, _)) => Answered::Again,
        Ok((403, body)) => Answered::Refused(said(&serde_json::from_slice(&body).unwrap_or_default(), "message").to_string()),
        Ok((503, _)) => Answered::NotRunning,
        _ => Answered::Failed,
    }
}

/// Views the paired PC `pc` till `stop`: its readings asked for again and again, from where it was last reached,
/// Glance told them and how reaching it goes.
fn view(receiver: &Receiver, pc: &str, stop: &Stop) {
    let told = &*receiver.told;
    let state = |state: Viewing| stop.unless_stopped(|| told.tell(Event::Viewing { pc: pc.to_string(), state }));
    let ask = |at: SocketAddr, path: &str| send::ask_pinned(&receiver.own, at, pc, "GET", &format!("{API}{path}"), b"", QUIET, WHOLE_ANSWER, MOST_ANSWER);
    let mut reached_once = false;
    state(Viewing::Reaching);
    while !stop.stopped() {
        // The first answer, at the first address that gives one.
        let first = receiver.reached_at(pc).into_iter().chain(std::iter::from_fn(|| receiver.reached_across(pc).ok()).take(1)).find_map(|at| {
            let began = now_ms();
            ask(at, "/panel").ok().map(|answer| (at, began, answer))
        });
        let (at, began, answer) = match first {
            Some(first) => first,
            None => {
                state(if reached_once { Viewing::Lost } else { Viewing::Unreached });
                std::thread::sleep(AGAIN_LOST);
                continue;
            }
        };
        let panel = match answered(Ok(answer)) {
            Answered::Read(panel) => panel,
            Answered::Again | Answered::Failed => {
                state(if reached_once { Viewing::Lost } else { Viewing::Unreached });
                std::thread::sleep(AGAIN_LOST);
                continue;
            }
            Answered::Refused(why) => {
                if why == "not paired" && receiver.not_paired_by(pc) {
                    state(Viewing::Refused { why });
                    return;
                }
                state(Viewing::Refused { why });
                std::thread::sleep(AGAIN_REFUSED);
                continue;
            }
            Answered::NotRunning => {
                state(Viewing::NotRunning);
                std::thread::sleep(AGAIN_REFUSED);
                continue;
            }
        };
        let number = |answer: &Value, name: &str| answer.get(name).and_then(Value::as_u64).unwrap_or_default();
        // (Its hardware too long to tell Glance in a line: an answer not read.)
        let machine = Event::Machine { pc: pc.to_string(), info: panel.get("info").cloned().unwrap_or_default(), interval_ms: number(&panel, "interval_ms") };
        if serde_json::to_string(&machine).map_or(true, |line| line.len() > MOST_LINE) {
            state(if reached_once { Viewing::Lost } else { Viewing::Unreached });
            std::thread::sleep(AGAIN_LOST);
            continue;
        }
        reached_once = true;
        receiver.answered_at(pc, (receiver.across.way_to(pc) != Some(at)).then_some(at), &[], None, None, None);
        // How far its clock is behind this one's, as it answered (half the way there and back).
        let came = now_ms();
        let offset = |answer: &Value| answer.get("now").and_then(Value::as_u64).map_or(0, |now| (began + came) as i64 / 2 - now as i64);
        let mut skew = offset(&panel);
        let (generation, revision) = (number(&panel, "generation"), number(&panel, "revision"));
        let mut next = number(&panel, "next");
        let samples = panel.get("samples").and_then(Value::as_array).cloned().unwrap_or_default();
        // (What plays there, told with each answer: Glance keeps the newest of it and of its controls' answers, so that
        // a control answered between two answers alike does not hide the second.)
        let tell_playing = |answer: &Value, came: u64| {
            if let Some(playing) = answer.get("playing").and_then(|playing| checked_playing(playing, came)) {
                stop.unless_stopped(|| told.tell(Event::Playing { pc: pc.to_string(), playing }));
            }
        };
        // (Its folders, told with an answer where they changed: the revision of those told, asked with the next.)
        let mut folders_told = None;
        let tell_folders = |answer: &Value, folders_told: &mut Option<u64>| {
            let (Some(folders), Some(revision)) = (answer.get("folders").filter(|folders| folders.is_array()), answer.get("folders_revision").and_then(Value::as_u64)) else { return };
            let event = Event::Folders { pc: pc.to_string(), folders: folders.clone() };
            // (Too long to tell Glance in a line: not told.)
            if serde_json::to_string(&event).is_ok_and(|line| line.len() <= MOST_LINE) {
                stop.unless_stopped(|| told.tell(event));
            }
            *folders_told = Some(revision);
        };
        stop.unless_stopped(|| {
            told.tell(machine);
            tell_samples(told, pc, samples, skew);
        });
        tell_folders(&panel, &mut folders_told);
        tell_playing(&panel, came);
        state(Viewing::Reached);
        // Then what comes after, till it is begun again (its generation over, its hardware told again) or fails.
        while !stop.stopped() {
            let began = now_ms();
            let known = folders_told.map_or(String::new(), |revision| format!("&folders={revision}"));
            match answered(ask(at, &format!("/panel/next?generation={generation}&from={next}{known}"))) {
                Answered::Read(more) if number(&more, "revision") == revision => {
                    let came = now_ms();
                    if let Some(now) = more.get("now").and_then(Value::as_u64) {
                        skew = (began + came) as i64 / 2 - now as i64;
                    }
                    next = number(&more, "next");
                    let samples = more.get("samples").and_then(Value::as_array).cloned().unwrap_or_default();
                    if !samples.is_empty() {
                        stop.unless_stopped(|| tell_samples(told, pc, samples, skew));
                    }
                    tell_folders(&more, &mut folders_told);
                    tell_playing(&more, came);
                }
                Answered::Read(_) | Answered::Again => break,
                Answered::Refused(why) => {
                    if why == "not paired" && receiver.not_paired_by(pc) {
                        state(Viewing::Refused { why });
                        return;
                    }
                    state(Viewing::Refused { why });
                    std::thread::sleep(AGAIN_REFUSED);
                    break;
                }
                Answered::NotRunning => {
                    state(Viewing::NotRunning);
                    std::thread::sleep(AGAIN_REFUSED);
                    break;
                }
                Answered::Failed => {
                    state(Viewing::Lost);
                    std::thread::sleep(AGAIN_LOST);
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Glance is told, kept.
    #[derive(Default)]
    struct Kept(Mutex<Vec<Event>>);

    impl Told for Kept {
        fn ask(&self, _: &super::super::Asked) -> Option<super::super::Answer> {
            None
        }

        fn withdraw(&self) {}

        fn tell(&self, event: Event) {
            self.0.lock().unwrap().push(event);
        }

        fn question(&self, _: &Value, _: Duration) -> Result<Value, super::super::Unreplied> {
            Err(super::super::Unreplied::NoGlance)
        }
    }

    /// A PC's samples are told to Glance in lines no longer than a line may be, each sample once, in order, its time
    /// moved by how far that PC's clock is.
    #[test]
    fn samples_are_told_in_lines_short_enough() {
        let sample = |t: u64| json!({ "t": t, "cpu": 12.5, "processes": (0..20).map(|at| json!({ "name": format!("process {at}"), "cpu": 1.0 })).collect::<Vec<_>>() });
        let one = sample(0).to_string().len();
        let samples: Vec<Value> = (0..(MOST_LINE / one * 3) as u64).map(sample).collect();
        let count = samples.len() as u64;
        let kept = Kept::default();
        tell_samples(&kept, "AB", samples, 1000);
        let events = kept.0.into_inner().unwrap();
        assert!(events.len() >= 3);
        assert!(events.iter().all(|event| serde_json::to_string(event).unwrap().len() <= MOST_LINE));
        let told: Vec<u64> = events.iter().flat_map(|event| match event { Event::Samples { samples, .. } => samples.iter().map(|sample| sample["t"].as_u64().unwrap()).collect::<Vec<_>>(), _ => Vec::new() }).collect();
        assert_eq!(told, (0..count).map(|t| t + 1000).collect::<Vec<_>>());
        // (One too long for a line alone: not told, those round it told.)
        let kept = Kept::default();
        let huge = json!({ "t": 1, "name": "x".repeat(MOST_LINE) });
        tell_samples(&kept, "AB", vec![sample(0), huge, sample(2)], 0);
        let events = kept.0.into_inner().unwrap();
        assert!(events.iter().all(|event| serde_json::to_string(event).unwrap().len() <= MOST_LINE));
        let told: Vec<u64> = events.iter().flat_map(|event| match event { Event::Samples { samples, .. } => samples.iter().map(|sample| sample["t"].as_u64().unwrap()).collect::<Vec<_>>(), _ => Vec::new() }).collect();
        assert_eq!(told, [0, 2]);
    }
}
