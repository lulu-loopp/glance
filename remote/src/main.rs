//! Glance's remote control helper: a paired phone, on the same network, may
//! ask this PC to put its screens and lights out, to sleep, to turn the
//! sound up or down. It runs as the user, never elevated, only while remote
//! control is on; the monitor itself opens no port.
//!
//!     glance-remote            listens
//!     glance-remote pair       shows the pairing code (a QR code) for the phone
//!     glance-remote lights     lists the lighting devices OpenRGB reaches
//!     glance-remote monitors   lists the monitors and what they answer over DDC/CI
//!     glance-remote screens    says how the screens are put out (signal, kept); with one of those, sets it
//!     glance-remote ask METHOD PATH [JSON]   asks the helper that listens, from this PC, as a phone would
//!     glance-remote address    says where the page for a phone's browser is
//!     glance-remote restore    puts on again the monitors a helper since ended was keeping dark
//!     glance-remote night-key [new|none]   says the key night is put on and off by alone; makes one anew, or keeps none

// No console of its own: it runs unseen for as long as the remote is on.
// (Asked something from a terminal, it answers into that terminal: see `main`.)
#![windows_subsystem = "windows"]

/// Says a line to whoever asked (see `speak_to_the_terminal`); one who has
/// stopped listening is not said it, and that is no failure of this.
macro_rules! say {
    ($($said:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($said)*);
    }};
}

mod actions;
mod config;
mod cooler;
mod display;
mod fetch;
mod journal;
mod keys;
mod lights;
mod media;
mod nearby;
mod power;
mod reads;
mod seal;
mod sign;
mod touch;

use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use config::{Config, Effect, Light, Night, Phone, Screens};
use serde_json::{json, Value};

/// The most a request may be: none of the phone's is near it.
const MOST: usize = 16 << 10;
/// The most what a page offers to send may be (its files' names, or words).
const MOST_OFFER: usize = 1 << 20;
/// How long a request may take to arrive whole.
const ARRIVING: Duration = Duration::from_secs(5);
/// How long a piece of a file a page sends is given to come (see `nearby::page::PIECE`).
const PIECE_ARRIVING: Duration = Duration::from_secs(60);
/// How long a phone's app asking what is held for it to take waits for one (see `/v1/take/held`): it asks again as it
/// is answered, so that it hears of one at once, and asks seldom.
const HELD_WAITS: Duration = Duration::from_secs(25);
/// How many requests are answered at once, and how many of them one
/// address may have: more are turned away till those are done.
const AT_ONCE: usize = 64;
const AT_ONCE_EACH: usize = 16;
/// How often screens this helper has put out are looked at: whether the PC
/// has been touched since.
const WATCH: Duration = Duration::from_millis(500);
/// How often lights that follow the heat are looked at again.
const FOLLOW: Duration = Duration::from_secs(2);
/// How long a maker's program started is given, and OpenRGB run by Glance's sensors to be started afresh and to find
/// the devices, before the lights are put back.
const AFRESH: Duration = Duration::from_secs(15);
/// How many of the log's latest lines go into a report.
const REPORTED: usize = 120;
/// The heat the coolest colour is for, and the warmest (°C).
const COOL: i64 = 40;
const HOT: i64 = 85;

/// The colour (RRGGBB) for how warm the PC is: blue while it is cool,
/// through green and amber, to red when it is hot.
fn heat(celsius: i64) -> String {
    let along = (celsius.clamp(COOL, HOT) - COOL) as f32 / (HOT - COOL) as f32;
    // Round the wheel of hues from blue (210 degrees) back to red (0).
    let hue = 210.0 * (1.0 - along) / 60.0;
    let channel = |n: f32| {
        let k = (n + hue) % 6.0;
        ((1.0 - k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    format!("{:02X}{:02X}{:02X}", channel(5.0), channel(3.0), channel(1.0))
}

#[derive(Default)]
struct State {
    seen: sign::Seen,
    /// Whether the lights are on, once this helper has set them.
    lights: Option<bool>,
    /// How many lighting devices OpenRGB had as it last set them (not set yet: not known).
    devices: Option<usize>,
    night: Option<Night>,
}

/// A light's colour as it shows: its own, as bright as the light is (see `Light`).
fn shown(light: &Light) -> [u8; 3] {
    let rgb = u32::from_str_radix(&light.color, 16).unwrap_or(0xFFFFFF);
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8].map(|part| (part as u32 * light.brightness.min(100) as u32 / 100) as u8)
}

/// Whether there are lights here the phone can set: the light under the keys, a cooler's display, or devices OpenRGB
/// sets (as many as it had as it last set them; not set yet, some, as far as is known: it is not started to be asked).
fn lights_there(keys: bool, cooler: bool, openrgb: bool, devices: Option<usize>) -> bool {
    keys || cooler || (openrgb && devices != Some(0))
}

/// The lights put on or out, as what was asked came to: the keys' light, a cooler's display, and how many devices
/// OpenRGB set (0, where it was not asked). Taken by any, they were set (what failed of the rest is noted); taken by
/// none, they were not, and the phone is told so.
fn lights_taken(on: bool, keyed: bool, cooled: bool, set: Result<usize, String>) -> Result<(), String> {
    match set {
        Err(error) if keyed || cooled => {
            journal::note(format!("the lights {}: the keys' or the cooler's were set; OpenRGB: {error}", if on { "on" } else { "out" }));
            Ok(())
        }
        Ok(0) if !keyed && !cooled => Err("no lights took it".into()),
        other => other.map(|_| ()),
    }
}

/// Whether this PC's lights are the light under its keys: a laptop whose
/// keyboard's light can be set here.
fn lights_are_keys() -> bool {
    actions::laptop() && keys::there()
}

/// How many colours are kept to choose from at most.
const COLOURS_MOST: usize = 24;

struct Helper {
    config: Config,
    /// How the lights are when they are on: as the phone last chose.
    light: Mutex<Light>,
    /// The colours they are chosen from, once kept (see `Config::colours`).
    colours: Mutex<Option<Vec<String>>>,
    /// How bright the light under the keys is with them, once chosen.
    keys: Mutex<Option<u8>>,
    /// The phones paired with, as the configuration had them when it was
    /// last kept (and when that was): read again once it is kept anew, by
    /// this or by another of this program offering a pairing.
    phones: Mutex<(Option<std::time::SystemTime>, Vec<Phone>)>,
    state: Mutex<State>,
    /// Held while the lights are being set: one at a time.
    lighting: Mutex<()>,
    /// How many times the lights were asked for: the last asked is how they are to be (see `Helper::lights`).
    lights_asked: std::sync::atomic::AtomicU64,
    /// A maker's own lighting program has started since OpenRGB was last
    /// started: OpenRGB is to be started afresh before it is asked again.
    stale: std::sync::atomic::AtomicBool,
    /// Held while night begins or ends: one such change at a time, whole.
    nighting: Mutex<()>,
    /// This run of the helper, by a number made up as it started: a request
    /// is signed for the run it is meant for, so that one overheard before
    /// the helper started again (what it had seen forgotten) is not taken.
    session: String,
    /// The addresses being answered now, and how many requests of each.
    callers: Mutex<std::collections::HashMap<std::net::IpAddr, usize>>,
    /// This PC across networks (see `nearby::across`), where its certificate could be had.
    across: Option<Arc<nearby::across::Across>>,
}

/// A request being answered: counted for its address till it is done.
struct Caller(Arc<Helper>, std::net::IpAddr);

impl Drop for Caller {
    fn drop(&mut self) {
        let mut callers = self.0.callers.lock().unwrap();
        if let Some(count) = callers.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                callers.remove(&self.1);
            }
        }
    }
}

/// A request that is a paired phone's: the key it was signed with, as it
/// is kept and as it signs.
struct Admitted {
    key: String,
    secret: [u8; 32],
}

/// Whether the lights are on, as this helper starts: as OpenRGB has them if it is running, else as they were last set.
/// One run by Glance's sensors starts with the PC as this does: it says nothing yet of how they are to be, having
/// found them as the PC left them, or not found them yet, and they are put back as they were last set.
fn lit_at_start(raised: bool, last_set: Option<bool>, running: impl FnOnce() -> Option<bool>) -> Option<bool> {
    if raised {
        last_set.or_else(running)
    } else {
        running().or(last_set)
    }
}

impl Helper {
    /// The lights on or off, as they are chosen to be. Asked again meanwhile, this is given up, or not begun: they are as
    /// the last asked, whichever is let on first, and nothing is set that is not wanted any longer.
    fn lights(&self, on: bool) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        let asked = self.lights_asked.fetch_add(1, Ordering::SeqCst) + 1;
        let superseded = || self.lights_asked.load(Ordering::SeqCst) != asked;
        // (The state is not held while OpenRGB is asked: that may take a while.)
        let _one = self.lighting.lock().unwrap();
        if superseded() {
            return Ok(());
        }
        self.refresh();
        let mut light = self.light.lock().unwrap().clone();
        if light.effect == Effect::Heat {
            if let Some(celsius) = reads::read().as_ref().and_then(reads::hottest) {
                light.color = heat(celsius);
            }
        }
        // A cooler's little display goes out and comes on with them
        // (whether or not there are other lights to set), and meanwhile:
        // each takes its own while.
        let cooler = std::thread::spawn(move || if on { cooler::lit() } else { cooler::dark() });
        // And the light under a laptop's keys: out, and on again as bright as it was chosen (not chosen yet, the
        // brightest).
        let keyed = keys::there() && keys::light(if on { self.keys.lock().unwrap().unwrap_or(keys::MOST) } else { 0 });
        // (In the lights' colour, doing what they do, where the keyboard takes a colour and its light is this PC's lights.)
        if on && keyed && lights_are_keys() && keys::coloured() {
            keys::colour(shown(&light), match light.effect {
                Effect::Breathing => keys::BREATHING,
                Effect::Rainbow => keys::RAINBOW,
                _ => keys::STEADY,
            });
        }
        // A laptop whose keys' light is set here has that for its lights: OpenRGB is not asked there (it knows
        // few laptops, and not starting on one must not stand for the keys' light not having been set). With no
        // OpenRGB on this PC, the lights it would set are left to their makers' programs: there is still the rest.
        let set = if lights_are_keys() || lights::program(&self.config).is_none() { Ok(Some(0)) } else { lights::set(&self.config, on, &light, &superseded).map_err(|error| error.to_string()) };
        // (Given up: the one asked since says how it went.)
        let set = match set {
            Ok(None) => {
                let _ = cooler.join();
                return Ok(());
            }
            Ok(Some(devices)) => Ok(devices),
            Err(error) => Err(error),
        };
        if let Ok(devices) = set {
            if !lights_are_keys() && lights::program(&self.config).is_some() {
                self.state.lock().unwrap().devices = Some(devices);
            }
        }
        let cooled = cooler.join().unwrap_or(false);
        lights_taken(on, keyed, cooled, set)?;
        self.state.lock().unwrap().lights = Some(on);
        let _ = Config::change(|config| config.lit = Some(on));
        // (The OpenRGB that set them stays: some devices fall back to their own light once it goes, OpenRGB having
        // kept them as it set them.)
        Ok(())
    }

    /// Whether the lights were asked for since this was called.
    fn lights_wanted_since(&self) -> impl Fn() -> bool + '_ {
        use std::sync::atomic::Ordering;
        let asked = self.lights_asked.load(Ordering::SeqCst);
        move || self.lights_asked.load(Ordering::SeqCst) != asked
    }

    /// OpenRGB started afresh, if a maker's program has taken the lights
    /// from the one running (see `lights::RIVALS`).
    fn refresh(&self) {
        if self.stale.swap(false, std::sync::atomic::Ordering::SeqCst) {
            lights::afresh();
        }
    }

    /// The lights put back as they were last set, once OpenRGB run by Glance's sensors is there again: a maker's
    /// program sets the memory's as it starts, and those lights were left as it set them till they were next asked.
    fn put_back(&self) {
        let _one = self.lighting.lock().unwrap();
        let Some(on) = self.state.lock().unwrap().lights else { return };
        if lights_are_keys() {
            return;
        }
        if let Err(error) = lights::found_all() {
            journal::note(format!("the lights were not put back: {error}"));
            return;
        }
        let mut light = self.light.lock().unwrap().clone();
        if light.effect == Effect::Heat {
            if let Some(celsius) = reads::read().as_ref().and_then(reads::hottest) {
                light.color = heat(celsius);
            }
        }
        if let Err(error) = lights::set(&self.config, on, &light, &self.lights_wanted_since()) {
            journal::note(format!("the lights were not put back: {error}"));
        }
    }

    /// Lights that follow the heat, put in the colour of how warm the PC
    /// is now, where that is another than `last` (the one they were last
    /// put in by this).
    fn follow(&self, last: &mut Option<String>) {
        let _one = self.lighting.lock().unwrap();
        let lit = {
            let state = self.state.lock().unwrap();
            state.lights == Some(true) && state.night.is_none()
        };
        if !lit || self.light.lock().unwrap().effect != Effect::Heat {
            *last = None;
            return;
        }
        let Some(color) = reads::read().as_ref().and_then(reads::hottest).map(heat) else { return };
        self.refresh();
        let warm = Light { color: color.clone(), effect: Effect::Steady, brightness: self.light.lock().unwrap().brightness };
        if last.as_ref() == Some(&color) {
            return;
        }
        let set = if lights_are_keys() { keys::colour(shown(&warm), keys::STEADY) } else { lights::set(&self.config, true, &warm, &self.lights_wanted_since()).is_ok_and(|set| set.is_some()) };
        if set {
            *last = Some(color);
        }
    }

    /// The lights' colour or what they do, changed from the phone: kept,
    /// for the lights on from then on.
    fn choose(&self, color: Option<&str>, effect: Option<Effect>, brightness: Option<u64>) {
        let mut light = self.light.lock().unwrap();
        if let Some(color) = color.filter(|color| color.len() == 6 && color.bytes().all(|b| b.is_ascii_hexdigit())) {
            light.color = color.to_ascii_uppercase();
        }
        if let Some(effect) = effect {
            light.effect = effect;
        }
        // (Never none: that is the lights off, which is asked for as such.)
        if let Some(brightness) = brightness {
            light.brightness = brightness.clamp(1, 100) as u8;
        }
        let chosen = light.clone();
        let _ = Config::change(|config| config.light = chosen);
    }

    /// Whether there is room to answer one more request from `from`:
    /// then it is counted, till what is returned is let go.
    fn room(self: &Arc<Self>, from: std::net::IpAddr) -> Option<Caller> {
        let from = nearby::counted_as(from);
        let mut callers = self.callers.lock().unwrap();
        if callers.values().sum::<usize>() >= AT_ONCE || callers.get(&from).is_some_and(|count| *count >= AT_ONCE_EACH) {
            return None;
        }
        *callers.entry(from).or_default() += 1;
        Some(Caller(self.clone(), from))
    }

    /// Whether a request is a paired phone's: signed with a key kept, for
    /// this run of the helper, now, by the phone the key belongs to, and
    /// not sent before. A key not used before becomes that phone's.
    /// Refused, the key it was signed with comes too where there was one
    /// (the answer can then be signed).
    /// One asked from this PC itself (`here`), as this PC, is taken by
    /// this PC's own key (see `Config::local`), which no other address may
    /// use.
    fn admit(&self, request: &sign::Request, here: bool) -> Result<Admitted, (sign::Refused, Option<[u8; 32]>)> {
        if request.phone == LOCAL {
            let secret = Config::load().local.as_deref().and_then(sign::key).filter(|_| here).ok_or((sign::Refused::Forged, None))?;
            let at = sign::verify(&secret, request).map_err(|refused| (refused, None))?;
            let now = sign::now();
            if request.session != self.session || !sign::timely(at, now) {
                return Err((sign::Refused::Stale, Some(secret)));
            }
            self.state.lock().unwrap().seen.take(&secret, at, request.nonce, now).map_err(|why| (why, Some(secret)))?;
            return Ok(Admitted { key: String::new(), secret });
        }
        let mut phones = self.phones.lock().unwrap();
        let kept = Config::kept_at();
        if phones.0 != kept {
            *phones = (kept, Config::load().phones);
        }
        let now = sign::now();
        let signed = phones.1.iter().filter(|phone| phone.offered_till.is_none_or(|till| till > now)).find_map(|phone| {
            let secret = sign::key(&phone.key)?;
            match sign::verify(&secret, request) {
                Ok(at) => Some(Ok((phone, secret, at))),
                Err(sign::Refused::Forged) => None,
                Err(refused) => Some(Err(refused)),
            }
        });
        let Some((phone, secret, at)) = signed.transpose().map_err(|refused| (refused, None))? else { return Err((sign::Refused::Forged, None)) };
        let refused = |why| Err((why, Some(secret)));
        if request.session != self.session || !sign::timely(at, now) {
            return refused(sign::Refused::Stale);
        }
        if phone.device.as_deref().is_some_and(|owner| owner != request.phone) {
            return refused(sign::Refused::Taken);
        }
        if let Err(why) = self.state.lock().unwrap().seen.take(&secret, at, request.nonce, now) {
            return refused(why);
        }
        let key = phone.key.clone();
        // (A request that names no phone leaves the key as it is. A browser is known as one from its first asking, or,
        // paired before browsers said so, from the first that says it.)
        let taken = phone.device.is_none() && !request.phone.is_empty();
        let browser = request.browser;
        if taken || (browser && !phone.web) {
            let (device, name) = (request.phone.to_string(), unescaped(request.name));
            let changed = Config::change(|config| {
                // A phone paired anew is that phone still: what it was paired by before is gone.
                if taken {
                    config.phones.retain(|phone| phone.device.as_deref() != Some(device.as_str()));
                }
                if let Some(phone) = config.phones.iter_mut().find(|phone| phone.key == key) {
                    if taken {
                        (phone.name, phone.device, phone.offered_till) = (name, Some(device), None);
                    }
                    phone.web |= browser;
                }
            });
            if let Ok(config) = changed {
                *phones = (Config::kept_at(), config.phones);
            }
        }
        Ok(Admitted { key, secret })
    }

    /// This PC's room kept on the introducer (see `nearby::across`), where it is not already: a paired PC knocking at it
    /// reaches the nearby channel, a paired phone's app the nearby channel and the phone channel (see
    /// `nearby::run::across_allowed`).
    fn keep_room(&self, config: &Config) {
        if let Some(across) = &self.across {
            keep_room(across, self.config.port, config);
        }
    }

    /// The room a paired phone's app (by its `key`) knocks at across networks, and the certificate this PC presents
    /// there, sealed by its key (see `seal`) as hex: none for a phone's browser, which does not knock. The room is kept
    /// from then on.
    fn meet_for(&self, key: &str) -> Option<String> {
        let config = Config::load();
        let sealed = sealed_meet(self.across.as_ref()?, &config.phones, key)?;
        self.keep_room(&config);
        Some(sealed)
    }

    /// `answer` to the phone of `key`, with where its app may reach this PC across networks (see `meet_for`).
    fn with_meet(&self, mut answer: Value, key: &str) -> Value {
        if let Some(meet) = self.meet_for(key) {
            answer["meet"] = json!(meet);
        }
        answer
    }

    /// A media key pressed for want of a program taking what was asked (see `media::Asked::Pressed`): a touch of the
    /// keyboard, at which night would end and the screens wake. It is none of the user's, so night goes on and the
    /// screens are put out again.
    fn key_pressed(&self) {
        if self.state.lock().unwrap().night.is_some() {
            let _ = self.screens_off();
        }
    }

    /// The screens out, the way that is chosen (see `display`).
    fn screens_off(&self) -> Result<(), String> {
        match Config::load().way() {
            Screens::Signal => display::sleep().map_err(|error| error.to_string()),
            Screens::Kept => {
                display::darken();
                self.keep_held().map_err(|error| error.to_string())
            }
        }
    }

    /// The monitors this helper has put out with their signal kept, kept
    /// in its configuration as they are now: one that ends before it has
    /// put them back does so when it next starts.
    fn keep_held(&self) -> std::io::Result<()> {
        let held = display::held();
        if Config::load().darkened == held {
            return Ok(());
        }
        Config::change(|config| config.darkened = held).map(|_| ())
    }

    /// The screens on again, whichever way they were put out.
    fn screens_on(&self) {
        display::wake();
        let _ = self.keep_held();
    }

    /// Night: the lights out, the sound muted, the power-saving plan, the
    /// screens off. Day again: the plan there was, the sound as it was, and
    /// the lights on (the screens come on at the touch that ends it, or stay
    /// off till one).
    fn night(&self, on: bool) -> Result<(), String> {
        let _one = self.nighting.lock().unwrap();
        if on {
            if self.state.lock().unwrap().night.is_some() {
                return Ok(());
            }
            // The lights put out meanwhile: they may take OpenRGB a while to reach (40 s, one started not answering),
            // and the screens wait for none of it.
            let (lit, dark) = std::thread::scope(|scope| {
                let lights = scope.spawn(|| self.lights(false));
                // Muted, if it is not already (then it stays so after: it was muted before night).
                let muted = actions::volume().is_some_and(|(_, muted)| !muted) && actions::set_volume(None, Some(true)).is_ok();
                let power = power::save();
                // Night is had and kept as soon as what it ends by is known, before the screens go out and before the
                // lights are waited for. A touch while they are waited for then ends it (once this has finished), and
                // a helper ended meanwhile has the next one end it.
                let night = Night { power, muted };
                let _ = Config::change(|config| config.night = Some(night.clone()));
                self.state.lock().unwrap().night = Some(night);
                let dark = self.screens_off();
                (lights.join().unwrap_or_else(|_| Err("the lights could not be put out".into())), dark)
            });
            journal::note(format!("night began (lights: {}; screens: {})", lit.as_ref().map_or_else(|error| error.as_str(), |_| "out"), dark.as_ref().map_or_else(|error| error.as_str(), |_| "out")));
            lit.and(dark)
        } else {
            let Some(night) = self.state.lock().unwrap().night.take() else { return Ok(()) };
            if let Some(power) = night.power {
                power::restore(power);
            }
            if night.muted {
                let _ = actions::set_volume(None, Some(false));
            }
            self.screens_on();
            let lit = self.lights(true);
            let _ = Config::change(|config| config.night = None);
            journal::note(format!("night ended (lights: {})", lit.as_ref().map_or_else(|error| error.as_str(), |_| "on")));
            lit
        }
    }

    /// Whether the lights are on: as OpenRGB has them; while it is not running, as this helper last set them (none: not
    /// known). A laptop whose lights are its keys' is never asked of OpenRGB (see `lights`): as set here, whatever
    /// OpenRGB last had. Whether there is the program the lights are set by at all; and whether, of those, there is the
    /// program that sets a board's and a card's lights and their colours (not asked on a laptop whose lights are its
    /// keys').
    fn lit_now(&self) -> (Option<bool>, bool, bool) {
        let (kept, devices) = {
            let state = self.state.lock().unwrap();
            (state.lights, state.devices)
        };
        let known = if lights_are_keys() { None } else { lights::known() };
        let lit = known.as_ref().map(|devices| devices.iter().any(lights::Device::lit)).or(kept);
        let there = lights_there(keys::there(), cooler::there(), lights::program(&self.config).is_some(), known.map(|devices| devices.len()).or(devices));
        let coloured = if lights_are_keys() { keys::coloured() } else { lights::program(&self.config).is_some() };
        (lit, there, coloured)
    }

    fn state(&self) -> Value {
        let (lights, there, coloured) = self.lit_now();
        let light = self.light.lock().unwrap().clone();
        // (The colour they are in now, where that is not their own: following the heat, how warm the PC is.)
        let reads = reads::read();
        let shown = (light.effect == Effect::Heat).then(|| reads.as_ref().and_then(reads::hottest).map(heat)).flatten();
        let mut light = serde_json::to_value(&light).unwrap();
        if let Some(shown) = shown {
            light["shown"] = json!(shown);
        }
        let playing = media::playing();
        let state = self.state.lock().unwrap();
        let sound = actions::volume();
        json!({
            // (Renamed in Glance's settings as this helper runs: read as it is now.)
            "name": Config::load().name,
            "version": env!("CARGO_PKG_VERSION"),
            "lights": lights,
            // Whether there is the program the lights are set by at all (none: the phone has no lights to show).
            "lights_there": there,
            // And whether, of those, there is the program that sets their colours.
            "colours_there": coloured,
            // A laptop is drawn as one, and its lights are called what they are.
            "laptop": actions::laptop(),
            "light": light,
            "colours": *self.colours.lock().unwrap(),
            "reads": reads,
            // A laptop's keys: how bright their light is set to be with the lights on (not known till chosen), of how bright it goes.
            "keys": keys::there().then(|| json!({ "level": *self.keys.lock().unwrap(), "most": keys::MOST })),
            "media": playing.map(|media| json!({ "title": media.title, "artist": media.artist, "app": media.app, "playing": media.playing })),
            "night": state.night.is_some(),
            "power": power::choices().iter().map(|choice| json!({ "id": choice.id, "name": choice.name, "on": choice.on })).collect::<Vec<_>>(),
            "screen": display::on(),
            "monitors": display::monitors().iter().map(|monitor| json!({ "name": monitor.name, "x": monitor.place.0, "y": monitor.place.1, "width": monitor.place.2, "height": monitor.place.3, "on": monitor.on, "brightness": monitor.brightness })).collect::<Vec<_>>(),
            "volume": sound.map(|(level, _)| level),
            "muted": sound.map(|(_, muted)| muted),
            "idle_seconds": actions::tick().wrapping_sub(actions::last_input()) / 1000,
            "nearby": nearby::run::told_to_phones(),
        })
    }

    /// A page's state told what this PC sends it (see `nearby::page`), sealed (see `seal`), where `key` is a page's: it
    /// is open, from `from`.
    fn page_told(&self, answer: &mut Value, key: &str, from: std::net::IpAddr) {
        let Some(phone) = Config::load().phones.into_iter().find(|phone| !key.is_empty() && phone.key == key && phone.web) else { return };
        answer["incoming"] = nearby::run::page_asked(&phone.id, &phone.name, from).zip(sealing(key).ok()).map_or(Value::Null, |(offer, sealing)| Value::String(sign::hex(&seal::seal(&sealing, offer.to_string().as_bytes()))));
        answer["files"] = json!(phone.files);
    }

    /// A piece of what this PC sends the page asking (see `nearby::page::piece_of`): `{ "job", "file", "at" }`. Sealed.
    fn take_piece(&self, body: &[u8], key: &str) -> Result<Vec<u8>, (u16, String)> {
        let phone = paired(key)?;
        let asked: Value = serde_json::from_slice(body).map_err(|_| (400, "the body is not JSON".to_string()))?;
        let number = |name: &str| asked.get(name).and_then(Value::as_u64).ok_or((400, format!("\"{name}\" is missing")));
        let piece = nearby::run::piece_for_page(&phone.id, number("job")?, number("file")? as usize, number("at")?).map_err(|(status, why)| (status, why.to_string()))?;
        Ok(seal::seal(&sealing(key)?, &piece))
    }

    /// Does what a request asks: its answer, or why not (with the status).
    fn act(self: &Arc<Self>, method: &str, path: &str, body: &[u8], key: &str, from: std::net::IpAddr) -> Result<Value, (u16, String)> {
        let failed = |error: String| (500, error);
        // (Files sent and fetched are no control of this PC: a page's, as an app's are nearby, whatever it may control.)
        let transfer = path.starts_with("/v1/send/") || path.starts_with("/v1/take/");
        // The remote off (this helper runs for nearby transfer alone), a phone is answered only what nearby transfer
        // has of it, its files, and its unpairing.
        if !self.config.remote && !path.starts_with("/v1/nearby") && path != "/v1/unpair" && !transfer && path != "/v1/state" {
            return Err((403, "the remote is off".into()));
        }
        // A phone that may only read how this PC is (see `Phone::control`): answered that too, and nothing it asks done.
        let reads_only = !key.is_empty() && Config::load().phones.iter().any(|phone| phone.key == key && !phone.control);
        if reads_only && !(method == "GET" && path == "/v1/state") && !path.starts_with("/v1/nearby") && path != "/v1/unpair" && !transfer {
            return Err((403, "this phone may not control this PC".into()));
        }
        // A piece of what a page sends: its bytes, the body itself, sealed (see `nearby::page`, `seal`).
        if let ("POST", Some(query)) = (method, path.strip_prefix("/v1/send/piece?")) {
            let phone = paired(key)?;
            let field = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name).and_then(|rest| rest.strip_prefix('='))).unwrap_or_default();
            let at = field("at").parse::<u64>().map_err(|_| (400, "no place in the file".to_string()))?;
            let bytes = seal::open(&sealing(key)?, body).ok_or((400, "not sealed".to_string()))?;
            nearby::run::piece_from_page(field("s"), field("f"), &nearby::page::fingerprint(&phone.id), at, &bytes).map_err(|(status, why)| (status, why.to_string()))?;
            return Ok(json!({}));
        }
        // What a page sends (see `nearby::page`), sealed: its own id for the offer, and its files' names, sizes and
        // types, or words. Taken as its phone's files are (see `Phone::files`): the receiving's id and its files', or
        // nothing (words, taken whole).
        if (method, path) == ("POST", "/v1/send/offer") {
            let phone = paired(key)?;
            let asked: Value = seal::open(&sealing(key)?, body).and_then(|opened| serde_json::from_slice(&opened).ok()).ok_or((400, "not a sealed offer".to_string()))?;
            let id = asked.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()).ok_or((400, "\"id\" is missing".to_string()))?;
            let files: Vec<(String, u64, String)> = asked
                .get("files")
                .and_then(Value::as_array)
                .map(|files| files.iter().map(|file| (file.get("name").and_then(Value::as_str).unwrap_or_default().to_string(), file.get("size").and_then(Value::as_u64).unwrap_or(0), file.get("type").and_then(Value::as_str).filter(|kind| !kind.is_empty()).unwrap_or("application/octet-stream").to_string())).collect())
                .unwrap_or_default();
            let words = asked.get("words").and_then(Value::as_str).filter(|words| !words.trim().is_empty()).map(str::to_string);
            let sender = nearby::Sender { alias: phone.name.clone(), model: None, kind: Some("mobile".into()), fingerprint: nearby::page::fingerprint(&phone.id), verified: false, address: from, glance: true };
            return match nearby::run::from_page(id, sender, &files, words, phone.files) {
                Ok(Some((session, files))) => Ok(json!({ "session": session, "files": files })),
                Ok(None) => Ok(json!({})),
                Err((status, why)) => Err((status, why.into())),
            };
        }
        let asked: Value = if body.is_empty() { Value::Null } else { serde_json::from_slice(body).map_err(|_| (400, "the body is not JSON".to_string()))? };
        let on = || asked.get("on").and_then(Value::as_bool).ok_or((400, "\"on\" is missing".to_string()));
        match (method, path) {
            ("GET", "/v1/state") if !self.config.remote => {
                // (A page told what it is sent, with nothing of how this PC is: the remote is off.)
                let mut answer = json!({ "name": Config::load().name, "remote": false, "nearby": nearby::run::told_to_phones() });
                self.page_told(&mut answer, key, from);
                return Ok(answer);
            }
            ("GET", "/v1/state") => {}
            // What a page sends, given up there: the receiving named, or else the offer named (its own id for it).
            ("POST", "/v1/send/cancel") => {
                let phone = paired(key)?;
                let said = |name: &str| asked.get(name).and_then(Value::as_str).unwrap_or_default();
                nearby::run::page_cancelled(said("session"), &nearby::page::fingerprint(&phone.id), said("offer"));
                return Ok(json!({}));
            }
            // What this PC sends a page, turned down there.
            ("POST", "/v1/take/refuse") => {
                let phone = paired(key)?;
                nearby::run::page_refused(&phone.id, asked.get("job").and_then(Value::as_u64).unwrap_or(0));
                return Ok(json!({}));
            }
            // What this PC holds for the app asking to take, where it did not reach it (see `nearby::page::Pages::hold`),
            // sealed: waited for a while where there is none yet.
            ("GET", "/v1/take/held") => {
                let phone = paired(key)?;
                let held = nearby::run::held_for(&phone.id, HELD_WAITS);
                let sealing = sealing(key)?;
                return Ok(json!({ "incoming": held.map_or(Value::Null, |offer| Value::String(sign::hex(&seal::seal(&sealing, offer.to_string().as_bytes())))) }));
            }
            // What this PC sends a page, all of it there: sent.
            ("POST", "/v1/take/done") => {
                let phone = paired(key)?;
                nearby::run::page_done(&phone.id, asked.get("job").and_then(Value::as_u64).unwrap_or(0)).map_err(|(status, why)| (status, why.to_string()))?;
                return Ok(json!({}));
            }
            // Where and as whom this PC receives nearby (its certificate's fingerprint, for the phone to pin).
            // (With where it may reach this PC across networks, as every answer to it: an app sending by itself asks this
            // alone.)
            ("GET", "/v1/nearby") => return Ok(self.with_meet(nearby::run::told_to_phones(), key)),
            // The certificate the asking phone sends nearby by: trusted while the phone is paired (it told it signed
            // with its key, which only it has), its files taken without asking.
            ("POST", "/v1/nearby/trust") => {
                let said = |name: &str| asked.get(name).and_then(Value::as_str).unwrap_or_default();
                let phone = Config::load().phones.into_iter().find(|phone| phone.key == key).map(|phone| phone.id).ok_or((403, "not a paired phone".to_string()))?;
                if !nearby::run::phone_trusted(&phone, said("fingerprint"), said("alias")).map_err(|error| failed(error.to_string()))? {
                    return Err((400, "not a certificate's fingerprint, or another phone's".into()));
                }
                return Ok(self.with_meet(nearby::run::told_to_phones(), key));
            }
            ("POST", "/v1/screen") => {
                if on()? {
                    self.screens_on()
                } else {
                    self.screens_off().map_err(failed)?
                }
            }
            // One monitor by itself, by its place among them.
            ("POST", "/v1/monitor") => {
                let index = asked.get("index").and_then(Value::as_u64).ok_or((400, "\"index\" is missing".to_string()))? as usize;
                // On or off, or as bright as asked.
                let done = match asked.get("brightness").and_then(Value::as_u64) {
                    Some(percent) => display::dim(index, percent.min(100) as u8),
                    None => display::turn(index, on()?),
                };
                let _ = self.keep_held();
                done.map_err(|why| failed(why.into()))?;
            }
            // On or off, in another colour, doing something else: any of
            // them. A colour or an effect alone lights them so.
            ("POST", "/v1/lights") => {
                let effect = asked.get("effect").and_then(|effect| serde_json::from_value::<Effect>(effect.clone()).ok());
                self.choose(asked.get("color").and_then(Value::as_str), effect, asked.get("brightness").and_then(Value::as_u64));
                self.lights(asked.get("on").and_then(Value::as_bool).unwrap_or(true)).map_err(failed)?
            }
            // The colours to choose from, as they are from now on: each a
            // colour, once, no more than a row of them holds.
            ("POST", "/v1/colours") => {
                let said = asked.get("colours").and_then(Value::as_array).ok_or((400, "\"colours\" is missing".to_string()))?;
                let mut colours: Vec<String> = Vec::new();
                for one in said {
                    let one = one.as_str().filter(|one| one.len() == 6 && one.bytes().all(|b| b.is_ascii_hexdigit())).ok_or((400, "a colour is not RRGGBB".to_string()))?.to_ascii_uppercase();
                    if !colours.contains(&one) {
                        colours.push(one);
                    }
                }
                if colours.len() > COLOURS_MOST {
                    return Err((400, "too many colours".to_string()));
                }
                let kept = colours.clone();
                Config::change(|config| config.colours = Some(kept)).map_err(|error| failed(error.to_string()))?;
                *self.colours.lock().unwrap() = Some(colours);
            }
            // How bright the light under the keys is: set now (unless the
            // lights are out: then for when they are on again), and kept.
            ("POST", "/v1/keys") => {
                let level = asked.get("level").and_then(Value::as_u64).ok_or((400, "\"level\" is missing".to_string()))?.min(keys::MOST as u64) as u8;
                *self.keys.lock().unwrap() = Some(level);
                let _ = Config::change(|config| config.keys = Some(level));
                let out = self.state.lock().unwrap().lights == Some(false);
                if !out && !keys::light(level) {
                    return Err((500, "the keyboard did not take it".into()));
                }
            }
            ("POST", "/v1/media") => {
                match media::ask(asked.get("do").and_then(Value::as_str).unwrap_or_default()) {
                    media::Asked::Taken => {}
                    // A key pressed is a touch of the keyboard, at which night
                    // would end and the screens wake: it is none of the user's,
                    // so night goes on and the screens are put out again.
                    media::Asked::Pressed => self.key_pressed(),
                    media::Asked::Not => return Err((500, "nothing playing took it".into())),
                }
            }
            // One of the PC's power modes (or plans), by its id as the state
            // gives it. (Night over, what is gone back to is what there was before
            // night, not one chosen during it.)
            ("POST", "/v1/power") => {
                if !power::choose(asked.get("plan").and_then(Value::as_str).unwrap_or_default()) {
                    return Err((500, "the plan was not taken".into()));
                }
            }
            // The phone that asks, paired no more (it has unpaired itself).
            ("POST", "/v1/unpair") => {
                let _ = Config::change(|config| config.phones.retain(|phone| phone.key != key));
            }
            ("POST", "/v1/night") => self.night(on()?).map_err(failed)?,
            ("POST", "/v1/volume") => {
                let level = asked.get("level").and_then(Value::as_u64).map(|level| level.min(100) as u8);
                let muted = asked.get("muted").and_then(Value::as_bool);
                actions::set_volume(level, muted).map_err(|error| failed(error.to_string()))?
            }
            // Answered first: asleep, it answers nothing.
            ("POST", "/v1/sleep") => {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(1));
                    actions::sleep();
                });
            }
            _ => return Err((404, "no such thing to ask".into())),
        }
        let mut answer = if self.config.remote { self.state() } else { json!({ "name": Config::load().name, "remote": false }) };
        // (Whether the phone asking may control this PC, for it to show so.)
        answer["control"] = json!(!reads_only);
        if method == "GET" && path == "/v1/state" {
            self.page_told(&mut answer, key, from);
        }
        // (Where else it may reach this PC: the app keeps them, to try where the address it asks by answers no more.)
        answer["addresses"] = json!(addresses_now().iter().map(|address| address.to_string()).collect::<Vec<_>>());
        Ok(self.with_meet(answer, key))
    }

    /// Reads one request from `stream`, checks it is the paired phone's,
    /// does it and answers.
    fn serve(self: &Arc<Self>, mut stream: TcpStream) -> std::io::Result<()> {
        stream.set_write_timeout(Some(ARRIVING))?;
        // The whole of it is to have come by then, however it trickles in.
        let by = std::cell::Cell::new(std::time::Instant::now() + ARRIVING);
        let mut chunk = vec![0u8; 64 << 10];
        let mut more = |stream: &mut TcpStream| -> std::io::Result<Vec<u8>> {
            let left = by.get().checked_duration_since(std::time::Instant::now()).filter(|left| !left.is_zero()).ok_or(std::io::ErrorKind::TimedOut)?;
            stream.set_read_timeout(Some(left))?;
            let read = stream.read(&mut chunk)?;
            Ok(chunk[..read].to_vec())
        };
        let mut taken = Vec::new();
        // The head, then as much body as it says.
        let (head, mut body) = loop {
            let came = more(&mut stream)?;
            taken.extend_from_slice(&came);
            if let Some(end) = taken.windows(4).position(|four| four == b"\r\n\r\n") {
                break (String::from_utf8_lossy(&taken[..end]).into_owned(), taken[end + 4..].to_vec());
            }
            if came.is_empty() || taken.len() > MOST {
                return Ok(());
            }
        };
        let mut lines = head.split("\r\n");
        let mut request = lines.next().unwrap_or_default().split(' ');
        let (method, path) = (request.next().unwrap_or_default(), request.next().unwrap_or_default());
        let header = |name: &str| lines.clone().filter_map(|line| line.split_once(':')).find(|(key, _)| key.eq_ignore_ascii_case(name)).map_or("", |(_, value)| value.trim());
        let length: usize = header("content-length").parse().unwrap_or(0);
        let piece = path.starts_with("/v1/send/piece?");
        if length > if piece { nearby::page::PIECE + seal::NONCE } else if path == "/v1/send/offer" { MOST_OFFER } else { MOST } {
            return Ok(());
        }
        let nonce = header("x-glance-nonce");
        let here = peer(&stream).is_some_and(from_here);
        let browser = header("x-glance-browser") == "1";
        macro_rules! request {
            ($body:expr) => {
                sign::Request { method, path, time: header("x-glance-time"), nonce, sign: header("x-glance-sign"), phone: header("x-glance-phone"), name: header("x-glance-name"), session: header("x-glance-session"), browser, body: $body }
            };
        }
        // A piece of a file a page sends is larger, and given longer to come over a slow network: once its head proves
        // it the page's, signed over the digest of the body to come (which is then to be that body's). Till then it is
        // given as long as any request, so that no one unpaired may hold this helper's room for longer.
        let digest = header("x-glance-body");
        let first = piece.then(|| self.admit(&request!(digest.as_bytes()), here));
        if first.as_ref().is_some_and(Result::is_ok) {
            by.set(std::time::Instant::now() + PIECE_ARRIVING);
        }
        while body.len() < length {
            let came = more(&mut stream)?;
            if came.is_empty() {
                return Ok(());
            }
            body.extend_from_slice(&came);
        }
        body.truncate(length);
        // Night, asked by whoever has the key kept for that alone (see `Config::night_key`): a phone's shortcut,
        // which cannot sign. Nothing else is done by it, and nothing is answered of the PC but whether it is night.
        if path == NIGHT_BY_KEY {
            let given = header("x-glance-key");
            let kept = Config::load().night_key;
            let (status, answer) = if !self.config.remote {
                (403, json!({ "error": "the remote is off" }))
            } else if method != "POST" || !kept.as_deref().is_some_and(|kept| sign::is_key(given, kept)) {
                journal::note(format!("refused {method} {path} from {}: not the night key", peer(&stream).map_or_else(|| "?".into(), |from| from.to_string())));
                (401, json!({ "error": "forged" }))
            } else {
                let on = serde_json::from_slice::<Value>(&body).ok().and_then(|asked| asked.get("on").and_then(Value::as_bool));
                match on {
                    None => (400, json!({ "error": "\"on\" is missing" })),
                    Some(on) => {
                        let done = self.night(on);
                        journal::note(format!("asked {path} by the night key, on {on}: {}", done.as_ref().map_or_else(|error| error.as_str(), |_| "done")));
                        match done {
                            Ok(()) => (200, json!({ "name": Config::load().name, "night": on })),
                            Err(error) => (500, json!({ "error": error })),
                        }
                    }
                }
            };
            let answer = answer.to_string();
            return write!(stream, "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", if status == 200 { "OK" } else { "Error" }, answer.len());
        }
        // The page a phone's browser controls this PC from (a phone with no
        // app for it): anyone's to fetch, for it holds nothing; what it
        // then asks is signed as the app's is, with a key it was paired by.
        if method == "GET" && path == "/" {
            let page = include_str!("web.html");
            return write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        }
        let admitted = match first {
            Some(admitted) => admitted.and_then(|admitted| {
                use sha2::Digest;
                if sign::hex(&sha2::Sha256::digest(&body)) == digest { Ok(admitted) } else { Err((sign::Refused::Forged, Some(admitted.secret))) }
            }),
            None => self.admit(&request!(&body), here),
        };
        let (status, answer, secret) = match admitted {
            // (With which run this is, and what time it has: a phone that had them wrong asks again by them.)
            Err((refused, secret)) => {
                // (Not of now is how every phone's first asking of a run is refused: nothing to note.)
                if refused != sign::Refused::Stale {
                    journal::note(format!("refused {method} {} from {}: {refused:?}", path.chars().take(40).collect::<String>(), peer(&stream).map_or_else(|| "?".into(), |from| from.to_string())));
                }
                (401, json!({ "error": format!("{refused:?}").to_lowercase(), "time": sign::now(), "session": self.session }), secret)
            }
            // A piece of what this PC sends a page: its bytes, signed as any answer is.
            Ok(admitted) if method == "POST" && path == "/v1/take/piece" => {
                let (status, bytes) = match self.take_piece(&body, &admitted.key) {
                    Ok(bytes) => (200, bytes),
                    Err((status, error)) => (status, json!({ "error": error }).to_string().into_bytes()),
                };
                let reason = if status == 200 { "OK" } else { "Error" };
                let signed = sign::answer(&admitted.secret, nonce, status, &bytes);
                write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/octet-stream\r\nX-Glance-Sign: {signed}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len())?;
                return stream.write_all(&bytes);
            }
            Ok(admitted) => {
                let done = self.act(method, path, &body, &admitted.key, peer(&stream).unwrap_or(std::net::Ipv4Addr::UNSPECIFIED.into()));
                // What was asked to be done, and how it went (not each look, nor each step of a slider: how loud, how
                // bright; nor a file's pieces, nor what is sent, which is the user's own).
                let slid = path == "/v1/volume" || (path == "/v1/monitor" && body.windows(10).any(|part| part == b"brightness"));
                let sent = path.starts_with("/v1/send/");
                if method == "POST" && !(slid && done.is_ok()) && !(path.starts_with("/v1/send/piece?") && done.is_ok()) {
                    let what = if sent { String::new() } else { String::from_utf8_lossy(&body).into_owned() };
                    journal::note(format!("asked {} {what}: {}", path.split('?').next().unwrap_or_default(), done.as_ref().map_or_else(|(_, error)| error.as_str(), |_| "done")));
                }
                match done {
                    Ok(answer) => (200, answer, Some(admitted.secret)),
                    Err((status, error)) => (status, json!({ "error": error }), Some(admitted.secret)),
                }
            }
        };
        let answer = answer.to_string();
        let reason = if status == 200 { "OK" } else { "Error" };
        // Signed, to whoever signed the request: the answer is this PC's, and to that asking.
        let signed = secret.map(|secret| format!("X-Glance-Sign: {}\r\n", sign::answer(&secret, nonce, status, answer.as_bytes()))).unwrap_or_default();
        write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{signed}Content-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len())
    }
}

/// This PC's address on the network it reaches others by.
fn address() -> Option<String> {
    // Nothing is sent: a socket "connected" to an address beyond the
    // network takes the address of the way there.
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip().to_string())
}

/// A text's QR code as rows of 1 (dark) and 0, a line each, with no margin.
fn cells(text: &str) -> std::io::Result<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(std::io::Error::other)?;
    let width = code.width();
    let dark: Vec<bool> = code.to_colors().into_iter().map(|cell| cell == qrcode::Color::Dark).collect();
    Ok(dark.chunks(width).map(|row| row.iter().map(|cell| if *cell { '1' } else { '0' }).collect::<String>() + "\n").collect())
}

/// Text as a link carries it: all but letters, figures and hyphens by
/// their bytes' numbers.
fn escaped(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The text a link carried (see `escaped`).
fn unescaped(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let number = (*first == b'%' && after.len() >= 2).then(|| std::str::from_utf8(&after[..2]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok())).flatten();
        match number {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The key what the page paired by `key` sends and fetches is sealed with (see `seal`).
fn sealing(key: &str) -> Result<[u8; 32], (u16, String)> {
    sign::key(key).map(|key| seal::key(&key)).ok_or((403, "not a paired phone".to_string()))
}

/// This PC's room kept through `across` (see `Helper::keep_room`), the phone channel on `port`, and one for each phone's
/// app paired in `config` to ask for it at. A phone unpaired since, by it or here, is let go of soon after.
fn keep_room(across: &Arc<nearby::across::Across>, port: u16, config: &Config) {
    let begun = across.own(move |fingerprint, service| nearby::run::across_allowed(fingerprint, service, port));
    across.meet_phones(&nearby::run::apps_of(config), nearby::run::app_trusted);
    if begun {
        let across = across.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(nearby::pcs::HELLO_EVERY);
            if let Ok(config) = Config::read() {
                across.meet_phones(&nearby::run::apps_of(&config), nearby::run::app_trusted);
            }
        });
    }
}

/// The room of `across` and the certificate this PC presents there, sealed for the app of the phone paired by `key`
/// among `phones` (see `Helper::meet_for`): none where `key` pairs no phone's app (a phone's browser does not knock).
fn sealed_meet(across: &nearby::across::Across, phones: &[Phone], key: &str) -> Option<String> {
    phones.iter().find(|phone| !key.is_empty() && phone.key == key && phone.device.is_some() && !phone.web)?;
    let said = json!({ "room": across.room.room, "key": across.room.key, "fingerprint": across.fingerprint() });
    Some(sign::hex(&seal::seal(&sealing(key).ok()?, said.to_string().as_bytes())))
}

/// The phone paired by `key`, as kept.
fn paired(key: &str) -> Result<Phone, (u16, String)> {
    Config::load().phones.into_iter().find(|phone| !key.is_empty() && phone.key == key).ok_or((403, "not a paired phone".to_string()))
}

/// Whether a connection from `from` is this PC's own: from `127.0.0.1` or `::1`, not another address of the loopback
/// (what comes through a tunnel across networks comes from `127.0.0.2`, see `glance_p2p::tunnel::ACROSS`).
fn from_here(from: std::net::IpAddr) -> bool {
    from == std::net::Ipv4Addr::LOCALHOST || from == std::net::Ipv6Addr::LOCALHOST
}

/// Where a connection comes from (an address of IPv4 as itself, not as the IPv6 socket that took it holds it).
fn peer(stream: &TcpStream) -> Option<std::net::IpAddr> {
    stream.peer_addr().ok().map(|from| from.ip().to_canonical())
}

/// The addresses a phone may reach this PC at (see `nearby::discover::reachable`), each network's IPv6 address
/// first (see `nearby::discover::addresses`). Looked at once in a while (phones ask for them every few seconds).
fn addresses_now() -> Vec<std::net::IpAddr> {
    static SEEN: Mutex<Option<(std::time::Instant, Vec<std::net::IpAddr>)>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap();
    if let Some((_, addresses)) = seen.as_ref().filter(|(at, _)| at.elapsed() < ADDRESSES_EVERY) {
        return addresses.clone();
    }
    let mut addresses = Vec::new();
    for address in nearby::discover::addresses().into_iter().filter(|address| address.reachable) {
        if !addresses.contains(&address.address) {
            addresses.push(address.address);
        }
    }
    *seen = Some((std::time::Instant::now(), addresses.clone()));
    addresses
}

/// How long the addresses looked at stand.
const ADDRESSES_EVERY: Duration = Duration::from_secs(15);

/// How many addresses the pairing code carries beside the one in its link (each makes the code denser to read).
const OTHER_ADDRESSES: usize = 3;

/// What a phone needs to pair, as the link its QR code holds, the same for the app and for a phone's camera: the
/// page's address (where this PC is: the app takes it from there, a browser opens the page: by IPv6 where `v6` is
/// asked and this PC has an IPv6 address, else by IPv4), then, after the `#` (which a browser keeps to itself: it is
/// never sent), the key offered to the phone that takes it, this PC's name and its other addresses (for the app to
/// try where the link's does not answer, as from another network). None while this PC is on no network.
fn pairing(config: &Config, key: &str, v6: bool) -> Option<String> {
    let all = addresses_now();
    let v4 = address().and_then(|address| address.parse().ok()).or_else(|| all.iter().copied().find(std::net::IpAddr::is_ipv4));
    let host = if v6 { all.iter().copied().find(std::net::IpAddr::is_ipv6).or(v4) } else { v4.or_else(|| all.first().copied()) }?;
    Some(pairing_link(host, config.port, key, &config.name, &all))
}

/// The pairing link for this PC at `host` on `port` (see `pairing`), the addresses in `all` but `host` after it.
fn pairing_link(host: std::net::IpAddr, port: u16, key: &str, name: &str, all: &[std::net::IpAddr]) -> String {
    let at = match host {
        std::net::IpAddr::V6(v6) => format!("[{v6}]"),
        std::net::IpAddr::V4(v4) => v4.to_string(),
    };
    let others: Vec<String> = all.iter().filter(|address| **address != host).take(OTHER_ADDRESSES).map(|address| address.to_string()).collect();
    // (As they are: an address has neither `&` nor `=`, and escaped they made the code denser.)
    let others = if others.is_empty() { String::new() } else { format!("&a={}", others.join(",")) };
    format!("http://{at}:{port}/#k={key}&n={}{others}", escaped(name))
}

/// What this PC calls itself, asking its own helper (see `Helper::admit`).
const LOCAL: &str = "this-pc";

/// Where night is asked for by the night key (see `Config::night_key`).
const NIGHT_BY_KEY: &str = "/v1/night/key";

/// Asks the helper that listens on this PC, as this PC: its answer's
/// status and what it said. Asked again once, for the run the helper says
/// it is, where it says the asking was not of now (as every first asking
/// of a run is).
fn ask_here(config: &Config, method: &str, path: &str, body: &[u8]) -> std::io::Result<(u16, String)> {
    let other = |what: &str| std::io::Error::other(what.to_string());
    let secret = sign::key(&Config::local()?).ok_or_else(|| other("no key of this PC's own"))?;
    let mut session = String::new();
    for _ in 0..2 {
        let mut nonce = [0u8; 8];
        getrandom::getrandom(&mut nonce).map_err(|error| other(&error.to_string()))?;
        let (nonce, time) = (sign::hex(&nonce), sign::now().to_string());
        let sign = sign::sign(&secret, &sign::Request { method, path, time: &time, nonce: &nonce, sign: "", phone: LOCAL, name: "", session: &session, browser: false, body });
        let mut stream = TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], config.port)), Duration::from_secs(3))?;
        stream.set_read_timeout(Some(Duration::from_secs(90)))?;
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Glance-Time: {time}\r\nX-Glance-Nonce: {nonce}\r\nX-Glance-Sign: {sign}\r\nX-Glance-Session: {session}\r\nX-Glance-Phone: {LOCAL}\r\nX-Glance-Name: \r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
        stream.write_all(body)?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer)?;
        let end = answer.windows(4).position(|four| four == b"\r\n\r\n").ok_or_else(|| other("no answer"))?;
        let head = String::from_utf8_lossy(&answer[..end]).into_owned();
        let said = &answer[end + 4..];
        let status: u16 = head.split(' ').nth(1).and_then(|status| status.parse().ok()).ok_or_else(|| other("no answer"))?;
        let signed = head.split("\r\n").filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("x-glance-sign")).map_or("", |(_, value)| value.trim());
        // Only what the holder of the key signed is its answer.
        if signed != sign::answer(&secret, &nonce, status, said) {
            return Err(other("an answer not signed by this PC's helper"));
        }
        let stale = status == 401 && serde_json::from_slice::<Value>(said).ok().is_some_and(|said| said["error"] == "stale");
        match serde_json::from_slice::<Value>(said).ok().and_then(|said| said["session"].as_str().map(str::to_string)).filter(|_| stale && session.is_empty()) {
            Some(told) => session = told,
            None => return Ok((status, String::from_utf8_lossy(said).into_owned())),
        }
    }
    Err(other("the helper would not say which run it is"))
}

/// What this says goes to whoever started it and gave it somewhere to say
/// it (Glance, reading it); started from a terminal with nowhere given, to
/// that terminal.
fn speak_to_the_terminal() {
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|given| !given.is_invalid() && !given.0.is_null()) {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            if let Ok(terminal) = CreateFileW(windows::core::w!("CONOUT$"), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, Default::default(), None) {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, terminal);
                let _ = SetStdHandle(STD_ERROR_HANDLE, terminal);
            }
        }
    }
}

fn main() -> std::io::Result<()> {
    speak_to_the_terminal();
    // The monitors' sizes in their own pixels, whatever each one's scale.
    let _ = unsafe { windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let config = Config::load();
    match std::env::args().nth(1).as_deref() {
        // glance-remote pair withdraw ID: the pairing offered of that name (as `pair cells` said it) taken back, where
        // no phone has taken it yet (one that has stays paired).
        Some("pair") if std::env::args().nth(2).as_deref() == Some("withdraw") => {
            Config::withdraw(&std::env::args().nth(3).unwrap_or_default())?;
            return Ok(());
        }
        // glance-remote pair [cells] [v6]: a pairing offered, as its link (for the app and a phone's browser alike, the
        // browser sent to this PC's IPv6 address with "v6": see `pairing`). With
        // "cells", the offer's name comes first (what it is taken back by: see `pair withdraw`), and the link's QR code
        // follows the link as rows of 1 and 0 (for Glance to draw); without, it follows drawn in the console's
        // characters, to be scanned off the screen (written to a file, the key in it was left on the disk).
        Some("pair") => {
            let asked = |word: &str| std::env::args().skip(2).any(|given| given == word);
            let link_for = |key: &str| pairing(&config, key, asked("v6")).ok_or_else(|| std::io::Error::other("this PC is on no network"));
            // (On no network, no pairing is offered: there is no address to offer it at.)
            link_for("")?;
            let (key, id) = Config::offer()?;
            let link = link_for(&key)?;
            if asked("cells") {
                say!("{id}");
                say!("{link}");
                say!("{}", cells(&link)?.trim_end());
            } else {
                say!("{link}");
                let code = qrcode::QrCode::new(link.as_bytes()).map_err(std::io::Error::other)?;
                say!("{}", code.render::<qrcode::render::unicode::Dense1x2>().dark_color(qrcode::render::unicode::Dense1x2::Light).light_color(qrcode::render::unicode::Dense1x2::Dark).quiet_zone(true).build());
            }
            return Ok(());
        }
        // glance-remote qr TEXT: any text's QR code, as rows of 1 and 0.
        Some("qr") => {
            say!("{}", cells(&std::env::args().nth(2).unwrap_or_default())?.trim_end());
            return Ok(());
        }
        // glance-remote lights there | fetch | forget: whether there is an
        // OpenRGB to set the lights by; one fetched for it; that one taken
        // away again (the lights then left to their makers' own programs).
        Some("lights") if std::env::args().nth(2).is_some() => {
            match std::env::args().nth(2).as_deref() {
                // (One the user has put there themselves does as well as one fetched.)
                Some("fetch") => {
                    let config = Config::change(|config| config.lights_left_alone = false)?;
                    if lights::program(&config).is_none() {
                        fetch::fetch()?;
                    }
                }
                Some("forget") => {
                    lights::afresh();
                    Config::change(|config| {
                        config.lights_left_alone = true;
                        config.lights_raised = false;
                    })?;
                    fetch::forget()?;
                }
                // Whether Glance's sensors run OpenRGB; that they are to (the release they take it from fetched, where
                // none was put with Glance, and the one this helper started stopped: it holds the port); that they no
                // longer do.
                Some("raised") => {
                    say!("{}", if Config::load().lights_raised { "raised" } else { "plain" });
                    return Ok(());
                }
                Some("raise") => {
                    // (The sensors run the one put with Glance, where there is one: see `lights::with_glance`.)
                    if lights::with_glance().is_none() {
                        fetch::fetch()?;
                    }
                    // (Told first: lights asked for as this one is stopped start no other.)
                    Config::change(|config| {
                        config.lights_left_alone = false;
                        config.lights_raised = true;
                    })?;
                    lights::afresh();
                    Config::change(|config| config.openrgb_started = None)?;
                    say!("raised");
                    return Ok(());
                }
                Some("lower") => {
                    Config::change(|config| config.lights_raised = false)?;
                    say!("plain");
                    return Ok(());
                }
                _ => {}
            }
            say!("{}", if lights::program(&Config::load()).is_some() { "there" } else { "none" });
            return Ok(());
        }
        Some("lights") => {
            for device in lights::devices(&config)? {
                say!("{} now: {} ({}), first colours {:06X?}", device.name, device.modes.get(device.active).map_or("?", |mode| mode.name.as_str()), if device.lit() { "lit" } else { "dark" }, device.colors.iter().take(3).collect::<Vec<_>>());
                say!("{}\n  modes: {}\n  zones: {}", device.name, device.modes.iter().map(|mode| mode.name.as_str()).collect::<Vec<_>>().join(", "), device.zones.iter().map(|zone| format!("{} ({} LEDs)", zone.name, zone.leds)).collect::<Vec<_>>().join(", "));
            }
            return Ok(());
        }
        // glance-remote nearby [on | off | alias NAME | forget FINGERPRINT | others ask|refuse | most FILE SENDING]:
        // nearby transfer as kept changed so (taken by the helper as it next starts), then said as JSON.
        Some("nearby") => {
            say!("{}", nearby::run::asked(&std::env::args().skip(2).collect::<Vec<_>>())?);
            return Ok(());
        }
        // glance-remote remote [on | off]: whether phones control this PC (taken by the helper as it next starts:
        // off, it runs for nearby transfer alone), changed so, then said.
        Some("remote") => {
            let config = match std::env::args().nth(2).as_deref() {
                Some(word @ ("on" | "off")) => Config::change(|config| config.remote = word == "on")?,
                _ => config,
            };
            say!("{}", json!({ "remote": config.remote }));
            return Ok(());
        }
        // The phones paired with (and the pairings offered), in their order.
        Some("phones") => {
            for phone in &config.phones {
                let what = match (&phone.device, phone.offered_till) {
                    (Some(_), _) => "paired",
                    (None, Some(_)) => "offered",
                    (None, None) => "paired before phones were told apart",
                };
                say!("{}: {} ({what})", phone.id, if phone.name.is_empty() { "?" } else { &phone.name });
            }
            return Ok(());
        }
        // glance-remote phone ID control|files on|off: what the phone of that name (as `phones` lists them) may do.
        Some("phone") => {
            let argument = |at: usize| std::env::args().nth(at).unwrap_or_default();
            let (id, what, on) = (argument(2), argument(3), argument(4) == "on");
            Config::change(|config| {
                if let Some(phone) = config.phones.iter_mut().find(|phone| phone.id == id) {
                    match what.as_str() {
                        "control" => phone.control = on,
                        "files" => phone.files = on,
                        _ => {}
                    }
                }
            })?;
            return Ok(());
        }
        // glance-remote unpair ID: the phone of that name (as `phones` lists them), paired no more.
        Some("unpair") => {
            if let Some(id) = std::env::args().nth(2) {
                Config::change(|config| config.phones.retain(|phone| phone.id != id))?;
            }
            return Ok(());
        }
        // glance-remote cooler off|on: the cooler's display alone.
        Some("cooler") => {
            let off = std::env::args().nth(2).as_deref() == Some("off");
            say!("{}", if off { cooler::dark() } else { cooler::lit() });
            return Ok(());
        }
        Some("media") => {
            say!("{:?}", media::sounding());
            if let Some(playing) = media::playing() {
                say!("{:?} by {:?} in {}: playing {}", playing.title, playing.artist, playing.app, playing.playing);
            }
            return Ok(());
        }
        Some("power") => {
            for choice in power::choices() {
                say!("{} {}{}", choice.id, choice.name, if choice.on { " *" } else { "" });
            }
            return Ok(());
        }
        // glance-remote ask METHOD PATH [JSON]: the helper that listens asked from this PC, as a phone asks it;
        // its answer's status, then what it said (0 and why, where it could not be asked).
        Some("ask") => {
            let argument = |at: usize| std::env::args().nth(at).unwrap_or_default();
            match ask_here(&config, &argument(2), &argument(3), argument(4).as_bytes()) {
                Ok((status, said)) => {
                    say!("{status}");
                    say!("{said}");
                }
                Err(error) => {
                    say!("0");
                    say!("{error}");
                }
            }
            return Ok(());
        }
        // glance-remote restore: the helper that listens has been ended (the remote turned off, Glance being
        // removed); monitors it was keeping dark are put on again, as that helper would at its next start.
        Some("restore") => {
            if !config.darkened.is_empty() {
                journal::note(format!("{} monitors were left dark by a helper that was ended: put on again", config.darkened.len()));
                // (Those that did not come on are kept, for the next helper to try again.)
                let dark = display::restore(&config.darkened);
                Config::change(|config| config.darkened = dark)?;
            }
            // Night it had on: the power plan and the sound as they were before it (the lights are no longer this
            // helper's to set).
            if let Some(night) = &config.night {
                journal::note("night was left on by a helper that was ended: its power plan and sound put back");
                if let Some(power) = night.power {
                    power::restore(power);
                }
                if night.muted {
                    let _ = actions::set_volume(None, Some(false));
                }
                Config::change(|config| config.night = None)?;
            }
            return Ok(());
        }
        // glance-remote night-key [new|none]: the key night alone is put on and off by, said; made anew first (any
        // shortcut made with the one before asks in vain from then on), or none kept.
        Some("night-key") => {
            let config = match std::env::args().nth(2).as_deref() {
                Some("new") => {
                    let mut key = [0u8; 32];
                    getrandom::getrandom(&mut key).map_err(|error| std::io::Error::other(error.to_string()))?;
                    Config::change(|config| config.night_key = Some(sign::hex(&key)))?
                }
                Some("none") => Config::change(|config| config.night_key = None)?,
                _ => config,
            };
            say!("{}", config.night_key.as_deref().unwrap_or("none"));
            return Ok(());
        }
        // glance-remote screens [signal|kept]: how the screens are put out, set (with one of the two) and said.
        Some("screens") => {
            let way = match std::env::args().nth(2).as_deref() {
                Some("signal") => Some(Screens::Signal),
                Some("kept") => Some(Screens::Kept),
                _ => None,
            };
            let config = match way {
                Some(way) => {
                    journal::note(format!("the screens are to be put out the {way:?} way"));
                    Config::change(|config| (config.screens, config.screens_chosen) = (way, true))?
                }
                None => config,
            };
            say!("{}", format!("{:?}", config.way()).to_lowercase());
            return Ok(());
        }
        Some("monitors") => {
            for monitor in display::monitors() {
                say!("{} ({}x{} at {},{}): on {:?}", monitor.name, monitor.place.2, monitor.place.3, monitor.place.0, monitor.place.1, monitor.on);
                say!("  brightness {:?}", monitor.brightness);
            }
            return Ok(());
        }
        // glance-remote report: what there is on this PC for the remote to
        // set, for a report of what is not right (nothing of the phones paired).
        Some("report") => {
            say!("version {}", env!("CARGO_PKG_VERSION"));
            if !Config::readable() {
                say!("configuration: kept, but not to be read");
            }
            say!("OpenRGB: {}", lights::program(&config).map_or("none".to_string(), |path| path.display().to_string()));
            // (Only an OpenRGB running already is asked: one is not started for a report.)
            match lights::known() {
                Some(devices) => {
                    for device in devices {
                        say!("light: {} ({}), modes {}, zones {}", device.name, device.modes.get(device.active).map_or("?", |mode| mode.name.as_str()), device.modes.iter().map(|mode| mode.name.as_str()).collect::<Vec<_>>().join("/"), device.zones.iter().map(|zone| format!("{}:{}", zone.name, zone.leds)).collect::<Vec<_>>().join("/"));
                    }
                }
                None => say!("lights: OpenRGB not running"),
            }
            for monitor in display::monitors() {
                say!("monitor: {} {}x{} at {},{}; on {:?}; brightness {:?}", monitor.name, monitor.place.2, monitor.place.3, monitor.place.0, monitor.place.1, monitor.on, monitor.brightness);
            }
            say!("cooler display: {}", if cooler::there() { "there" } else { "none" });
            say!("keyboard light: {}", if keys::there() { "there" } else { "none" });
            say!("power: {}", power::choices().iter().map(|choice| format!("{}{}", if choice.name.is_empty() { &choice.id } else { &choice.name }, if choice.on { "*" } else { "" })).collect::<Vec<_>>().join(", "));
            say!("screens put out: {}{}", format!("{:?}", config.way()).to_lowercase(), if config.screens_chosen { " (chosen)" } else { "" });
            say!("a laptop: {}; stands by with its screens: {}", actions::laptop(), actions::stands_by_with_its_screens());
            for line in journal::recent(REPORTED) {
                say!("log: {line}");
            }
            return Ok(());
        }
        // glance-remote keys LEVEL: the light under a laptop's keys.
        Some("keys") => {
            // glance-remote keys [LEVEL | colour RRGGBB | parts]: the light under the keys, set or said.
            let colour = |text: String| u32::from_str_radix(&text, 16).ok().filter(|_| text.len() == 6).map(|rgb| [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
            match (std::env::args().nth(2).as_deref(), std::env::args().nth(3)) {
                // (And what it does, by the keyboard's own number for it: steady, unless said.)
                (Some("colour"), Some(text)) => match colour(text) {
                    Some(rgb) => say!("{}", if keys::colour(rgb, std::env::args().nth(4).and_then(|does| does.parse().ok()).unwrap_or(keys::STEADY)) { "taken" } else { "not taken" }),
                    None => say!("a colour is RRGGBB"),
                },
                (Some("parts"), _) => {
                    keys::parts().iter().for_each(|part| say!("{part}"));
                    say!("its light takes a colour: {}", keys::coloured());
                }
                (Some(level), _) if level.parse::<u8>().is_ok() => say!("{}", if keys::light(level.parse().unwrap_or(0)) { "taken" } else { "not taken" }),
                _ => say!("{}", if keys::there() { "a keyboard whose light can be set" } else { "none" }),
            }
            return Ok(());
        }
        // glance-remote dim MONITOR PERCENT: one monitor as bright as that.
        Some("dim") => {
            let number = |at: usize| std::env::args().nth(at).and_then(|text| text.parse::<usize>().ok());
            if let (Some(monitor), Some(percent)) = (number(2), number(3)) {
                say!("{}", display::dim(monitor, percent.min(100) as u8).map_or_else(|why| why, |_| "taken"));
            }
            return Ok(());
        }
        // glance-remote screen off|on: every screen.
        Some("screen") => {
            if std::env::args().nth(2).as_deref() == Some("off") {
                say!("{:?}", display::sleep());
            } else {
                display::wake();
            }
            return Ok(());
        }
        // glance-remote vcp MONITOR CODE VALUE: one feature of one monitor, set.
        Some("vcp") => {
            let number = |at: usize, radix: u32| std::env::args().nth(at).and_then(|text| u32::from_str_radix(&text, radix).ok());
            if let (Some(monitor), Some(code), Some(value)) = (number(2, 10), number(3, 16), number(4, 10)) {
                say!("{}", if display::tell(monitor as usize, code as u8, value) { "told" } else { "not taken" });
            }
            return Ok(());
        }
        _ => {}
    }
    journal::note_crashes();
    // (Held by another program as Glance starts, what is kept is waited for a while: begun without it, nobody would be paired
    // and nothing be on till the next start.)
    let waits_till = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !Config::readable() && std::time::Instant::now() < waits_till {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let config = Config::load();
    journal::note(format!("started: version {}, port {}, the screens put out the {:?} way, phones control this PC: {}, nearby transfer: {}", env!("CARGO_PKG_VERSION"), config.port, config.way(), config.remote, config.nearby.on));
    for monitor in display::monitors() {
        journal::note(format!("monitor: {} {}x{} at {},{}; says it is on: {:?}; brightness: {:?}", monitor.name, monitor.place.2, monitor.place.3, monitor.place.0, monitor.place.1, monitor.on, monitor.brightness));
    }
    // Monitors a helper before this one kept dark and did not put back (it was ended first): put back now.
    if !config.darkened.is_empty() {
        journal::note(format!("{} monitors were left dark by a helper that ended: put on again", config.darkened.len()));
        // (Those that did not come on are held as off still: see `display::hold`.)
        let dark = display::restore(&config.darkened);
        display::hold(dark.clone());
        Config::change(|config| config.darkened = dark)?;
    }
    display::watch();
    std::thread::spawn(display::ask_ahead);
    // (Over IPv6 as over IPv4: a phone on another network, as across a campus, reaches this PC by its IPv6 address.)
    let listener = nearby::run::listening(config.port).inspect_err(|error| journal::note(format!("port {} cannot be listened on: {error}", config.port)))?;
    // A phone that has lost this PC (its address changed) asks the whole
    // network for it by its key's name: answered with proof of the key,
    // from the address this PC has now.
    if let Ok(asked) = UdpSocket::bind(("0.0.0.0", config.port)) {
        std::thread::spawn(move || {
            let mut packet = [0u8; 256];
            loop {
                let Ok((length, from)) = asked.recv_from(&mut packet) else { continue };
                let text = String::from_utf8_lossy(&packet[..length]);
                let mut words = text.split(' ');
                let (Some("glance-find"), Some(id), Some(nonce)) = (words.next(), words.next(), words.next()) else { continue };
                if nonce.is_empty() || nonce.len() > 64 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                let now = sign::now();
                let phones = Config::load().phones;
                let key = phones.iter().filter(|phone| phone.offered_till.is_none_or(|till| till > now)).filter_map(|phone| sign::key(&phone.key)).find(|key| sign::key_id(key) == id);
                if let Some(key) = key {
                    let _ = asked.send_to(format!("glance-here {nonce} {}", sign::here(&key, nonce)).as_bytes(), from);
                }
            }
        });
    }
    let mut session = [0u8; 8];
    getrandom::getrandom(&mut session).map_err(|error| std::io::Error::other(error.to_string()))?;
    let session = sign::hex(&session);
    // (Kept once as this version keeps it: each phone with what it is told from the others by.)
    let _ = Config::change(|_| {});
    // This PC across networks (see `nearby::across`), as its nearby certificate.
    // (A certificate that is there and cannot be read, held by another program as Glance starts, is waited for a while.)
    // (Wanted by nothing, it is not waited for: phones are answered once this is had.)
    let wanted = config.nearby.runs() || config.phones.iter().any(|phone| phone.device.is_some() && !phone.web);
    let waits_till = std::time::Instant::now() + std::time::Duration::from_secs(if wanted { 10 } else { 0 });
    let own = loop {
        match nearby::tls::Own::in_folder(&config::folder()) {
            Err(error) if error.kind() != std::io::ErrorKind::StorageFull && std::time::Instant::now() < waits_till => std::thread::sleep(std::time::Duration::from_millis(500)),
            own => break own,
        }
    };
    let across = own.as_ref().ok().map(|own| Arc::new(nearby::across::Across::in_folder(&config::folder(), own.identity())));
    // (The room kept from the start where a paired PC or a phone's app may knock at it: see `Helper::keep_room`. Before
    // nearby transfer starts: its first hellos keep the rooms between paired PCs, once this one is.)
    if config.nearby.runs() || config.phones.iter().any(|phone| phone.device.is_some() && !phone.web) {
        if let Some(across) = &across {
            keep_room(across, config.port, &config);
        }
    }
    // (Receiving, wanted to send alone, or PCs paired: see `Kept::runs`.)
    if config.nearby.runs() {
        if let Err(error) = own.and_then(|own| nearby::run::start(&config.name, own, across.clone().expect("this PC across networks, as its certificate is had"))) {
            journal::note(format!("nearby transfer could not start: {error}"));
        }
    }
    let state = State { lights: lit_at_start(config.lights_raised, config.lit, lights::lit), ..State::default() };
    let helper = Arc::new(Helper { light: Mutex::new(config.light.clone()), colours: Mutex::new(config.colours.clone()), keys: Mutex::new(config.keys), phones: Mutex::new((None, Vec::new())), config, state: Mutex::new(state), lighting: Mutex::new(()), lights_asked: Default::default(), stale: std::sync::atomic::AtomicBool::new(false), nighting: Mutex::new(()), session, callers: Mutex::default(), across });
    // (A media key pressed for a paired PC's control: as for a phone's.)
    let pressing = helper.clone();
    let _ = nearby::pcs::KEY_PRESSED.set(Box::new(move || pressing.key_pressed()));
    // (The phone's page, for a paired PC: answered as this PC itself is, its switches looked at in `nearby::pcs`.)
    let paging = helper.clone();
    let _ = nearby::pcs::PAGE.set(Box::new(move |method, path, body| paging.act(method, path, body, "", std::net::Ipv4Addr::LOCALHOST.into())));
    // Night a helper before this one put on and did not end (it was ended first): ended now, as the monitors it kept
    // dark are put on again (above), the power plan, the sound and the lights as they were before it.
    if let Some(left) = helper.config.night.clone() {
        journal::note("night was left on by a helper that ended: ended");
        helper.state.lock().unwrap().night = Some(left);
        let _ = helper.night(false);
    }
    // The lights following the heat, and night and dark screens ended at a touch: what phones control, with the
    // remote off none of it (this helper runs for nearby transfer alone).
    if helper.config.remote {
        let following = helper.clone();
        std::thread::spawn(move || {
            let mut last = None;
            // The makers' lighting programs seen running, by their numbers: others than last time, one has started or gone.
            let mut rivals: Vec<u32> = Vec::new();
            // The OpenRGBs seen running, by their numbers: one not seen before was started afresh, and set nothing of
            // what the lights were asked to be (Glance's sensors start theirs again once the memory's SMBus answers).
            // (None before the first look: those running as this helper starts are not new.)
            let mut openrgbs: Option<Vec<u32>> = None;
            // When the lights are to be put back (see `put_back`): first as this helper starts with the PC.
            let mut put_back_at = Config::load().lights_raised.then(|| std::time::Instant::now() + AFRESH);
            loop {
                std::thread::sleep(FOLLOW);
                let programs = actions::programs();
                let running: Vec<u32> = programs.iter().filter(|(_, name)| name.eq_ignore_ascii_case("OpenRGB.exe")).map(|(number, _)| *number).collect();
                if openrgbs.as_ref().is_some_and(|seen| running.iter().any(|number| !seen.contains(number))) && Config::load().lights_raised {
                    put_back_at = Some(std::time::Instant::now() + AFRESH);
                }
                openrgbs = Some(running);
                let now: Vec<u32> = programs.into_iter().filter(|(_, name)| lights::RIVALS.iter().any(|rival| name.eq_ignore_ascii_case(rival))).map(|(number, _)| number).collect();
                // (One gone counts too: it does not give the lights back as it goes.)
                if now != rivals {
                    following.stale.store(true, std::sync::atomic::Ordering::SeqCst);
                    // (Lights that follow the heat are put in their colour again by the OpenRGB to come.)
                    last = None;
                    if Config::load().lights_raised {
                        put_back_at = Some(std::time::Instant::now() + AFRESH);
                    }
                }
                rivals = now;
                if put_back_at.is_some_and(|at| std::time::Instant::now() >= at) {
                    put_back_at = None;
                    following.put_back();
                }
                following.follow(&mut last);
            }
        });
        // Night ends at the first touch of the mouse or the keyboard; and so do
        // screens this helper keeps dark with their signal kept (Windows, which
        // has them as on, wakes nothing).
        let watching = helper.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(WATCH);
            let woken = display::woken();
            match woken {
                display::Woken::No => continue,
                // A report that said nothing is no touch: the screens Windows put on at it are put out again.
                display::Woken::ByNothing => {
                    journal::note(format!("the screens came on with nothing touched ({}): put out again", display::last_touch()));
                    let _ = display::sleep();
                    continue;
                }
                display::Woken::Touched => journal::note(format!("touched while the screens were out ({})", display::last_touch())),
                display::Woken::Unasked => journal::note(format!("the screens came on unasked, nothing heard from ({}): left on", display::last_touch())),
            }
            let night = watching.state.lock().unwrap().night.is_some();
            if night {
                let _ = watching.night(false);
            } else {
                watching.screens_on();
            }
        });
    }
    for stream in listener.incoming().flatten() {
        // (One for whom there is no room, or no thread to be had, is hung up on.)
        let Some(caller) = peer(&stream).and_then(|from| helper.room(from)) else { continue };
        let helper = helper.clone();
        let _ = std::thread::Builder::new().spawn(move || {
            let _caller = caller;
            let _ = helper.serve(stream);
        });
    }
    Ok(())
}

/// For tests: the folder of this test process's own among Windows' temporary files (`glance-tests`, in it the
/// process's number, beside Glance's own tests'), where whatever a test writes goes (see `test_path`). Begun as it is
/// first asked for: the folders there of test processes that have ended let go of, and its own emptied (of a process
/// of the same number before).
#[cfg(test)]
pub fn test_folder() -> std::path::PathBuf {
    static BEGUN: std::sync::Once = std::sync::Once::new();
    let tests = std::env::temp_dir().join("glance-tests");
    let own = tests.join(std::process::id().to_string());
    static HELD: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    BEGUN.call_once(|| {
        // (Each taken out of the way whole before it goes, by a name of this process's: one a process now numbered so
        // holds is not, its file held open, and one left so by a process that ended as it went goes as well.)
        for entry in std::fs::read_dir(&tests).into_iter().flatten().flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
            if name.starts_with("gone-") {
                let _ = std::fs::remove_dir_all(entry.path());
                continue;
            }
            if !name.parse::<u32>().is_ok_and(|process| process != std::process::id() && process_ended(process)) {
                continue;
            }
            let gone = tests.join(format!("gone-{name}-{}", std::process::id()));
            if std::fs::rename(entry.path(), &gone).is_ok() {
                let _ = std::fs::remove_dir_all(&gone);
            }
        }
        let _ = std::fs::remove_dir_all(&own);
        std::fs::create_dir_all(&own).expect("the test process's own folder");
        let _ = HELD.set(held_open(&own.join("held")));
    });
    std::fs::create_dir_all(&own).expect("the test process's own folder");
    own
}

/// For tests: the file `path` opened, none other to write it, move it or take it away while it is (nor its folder).
#[cfg(test)]
fn held_open(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    /// FILE_SHARE_READ.
    const READ_ALONE: u32 = 0x1;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(READ_ALONE).open(path).expect("the test process's own folder held")
}

/// For tests: `name` in this test process's own folder (see `test_folder`).
#[cfg(test)]
pub fn test_path(name: &str) -> std::path::PathBuf {
    test_folder().join(name)
}

/// For tests: whether the process numbered `process` has ended (or there is none so numbered). One Windows refuses to
/// open runs.
#[cfg(test)]
fn process_ended(process: u32) -> bool {
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    /// STILL_ACTIVE.
    const RUNNING: u32 = 259;
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) } {
        Ok(opened) => {
            let mut code = 0u32;
            let read = unsafe { GetExitCodeProcess(opened, &mut code) };
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(opened) };
            read.is_ok() && code != RUNNING
        }
        Err(error) => error.code() == windows::Win32::Foundation::E_INVALIDARG,
    }
}

#[cfg(test)]
mod tests {
    /// A helper of `config`, as `main` makes one (nothing started with it).
    fn helper(config: super::Config) -> std::sync::Arc<super::Helper> {
        use std::sync::Mutex;
        std::sync::Arc::new(super::Helper { light: Mutex::new(config.light.clone()), colours: Mutex::new(None), keys: Mutex::new(None), phones: Mutex::new((None, Vec::new())), config, state: Mutex::default(), lighting: Mutex::new(()), lights_asked: Default::default(), stale: std::sync::atomic::AtomicBool::new(false), nighting: Mutex::new(()), session: "s".into(), callers: Mutex::default(), across: None })
    }

    /// What `helper` answers `request`, sent to it over the loopback as it came.
    fn answered(helper: &std::sync::Arc<super::Helper>, request: &[u8]) -> Vec<u8> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut asking = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (served, _) = listener.accept().unwrap();
        let serving = helper.clone();
        let done = std::thread::spawn(move || serving.serve(served));
        asking.write_all(request).unwrap();
        let mut answer = Vec::new();
        asking.read_to_end(&mut answer).unwrap();
        done.join().unwrap().unwrap();
        answer
    }

    /// A paired phone's app is told this PC's room and the certificate it presents across networks, sealed by the key
    /// it is paired by. A phone's browser, a pairing not yet taken and anyone else are told nothing.
    #[test]
    fn a_phones_app_is_told_the_room_sealed() {
        let folder = crate::test_path("meet-told");
        let own = super::nearby::tls::Own::in_folder(&folder).unwrap();
        let across = super::nearby::across::Across::in_folder(&folder, own.identity());
        let (app, web, offered) = ("11".repeat(32), "22".repeat(32), "33".repeat(32));
        let phones = vec![
            super::Phone { key: app.clone(), device: Some("app".into()), ..Default::default() },
            super::Phone { key: web.clone(), device: Some("web".into()), web: true, ..Default::default() },
            super::Phone { key: offered.clone(), offered_till: Some(u64::MAX), ..Default::default() },
        ];
        let sealed = super::sealed_meet(&across, &phones, &app).expect("told to the app");
        let bytes: Vec<u8> = (0..sealed.len()).step_by(2).map(|at| u8::from_str_radix(&sealed[at..at + 2], 16).unwrap()).collect();
        let opened = super::seal::open(&super::sealing(&app).unwrap(), &bytes).expect("sealed by its key");
        let said: serde_json::Value = serde_json::from_slice(&opened).unwrap();
        assert_eq!(said["room"], across.room.room);
        assert_eq!(said["key"], across.room.key);
        assert_eq!(said["fingerprint"], own.fingerprint);
        assert!(super::seal::open(&super::sealing(&web).unwrap(), &bytes).is_none_or(|other| other != opened));
        for key in [&web, &offered, &"44".repeat(32), &String::new()] {
            assert_eq!(super::sealed_meet(&across, &phones, key), None, "{key}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The night key's answer is HTTP as any other: its head's lines ended by CR LF, then a blank line, then the body.
    #[test]
    fn the_night_key_is_answered_in_http() {
        let mut config = super::Config::default();
        config.remote = false;
        let helper = helper(config);
        let answer = answered(&helper, b"POST /v1/night/key HTTP/1.1\r\nX-Glance-Key: 00\r\nContent-Length: 11\r\n\r\n{\"on\":true}");
        let answer = String::from_utf8(answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").expect("a head, a blank line, a body");
        assert!(head.starts_with("HTTP/1.1 403 Error\r\n"), "{head:?}");
        assert!(!head.replace("\r\n", "").contains('\n'), "{head:?}");
        assert_eq!(body, r#"{"error":"the remote is off"}"#);
    }

    /// A piece of a file whose head proves it no paired page's is given no longer to come than any request: answered
    /// as refused once that time is up, not after the minute a page's piece is given.
    #[test]
    fn an_unpaired_piece_holds_no_room_for_long() {
        use std::io::{Read, Write};
        let helper = helper(super::Config::default());
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut asking = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (served, _) = listener.accept().unwrap();
        let began = std::time::Instant::now();
        let serving = std::thread::spawn(move || helper.serve(served));
        asking.write_all(b"POST /v1/send/piece?s=x&f=0&at=0 HTTP/1.1\r\nX-Glance-Body: 00\r\nContent-Length: 524288\r\n\r\nslow").unwrap();
        let ended = serving.join().unwrap();
        assert!(began.elapsed() < super::ARRIVING + std::time::Duration::from_secs(2), "{:?}", began.elapsed());
        assert_eq!(ended.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        let mut answer = Vec::new();
        let _ = asking.read_to_end(&mut answer);
        assert!(answer.is_empty(), "{}", String::from_utf8_lossy(&answer));
    }

    /// OpenRGB run by the sensors starts with this helper: that it has its lights dark, or none yet, is not how they
    /// are to be. One running as this helper starts otherwise is the user's, and says how they are.
    #[test]
    fn lights_at_start_are_as_last_set_when_the_sensors_run_openrgb() {
        assert_eq!(super::lit_at_start(true, Some(true), || Some(false)), Some(true));
        assert_eq!(super::lit_at_start(true, None, || Some(false)), Some(false));
        assert_eq!(super::lit_at_start(false, Some(true), || Some(false)), Some(false));
        assert_eq!(super::lit_at_start(false, Some(true), || None), Some(true));
    }

    /// Lights there only where something would take them: OpenRGB with no devices (as it last set them) is none,
    /// not yet asked, it may have some.
    #[test]
    fn lights_there_only_where_something_takes_them() {
        assert!(!super::lights_there(false, false, true, Some(0)));
        assert!(super::lights_there(false, false, true, Some(2)));
        assert!(super::lights_there(false, false, true, None));
        assert!(super::lights_there(true, false, true, Some(0)));
        assert!(super::lights_there(false, true, false, None));
        assert!(!super::lights_there(false, false, false, None));
    }

    /// Lights taken by none of what sets them are not set: the phone is told, not shown them as changed.
    #[test]
    fn lights_taken_by_none_are_not_set() {
        assert!(super::lights_taken(true, false, false, Ok(0)).is_err());
        assert!(super::lights_taken(true, false, false, Ok(3)).is_ok());
        assert!(super::lights_taken(false, true, false, Ok(0)).is_ok());
        assert!(super::lights_taken(true, false, true, Err("no server".into())).is_ok());
        assert_eq!(super::lights_taken(true, false, false, Err("no server".into())), Err("no server".into()));
    }

    #[test]
    fn text_goes_through_a_link_and_back() {
        for text in ["DESKTOP-7K2QM", "书房 的电脑", "SM-F971U1", "100%"] {
            assert_eq!(super::unescaped(&super::escaped(text)), text);
        }
        assert_eq!(super::escaped("a b"), "a%20b");
        // What is no number stays as it is.
        assert_eq!(super::unescaped("%zz%4"), "%zz%4");
    }

    /// The pairing link opens the page at the address chosen (an IPv6 one in brackets), and carries the others after
    /// the `#`, as few as the code is to hold, the link's own not among them.
    #[test]
    fn the_pairing_link_carries_the_other_addresses() {
        let v6: std::net::IpAddr = "2601:40f:4401:1d9e::5b68".parse().unwrap();
        let v4: std::net::IpAddr = "10.0.0.19".parse().unwrap();
        let more: Vec<std::net::IpAddr> = ["192.168.56.1", "172.20.0.1", "10.1.2.3"].iter().map(|text| text.parse().unwrap()).collect();
        let all = [vec![v6, v4], more].concat();
        let by_v4 = super::pairing_link(v4, 47631, "ab", "书房", &all);
        assert_eq!(by_v4, "http://10.0.0.19:47631/#k=ab&n=%E4%B9%A6%E6%88%BF&a=2601:40f:4401:1d9e::5b68,192.168.56.1,172.20.0.1");
        let by_v6 = super::pairing_link(v6, 47631, "ab", "PC", &[v6, v4]);
        assert_eq!(by_v6, "http://[2601:40f:4401:1d9e::5b68]:47631/#k=ab&n=PC&a=10.0.0.19");
        assert_eq!(super::pairing_link(v4, 47631, "ab", "PC", &[v4]), "http://10.0.0.19:47631/#k=ab&n=PC");
    }

    #[test]
    fn the_heat_goes_from_blue_to_red() {
        assert_eq!(super::heat(20), "0080FF");
        assert_eq!(super::heat(40), "0080FF");
        assert_eq!(super::heat(85), "FF0000");
        assert_eq!(super::heat(120), "FF0000");
        // About half way: green.
        assert_eq!(super::heat(62), "36FF00");
    }
}
