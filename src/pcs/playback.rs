//! What plays on a PC viewed and how loud, and its controls (see `docs/multi-pc.md`, step 4): what its helper told as
//! it was viewed, and what this PC asked of it since, shown at once (pressed) till it is answered.
//!
//! What is told is ordered by when that PC read it, by its own clock: an answer that crossed a control on the way (read
//! before the control was done) is older than the control's own answer, and does not undo it. A viewing begun anew
//! takes what it is told first whatever its time (that PC's clock may have been set back meanwhile).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::playing::{Act, Key, Slider};

/// How long a control is waited on before it is taken for lost (its helper gone, or the answer never come): the
/// helper gives one 3 s, and one waiting before it as long.
const GIVEN: Duration = Duration::from_secs(8);

/// What plays on a PC viewed, as its helper told it (checked there, see its `pcs::checked_playing`): when that PC read
/// it by its own clock (`read`, ms since 1970) and by this one's (`t`), what plays (each empty where it is not said),
/// whether it plays, its track, how many programs tell Windows what they play, how loud and whether muted, the output's
/// name, that PC's time zone (minutes from UTC, east positive), and whether this PC may control it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Played {
    pub read: u64,
    pub t: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app: String,
    pub playing: bool,
    pub timeline: Option<Timeline>,
    pub players: u8,
    pub volume: Option<u8>,
    pub muted: bool,
    pub output: Option<String>,
    pub offset_min: i32,
    pub control: bool,
}

/// How far into its track what plays was as it was read (seconds), how long the track is, how fast it plays, and
/// whether its player lets it be moved along it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Timeline {
    pub at: f64,
    pub length: f64,
    pub rate: f64,
    pub seekable: bool,
}

impl Played {
    /// How far into its track it is at `now` (ms since 1970, this PC's clock): on from where it was read at its rate
    /// while it plays, to its end at most.
    pub fn at(&self, now: u64) -> Option<f64> {
        let timeline = self.timeline?;
        let since = if self.playing { now.saturating_sub(self.t) as f64 / 1000.0 * timeline.rate } else { 0.0 };
        Some((timeline.at + since).min(timeline.length))
    }

    /// The time on that PC's clock at `now` (this PC's clock): as far on from when it read this as this PC's clock is.
    pub fn clock(&self, now: u64) -> u64 {
        self.read.saturating_add(now.saturating_sub(self.t))
    }

    /// As it is at `now` (its track as far on, its clock too), from then on.
    fn at_now(&self, now: u64) -> Played {
        Played { timeline: self.timeline.map(|timeline| Timeline { at: self.at(now).unwrap_or(timeline.at), ..timeline }), read: self.clock(now), t: now, ..self.clone() }
    }

    /// As it is now (`now`) where it was asked to `turn` (pressed: shown so at once), from where it is now.
    fn turned(&self, act: &Turn, now: u64) -> Played {
        let mut turned = self.at_now(now);
        match *act {
            Turn::Playing(playing) => turned.playing = playing,
            Turn::Muted(muted) => turned.muted = muted,
            Turn::Volume(level) => turned.volume = Some(level),
            Turn::Seek(at) => turned.timeline = turned.timeline.map(|timeline| Timeline { at: at.clamp(0.0, timeline.length), ..timeline }),
            Turn::Other => {}
        }
        turned
    }
}

/// How what plays is shown at once as it is pressed (see `Played::turned`): played or paused, muted or not, the volume,
/// the place in the track; nothing (another track or player, shown as it is told).
enum Turn {
    Playing(bool),
    Muted(bool),
    Volume(u8),
    Seek(f64),
    Other,
}

/// What plays on a PC viewed as this PC knows it: the newest told (by when that PC read it), whether a viewing begun
/// anew takes what comes whatever its time, the controls asked of it not yet answered (by their numbers, as asked),
/// what plays as they show it, and where its track is being dragged to.
#[derive(Clone, Debug, Default)]
pub struct Playback {
    told: Option<Played>,
    anew: bool,
    going: Vec<(u64, Instant)>,
    pressed: Option<Played>,
    dragged: Option<f64>,
}

impl Playback {
    /// What plays as shown now: as the controls going show it, while any does (dragged along, as dragged), else as told.
    /// Whether this PC may control it, always as told last.
    pub fn shown(&self) -> Option<Played> {
        let told = self.told.as_ref()?;
        let going = self.going.iter().any(|(_, asked)| asked.elapsed() < GIVEN);
        let mut shown = if going { self.pressed.clone().unwrap_or_else(|| told.clone()) } else { told.clone() };
        shown.control = told.control;
        if let Some(at) = self.dragged {
            shown = shown.at_now(now_ms());
            if let Some(timeline) = shown.timeline.as_mut() {
                timeline.at = at.clamp(0.0, timeline.length);
            }
        }
        Some(shown)
    }

    /// `played` told: kept where that PC read it after what was kept (or the viewing is new).
    fn take(&mut self, played: Played) {
        if self.anew || self.told.as_ref().is_none_or(|told| played.read >= told.read) {
            self.told = Some(played);
            self.anew = false;
        }
    }

    /// Control `job` answered (`played`, where it was): no longer going, and once none is, shown as told.
    fn answered(&mut self, job: u64, played: Option<Played>) {
        self.going.retain(|(going, _)| *going != job);
        if let Some(played) = played {
            self.take(played);
        }
        if self.going.is_empty() {
            self.pressed = None;
        }
    }

    /// Viewed anew: what comes first is taken whatever its time.
    pub fn viewed_anew(&mut self) {
        self.anew = true;
    }
}

/// What plays on another PC as its time's lane shows it at `now` (ms since 1970, this PC's clock) of `played`, its
/// controls acting on it where it lets this PC control it and `current` (its readings are).
pub fn there(played: &Played, now: u64, current: bool) -> crate::ui::view::PlayedThere {
    let timeline = played.timeline.map(|timeline| crate::playing::Timeline { at: played.at(now).unwrap_or(timeline.at).floor(), length: timeline.length, seekable: timeline.seekable });
    let shown = crate::playing::Now { title: played.title.clone(), artist: played.artist.clone(), album: played.album.clone(), app: played.app.clone(), playing: played.playing, volume: played.volume, muted: played.muted, timeline, players: played.players, sung: None };
    crate::ui::view::PlayedThere { now: shown, clock: played.clock(now) / 60_000 * 60_000, offset_min: played.offset_min, output: played.output.clone(), control: played.control && current }
}

/// The milliseconds since 1970 now, this PC's clock.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// The helper told what plays on the PC viewed `pc`.
pub fn told(pc: &str, played: Value) {
    match serde_json::from_value::<Played>(played) {
        Ok(played) => super::changing(pc, |machine| {
            machine.seen.note_playing((played.volume.is_some(), true, played.timeline.is_some(), false));
            machine.playback.take(played);
        }),
        Err(error) => crate::journal::note(format!("pcs: what plays on {pc} is not understood ({error})")),
    }
}

/// The helper told control `job` of `pc` answered: what plays there after it, where it was.
pub fn controlled(job: u64, pc: &str, played: Option<Value>) {
    let played = played.and_then(|played| serde_json::from_value::<Played>(played).ok());
    super::changing(pc, |machine| machine.playback.answered(job, played));
}

/// `act` asked of what plays on `pc` (it lets this PC control it, and its readings are current): shown at once as it
/// will be, its helper told. (`Key::Toggle` asks it to play or pause as it is shown; `Key::Mute`, to be muted or not
/// as it is shown.)
pub fn act(pc: &str, act: Act) {
    let Some(shown) = super::machine(pc, |machine| machine.playback.shown().filter(|_| machine.current())).flatten().filter(|shown| shown.control) else { return };
    let (asked, turn) = match act {
        Act::Key(Key::Previous) => (json!({ "do": "previous" }), Turn::Other),
        Act::Key(Key::Next) => (json!({ "do": "next" }), Turn::Other),
        Act::Key(Key::Player) => (json!({ "do": "player" }), Turn::Other),
        Act::Key(Key::Toggle) => (json!({ "do": if shown.playing { "pause" } else { "play" } }), Turn::Playing(!shown.playing)),
        Act::Key(Key::Mute) => (json!({ "muted": !shown.muted }), Turn::Muted(!shown.muted)),
        Act::Volume(level) => (json!({ "volume": level.min(100) }), Turn::Volume(level.min(100))),
        Act::Seek(at) => (json!({ "seek": at.max(0.0) }), Turn::Seek(at.max(0.0))),
    };
    static JOBS: AtomicU64 = AtomicU64::new(1);
    let job = JOBS.fetch_add(1, Ordering::Relaxed);
    let now = now_ms();
    super::changing(pc, |machine| {
        let playback = &mut machine.playback;
        playback.going.retain(|(_, asked)| asked.elapsed() < GIVEN);
        playback.going.push((job, Instant::now()));
        playback.pressed = Some(shown.turned(&turn, now));
    });
    if !crate::nearby::command(&json!({ "kind": "control", "job": job, "pc": pc, "act": asked })) {
        super::changing(pc, |machine| machine.playback.answered(job, None));
    }
}

/// The wheel turned by `delta` over the sound of `pc` (`kept`: what was turned short of a step): its volume turned, two
/// steps a notch, as this PC's is.
pub fn wheel(pc: &str, kept: &mut i32, delta: i16) {
    let steps = crate::playing::wheel_steps(kept, delta, 2);
    let level = super::machine(pc, |machine| machine.playback.shown().and_then(|shown| shown.volume)).flatten();
    if let (Some(level), true) = (level, steps != 0) {
        act(pc, Act::Volume((i32::from(level) + steps).clamp(0, 100) as u8));
    }
}

/// `slider` of `pc` dragged to `fraction` of the way along it: the volume set as it goes; the track shown as that far
/// into it, and played from there once let go (see `slid`).
pub fn slide_along(pc: &str, slider: Slider, fraction: f32) {
    let fraction = fraction.clamp(0.0, 1.0);
    match slider {
        Slider::Volume => {
            let level = (fraction * 100.0).round() as u8;
            if super::machine(pc, |machine| machine.playback.shown().is_some_and(|shown| shown.volume != Some(level))).unwrap_or(false) {
                act(pc, Act::Volume(level));
            }
        }
        Slider::Seek(_) => super::changing(pc, |machine| {
            let length = machine.playback.shown().and_then(|shown| shown.timeline).map(|timeline| timeline.length);
            if let Some(length) = length {
                machine.playback.dragged = Some(fraction as f64 * length);
            }
        }),
    }
}

/// `slider` of `pc` let go: its track played from where it was left (`kept`), or shown again as it is.
pub fn slid(pc: &str, slider: Slider, kept: bool) {
    if let Slider::Seek(_) = slider {
        let mut left_at = None;
        super::changing(pc, |machine| left_at = machine.playback.dragged.take());
        if let Some(at) = left_at.filter(|_| kept) {
            act(pc, Act::Seek(at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn played(read: u64, t: u64) -> Played {
        Played { read, t, title: "Song".into(), artist: String::new(), album: String::new(), app: "Player".into(), playing: true, timeline: Some(Timeline { at: 10.0, length: 100.0, rate: 1.0, seekable: true }), players: 1, volume: Some(50), muted: false, output: None, offset_min: 480, control: true }
    }

    /// What plays moves on from where it was read, at its rate, to its end; paused, it stays. That PC's clock moves on
    /// as this one's does from when it read it.
    #[test]
    fn what_plays_moves_on_from_where_it_was_read() {
        let mut playing = played(5_000, 1_000_000);
        assert_eq!(playing.at(1_002_500), Some(12.5));
        playing.timeline.as_mut().unwrap().rate = 2.0;
        assert_eq!(playing.at(1_002_500), Some(15.0));
        assert_eq!(playing.at(2_000_000), Some(100.0));
        playing.playing = false;
        assert_eq!(playing.at(1_002_500), Some(10.0));
        assert_eq!(playing.clock(1_002_500), 7_500);
    }

    /// What was read before what is kept does not replace it (an answer that crossed a control's), what was read after
    /// does; a viewing begun anew takes what comes first whatever its time.
    #[test]
    fn what_plays_is_kept_as_that_pc_read_it_last() {
        let mut playback = Playback::default();
        playback.take(played(2_000, 0));
        playback.take(Played { volume: Some(10), ..played(1_000, 0) });
        assert_eq!(playback.shown().unwrap().volume, Some(50));
        playback.take(Played { volume: Some(20), ..played(3_000, 0) });
        assert_eq!(playback.shown().unwrap().volume, Some(20));
        playback.viewed_anew();
        playback.take(Played { volume: Some(30), ..played(100, 0) });
        assert_eq!(playback.shown().unwrap().volume, Some(30));
        playback.take(Played { volume: Some(40), ..played(50, 0) });
        assert_eq!(playback.shown().unwrap().volume, Some(30));
    }

    /// While controls go, what plays shows them (a newer volume pressed over one going is not undone as the older is
    /// answered, nor by what is told meanwhile); all answered, it is as told last, whichever told it.
    #[test]
    fn controls_going_show_what_was_pressed_till_all_are_answered() {
        let mut playback = Playback::default();
        playback.take(played(1_000, now_ms()));
        let press = |playback: &mut Playback, job: u64, turn: Turn| {
            let shown = playback.shown().unwrap();
            playback.going.push((job, Instant::now()));
            playback.pressed = Some(shown.turned(&turn, now_ms()));
        };
        press(&mut playback, 1, Turn::Volume(30));
        press(&mut playback, 2, Turn::Volume(10));
        playback.take(Played { volume: Some(50), ..played(1_500, now_ms()) });
        playback.answered(1, Some(Played { volume: Some(30), ..played(2_000, now_ms()) }));
        assert_eq!(playback.shown().unwrap().volume, Some(10));
        // (The last answered unanswered, gone: what was told last is shown.)
        playback.answered(2, None);
        assert_eq!(playback.shown().unwrap().volume, Some(30));
        // Paused at once, where it was then.
        press(&mut playback, 3, Turn::Playing(false));
        let paused = playback.shown().unwrap();
        assert!(!paused.playing && paused.at(now_ms() + 5_000) == paused.at(now_ms()));
    }

    /// What is pressed shows that PC's clock moving on, not as it was when what plays was last told; whether this PC
    /// may control it is as told last, whatever is pressed.
    #[test]
    fn what_is_pressed_keeps_that_pcs_clock_and_what_it_lets_this_pc_do() {
        let mut playback = Playback::default();
        let long_ago = now_ms() - 600_000;
        playback.take(Played { playing: false, ..played(1_000_000, long_ago) });
        let shown = playback.shown().unwrap();
        playback.going.push((1, Instant::now()));
        playback.pressed = Some(shown.turned(&Turn::Volume(20), now_ms()));
        let now = now_ms();
        assert!(playback.shown().unwrap().clock(now) >= 1_000_000 + 600_000);
        playback.take(Played { control: false, playing: false, ..played(1_000_000 + (now - long_ago), now) });
        let shown = playback.shown().unwrap();
        assert_eq!((shown.volume, shown.control), (Some(20), false));
        // (Dragged: the clock goes on too.)
        playback.dragged = Some(30.0);
        assert!(playback.shown().unwrap().clock(now_ms()) >= 1_600_000);
    }

    /// The track dragged along shows where it is dragged to, and nothing else changes as it is.
    #[test]
    fn a_track_dragged_shows_where_it_is_dragged() {
        let mut playback = Playback::default();
        playback.take(played(1_000, now_ms()));
        playback.dragged = Some(70.0);
        let shown = playback.shown().unwrap();
        assert_eq!((shown.at(shown.t), shown.volume), (Some(70.0), Some(50)));
    }
}
