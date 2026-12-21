//! The history's page between paired PCs (see `docs/multi-pc.md`, the `/history` route): what this PC shows a paired PC
//! of the readings it kept (the helper asks, Glance answers on a thread of its own), and what this PC's page asks of a
//! paired PC's (told to the helper, waited for on the page's asking thread). What goes is what the page draws of the
//! range asked (see `ui::history::looked`): JSON, deflated, in base64, checked as it comes against what was asked.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::disk::Unread;
use crate::busiest::Moment;
use crate::history::{stops_of, Field, HardwareError, Restart, Second, Stop, SECONDS};
use crate::ui::history::{look, LookAsk, Looked};

/// The most an answer may be: the link's line (8 MB) less what the helpers wrap it in, and the most it may be as JSON.
const MOST_ANSWER: usize = (8 << 20) - (4 << 10);
const MOST_JSON: usize = 32 << 20;
/// How long what was read for paired PCs is kept after the last ask, and how often what Windows logged is read again
/// while it is.
const KEPT_FOR: Duration = Duration::from_secs(60);
const LOGGED_EVERY: Duration = Duration::from_secs(300);
/// How long an answer is waited for (the PC's own 5 s, and the way there and back), and how often a wait asks whether
/// it is still wanted.
const ANSWER_FOR: Duration = Duration::from_secs(7);
const WANTED_EVERY: Duration = Duration::from_millis(50);
/// The most readings an ask may choose (as the helper takes it).
const MOST_LINES: usize = 64;

// ---- An ask as it goes ----

/// `ask` as it goes: its readings by their keys.
pub fn asked_json(ask: &LookAsk) -> Value {
    json!({
        "from": ask.from,
        "till": ask.till,
        "bucket_s": ask.bucket_s,
        "day_from": ask.day_from,
        "strip_s": ask.strip_s,
        "lines": ask.lines.iter().map(|field| field.key()).collect::<Vec<_>>(),
        "picked": ask.picked,
        "over": ask.over,
    })
}

/// The ask `asked` is, where it is one a PC may be asked (see `LookAsk::sound`): a reading this Glance does not know
/// (a newer one's) passed over.
fn ask_of(asked: &Value) -> Option<LookAsk> {
    let number = |name: &str| asked.get(name)?.as_u64().and_then(|number| u32::try_from(number).ok());
    let lines = asked.get("lines")?.as_array().filter(|lines| lines.len() <= MOST_LINES)?.iter().map(|key| key.as_str()).collect::<Option<Vec<_>>>()?;
    let picked = match asked.get("picked")? {
        Value::Null => None,
        picked => Some(u32::try_from(picked.as_u64()?).ok()?),
    };
    let ask = LookAsk {
        from: number("from")?,
        till: number("till")?,
        bucket_s: number("bucket_s")?,
        day_from: number("day_from")?,
        strip_s: number("strip_s")?,
        lines: lines.into_iter().filter_map(Field::of_key).collect(),
        picked,
        over: asked.get("over")?.as_bool()?,
    };
    ask.sound().then_some(ask)
}

// ---- Answering a paired PC ----

/// What is kept read of this PC's history while paired PCs ask: the seconds and the moments of the last day, what
/// Windows logged, and when each was last read.
#[derive(Default)]
struct Kept {
    seconds: Vec<Second>,
    moments: Vec<Moment>,
    logged: (Vec<Restart>, Vec<HardwareError>),
    logged_at: Option<Instant>,
}

impl Kept {
    /// What was kept since it was last read taken in, it being `at` (what is older than a day let go of), and what
    /// Windows logged read again where that is due: the stops found of it.
    fn read(&mut self, at: u32) -> Vec<Stop> {
        let day_from = at.saturating_sub(SECONDS);
        // (The last second read again: read as it was being taken, it may have been written over since.)
        let from = self.seconds.pop().map_or(day_from, |last| last.at).max(day_from);
        self.seconds.extend(crate::history::read(from, at + 1));
        self.seconds.drain(..self.seconds.partition_point(|second| second.at < day_from));
        let from = self.moments.last().map_or(day_from, |last| last.at + crate::busiest::PERIOD).max(day_from);
        self.moments.extend(crate::busiest::read(from, at + 1));
        self.moments.drain(..self.moments.partition_point(|moment| moment.at < day_from));
        if self.logged_at.is_none_or(|logged| logged.elapsed() >= LOGGED_EVERY) {
            self.logged = crate::history::told_by_windows(Duration::from_secs(SECONDS as u64 + 3600));
            self.logged_at = Some(Instant::now());
        }
        stops_of(&self.seconds, &self.logged.0, &self.logged.1).into_iter().filter(|stop| stop.logged + SECONDS > at).collect()
    }
}

/// The history asks of paired PCs, one answered at a time (the newest waiting).
static ASKS: super::served::Queue = super::served::Queue::new();
static STARTED: std::sync::Once = std::sync::Once::new();

/// A paired PC's history ask `id` (`question["history"]` as the helper checked it, `within` it lets go of it):
/// answered.
pub fn asked(id: u64, question: Value, within: Duration) {
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("glance: history of a paired PC".into()).spawn(|| {
            crate::settle::background("history: a paired PC's");
            let mut kept: Option<Kept> = None;
            let mut last = Instant::now();
            loop {
                // (What was read kept, let go of a while after the last ask.)
                let asked = match kept {
                    Some(_) => ASKS.take_until(last + KEPT_FOR),
                    None => Some(ASKS.take()),
                };
                let Some(asked) = asked else {
                    kept = None;
                    continue;
                };
                last = Instant::now();
                let answer = match ask_of(&asked.question["history"]) {
                    Some(ask) => {
                        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as u32);
                        let kept = kept.get_or_insert_with(Kept::default);
                        let stops = kept.read(at);
                        let recording = crate::app().settings.lock().unwrap().history;
                        answer_of(&look(&kept.seconds, &kept.moments, &stops, &ask), recording)
                    }
                    None => json!({ "refused": "not understood" }),
                };
                super::served::reply(asked.id, &answer);
            }
        });
    });
    ASKS.put(super::served::Asked { id, until: Instant::now() + within, question });
}

/// The answer a paired PC is given of `looked`, this PC `recording` or not.
fn answer_of(looked: &Looked, recording: bool) -> Value {
    let json = crate::ui::history::looked::sent(looked);
    if json.len() > MOST_JSON {
        return json!({ "refused": "too large" });
    }
    let packed = crate::diagnostics::base64(&miniz_oxide::deflate::compress_to_vec(&json, 6));
    let answer = json!({ "recording": recording, "looked": packed });
    match answer.to_string().len() <= MOST_ANSWER {
        true => answer,
        false => json!({ "refused": "too large" }),
    }
}

// ---- Asking a paired PC ----

/// What a paired PC answered: whether it records its readings, and what its history shows of what was asked.
pub struct Answer {
    pub recording: bool,
    pub looked: Looked,
}

/// An ask waited for (its job), and what came of it (none yet).
type Waited = (u64, Option<Result<Value, Unread>>);

/// The asks waited for, each by its job: one page's ask never takes another's place (two paired PCs' pages, one let
/// go of as the other asks, wait apart).
static ASKING: Mutex<Vec<Waited>> = Mutex::new(Vec::new());
static CAME: Condvar = Condvar::new();
/// Held as an ask is sent: whether it is still wanted is asked under it, so one let go of is never sent after one
/// asked since (the helper keeps the newest of each PC's, and would let go of the wanted one for it).
static SENDING: Mutex<()> = Mutex::new(());

/// What the paired PC `pc` shows of `ask`, waited for while `wanted`: none where it is no longer.
pub fn ask(pc: &str, ask: &LookAsk, wanted: impl Fn() -> bool) -> Option<Result<Answer, Unread>> {
    let job = crate::nearby::job();
    let waiting = Waiting::of(job);
    {
        let _sending = SENDING.lock().unwrap();
        if !wanted() {
            return None;
        }
        if !crate::nearby::command(&json!({ "kind": "history", "job": job, "pc": pc, "ask": asked_json(ask) })) {
            return Some(Err(Unread::NotReached));
        }
    }
    let came = waiting.came(Instant::now() + ANSWER_FOR, wanted)?;
    Some(came.and_then(|answer| answer_from(&answer, ask)))
}

/// An ask's job waited for, let go of as this is dropped (whatever came of it or did not).
struct Waiting(u64);

impl Waiting {
    /// `job` waited for from now.
    fn of(job: u64) -> Waiting {
        ASKING.lock().unwrap().push((job, None));
        Waiting(job)
    }

    /// What came of the job by `until` (late where nothing had), waited for while `wanted`: none where it no longer is.
    fn came(&self, until: Instant, wanted: impl Fn() -> bool) -> Option<Result<Value, Unread>> {
        let mut asking = ASKING.lock().unwrap();
        loop {
            if let Some(came) = asking.iter_mut().find(|(asked, _)| *asked == self.0).and_then(|(_, came)| came.take()) {
                return Some(came);
            }
            if !wanted() {
                return None;
            }
            let now = Instant::now();
            if now >= until {
                return Some(Err(Unread::Late));
            }
            asking = CAME.wait_timeout(asking, WANTED_EVERY.min(until - now)).unwrap().0;
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        ASKING.lock().unwrap().retain(|(asked, _)| *asked != self.0);
    }
}

/// The answer the helper told for `job` (`history_read`), or why there was none (`history_unread`).
pub fn answered(job: u64, answer: Result<Value, Unread>) {
    let mut asking = ASKING.lock().unwrap();
    if let Some((_, came)) = asking.iter_mut().find(|(asked, _)| *asked == job) {
        *came = Some(answer);
        CAME.notify_all();
    }
}

/// The link gone: what is waited for comes to nothing.
pub fn gone() {
    let mut asking = ASKING.lock().unwrap();
    for (_, came) in asking.iter_mut().filter(|(_, came)| came.is_none()) {
        *came = Some(Err(Unread::NotReached));
    }
    CAME.notify_all();
}

/// An answer as it came, read for `ask`: none sound, unreadable.
fn answer_from(answer: &Value, ask: &LookAsk) -> Result<Answer, Unread> {
    let recording = answer["recording"].as_bool().ok_or(Unread::Unreadable)?;
    let packed = answer["looked"].as_str().and_then(crate::lyrics::base64_decoded).ok_or(Unread::Unreadable)?;
    let json = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, MOST_JSON).map_err(|_| Unread::Unreadable)?;
    let looked = crate::ui::history::looked::received(&json, ask).ok_or(Unread::Unreadable)?;
    Ok(Answer { recording, looked })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ask goes as JSON and is read back as it was; one past what a PC may be asked, or not as one goes, is not.
    #[test]
    fn an_ask_is_read_back_as_it_went() {
        let ask = LookAsk { from: 1_800_000_000, till: 1_800_000_600, bucket_s: 1, day_from: 1_799_913_601, strip_s: 240, lines: vec![Field::CpuTemp, Field::NetDown], picked: Some(1_800_000_100), over: false };
        assert_eq!(ask_of(&asked_json(&ask)), Some(ask.clone()));
        let mut newer = asked_json(&ask);
        newer["lines"] = json!(["cpu.celsius", "npu.percent", "network.down_bytes_per_s"]);
        assert_eq!(ask_of(&newer), Some(ask.clone()), "a reading of a newer Glance passed over");
        for (name, value) in [("bucket_s", json!(0)), ("till", json!(1_900_000_000u32)), ("picked", json!(1)), ("over", json!("no")), ("from", json!(-1)), ("lines", json!([1]))] {
            let mut wrong = asked_json(&ask);
            wrong[name] = value;
            assert_eq!(ask_of(&wrong), None, "{name}");
        }
    }

    /// An answer for a whole day of every reading, a chart's width of it, is as small as one for minutes: tens of KB.
    #[test]
    fn an_answer_for_a_day_is_a_charts_width() {
        let now = 1_800_000_000;
        let wavy = |at: u32, field: usize| 40.0 + ((at as f32 / (37.0 + field as f32)).sin() * 20.0) + (at % (7 + field as u32)) as f32 * 0.37;
        let seconds: Vec<Second> = (now - SECONDS..now)
            .map(|at| {
                let mut values = [None; crate::history::FIELDS];
                for (field, value) in values.iter_mut().enumerate() {
                    *value = Some(wavy(at, field));
                }
                Second { at, interval_ms: 1000, cpu_limit: None, gpu_limit: None, values }
            })
            .collect();
        let sizes: Vec<usize> = [(now - 600, 1), (now - SECONDS, 144)]
            .into_iter()
            .map(|(from, bucket_s)| {
                let ask = LookAsk { from, till: now, bucket_s, day_from: now - SECONDS, strip_s: 288, lines: vec![Field::CpuTemp, Field::GpuTemp], picked: None, over: false };
                answer_of(&look(&seconds, &[], &[], &ask), true).to_string().len()
            })
            .collect();
        eprintln!("answers: ten minutes {} bytes, a day {} bytes", sizes[0], sizes[1]);
        assert!(sizes.iter().all(|size| *size < 160 << 10), "{sizes:?}");
    }

    /// An answer is read back as what the PC made of the ask; one cut, of another ask, or not of an answer, is not.
    #[test]
    fn an_answer_is_read_for_its_ask() {
        let now = 1_800_000_000;
        let seconds: Vec<Second> = (now - 900..now).map(|at| Second { at, interval_ms: 1000, cpu_limit: None, gpu_limit: None, values: [Some((at % 50) as f32); crate::history::FIELDS] }).collect();
        let ask = LookAsk { from: now - 600, till: now, bucket_s: 1, day_from: now - SECONDS, strip_s: 240, lines: vec![Field::CpuTemp], picked: None, over: false };
        let looked = look(&seconds, &[], &[], &ask);
        let answer = answer_of(&looked, true);
        let Ok(read) = answer_from(&answer, &ask) else { panic!("not read") };
        assert!(read.recording && read.looked == looked);
        assert!(answer_from(&answer, &LookAsk { bucket_s: 2, ..ask.clone() }).is_err());
        let mut cut = answer.clone();
        cut["looked"] = json!(&answer["looked"].as_str().unwrap()[..40]);
        assert!(answer_from(&cut, &ask).is_err());
        assert!(answer_from(&json!({ "recording": true }), &ask).is_err());
    }

    /// Two asks waited for at once (two paired PCs' pages, the first let go of as the second asks) each get what came
    /// of their own job, whichever began to wait first: the second is never left waiting for the first's.
    #[test]
    fn asks_waited_for_at_once_wait_apart() {
        let (first, second) = (u64::MAX - 2, u64::MAX - 1);
        let second_waits = Waiting::of(second);
        let first_waits = Waiting::of(first);
        let until = Instant::now() + Duration::from_secs(5);
        let let_go = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let a = scope.spawn(|| first_waits.came(until, || !let_go.load(std::sync::atomic::Ordering::Relaxed)));
            let b = scope.spawn(|| second_waits.came(until, || true));
            let_go.store(true, std::sync::atomic::Ordering::Relaxed);
            answered(second, Ok(json!("second")));
            assert!(a.join().unwrap().is_none(), "the first, no longer wanted, comes to nothing");
            assert_eq!(b.join().unwrap().map(Result::ok), Some(Some(json!("second"))));
        });
        drop(first_waits);
        drop(second_waits);
        assert!(ASKING.lock().unwrap().iter().all(|(job, _)| *job != first && *job != second), "both let go of");
    }
}
