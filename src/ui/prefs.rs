//! What the panel shows and how: the settings window stores these as the
//! settings' `view`, in the shape its page uses.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Prefs {
    /// The readings' modules, in their order, each on or off with its items.
    pub modules: Vec<ModuleEntry>,
    /// The workbench's, as the readings' are (the time and what plays in it are its own, apart from the readings').
    pub workbench: Vec<ModuleEntry>,
    /// The AI component's: what was spent today, then each source (see `AI`).
    pub ai: Vec<ModuleEntry>,
    /// The switches each module's items had before they were the modules'
    /// own (up to 0.1.7): read once, to carry the choices over, and not
    /// written again.
    #[serde(skip_serializing)]
    cpu: Option<CpuPrefs>,
    #[serde(skip_serializing)]
    gpu: Option<GpuPrefs>,
    #[serde(skip_serializing)]
    memory: Option<MemoryPrefs>,
    #[serde(skip_serializing)]
    disk: Option<DiskPrefs>,
    pub network: NetworkPrefs,
    pub processes: ProcessPrefs,
    pub music: MusicPrefs,
    pub devices: DevicesPrefs,
    pub calendar: CalendarPrefs,
    #[serde(rename = "chartSeconds")]
    pub chart_seconds: f64,
    #[serde(rename = "hotTemp")]
    pub hot_temp: f32,
    /// The AI component's limits told by how much of each is left, not used: its figures, its bars and its rings.
    #[serde(rename = "aiLeft")]
    pub ai_left: bool,
    pub theme: ThemePref,
    pub language: LanguagePref,
    /// The names the user gave the board's sensors, each by its board and its sensor (see `sensor_key`): what the
    /// board's wiring is not known to name, or names otherwise than the user sees it.
    #[serde(rename = "sensorNames", skip_serializing_if = "BTreeMap::is_empty")]
    pub sensor_names: BTreeMap<String, String>,
    /// The AI component laid out across, its sources side by side, as a panel opened from a top edge shows it (see
    /// `ai::together`): the panel's own, never kept.
    #[serde(skip)]
    pub across: bool,
}

/// The most a sensor's name given by the user holds (characters).
pub const SENSOR_NAME_MOST: usize = 24;

/// What the name given to sensor `sensor` of `group` ("temps" or "fans") on the board `board` is kept under: another
/// board's sensor of the same number is another.
fn sensor_key(board: &str, group: &str, sensor: &str) -> String {
    format!("{board}/{group}:{sensor}")
}

/// The load (percent) past which a reading is marked as high: its figure in the signal colour, its chart's line drawn.
pub const HOT_LOAD: f32 = 85.0;

#[derive(Clone, PartialEq, Debug, Hash, Deserialize, Serialize)]
pub struct ModuleEntry {
    pub id: String,
    pub on: bool,
    /// Each of its items switched from what it is by default, by name (see
    /// `items`). Kept while the module is off, and in force again with it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, bool>,
}

/// One thing a module's lane can show, which its own switch turns on and
/// off: its name in the settings file, and whether it is on by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub on: bool,
    /// On by default where the interface is in Chinese only (the lunar calendar, China's holidays): read by
    /// `by_language`, its choice always kept as made (its default is the language's).
    pub chinese: bool,
}

const fn item(name: &'static str, on: bool) -> Item {
    Item { name, on, chinese: false }
}

/// An item on by default where the interface is in Chinese, else off (see `Item::chinese`).
const fn chinese_item(name: &'static str) -> Item {
    Item { name, on: false, chinese: true }
}


// The items of each kind of module, in the order the settings list them.
/// (The CPU's fans: of the board's, as its group, "fans:cpu_fan"; see `CPU_FAN`.)
const CPU: [Item; 7] = [item("chart", true), item("temp", true), item("clock", true), item("power", true), item("fans", true), item("ccds", true), item("threads", true)];
/// The fan the CPU's lane shows by default, of the board's (as the board's chip and a laptop's firmware name the
/// CPU's).
pub const CPU_FAN: &str = "cpu_fan";
const GPU: [Item; 10] = [
    item("chart", true),
    item("temp", true),
    item("hotspot", true),
    item("memtemp", true),
    item("vram", true),
    item("clock", true),
    item("power", true),
    item("fan", true),
    item("shared", true),
    item("engines", false),
];
const MEMORY: [Item; 5] = [item("chart", true), item("speed", true), item("dimms", true), item("committed", false), item("cached", false)];
/// (Its latency and loss off till asked for: they send echoes out, see `latency`.)
const NETWORK: [Item; 9] = [
    item("chart", true),
    item("adapter", false),
    item("wifi", false),
    item("address", false),
    item("gateway", false),
    item("link", false),
    item("totals", false),
    item("latency", false),
    item("loss", false),
];
const DISK: [Item; 4] = [item("chart", true), item("drives", true), item("rates", true), item("active", false)];
const BOARD: [Item; 2] = [item("temps", true), item("fans", true)];
/// Each drive the machine has, by its letter ("volumes:C:"), as the group.
const STORAGE: [Item; 1] = [item("volumes", true)];
const BATTERY: [Item; 3] = [item("chart", true), item("power", true), item("health", true)];
const WSL: [Item; 4] = [item("chart", true), item("memory", true), item("gpu", true), item("distros", true)];
/// The wireless devices': a notification as one runs low (see `devices`), off till asked for.
const DEVICES: [Item; 1] = [item("notice", false)];
/// (The lunar date's as the language has it: see `lunar`. The weather beside the clock, its temperatures in °F or not:
/// see `weather`.)
const TIME: [Item; 6] = [chinese_item("lunar"), item("sound", true), item("media", true), item("lyrics", false), item("weather", true), item("fahrenheit", false)];
/// What plays, as the music widgets show it (see `music::Shows`): the translation under the line sung now, else the
/// next line; the cover, what plays, the lines round the one sung now, the spectrum, the controls kept showing. (What
/// they are drawn on is a choice of its own: see `MusicGround`.)
const LYRICS: [Item; 5] = [item("translation", true), item("cover", true), item("title", true), item("spectrum", true), item("controls", false)];
/// An AI source's: its share of each model, its sessions.
const AI_ITEMS: [Item; 2] = [item("models", true), item("sessions", true)];
/// The station: what was copied lately under what is on it.
const STATION: [Item; 0] = [];
/// The calendar's: the lunar day in each cell, China's holidays marked (休, 班), the to-dos due on a day among its
/// events.
const CALENDAR: [Item; 3] = [chinese_item("lunar"), chinese_item("holidays"), item("todos", true)];
const SYSTEM: [Item; 4] = [item("uptime", true), item("processes", true), item("threads", true), item("handles", true)];
const GAME: [Item; 9] = [
    item("chart", true),
    item("frametimes", true),
    item("low", true),
    item("longest", true),
    item("usage", true),
    item("memory", true),
    item("limit", true),
    item("time", true),
    item("mic", true),
];

/// Whether the lyrics are offered in the settings (their module, as Music,
/// and the line the time module shows). A player that says no position
/// (NetEase's own, without its plugin) has the rest of Music, and is told why
/// it has no lyrics.
pub const LYRICS_OFFERED: bool = true;

/// Whether module `module` is offered in the settings (see `LYRICS_OFFERED`).
pub fn offered(module: &str) -> bool {
    LYRICS_OFFERED || module != "lyrics"
}

/// The items of module `module` ("cpu", "gpu:1", …), in the order the
/// settings list them.
pub fn items(module: &str) -> &'static [Item] {
    // (What every AI source spent today is a figure alone, and a provider read by its key alone tells no models or
    // sessions.)
    if module.starts_with("ai:") && !AI_RECORDED.contains(&module) {
        return &[];
    }
    match module.split(':').next().unwrap_or(module) {
        "cpu" => &CPU,
        "gpu" => &GPU,
        "memory" => &MEMORY,
        "network" => &NETWORK,
        "disk" => &DISK,
        "board" => &BOARD,
        "storage" => &STORAGE,
        "battery" => &BATTERY,
        "system" => &SYSTEM,
        "time" => &TIME,
        "calendar" => &CALENDAR,
        "station" => &STATION,
        "lyrics" => &LYRICS,
        "wsl" => &WSL,
        "devices" => &DEVICES,
        "game" => &GAME,
        "ai" => &AI_ITEMS,
        _ => &[],
    }
}

// The switches before 0.1.8, as they were stored.
#[derive(Clone, Deserialize)]
#[serde(default)]
struct CpuPrefs {
    threads: bool,
    clock: bool,
}

#[derive(Clone, Deserialize)]
#[serde(default)]
struct GpuPrefs {
    memory: bool,
    sensors: bool,
    engines: bool,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct MemoryPrefs {
    details: bool,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct DiskPrefs {
    active: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct NetworkPrefs {
    pub bits: bool,
    /// Where its latency is measured to (see `latency`); none: as the language has it (see `ping_to`).
    pub ping: Option<PingTarget>,
    /// Before 0.1.8: the adapter, address, link and totals together.
    #[serde(skip_serializing)]
    details: Option<bool>,
}

/// Where the network's latency is measured to: the router the way out goes through, or a public resolver (Alibaba's,
/// Tencent's, Cloudflare's).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PingTarget {
    Gateway,
    Alibaba,
    Tencent,
    Cloudflare,
}

impl PingTarget {
    /// As the settings list them.
    pub const ALL: [PingTarget; 4] = [PingTarget::Gateway, PingTarget::Alibaba, PingTarget::Tencent, PingTarget::Cloudflare];
}

impl NetworkPrefs {
    /// Where its latency is measured to: as chosen, else a resolver near those who read `lang` (Alibaba's for Chinese,
    /// Cloudflare's otherwise).
    pub fn ping_to(&self, lang: crate::ui::text::Lang) -> PingTarget {
        self.ping.unwrap_or(if lang == crate::ui::text::Lang::Zh { PingTarget::Alibaba } else { PingTarget::Cloudflare })
    }
}

/// What the music widgets, and the panel showing what plays, are drawn on: the cover blurred (their own look), the
/// skin's ground (as every other widget is), or none (their words edged, on whatever is behind).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MusicGround {
    #[default]
    Cover,
    Skin,
    Clear,
}

impl MusicGround {
    /// As the settings list them.
    pub const ALL: [MusicGround; 3] = [MusicGround::Cover, MusicGround::Skin, MusicGround::Clear];
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MusicPrefs {
    pub ground: MusicGround,
}

/// The calendar's: whether its weeks start on Sunday (else on Monday), in its lane, its widgets and the picker of a time,
/// and the countries whose holidays it shows, where chosen (see `ui::calendar::holidays`).
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct CalendarPrefs {
    pub sunday_first: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holidays: Option<Holidays>,
}

/// The countries whose holidays the calendar shows: China's arrangement (days off and the work days in their place),
/// the United States' federal holidays.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Holidays {
    pub china: bool,
    pub us: bool,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct DevicesPrefs {
    pub form: DevicesForm,
}

/// How the wireless devices' lane shows them: a row for each (its ring, its name, its charge), or their rings alone in
/// a row where they fit so (four at most, no two alike: see `view::rings_alone`).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DevicesForm {
    #[default]
    Rows,
    Rings,
}

impl DevicesForm {
    /// As the settings list them.
    pub const ALL: [DevicesForm; 2] = [DevicesForm::Rings, DevicesForm::Rows];
}

/// What the music widgets are drawn on, as the stored settings say: as chosen; never chosen, none where the lyrics'
/// switch for no ground (up to 0.4.2) was on, else the cover.
pub fn music_ground(stored: &serde_json::Value) -> MusicGround {
    match serde_json::from_value(stored["music"]["ground"].clone()) {
        Ok(ground) => ground,
        Err(_) if item_on(stored, "lyrics", "clear") => MusicGround::Clear,
        Err(_) => MusicGround::Cover,
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ProcessPrefs {
    pub count: usize,
    pub sort: ProcessSort,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcessSort {
    #[default]
    Cpu,
    Memory,
    Io,
    Gpu,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
    Backdrop,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePref {
    #[default]
    System,
    Zh,
    En,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            modules: Vec::new(),
            workbench: Vec::new(),
            ai: Vec::new(),
            cpu: None,
            gpu: None,
            memory: None,
            disk: None,
            network: NetworkPrefs::default(),
            processes: ProcessPrefs::default(),
            music: MusicPrefs::default(),
            devices: DevicesPrefs::default(),
            calendar: CalendarPrefs::default(),
            chart_seconds: 60.0,
            hot_temp: 85.0,
            ai_left: false,
            theme: ThemePref::System,
            language: LanguagePref::System,
            sensor_names: BTreeMap::new(),
            across: false,
        }
    }
}

impl Default for CpuPrefs {
    fn default() -> Self {
        CpuPrefs { threads: true, clock: true }
    }
}

impl Default for GpuPrefs {
    fn default() -> Self {
        GpuPrefs { memory: true, sensors: true, engines: false }
    }
}

impl Default for ProcessPrefs {
    fn default() -> Self {
        ProcessPrefs { count: 5, sort: ProcessSort::Cpu }
    }
}

/// The workbench's modules, in default order (each on until chosen otherwise).
pub const WORKBENCH: [&str; 7] = ["search", "time", "station", "notes", "calendar", "todo", "apps"];

/// The AI component's modules, in default order: what all its sources spent today, then each source's lane (Claude
/// Code's, Codex's: ChatGPT's, Qwen Code's, WorkBuddy's), then each provider's whose account is read by the user's key.
pub const AI: [&str; 15] = ["ai:today", "ai:claude", "ai:codex", "ai:qwen", "ai:workbuddy", "ai:deepseek", "ai:kimi", "ai:moonshot", "ai:glm", "ai:minimax", "ai:volcengine", "ai:openrouter", "ai:google", "ai:grok", "ai:cursor"];
/// Those of them that were on until chosen otherwise before each was turned on only as it is found here (see
/// `App::follow_ai_found`): kept on in preferences from then (see `ai_as_before`).
const AI_ON_BEFORE: [&str; 3] = ["ai:today", "ai:claude", "ai:codex"];
/// The sum of what the AI sources spent today: shown with the first of them found.
pub const AI_TODAY: &str = "ai:today";
/// The sources whose own records on this PC tell what they spent, by model and by session.
const AI_RECORDED: [&str; 7] = ["ai:claude", "ai:codex", "ai:qwen", "ai:workbuddy", "ai:kimi", "ai:glm", "ai:minimax"];

/// Whether module `id` among `entries` shows its item `name` (whether or not the module itself is on).
pub fn shows_in(entries: &[ModuleEntry], id: &str, name: &str) -> bool {
    let chosen = entries.iter().find(|entry| entry.id == id).and_then(|entry| entry.items.get(name).copied());
    chosen.unwrap_or_else(|| shows_by_default(entries, id, name))
}

/// Whether module `id` among `entries` shows item `name` unless it is switched: as the module's items are by default;
/// one of a group the machine names ("temps:CPU", a board's sensor), as the group is; of the board's fans, the CPU's
/// shows its own (see `CPU_FAN`).
fn shows_by_default(entries: &[ModuleEntry], id: &str, name: &str) -> bool {
    match name.split_once(':') {
        Some(("fans", fan)) if id == "cpu" => fan == CPU_FAN && shows_in(entries, id, "fans"),
        Some((group, _)) => shows_in(entries, id, group),
        None => items(id).iter().find(|item| item.name == name).is_some_and(|item| item.on),
    }
}

/// Whether the time among `entries` tells the lunar date, shown in `lang`: as it was switched, else in Chinese.
pub fn lunar(entries: &[ModuleEntry], lang: super::text::Lang) -> bool {
    by_language(entries, "time", "lunar", lang)
}

/// Whether module `id` among `entries` shows item `name`, the interface in `lang`: as it was switched, else as it is by
/// default (one on in Chinese only, see `Item::chinese`, as the language is).
pub fn by_language(entries: &[ModuleEntry], id: &str, name: &str, lang: super::text::Lang) -> bool {
    let chinese = items(id).iter().any(|item| item.name == name && item.chinese);
    let chosen = entries.iter().find(|entry| entry.id == id).and_then(|entry| entry.items.get(name).copied());
    match chosen {
        Some(on) => on,
        None if chinese => lang == super::text::Lang::Zh,
        None => shows_in(entries, id, name),
    }
}

/// Whether item `name` of module `id` is on by default in Chinese only (see `Item::chinese`).
pub fn chinese(id: &str, name: &str) -> bool {
    items(id).iter().any(|item| item.name == name && item.chinese)
}

/// Turns module `id`'s item `name` among `entries` on or off.
pub fn set_item_in(entries: &mut [ModuleEntry], id: &str, name: &str, on: bool) {
    let default = shows_by_default(entries, id, name);
    if let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) {
        // Only what differs from the default is kept (one on in Chinese only, always: its default is the language's).
        if on == default && !chinese(id, name) {
            entry.items.remove(name);
        } else {
            entry.items.insert(name.to_string(), on);
        }
    }
}

/// Modules made but not offered yet: not among a machine's (see `Controller::known_modules`), so neither listed in the
/// settings nor drawn, and what they show not read.
pub const HELD_BACK: [&str; 1] = ["ports"];

/// Modules off until chosen.
const DEFAULT_OFF: [&str; 6] = ["system", "time", "lyrics", "wsl", "docker", "ports"];

/// Whether module `id` is on in the stored preferences `stored` (as kept,
/// before they are resolved: off unless listed on).
pub fn module_on(stored: &serde_json::Value, id: &str) -> bool {
    module_on_in(stored, "modules", id)
}

/// Whether the readings' module `id` is shown by the stored preferences `stored`: as switched there, else (a module
/// newer than they are) as modules are by default.
pub fn module_shown(stored: &serde_json::Value, id: &str) -> bool {
    let entry = stored["modules"].as_array().and_then(|modules| modules.iter().find(|entry| entry["id"] == id));
    entry.map_or(!DEFAULT_OFF.contains(&id), |entry| entry["on"] == true)
}

/// As `module_on`, in the stored list `list` ("modules", the readings'; "workbench", the workbench's, and "ai", the
/// AI component's, each of their modules on unless listed off).
/// `prefs` as they are kept, over the preferences `held` they were resolved from: the modules of what is not on this
/// machine now (a GPU taken out, an external one unplugged) kept as they were, each after the one it followed. (Left
/// out, as `resolve` leaves them out of what is shown, a change of any preference lost their switches and their
/// place, and they came back as new.) What earlier versions kept, carried over into `prefs`, is not written again.
pub fn kept(prefs: &Prefs, held: &serde_json::Value) -> serde_json::Value {
    let mut kept = serde_json::to_value(prefs).unwrap();
    for list in ["modules", "workbench", "ai"] {
        let (Some(held), Some(now)) = (held[list].as_array(), kept[list].as_array_mut()) else { continue };
        let id = |entry: &serde_json::Value| entry["id"].as_str().map(str::to_string);
        // Where the next one away goes: after the one held before it, as it is now.
        let mut at = 0;
        for entry in held {
            let Some(this) = id(entry) else { continue };
            match now.iter().position(|shown| id(shown).as_deref() == Some(this.as_str())) {
                Some(shown) => at = shown + 1,
                None => {
                    now.insert(at, entry.clone());
                    at += 1;
                }
            }
        }
    }
    kept
}

pub fn module_on_in(stored: &serde_json::Value, list: &str, id: &str) -> bool {
    let entry = stored[list].as_array().and_then(|modules| modules.iter().find(|entry| entry["id"] == id));
    match entry {
        Some(entry) => entry["on"] == true,
        None => list == "workbench" && WORKBENCH.contains(&id),
    }
}

/// The stored preferences `stored` as they were read before the AI sources were each turned on only as they are found
/// here: where they say nothing of the AI component's lanes, those that were on then said on (see `AI_ON_BEFORE`), that
/// they stay as they showed.
pub fn ai_as_before(stored: &serde_json::Value) -> serde_json::Value {
    if stored["ai"].is_array() {
        return stored.clone();
    }
    let mut kept = if stored.is_object() { stored.clone() } else { serde_json::json!({}) };
    kept["ai"] = AI.iter().map(|id| serde_json::json!({"id": id, "on": AI_ON_BEFORE.contains(id)})).collect();
    kept
}

/// The AI component's lanes found here, of `found` (the sources' lanes whose records or keys are here): those, the sum
/// of what they spent today with them where there is one.
pub fn ai_found<'a>(found: &[&'a str]) -> Vec<&'a str> {
    let mut lanes: Vec<&str> = found.iter().copied().filter(|lane| *lane != AI_TODAY).collect();
    if !lanes.is_empty() {
        lanes.insert(0, AI_TODAY);
    }
    lanes
}

/// Whether the lanes turned on as their sources were first found here, `first` (see `App::follow_ai_found`), have
/// Claude's limits read through Claude Code's status line put in (see `ai::statusline::follow`): as switching it on by
/// hand does, where Claude's lane is among them.
pub fn connects_limits(first: &[String]) -> bool {
    first.iter().any(|lane| lane == crate::ai::statusline::SOURCE)
}

/// Whether module `id` shows item `name` in the stored preferences `stored`: as switched there, else as it is
/// by default.
pub fn item_on(stored: &serde_json::Value, id: &str, name: &str) -> bool {
    item_on_in(stored, "modules", id, name)
}

/// As `item_on`, in the stored list `list` (see `module_on_in`).
pub fn item_on_in(stored: &serde_json::Value, list: &str, id: &str, name: &str) -> bool {
    let switched = stored[list].as_array().and_then(|modules| modules.iter().find(|entry| entry["id"] == id)).and_then(|entry| entry["items"][name].as_bool());
    switched.unwrap_or_else(|| items(id).iter().find(|item| item.name == name).is_some_and(|item| item.on))
}

/// `entries` matched to this machine's modules (`known`, in default order):
/// modules it no longer has are dropped, new ones put where the default
/// order puts them (before the first module listed after them there), on
/// as `on` says.
fn fit(entries: &mut Vec<ModuleEntry>, known: &[String], on: impl Fn(&str) -> bool) {
    entries.retain(|entry| known.contains(&entry.id));
    for (index, id) in known.iter().enumerate() {
        if !entries.iter().any(|entry| &entry.id == id) {
            let at = known[index + 1..].iter().find_map(|next| entries.iter().position(|entry| &entry.id == next)).unwrap_or(entries.len());
            entries.insert(at, ModuleEntry { id: id.clone(), on: on(id), items: BTreeMap::new() });
        }
    }
}

impl Prefs {
    /// What of it a small layout draws from (which readings, their items,
    /// where they turn hot), hashed into `key`.
    pub fn hash_drawn(&self, key: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (&self.modules, self.across).hash(key);
        (self.hot_temp.to_bits(), self.chart_seconds.to_bits(), self.ai_left, self.devices.form, self.calendar.sunday_first).hash(key);
    }

    /// The same, the AI component laid out across or not (see `across`).
    pub fn laid_across(mut self, across: bool) -> Prefs {
        self.across = across;
        self
    }

    /// The stored preferences, completed with defaults, with the module list
    /// matched to this machine's modules (`known`, in default order):
    /// modules it no longer has are dropped, new ones appended.
    pub fn resolve(stored: &serde_json::Value, known: &[String]) -> Self {
        let mut prefs: Prefs = serde_json::from_value(stored.clone()).unwrap_or_default();
        // A hand-edited file may hold numbers the settings never offer.
        prefs.chart_seconds = prefs.chart_seconds.clamp(10.0, 300.0);
        prefs.hot_temp = prefs.hot_temp.clamp(1.0, 150.0);
        prefs.processes.count = prefs.processes.count.clamp(1, 30);
        prefs.music.ground = music_ground(stored);
        fit(&mut prefs.modules, known, |id| !DEFAULT_OFF.contains(&id));
        fit(&mut prefs.workbench, &WORKBENCH.map(String::from), |_| true);
        fit(&mut prefs.ai, &AI.map(String::from), |_| false);
        prefs.carry_over();
        prefs
    }

    /// As a panel showing `part` draws its lanes: the readings' modules (what plays not among them: it is a
    /// component of its own), the workbench's, or the AI component's.
    pub fn holding(mut self, part: crate::settings::Part) -> Prefs {
        use crate::settings::Part;
        match part {
            Part::Workbench => self.modules = std::mem::take(&mut self.workbench),
            Part::Ai => self.modules = std::mem::take(&mut self.ai),
            Part::Monitor | Part::Music => self.modules.retain(|module| module.id != "lyrics"),
        }
        self
    }

    /// Whether module `id` shows its item `name` (whether or not the module
    /// itself is on).
    pub fn shows(&self, id: &str, name: &str) -> bool {
        shows_in(&self.modules, id, name)
    }

    /// Turns module `id`'s item `name` on or off.
    pub fn set_item(&mut self, id: &str, name: &str, on: bool) {
        set_item_in(&mut self.modules, id, name, on);
    }

    /// What the board `board`'s sensor `sensor` of `group` ("temps" or "fans") is called: the name the user gave it,
    /// else by what it is wired to where the board is known, else by its number (see `view::board_sensor`).
    pub fn sensor_name(&self, board: &str, group: &str, sensor: &str, lang: super::text::Lang) -> String {
        self.given_name(board, group, sensor).map_or_else(|| super::view::board_sensor(sensor, group, lang), str::to_string)
    }

    /// The name the user gave the board `board`'s sensor `sensor` of `group`, if any.
    pub fn given_name(&self, board: &str, group: &str, sensor: &str) -> Option<&str> {
        self.sensor_names.get(&sensor_key(board, group, sensor)).map(String::as_str)
    }

    /// The board `board`'s sensor `sensor` of `group` named `name` by the user: its spaces at its ends left out, no
    /// longer than `SENSOR_NAME_MOST`; none (or only spaces), it is called as it was before it was named.
    pub fn name_sensor(&mut self, board: &str, group: &str, sensor: &str, name: &str) {
        let name: String = name.trim().chars().take(SENSOR_NAME_MOST).collect();
        let key = sensor_key(board, group, sensor);
        if name.trim().is_empty() {
            self.sensor_names.remove(&key);
        } else {
            self.sensor_names.insert(key, name.trim_end().to_string());
        }
    }

    /// The switches stored before 0.1.8 made the modules' items: the
    /// choices they held, for every module of their kind.
    fn carry_over(&mut self) {
        let (cpu, gpu, memory, disk, network) = (self.cpu.take(), self.gpu.take(), self.memory.take(), self.disk.take(), self.network.details.take());
        let mut carried: Vec<(&str, &str, bool)> = Vec::new();
        if let Some(cpu) = cpu {
            carried.extend([("cpu", "threads", cpu.threads), ("cpu", "clock", cpu.clock)]);
        }
        if let Some(gpu) = gpu {
            carried.push(("gpu", "vram", gpu.memory));
            carried.extend(["temp", "clock", "power", "fan", "shared"].map(|name| ("gpu", name, gpu.sensors)));
            carried.push(("gpu", "engines", gpu.engines));
        }
        if let Some(memory) = memory {
            carried.extend([("memory", "committed", memory.details), ("memory", "cached", memory.details)]);
        }
        if let Some(disk) = disk {
            carried.push(("disk", "active", disk.active));
        }
        if let Some(details) = network {
            carried.extend(["adapter", "address", "link", "totals"].map(|name| ("network", name, details)));
        }
        let ids: Vec<String> = self.modules.iter().map(|entry| entry.id.clone()).collect();
        for (kind, name, on) in carried {
            for id in ids.iter().filter(|id| id.split(':').next() == Some(kind)) {
                self.set_item(id, name, on);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The wireless devices' lane is on in preferences kept before it was (its lane shows only while one is connected),
    /// its notification off till asked for, each as switched once it is.
    #[test]
    fn devices_are_shown_and_not_told_of_till_switched() {
        let before = serde_json::json!({"modules": [{"id": "cpu", "on": true}]});
        assert!(module_shown(&before, "devices") && !item_on(&before, "devices", "notice"));
        assert!(!module_shown(&before, "wsl"));
        let switched = serde_json::json!({"modules": [{"id": "devices", "on": false, "items": {"notice": true}}]});
        assert!(!module_shown(&switched, "devices") && item_on(&switched, "devices", "notice"));
        let resolved = Prefs::resolve(&before, &["cpu".to_string(), "devices".to_string()]);
        assert!(resolved.modules.iter().any(|module| module.id == "devices" && module.on));
    }

    /// The latency is measured, unless chosen otherwise, to a resolver near those who read the language shown, and
    /// what is chosen is kept as it is named.
    #[test]
    fn the_latency_is_measured_to_where_it_was_chosen() {
        use super::{NetworkPrefs, PingTarget};
        use crate::ui::text::Lang;
        let unchosen = NetworkPrefs::default();
        assert_eq!((unchosen.ping_to(Lang::Zh), unchosen.ping_to(Lang::En)), (PingTarget::Alibaba, PingTarget::Cloudflare));
        let chosen = NetworkPrefs { ping: Some(PingTarget::Gateway), ..Default::default() };
        assert_eq!(chosen.ping_to(Lang::Zh), PingTarget::Gateway);
        let kept = serde_json::to_value(&chosen).unwrap();
        assert_eq!(kept["ping"], "gateway");
        assert_eq!(serde_json::from_value::<NetworkPrefs>(kept).unwrap().ping, Some(PingTarget::Gateway));
    }

    /// The time tells the lunar date in Chinese and not in English, unless it was switched: then as it was in either.
    #[test]
    fn the_lunar_date_is_told_in_chinese_unless_switched() {
        use super::{lunar, set_item_in, Prefs};
        use crate::ui::text::Lang;
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &["time".to_string()]);
        for list in [&mut prefs.modules, &mut prefs.workbench] {
            assert_eq!((lunar(list, Lang::Zh), lunar(list, Lang::En)), (true, false));
            for on in [false, true] {
                set_item_in(list, "time", "lunar", on);
                assert_eq!((lunar(list, Lang::Zh), lunar(list, Lang::En)), (on, on));
            }
        }
        // (Kept as it was switched before, through the file.)
        let stored = serde_json::json!({ "workbench": [{ "id": "time", "on": true, "items": { "lunar": false } }] });
        let kept = super::kept(&Prefs::resolve(&stored, &[]), &stored);
        assert!(!lunar(&Prefs::resolve(&kept, &[]).workbench, Lang::Zh));
    }

    /// A module of what is not here now is kept as it was, where it was, through a change of another preference.
    #[test]
    fn a_gpu_away_keeps_its_module() {
        let known: Vec<String> = ["cpu", "gpu:0", "memory"].map(String::from).to_vec();
        let held = serde_json::json!({ "modules": [
            { "id": "cpu", "on": true },
            { "id": "gpu:1", "on": false, "items": { "temp": false } },
            { "id": "gpu:0", "on": true },
            { "id": "memory", "on": true },
        ] });
        let mut prefs = super::Prefs::resolve(&held, &known);
        assert_eq!(prefs.modules.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["cpu", "gpu:0", "memory"]);
        prefs.processes.sort = super::ProcessSort::Memory;
        let kept = super::kept(&prefs, &held);
        let modules = kept["modules"].as_array().unwrap();
        assert_eq!(modules.iter().map(|entry| entry["id"].as_str().unwrap()).collect::<Vec<_>>(), ["cpu", "gpu:1", "gpu:0", "memory"]);
        assert_eq!(modules[1], held["modules"][1]);
        // Back: as it was.
        let known: Vec<String> = ["cpu", "gpu:0", "gpu:1", "memory"].map(String::from).to_vec();
        let back = super::Prefs::resolve(&kept, &known);
        assert!(!back.modules.iter().find(|entry| entry.id == "gpu:1").unwrap().on);
    }

    #[test]
    fn a_panel_shows_what_its_edge_holds() {
        use crate::settings::Part::{Monitor, Workbench};
        let known: Vec<String> = ["cpu", "memory", "lyrics", "time"].map(String::from).to_vec();
        let stored = serde_json::json!({ "modules": [{ "id": "cpu", "on": true }, { "id": "lyrics", "on": true }, { "id": "time", "on": false }] });
        let mut prefs = super::Prefs::resolve(&stored, &known);
        let on = |prefs: &super::Prefs| prefs.modules.iter().filter(|module| module.on).map(|module| module.id.clone()).collect::<Vec<_>>();
        // The readings without what plays, the workbench its search, time, station, notes, calendar, to-dos and quick
        // launch, on, on their own.
        assert_eq!(on(&prefs.clone().holding(Monitor)), ["cpu", "memory"]);
        assert_eq!(on(&prefs.clone().holding(Workbench)), ["search", "time", "station", "notes", "calendar", "todo", "apps"]);
        // Its items its own: the workbench's time switched, the readings' as it was.
        super::set_item_in(&mut prefs.workbench, "time", "lyrics", true);
        assert!(prefs.clone().holding(Workbench).shows("time", "lyrics"));
        assert!(!prefs.shows("time", "lyrics"));
    }

    use super::*;

    /// Where Glance begins, no AI source is on: each is turned on as it is found here (its records, or its key: see
    /// `App::follow_ai_found`), the sum of what they spent today with the first of them.
    #[test]
    fn no_ai_source_is_on_till_it_is_found() {
        let begun = Prefs::resolve(&serde_json::Value::Null, &known());
        assert!(begun.ai.iter().all(|lane| !lane.on), "{:?}", begun.ai);
        assert!(AI.iter().all(|lane| !module_on_in(&serde_json::Value::Null, "ai", lane)));
        // (Found: those found, and the sum with them; none found, none.)
        assert_eq!(ai_found(&["ai:codex", "ai:glm"]), vec![AI_TODAY, "ai:codex", "ai:glm"]);
        assert!(ai_found(&[]).is_empty());
        // (Preferences kept before: what showed then shows still, where they did not say; what they said, as said.)
        for before in [serde_json::Value::Null, serde_json::json!({"modules": [{"id": "cpu", "on": true}]})] {
            let kept = ai_as_before(&before);
            assert_eq!(kept["modules"], before["modules"]);
            let lanes = Prefs::resolve(&kept, &known()).ai;
            assert_eq!(lanes.iter().filter(|lane| lane.on).map(|lane| lane.id.as_str()).collect::<Vec<_>>(), vec!["ai:today", "ai:claude", "ai:codex"]);
        }
        let said = serde_json::json!({"ai": [{"id": "ai:claude", "on": false}]});
        assert_eq!(ai_as_before(&said), said);
        // (Claude's turned on as it is found: its limits read through Claude Code's status line, as switched on by hand.)
        assert!(connects_limits(&[AI_TODAY.to_string(), "ai:claude".to_string()]));
        assert!(!connects_limits(&[AI_TODAY.to_string(), "ai:codex".to_string()]) && !connects_limits(&[]));
    }

    fn known() -> Vec<String> {
        ["cpu", "gpu:0", "gpu:1", "memory", "network", "disk", "processes"].map(String::from).to_vec()
    }

    #[test]
    fn puts_a_new_module_where_the_default_order_has_it() {
        // Settings from before the game module, the user's own order.
        let stored = serde_json::json!({"modules": [{"id": "memory", "on": true}, {"id": "cpu", "on": true}, {"id": "disk", "on": false}]});
        let known: Vec<String> = ["game", "cpu", "memory", "disk", "storage"].map(String::from).to_vec();
        let prefs = Prefs::resolve(&stored, &known);
        let order: Vec<&str> = prefs.modules.iter().map(|entry| entry.id.as_str()).collect();
        // The game before the CPU, which follows it by default; the user's
        // order kept; storage, last by default, after the rest.
        assert_eq!(order, ["memory", "game", "cpu", "disk", "storage"]);
        assert!(!prefs.modules[3].on);
    }

    #[test]
    fn items_default_and_switch() {
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &known());
        assert!(prefs.shows("cpu", "clock"));
        assert!(!prefs.shows("gpu:1", "engines"));
        // Each GPU its own.
        prefs.set_item("gpu:0", "power", false);
        assert!(!prefs.shows("gpu:0", "power") && prefs.shows("gpu:1", "power"));
        // Back to the default: nothing kept.
        prefs.set_item("gpu:0", "power", true);
        assert!(prefs.modules.iter().all(|entry| entry.items.is_empty()));
    }

    #[test]
    fn carries_the_old_switches_over() {
        let stored = serde_json::json!({
            "modules": [{ "id": "cpu", "on": true }, { "id": "gpu:0", "on": true }, { "id": "network", "on": false }],
            "cpu": { "threads": false, "clock": true },
            "gpu": { "memory": true, "sensors": false, "engines": true },
            "network": { "bits": true, "details": true },
        });
        let prefs = Prefs::resolve(&stored, &known());
        assert!(!prefs.shows("cpu", "threads") && prefs.shows("cpu", "clock"));
        assert!(!prefs.shows("gpu:0", "temp") && !prefs.shows("gpu:0", "fan") && prefs.shows("gpu:0", "engines"));
        // A GPU not in the old list takes the old switches too.
        assert!(!prefs.shows("gpu:1", "power"));
        assert!(prefs.network.bits && prefs.shows("network", "address"));
        // Saved, the old fields are gone and the choices stay.
        let saved = serde_json::to_value(&prefs).unwrap();
        assert!(saved.get("cpu").is_none() && saved["network"].get("details").is_none());
        let again = Prefs::resolve(&saved, &known());
        assert!(!again.shows("cpu", "threads") && again.shows("network", "address") && again.shows("gpu:0", "engines"));
    }

    /// What the music widgets are drawn on: the cover, unless chosen otherwise; none, where the lyrics' switch for no
    /// ground was on before it was a choice of its own; and the choice kept as it is saved.
    #[test]
    fn the_music_ground_carries_the_clear_switch_over() {
        use super::{music_ground, MusicGround};
        assert_eq!(music_ground(&serde_json::json!({})), MusicGround::Cover);
        let clear = serde_json::json!({ "modules": [{ "id": "lyrics", "on": true, "items": { "clear": true } }] });
        assert_eq!(music_ground(&clear), MusicGround::Clear);
        let prefs = Prefs::resolve(&clear, &known());
        assert_eq!(prefs.music.ground, MusicGround::Clear);
        // Chosen since, the choice stands, the old switch still in the file or not.
        let mut chosen = serde_json::to_value(&prefs).unwrap();
        chosen["music"]["ground"] = "skin".into();
        assert_eq!(music_ground(&chosen), MusicGround::Skin);
        assert_eq!(Prefs::resolve(&chosen, &known()).music.ground, MusicGround::Skin);
        chosen["music"]["ground"] = "cover".into();
        assert_eq!(Prefs::resolve(&chosen, &known()).music.ground, MusicGround::Cover);
    }

    /// A board's sensor named by the user goes by that name on that board only (another board's sensor of the same
    /// number keeps its own), its spaces at the ends left out and cut to the most a name holds; named nothing (or only
    /// spaces), it goes by its board's name for it again; the names are kept with the settings, and none kept, none
    /// are written.
    #[test]
    fn a_sensor_named_goes_by_that_name_on_its_board_only() {
        use super::{Prefs, SENSOR_NAME_MOST};
        use crate::ui::text::Lang;
        let mut prefs = Prefs::default();
        assert_eq!(prefs.sensor_name("B760M", "fans", "2", Lang::En), "Fan 2");
        prefs.name_sensor("B760M", "fans", "2", "  Front intake  ");
        assert_eq!(prefs.sensor_name("B760M", "fans", "2", Lang::En), "Front intake");
        assert_eq!(prefs.sensor_name("B760M", "fans", "2", Lang::Zh), "Front intake");
        assert_eq!(prefs.sensor_name("X670E", "fans", "2", Lang::En), "Fan 2");
        assert_eq!(prefs.sensor_name("B760M", "temps", "2", Lang::En), "Sensor 2");
        let kept = serde_json::to_value(&prefs).unwrap();
        assert_eq!(kept["sensorNames"]["B760M/fans:2"], "Front intake");
        assert_eq!(Prefs::resolve(&kept, &[]).given_name("B760M", "fans", "2"), Some("Front intake"));
        prefs.name_sensor("B760M", "fans", "2", &"风".repeat(SENSOR_NAME_MOST + 5));
        assert_eq!(prefs.given_name("B760M", "fans", "2").unwrap().chars().count(), SENSOR_NAME_MOST);
        prefs.name_sensor("B760M", "fans", "2", "   ");
        assert_eq!(prefs.given_name("B760M", "fans", "2"), None);
        assert!(serde_json::to_value(&prefs).unwrap().get("sensorNames").is_none());
    }
}
