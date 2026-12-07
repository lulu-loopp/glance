//! The lights of a PC viewed, and their controls: what its helper told as it was viewed (where it has lights its
//! helper sets, as a phone's remote sets them), and what this PC asked of them since, shown at once (pressed) till it is
//! answered.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

/// How long a set is waited on before it is taken for lost (its helper gone, or the answer never come): the helper
/// gives one 8 s.
const GIVEN: Duration = Duration::from_secs(12);
/// The most colours told that are kept (a phone's row of them holds no more).
const MOST_COLOURS: usize = 16;

/// What the lights do while they are on (as the helper names it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Steady,
    Breathing,
    Rainbow,
    Heat,
}

impl Effect {
    /// Every effect, in the order they are offered.
    pub const ALL: [Effect; 4] = [Effect::Steady, Effect::Breathing, Effect::Rainbow, Effect::Heat];

    /// The effect the helper calls `word`.
    pub fn named(word: &str) -> Option<Effect> {
        Effect::ALL.into_iter().find(|effect| effect.word() == word)
    }

    /// Its name, as the helper takes it.
    pub fn word(self) -> &'static str {
        match self {
            Effect::Steady => "steady",
            Effect::Breathing => "breathing",
            Effect::Rainbow => "rainbow",
            Effect::Heat => "heat",
        }
    }
}

/// The lights of a PC viewed, as its helper told them: whether they are on (none: not known), whether their colour can
/// be chosen, their colour (RRGGBB) and effect, the colours to choose from, whether they can follow how warm that PC
/// is (its Glance there to tell), and whether this PC may set them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
pub struct Lights {
    pub on: Option<bool>,
    pub coloured: bool,
    pub color: String,
    pub effect: Effect,
    pub colours: Vec<String>,
    pub heat: bool,
    pub control: bool,
}

/// What is asked of them: on or out; lit in a colour (RRGGBB); lit doing an effect.
#[derive(Clone, Debug, PartialEq)]
pub enum Set {
    On(bool),
    Color(String),
    Effect(Effect),
}

impl Set {
    /// As the helper takes it (see its `pcs::lights_asked`).
    fn asked(&self) -> Value {
        match self {
            Set::On(on) => json!({ "on": on }),
            Set::Color(color) => json!({ "color": color }),
            Set::Effect(effect) => json!({ "effect": effect.word() }),
        }
    }
}

impl Lights {
    /// As they will be once `set` is done: a colour or an effect alone lights them so.
    fn turned(&self, set: &Set) -> Lights {
        let mut lights = self.clone();
        match set {
            Set::On(on) => lights.on = Some(*on),
            Set::Color(color) => {
                lights.color = color.clone();
                lights.on = Some(true);
            }
            Set::Effect(effect) => {
                lights.effect = *effect;
                lights.on = Some(true);
            }
        }
        lights
    }
}

/// What a valid colour is: RRGGBB, upper case.
fn colour(said: &str) -> Option<String> {
    (said.len() == 6 && said.bytes().all(|b| b.is_ascii_hexdigit())).then(|| said.to_ascii_uppercase())
}

/// The lights as a helper told them (none: none to set, or not told as they should be): their colours checked.
pub fn read(told: Value) -> Option<Lights> {
    let mut lights: Lights = serde_json::from_value(told).ok()?;
    lights.color = colour(&lights.color)?;
    lights.colours = lights.colours.iter().filter_map(|said| colour(said)).take(MOST_COLOURS).collect();
    Some(lights)
}

/// The lights of a PC viewed as this PC knows them: as last told, and as last asked of them (the set's job, when it was
/// asked, and how they will be) till that is answered.
#[derive(Default)]
pub struct Kept {
    told: Option<Lights>,
    pressed: Option<(u64, Instant, Lights)>,
}

impl Kept {
    /// How they are shown: as asked, while that waits for its answer; else as told.
    pub fn shown(&self) -> Option<Lights> {
        match &self.pressed {
            Some((_, asked, lights)) if asked.elapsed() < GIVEN => Some(lights.clone()),
            _ => self.told.clone(),
        }
    }
}

/// The helper told the lights of `pc` as they are now (none: it has none to set).
pub fn told(pc: &str, lights: Value) {
    let lights = read(lights);
    super::changing(pc, |machine| machine.lights.told = lights);
}

/// `set` asked of the lights of `pc` (it lets this PC set them, and its readings are current): shown at once as it will
/// be, its helper told.
pub fn set(pc: &str, set: Set) {
    let Some(shown) = super::machine(pc, |machine| machine.lights.shown().filter(|_| machine.current())).flatten().filter(|shown| shown.control) else { return };
    static JOBS: AtomicU64 = AtomicU64::new(1);
    let job = JOBS.fetch_add(1, Ordering::Relaxed);
    let turned = shown.turned(&set);
    super::changing(pc, |machine| machine.lights.pressed = Some((job, Instant::now(), turned)));
    if !crate::nearby::command(&json!({ "kind": "lights", "job": job, "pc": pc, "set": set.asked() })) {
        answered(job, pc, None);
    }
}

/// The helper told lights set `job` of `pc` answered: how the lights are after it, where that PC answered. (Shown as
/// asked no longer, where it was the last asked.)
pub fn answered(job: u64, pc: &str, lights: Option<Value>) {
    let lights = lights.and_then(read);
    super::changing(pc, |machine| {
        if machine.lights.pressed.as_ref().is_some_and(|(pressed, _, _)| *pressed == job) {
            machine.lights.pressed = None;
        }
        if let Some(lights) = lights {
            machine.lights.told = Some(lights);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told() -> Value {
        json!({ "on": false, "coloured": true, "color": "ff7b4a", "effect": "steady", "colours": ["FF7B4A", "70b3ff", "nope"], "heat": true, "control": true })
    }

    /// The lights told are read with their colours checked (each RRGGBB, upper case, those that are not left out); told
    /// otherwise, none.
    #[test]
    fn the_lights_told_are_read_checked() {
        let lights = read(told()).unwrap();
        assert_eq!((lights.color.as_str(), lights.colours.as_slice(), lights.effect, lights.on), ("FF7B4A", ["FF7B4A".to_string(), "70B3FF".to_string()].as_slice(), Effect::Steady, Some(false)));
        assert!(read(Value::Null).is_none());
        assert!(read(json!({ "on": true, "coloured": true, "color": "red", "effect": "steady", "colours": [], "heat": false, "control": true })).is_none());
        assert!(read(json!({ "on": true, "coloured": true, "color": "FFFFFF", "effect": "strobe", "colours": [], "heat": false, "control": true })).is_none());
    }

    /// A colour or an effect asked lights them so; on or out, only that.
    #[test]
    fn a_colour_or_an_effect_asked_lights_them() {
        let lights = read(told()).unwrap();
        let colour = lights.turned(&Set::Color("70B3FF".into()));
        assert_eq!((colour.on, colour.color.as_str()), (Some(true), "70B3FF"));
        let effect = lights.turned(&Set::Effect(Effect::Rainbow));
        assert_eq!((effect.on, effect.effect), (Some(true), Effect::Rainbow));
        assert_eq!(lights.turned(&Set::On(true)), Lights { on: Some(true), ..lights.clone() });
        assert_eq!(Set::Effect(Effect::Heat).asked(), json!({ "effect": "heat" }));
    }

    /// Shown as asked till that set is answered (another answered meanwhile does not end it), then as told.
    #[test]
    fn the_lights_are_shown_as_asked_till_answered() {
        let pc = "LIGHTS-TEST";
        super::super::changing(pc, |machine| machine.lights.told = read(told()));
        let asked = Lights { on: Some(true), ..read(told()).unwrap() };
        super::super::changing(pc, |machine| machine.lights.pressed = Some((7, Instant::now(), asked.clone())));
        answered(6, pc, None);
        assert_eq!(super::super::machine(pc, |machine| machine.lights.shown()).flatten(), Some(asked.clone()));
        answered(7, pc, Some(json!({ "on": true, "coloured": true, "color": "FFFFFF", "effect": "breathing", "colours": [], "heat": false, "control": true })));
        let shown = super::super::machine(pc, |machine| machine.lights.shown()).flatten().unwrap();
        assert_eq!((shown.color.as_str(), shown.effect), ("FFFFFF", Effect::Breathing));
    }
}
