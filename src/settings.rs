use std::collections::BTreeMap;
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
#[cfg(windows)]
#[cfg(not(test))]
use windows::Win32::System::Com::CoTaskMemFree;
#[cfg(windows)]
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData};
#[cfg(all(windows, not(test)))]
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};

#[cfg(windows)]
const FILE: &str = "settings.json";

/// Whether Glance has saved settings in `dir` before.
#[cfg(windows)]
pub fn saved(dir: &Path) -> bool {
    dir.join(FILE).is_file()
}
/// Larger than this, a settings file is not one Glance wrote (it writes none larger: see `Settings::save`).
#[cfg(windows)]
const MOST: u64 = 16 << 20;
/// The settings file as it was, where it did not read whole (see `Settings::load`).
#[cfg(windows)]
pub const UNREAD: &str = "settings.unread.json";

/// The settings `text` holds, and the parts of it left out, by where they are (`widgets[1].layout`): none where it
/// reads whole. Where it does not, every part that does is kept (see `salvaged`).
fn read(text: &str) -> (Settings, Vec<String>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else { return (Settings::default(), vec!["all of it (not JSON)".to_string()]) };
    // What a file that does not say reads as, not the defaults of one not there: not saying is how settings from before
    // are known (see `carry_over`), in a file that does not read whole too.
    let unsaid = serde_json::from_value(serde_json::json!({})).unwrap_or_default();
    read_value(value, &unsaid)
}

/// The settings `value` holds, and the parts of it left out (see `salvaged`), each as `from` has it.
fn read_value(value: serde_json::Value, from: &Settings) -> (Settings, Vec<String>) {
    if usable(&value) {
        if let Ok(settings) = serde_json::from_value(value.clone()) {
            return (settings, Vec::new());
        }
    }
    salvaged(value, from)
}

/// Whether `value` is settings as Glance writes them: read, written again and read again alike (a number too large
/// to be one reads as infinite, and is written as none at all).
fn usable(value: &serde_json::Value) -> bool {
    serde_json::from_value::<Settings>(value.clone())
        .ok()
        .and_then(|settings| serde_json::to_value(&settings).ok())
        .is_some_and(|again| serde_json::from_value::<Settings>(again).is_ok())
}

/// Settings from `kept` that does not read whole: from `from` (the defaults, read from a file), each part of it put
/// in its place where the whole still reads; one that does not, an object or a list, its own parts one by one (a widget that does not read
/// leaves the others); a part that reads in no way, left as the defaults have it. Returns them, and the parts left
/// out, by where they are.
fn salvaged(kept: serde_json::Value, from: &Settings) -> (Settings, Vec<String>) {
    let mut whole = serde_json::to_value(from).unwrap_or(serde_json::Value::Null);
    let mut left_out = Vec::new();
    let serde_json::Value::Object(fields) = kept else { return (from.clone(), vec!["all of it (not an object)".to_string()]) };
    for (name, part) in fields {
        graft(&mut whole, &[Step::Key(name.clone())], &name, part, &mut left_out);
    }
    (serde_json::from_value(whole).unwrap_or_else(|_| from.clone()), left_out)
}

/// A step into a JSON value: a field of an object, or a place in a list.
#[derive(Clone)]
enum Step {
    Key(String),
    Place(usize),
}

/// `part` put at `path` in `whole` where `whole` still reads as settings (see `usable`); where it does not, an
/// object or a list, put there empty first and filled part by part (each that fits kept, the others left out and
/// named in `left_out` as the file has them: `shown`); else left out whole, `whole` as it was.
fn graft(whole: &mut serde_json::Value, path: &[Step], shown: &str, part: serde_json::Value, left_out: &mut Vec<String>) {
    let before = at(whole, path).cloned();
    *slot(whole, path) = part.clone();
    if usable(whole) {
        return;
    }
    let empty = match &part {
        serde_json::Value::Object(_) => Some(serde_json::Value::Object(serde_json::Map::new())),
        serde_json::Value::Array(_) => Some(serde_json::Value::Array(Vec::new())),
        _ => None,
    };
    // (An object starts from what the defaults have there, where they have one: its fields that do not read keep
    // theirs.)
    let start = match (&part, &before) {
        (serde_json::Value::Object(_), Some(serde_json::Value::Object(defaults))) => Some(serde_json::Value::Object(defaults.clone())),
        _ => empty,
    };
    if let Some(start) = start {
        *slot(whole, path) = start;
        if usable(whole) {
            match part {
                serde_json::Value::Object(fields) => {
                    for (name, inner) in fields {
                        let mut deeper = path.to_vec();
                        deeper.push(Step::Key(name.clone()));
                        graft(whole, &deeper, &format!("{shown}.{name}"), inner, left_out);
                    }
                }
                serde_json::Value::Array(items) => {
                    for (index, item) in items.into_iter().enumerate() {
                        let place = at(whole, path).and_then(serde_json::Value::as_array).map_or(0, Vec::len);
                        if let Some(serde_json::Value::Array(list)) = at_mut(whole, path) {
                            list.push(serde_json::Value::Null);
                        }
                        let mut deeper = path.to_vec();
                        deeper.push(Step::Place(place));
                        graft(whole, &deeper, &format!("{shown}[{index}]"), item, left_out);
                        // (One that does not fit is taken out again, not left as a hole.)
                        if at(whole, &deeper).is_some_and(serde_json::Value::is_null) {
                            if let Some(serde_json::Value::Array(list)) = at_mut(whole, path) {
                                list.pop();
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
    }
    left_out.push(shown.to_string());
    match before {
        Some(before) => *slot(whole, path) = before,
        None => remove(whole, path),
    }
}

/// The value at `path` in `whole`, if there is one.
fn at<'a>(whole: &'a serde_json::Value, path: &[Step]) -> Option<&'a serde_json::Value> {
    path.iter().try_fold(whole, |value, step| match step {
        Step::Key(name) => value.get(name),
        Step::Place(place) => value.get(*place),
    })
}

fn at_mut<'a>(whole: &'a mut serde_json::Value, path: &[Step]) -> Option<&'a mut serde_json::Value> {
    path.iter().try_fold(whole, |value, step| match step {
        Step::Key(name) => value.get_mut(name),
        Step::Place(place) => value.get_mut(*place),
    })
}

/// The place at `path` in `whole`, made where it is not there yet (its parent is: `graft` goes down from it).
fn slot<'a>(whole: &'a mut serde_json::Value, path: &[Step]) -> &'a mut serde_json::Value {
    let (last, parent) = path.split_last().expect("a path has a step");
    let parent = at_mut(whole, parent).expect("the parent is there");
    match last {
        Step::Key(name) => {
            if !parent.is_object() {
                *parent = serde_json::Value::Object(serde_json::Map::new());
            }
            parent.as_object_mut().unwrap().entry(name.clone()).or_insert(serde_json::Value::Null)
        }
        Step::Place(place) => &mut parent.as_array_mut().expect("a list")[*place],
    }
}

fn remove(whole: &mut serde_json::Value, path: &[Step]) {
    let Some((Step::Key(name), parent)) = path.split_last() else { return };
    if let Some(serde_json::Value::Object(fields)) = at_mut(whole, parent) {
        fields.remove(name);
    }
}


#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    #[default]
    Right,
    Top,
}

/// The edges a panel can open from, in the order they are gone through.
pub const EDGES: [Edge; 3] = [Edge::Left, Edge::Top, Edge::Right];

/// What an edge opens: a component, the panel it slides out.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// The PC's readings.
    Monitor,
    /// What the user has at hand: the time and what plays (the station, notes and quick launch to come).
    Workbench,
    /// What plays, its lyrics and its controls.
    Music,
    /// What AI tools have spent and what is left of their limits.
    Ai,
}

/// Every component there is, in the order the settings offer them.
pub const PARTS: [Part; 4] = [Part::Monitor, Part::Workbench, Part::Music, Part::Ai];

/// What an edge holding the AI component opens: its card (a panel of its lanes, as the readings'), or its dock (a
/// narrow strip down the edge, a ring for each source, across a top edge; each source's card beside it as the pointer
/// rests on its ring).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiForm {
    Card,
    #[default]
    Dock,
}

/// One edge of a screen and the component it opens.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Hold {
    pub edge: Edge,
    pub part: Part,
}

/// What the edges of one screen open: the screen by the name that stays its own (see `screens`).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ScreenHolds {
    pub screen: String,
    pub holds: Vec<Hold>,
}

/// What each screen edge opens: a screen's own where it was set apart, else as every screen not set apart does
/// (every screen alike, while `same`). An edge holding a component opens it where the pointer is pushed into it, and
/// where another screen lies against it (a seam), where the pointer rests there.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Places {
    pub same: bool,
    pub every: Vec<Hold>,
    pub screens: Vec<ScreenHolds>,
}

impl Default for Places {
    /// Every component on an edge of every screen, that each is found: the readings at the right edge (first, what a
    /// panel opened by hand shows: see `by_hand`), the workbench at the left, what plays at the top.
    fn default() -> Self {
        let every = vec![
            Hold { edge: Edge::Right, part: Part::Monitor },
            Hold { edge: Edge::Left, part: Part::Workbench },
            Hold { edge: Edge::Top, part: Part::Music },
        ];
        Places { same: true, every, screens: Vec::new() }
    }
}

impl Places {
    /// What the edges of the screen named `screen` open.
    pub fn holds(&self, screen: &str) -> &[Hold] {
        match self.screens.iter().find(|entry| !self.same && entry.screen == screen) {
            Some(entry) => &entry.holds,
            None => &self.every,
        }
    }

    /// What `edge` of the screen named `screen` opens (none: nothing).
    pub fn part(&self, screen: &str, edge: Edge) -> Option<Part> {
        self.holds(screen).iter().find(|hold| hold.edge == edge).map(|hold| hold.part)
    }

    /// The edges of the screen named `screen` that open a panel.
    pub fn lit(&self, screen: &str) -> Lit {
        Lit::of(&EDGES.into_iter().filter(|edge| self.part(screen, *edge).is_some()).collect::<Vec<_>>())
    }

    /// Every list of edges kept: every screen's, and while they are set apart, each one's.
    fn all(&self) -> impl Iterator<Item = &Hold> {
        let apart = if self.same { &[][..] } else { &self.screens[..] };
        self.every.iter().chain(apart.iter().flat_map(|entry| &entry.holds))
    }

    /// Whether `edge` of any screen opens a panel.
    pub fn anywhere(&self, edge: Edge) -> bool {
        self.all().any(|hold| hold.edge == edge)
    }

    /// Whether any edge of any screen opens `part`.
    pub fn shows(&self, part: Part) -> bool {
        self.all().any(|hold| hold.part == part)
    }

    /// What the edges of the screen named `screen` open, to be changed: that screen's own (set apart from the rest as
    /// it was, if it was not), or every screen's while they are alike.
    fn holds_mut(&mut self, screen: &str) -> &mut Vec<Hold> {
        if self.same {
            return &mut self.every;
        }
        let at = match self.screens.iter().position(|entry| entry.screen == screen) {
            Some(at) => at,
            None => {
                self.screens.push(ScreenHolds { screen: screen.to_string(), holds: self.every.clone() });
                self.screens.len() - 1
            }
        };
        &mut self.screens[at].holds
    }

    /// `part` put on `edge` of the screen named `screen`, in place of what it held. Moved there from another edge
    /// (`from`, its screen and edge), that one takes what this held, if it held anything: the two change places.
    pub fn put(&mut self, screen: &str, edge: Edge, part: Part, from: Option<(&str, Edge)>) {
        let was = self.part(screen, edge);
        if let Some((from_screen, from_edge)) = from {
            self.take(from_screen, from_edge);
            if let Some(was) = was {
                self.holds_mut(from_screen).push(Hold { edge: from_edge, part: was });
            }
        }
        let holds = self.holds_mut(screen);
        holds.retain(|hold| hold.edge != edge);
        holds.push(Hold { edge, part });
    }

    /// What `edge` of the screen named `screen` held, taken off it: it opens nothing.
    pub fn take(&mut self, screen: &str, edge: Edge) {
        self.holds_mut(screen).retain(|hold| hold.edge != edge);
    }

    /// Every screen alike (as the screen named `screen` is now), or each set apart as it is now.
    pub fn set_same(&mut self, same: bool, screen: &str) {
        if same && !self.same {
            self.every = self.holds(screen).to_vec();
            self.screens.clear();
        }
        self.same = same;
    }

    /// Where a panel opened by hand (the shortcut, the tray) on a screen none of whose edges opens one opens, and
    /// what it shows: as the first edge kept; the readings at the right edge, where no edge opens anything anywhere.
    pub fn by_hand(&self) -> (Edge, Part) {
        self.all().next().map_or((Edge::Right, Part::Monitor), |hold| (hold.edge, hold.part))
    }
}

/// The edges of one screen that opened the panel, up to 0.3.11 (see `Places`): the screen by the name that stays
/// its own; those that opened it where they are open, to a pointer pushed into them; and those that opened it where
/// another screen lies against them (a seam), to a pointer resting there.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ScreenEdges {
    pub screen: String,
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub seams: Vec<Edge>,
}

/// Which of a screen's edges open a panel.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Lit {
    pub left: bool,
    pub top: bool,
    pub right: bool,
}

impl Lit {
    pub fn of(edges: &[Edge]) -> Lit {
        Lit { left: edges.contains(&Edge::Left), top: edges.contains(&Edge::Top), right: edges.contains(&Edge::Right) }
    }

    pub fn has(self, edge: Edge) -> bool {
        match edge {
            Edge::Left => self.left,
            Edge::Top => self.top,
            Edge::Right => self.right,
        }
    }

    pub fn each(self) -> impl Iterator<Item = Edge> {
        EDGES.into_iter().filter(move |edge| self.has(*edge))
    }

    /// The one of them nearest `point` on a screen at `monitor` (left, top,
    /// right, bottom); none, when none of its edges opens a panel.
    pub fn nearest(self, monitor: (i32, i32, i32, i32), point: (i32, i32)) -> Option<Edge> {
        let (left, top, right, _) = monitor;
        self.each().min_by_key(|edge| match edge {
            Edge::Left => point.0 - left,
            Edge::Top => point.1 - top,
            Edge::Right => right - point.0,
        })
    }
}

/// What a desktop widget was sized to show (see `arrange::Choice`): its
/// form by name ("full-2", "compact-1", "tiles-3x2", "rail", …), its
/// scale, and how much wider and taller than designed it is drawn (DIPs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "KeptLayout", into = "KeptLayout")]
pub struct PanelLayout {
    pub form: String,
    pub scale: f32,
    pub extra: (f32, f32),
    /// Whose lanes it shows: the readings', the workbench's or the AI component's (what plays is told by its form).
    pub lanes: Part,
    /// The AI component's source it shows first, by its module's id, where it is too small for all of them and they are
    /// turned through by the wheel (see `view::keep_source`).
    pub ai_source: Option<String>,
}

/// A `PanelLayout` as it is written: whose lanes it shows said only where they are not the readings', the workbench's
/// as an older Glance reads it.
#[derive(Clone, Serialize, Deserialize)]
struct KeptLayout {
    form: String,
    scale: f32,
    extra: (f32, f32),
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    workbench: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ai: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ai_source: Option<String>,
}

impl From<KeptLayout> for PanelLayout {
    fn from(kept: KeptLayout) -> Self {
        let lanes = match (kept.workbench, kept.ai) {
            (_, true) => Part::Ai,
            (true, false) => Part::Workbench,
            (false, false) => Part::Monitor,
        };
        PanelLayout { form: kept.form, scale: kept.scale, extra: kept.extra, lanes, ai_source: kept.ai_source }
    }
}

impl From<PanelLayout> for KeptLayout {
    fn from(layout: PanelLayout) -> Self {
        KeptLayout { form: layout.form, scale: layout.scale, extra: layout.extra, workbench: layout.lanes == Part::Workbench, ai: layout.lanes == Part::Ai, ai_source: layout.ai_source }
    }
}

/// A player music is followed from: as Windows identifies it, and by the name it is shown by (said in the settings
/// while it is not running).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct MusicSource {
    pub id: String,
    pub name: String,
}

/// The form a widget showing what plays is kept as, in place of the readings' (see `PanelLayout`): an older Glance,
/// which has no such form, leaves it out rather than show something else.
pub const MUSIC_FORM: &str = "music";

/// What a widget showing one lane alone keeps before its module's id and its form (see `PanelLayout::alone`).
pub const ONLY_FORM: &str = "only:";

impl PanelLayout {
    /// The one lane it shows alone, by its module's id (kept in its form after `ONLY_FORM`), if it shows one.
    pub fn alone(&self) -> Option<&str> {
        // (A module's id may hold ':', as a note stuck on the desktop's does; '|' none, nor a file's name.)
        self.form.strip_prefix(ONLY_FORM).and_then(|rest| rest.split_once('|')).map(|(id, _)| id)
    }
}

impl WidgetAt {
    /// Whether it shows the lane of the module `id` among `lanes` alone (merged into it or not): shown there, and so
    /// read for it, whatever the panel's switches say.
    pub fn shows_alone(&self, lanes: Part, id: &str) -> bool {
        std::iter::once(&self.layout).chain(self.parts.iter().flatten()).any(|layout| layout.lanes == lanes && layout.alone() == Some(id))
    }

    /// Whether it shows the AI component's lanes (merged into it or not).
    pub fn shows_ai(&self) -> bool {
        self.layout.lanes == Part::Ai || self.parts.iter().flatten().any(|part| part.lanes == Part::Ai)
    }

    /// Whether it shows what plays (merged into it or not).
    pub fn shows_music(&self) -> bool {
        self.layout.form == MUSIC_FORM || self.parts.iter().flatten().any(|part| part.form == MUSIC_FORM)
    }
}

/// A desktop widget as it is kept: its surface's corner on the screen
/// (physical px), what it shows, whether it is pinned (not moved or sized),
/// lets clicks through and shows only while a game runs, and the side of its
/// screen it is stuck to, if it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetAt {
    pub at: (i32, i32),
    pub layout: PanelLayout,
    #[serde(default)]
    pub pinned: bool,
    /// Clicks pass through it (Ctrl held, it takes them).
    #[serde(default)]
    pub click_through: bool,
    #[serde(default)]
    pub game_only: bool,
    /// Kept on the desktop, under every other window, rather than above
    /// them all.
    #[serde(default)]
    pub on_desktop: bool,
    #[serde(default)]
    pub stuck: Option<WidgetSide>,
    /// The side across `stuck` it is stuck to as well: it is stuck in their corner.
    #[serde(default)]
    pub corner: Option<WidgetSide>,
    /// How large it is (DIPs), where its size is its own (what plays) rather than its form's.
    #[serde(default)]
    pub size: Option<(f32, f32)>,
    /// Widgets merged into it: each part's form (its own first), and whether they are beside it rather than below.
    #[serde(default)]
    pub parts: Option<Vec<PanelLayout>>,
    #[serde(default)]
    pub beside: bool,
    /// What it showed before it was stuck to an edge and made a rail or a strip there (as widgets were up to 0.3.13:
    /// stuck now, one shows what it showed): read, to show that again (see `Settings::carry_over`), never written.
    #[serde(default, skip_serializing)]
    pub before: Option<PanelLayout>,
    /// The paired PC it shows (its fingerprint), where it shows another than this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WidgetSide {
    Left,
    Right,
    Top,
    Bottom,
}

/// Where along the edge the panel opens.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    /// Centred on the pointer, as far as the screen allows.
    #[default]
    Pointer,
    Center,
}

/// A key combination: modifier keys held, and one other key, by its
/// Windows virtual-key code.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: u16,
}

impl Default for Shortcut {
    /// Ctrl+Alt+G.
    fn default() -> Self {
        Shortcut { ctrl: true, alt: true, shift: false, win: false, key: u16::from(b'G') }
    }
}

impl Shortcut {
    /// Win+Alt+Space, search's.
    pub fn search() -> Self {
        Shortcut { ctrl: false, alt: true, shift: false, win: true, key: 0x20 }
    }

    /// Ctrl+Q, the preview's: one hand reaches it.
    pub fn preview() -> Self {
        Shortcut { ctrl: true, alt: false, shift: false, win: false, key: u16::from(b'Q') }
    }

    /// Whether it can be the preview's: usable, with Ctrl or Alt held (pressed in the search window as words are
    /// typed in its field, Win alone would leave a key that types).
    pub fn previews(&self) -> bool {
        self.usable() && (self.ctrl || self.alt)
    }

    /// Whether it can be a shortcut: a key that is not itself a modifier,
    /// with Ctrl, Alt or Win held (Shift alone would take a key from typing).
    pub fn usable(&self) -> bool {
        // Shift, Ctrl, Alt (either side or neither) and the Windows keys.
        const MODIFIERS: [u16; 9] = [0x10, 0x11, 0x12, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5];
        let key = self.key != 0 && !MODIFIERS.contains(&self.key) && self.key != 0x5B && self.key != 0x5C;
        key && (self.ctrl || self.alt || self.win)
    }
}

/// Where the panel was moved to, away from the screen's edge: it stays
/// there, Glance restarting too, until it is moved back to the edge.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct PanelAt {
    /// How far across and down the room there is for it on its screen's
    /// work area (0 at the left or top, 1 at the right or bottom).
    pub at: (f32, f32),
    /// A point on its screen (physical pixels).
    pub screen: (i32, i32),
    /// Pinned there: not moved or sized by the pointer.
    #[serde(default)]
    pub locked: bool,
}

/// A few readings floating over the screen: all the time, or while a game
/// is played (over the game) only.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    /// Shown all the time.
    pub on: bool,
    /// Shown while a game is played, off or not otherwise.
    pub in_game: bool,
    /// What it shows, group by group, in order (see `ui::overlay::GROUPS`).
    pub groups: Vec<crate::ui::prefs::ModuleEntry>,
    /// What it showed up to 0.2.1, by name: read once, to carry the choices
    /// over, and not written again.
    #[serde(skip_serializing)]
    items: Option<Vec<String>>,
    /// Where it is on its screen: how far across and down the room there is
    /// for it (0 at the left or top, 1 at the right or bottom).
    pub at: (f32, f32),
    /// A point on the screen it was put on (physical pixels), where it
    /// shows, a game played or not; never put anywhere, it shows over the
    /// game's screen.
    pub screen: Option<(i32, i32)>,
    /// Locked where it is: not dragged.
    pub locked: bool,
    /// How clear its glass is: 0, all there (what is behind tinted); 1,
    /// gone (the words alone over what is behind).
    pub clear: f32,
    /// Its words, marks and chart outlined in the other tone as its glass is made clear (see `ui::overlay::halo`).
    pub outline: bool,
    /// Clicks pass through it (Ctrl held, it takes them).
    pub click_through: bool,
    /// A card or a strip.
    pub layout: crate::ui::overlay::Layout,
    /// A strip's rows (see `ui::overlay::ROWS`).
    pub rows: usize,
    /// How large it is drawn, 1 as designed (0.75 to 2).
    pub size: f32,
    /// Offered once already: the first game told of it.
    pub offered: bool,
}

/// When the overlay shows, as its settings offer it: never, while a game is played, or all the time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverlayShown {
    Off,
    InGame,
    Always,
}

impl OverlaySettings {
    /// When it shows: all the time over while a game is played (which it is then too).
    pub fn shown(&self) -> OverlayShown {
        match (self.on, self.in_game) {
            (true, _) => OverlayShown::Always,
            (false, true) => OverlayShown::InGame,
            (false, false) => OverlayShown::Off,
        }
    }

    /// Shows it `when`: all the time leaves while a game is played as it was (the overlay shows then either way, and
    /// turned back from all the time it is what it was).
    pub fn show(&mut self, when: OverlayShown) {
        self.on = when == OverlayShown::Always;
        if when != OverlayShown::Always {
            self.in_game = when == OverlayShown::InGame;
        }
        self.offered = true;
    }

    /// What it shows, by item, group by group, on a machine whose drives `drives` (by number) have told their
    /// temperature.
    pub fn chosen(&self, drives: &[u32]) -> Vec<String> {
        crate::ui::overlay::chosen(&self.groups, drives)
    }

    /// How its readings are laid out, on a screen `width` DIPs wide (at
    /// its size).
    pub fn shape(&self, width: f32) -> crate::ui::overlay::Shape {
        crate::ui::overlay::Shape { layout: self.layout, rows: self.rows, width }
    }
}

impl Default for OverlaySettings {
    fn default() -> Self {
        OverlaySettings {
            on: false,
            in_game: false,
            groups: crate::ui::overlay::default_groups(),
            items: None,
            at: (0.0, 0.0),
            screen: None,
            locked: false,
            clear: 0.0,
            outline: true,
            click_through: false,
            layout: Default::default(),
            rows: 1,
            size: 1.0,
            offered: false,
        }
    }
}

/// What search looks for words on the web with, in the browser.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebSearch {
    #[default]
    Bing,
    Baidu,
    Google,
    DuckDuckGo,
    /// Nothing: no web search is shown.
    Off,
}

impl WebSearch {
    pub const ALL: [WebSearch; 5] = [WebSearch::Bing, WebSearch::Baidu, WebSearch::Google, WebSearch::DuckDuckGo, WebSearch::Off];

    pub fn name(self, lang: crate::ui::text::Lang) -> &'static str {
        match self {
            WebSearch::Bing => lang.pick("必应", "Bing"),
            WebSearch::Baidu => lang.pick("百度", "Baidu"),
            WebSearch::Google => "Google",
            WebSearch::DuckDuckGo => "DuckDuckGo",
            WebSearch::Off => lang.pick("不使用", "None"),
        }
    }

    /// Where `words` are looked for.
    pub fn url(self, words: &str) -> Option<String> {
        let at = match self {
            WebSearch::Bing => "https://www.bing.com/search?q=",
            WebSearch::Baidu => "https://www.baidu.com/s?wd=",
            WebSearch::Google => "https://www.google.com/search?q=",
            WebSearch::DuckDuckGo => "https://duckduckgo.com/?q=",
            WebSearch::Off => return None,
        };
        Some(format!("{at}{}", crate::ui::find::quoted(words)))
    }
}

/// What opens the panel over a fullscreen game, borderless or exclusive.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverFullscreen {
    /// Nothing: the game keeps the screen.
    Never,
    /// The shortcut, which is asked for; a push into the edge may be an
    /// accident mid-game.
    #[default]
    Shortcut,
    /// The shortcut and a push into the edge.
    Both,
}

/// How hard the pointer has to push into the edge.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    /// Up to 0.2.6, pushing into the edge opened nothing; read as no edge
    /// opening the panel so (see `Settings::pushed`), and not written again.
    Off,
    Light,
    #[default]
    Medium,
    Firm,
}

impl Sensitivity {
    /// Raw mouse counts of outward travel against the edge; none when the
    /// edge opens nothing.
    pub fn pressure(self) -> Option<i32> {
        match self {
            Sensitivity::Off => None,
            Sensitivity::Light => Some(50),
            Sensitivity::Medium => Some(120),
            Sensitivity::Firm => Some(260),
        }
    }
}

/// How large what plays is as the panel slides it out (DIPs, at the panel's size 1), from a side edge and from the
/// top, where the hand has sized it there by its edges; none: as it was designed (see `music::PANEL_SIDE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicRooms {
    pub side: Option<(f32, f32)>,
    pub top: Option<(f32, f32)>,
}

impl MusicRooms {
    /// The room from the top (`top`) or from a side.
    pub fn at(&self, top: bool) -> (f32, f32) {
        match top {
            true => self.top.unwrap_or(crate::ui::music::PANEL_TOP),
            false => self.side.unwrap_or(crate::ui::music::PANEL_SIDE),
        }
    }

    /// The room from the top (`top`) or from a side made `room`.
    pub fn set(&mut self, top: bool, room: (f32, f32)) {
        *if top { &mut self.top } else { &mut self.side } = Some(room);
    }
}

/// How large each component's panel is drawn on each screen it was sized on, by the name that stays the screen's own
/// (see `screens`), one known by no name of its own under none (""). What plays has no size of this kind: it is made
/// larger or smaller by its edges, as a widget is (see `MusicRooms`). (Both written even while empty, so that two
/// screens sized at once from two places each stand: see `merged`.)
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSizes {
    monitor: BTreeMap<String, f32>,
    workbench: BTreeMap<String, f32>,
    ai: BTreeMap<String, f32>,
}

impl PanelSizes {
    /// How large `part`'s panel is drawn on the screen named `screen`: `otherwise`, where it was not sized there; what
    /// plays, as designed.
    pub fn on(&self, part: Part, screen: Option<&str>, otherwise: f32) -> f32 {
        let sized = match part {
            Part::Monitor => &self.monitor,
            Part::Workbench => &self.workbench,
            Part::Ai => &self.ai,
            Part::Music => return 1.0,
        };
        sized.get(screen.unwrap_or_default()).copied().unwrap_or(otherwise)
    }
}

/// Everything the backend acts on, plus the page's own preferences, which it
/// stores without looking inside.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// What each screen edge opens; none, in settings from before (see `carry_over`).
    #[serde(default)]
    pub places: Option<Places>,
    /// Up to 0.3.11, the edge every screen `screens` did not name opened the panel from; whether a pointer pushed
    /// into it opened it, and whether one resting where another screen lies against it did; and the screens whose
    /// edges were chosen, each with those that opened it. Read once (see `carry_over`), not written again.
    #[serde(skip_serializing)]
    edge: Edge,
    #[serde(skip_serializing)]
    pushed: bool,
    #[serde(skip_serializing)]
    seam: bool,
    #[serde(skip_serializing)]
    screens: Vec<ScreenEdges>,
    pub skin: String,
    pub anchor: Anchor,
    /// How many columns the readings' panel's lanes are dealt into; none chosen, as few as fit the screen's height.
    pub columns: Option<usize>,
    /// And the workbench's. Up to 0.4.3 it had the readings' (chosen on their page, it was dealt into as many unasked):
    /// settings from then, whose `columns_apart` is not set, keep what it showed (see `carry_over`).
    pub workbench_columns: Option<usize>,
    /// And the AI component's card's.
    pub ai_columns: Option<usize>,
    /// What an edge holding the AI component opens.
    pub ai_form: AiForm,
    /// The AI component's sources folded by hand (their lanes' ids): the others show, under their limits, what they
    /// spent by kind and by model and their sessions.
    pub ai_folded: Vec<String>,
    #[serde(default)]
    columns_apart: bool,
    /// How large a panel is drawn, 1 as designed (0.75 to 2), where it was not sized (see `part_sizes`). Up to 0.4.3,
    /// every panel on every screen.
    pub panel_size: f32,
    /// How large each component's panel is drawn on each screen sized since: a large screen kept as designed, a small
    /// one made smaller, the readings at one edge and the workbench at another each as large as it was made.
    #[serde(default)]
    pub part_sizes: PanelSizes,
    /// On the way to 0.4.3, each screen's one size for all it opened. Read once (see `carry_over`), not written again.
    #[serde(default, skip_serializing)]
    panel_sizes: BTreeMap<String, f32>,
    pub sensitivity: Sensitivity,
    pub close_delay_ms: u64,
    pub interval_ms: u64,
    /// Keep what shows behind the glass up with what changes there (see
    /// `ui::scene`).
    pub live_backdrop: bool,
    /// The panel, pulled away from its edge, is torn off as a widget; off,
    /// pulling it does nothing.
    pub tear_off: bool,
    /// Ask GitHub once a day whether a newer Glance is out.
    pub check_updates: bool,
    /// The shortcut that opens and closes the panel (Ctrl+Alt+G unless
    /// another is chosen); none, when it is cleared.
    pub shortcut: Option<Shortcut>,
    /// The shortcut that calls up search (Win+Alt+Space unless another is chosen); none, when it is cleared.
    pub search_shortcut: Option<Shortcut>,
    /// The shortcut that previews what is under the pointer on a station, or picked in search (Ctrl+Q unless another
    /// is chosen); none, when it is cleared.
    pub preview_shortcut: Option<Shortcut>,
    /// The order search puts the files and folders it finds in: as last chosen there.
    pub search_order: crate::search::Order,
    /// The drive the disk organizer showed last (its root, "D:\\"): what it opens on when asked for by name.
    pub disk_drive: Option<String>,
    /// What search looks for words on the web with.
    pub web_search: WebSearch,
    /// How loud a video or a sound looked at plays (0 to 1), and whether it is muted: as it was last set there.
    pub look_volume: f32,
    pub look_muted: bool,
    /// Up to 0.1.8, the shortcut's own switch: off, it reads as cleared.
    /// Read once, not written again.
    #[serde(skip_serializing)]
    hotkey: Option<bool>,
    /// What opens the panel over a game holding the screen in exclusive
    /// fullscreen, which the panel showing sends to the background.
    pub over_fullscreen: OverFullscreen,
    /// Tell from the tray when the CPU or a graphics card stays at or above
    /// the temperature alert.
    pub heat_alert: bool,
    /// Whether the icon in the notification area is hidden: kept there unseen, its notifications still shown (see
    /// `tray`); the settings opened by starting Glance again.
    pub tray_hidden: bool,
    /// Whether the plugin loader in NetEase Cloud Music's folder is the one Glance put there (installing InfLink-rs
    /// for it): only then is it taken back with the plugin.
    pub netease_loader: bool,
    /// The version that last ran: a newer one starting says it was updated.
    pub last_version: Option<String>,
    /// Whether the guide to Glance has been shown (see `settings_window::guide`): it is, once, as Glance first starts
    /// with it, installed or updated.
    pub guided: bool,
    /// The day Glance first ran here (days since 1970), where it has been
    /// known since: asking its site for a newer version, Glance says how
    /// many weeks ago that was, and no more of when.
    pub began: Option<u64>,
    /// The version that last asked Glance's site for a newer one and was
    /// answered: the next to ask says which it came from, where another.
    pub asked_as: Option<String>,
    /// The notices of Glance's site told in a notification (see `notice`): each is, once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices_told: Vec<String>,
    /// The notices read ("Got it" pressed): no longer shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices_read: Vec<String>,
    pub overlay: OverlaySettings,
    /// See `PanelAt`; none while the panel opens from the edge.
    pub panel_at: Option<PanelAt>,
    /// Pinned open at its edge, along it where this point is (physical px;
    /// its screen's): open so again as Glance starts.
    #[serde(default)]
    pub panel_pinned: Option<(i32, i32)>,
    /// The edge it was pinned at (none, pinned before this was kept: the edge nearest that point).
    #[serde(default)]
    pub panel_pinned_edge: Option<Edge>,
    /// The panels pinned open at their edges, each along its edge where its point is (physical px; its screen's),
    /// and the edge (none, pinned before this was kept: the edge nearest that point): open so again as Glance starts.
    /// (Each edge has a panel of its own: those of several may be pinned at once. Settings that kept one alone, in
    /// `panel_pinned`, are carried over into it.)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels_pinned: Vec<((i32, i32), Option<Edge>)>,
    /// Each GPU's number in the module that shows it ("gpu:N"), by what it is (see `GpuInfo::identity`), as it was
    /// first given (see `slot_gpus`).
    #[serde(default)]
    pub gpu_slots: Vec<(String, usize)>,
    /// The AI sources Glance has found here, by their lanes ("ai:glm"): their records on this PC, or their keys (see
    /// `App::follow_ai_found`). A lane is turned on as it is first found, and never again (turned off, it stays off:
    /// see `first_found`). None: not looked for yet, as with settings from before this was kept, whose lanes are as the
    /// user left them (see `carry_over`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_found: Option<Vec<String>>,
    /// The AI providers whose keys Glance had found, by their lanes, as 0.4.12 to 0.4.15 kept them before `ai_found`
    /// was: taken as found before as `ai_found` is first kept (see `first_found`), then let go of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_keys_found: Option<Vec<String>>,
    /// How large what plays is as the panel slides it out, from a side edge and from the top, as the hand made it.
    pub music_rooms: MusicRooms,
    /// The desktop widgets torn off the panel.
    pub widgets: Vec<WidgetAt>,
    /// The player music is followed from, while it plays (see `media::choose_music`); none: as Glance picks.
    pub music_source: Option<MusicSource>,
    /// The station's (see `station`).
    #[serde(default)]
    pub station: StationSettings,
    /// Folders whose files Recent files does not list (see `station::recent`).
    #[serde(default)]
    pub recent_hidden: Vec<PathBuf>,
    /// Drives whose files Recent files does not list (see `HiddenDrive`).
    #[serde(default)]
    pub recent_hidden_drives: Vec<HiddenDrive>,
    /// Drives searched though they lie on no disk of this PC's, as asked (see `AddedDrive`).
    #[serde(default)]
    pub search_added_drives: Vec<AddedDrive>,
    /// Whether Recent files lists only the files in `recent_folders` (and in the folders in them), the folders kept
    /// while it does not.
    #[serde(default)]
    pub recent_only: bool,
    #[serde(default)]
    pub recent_folders: Vec<PathBuf>,
    /// The folders whose sizes the storage component tells, in their order (see `folders`).
    #[serde(default)]
    pub storage_folders: Vec<String>,
    /// What is kept at hand on the workbench, in its order (see `station::apps`).
    #[serde(default)]
    pub apps: Vec<crate::station::apps::App>,
    /// Whether what is kept at hand is named under its picture wherever it shows, its tags left off (see
    /// `station::apps::always_named`).
    #[serde(default)]
    pub apps_named: bool,
    /// The notes' folder, where another than `Documents\Glance 便签` was chosen (see `notes`).
    #[serde(default)]
    pub notes_folder: Option<PathBuf>,
    /// How the notes show (see `NotesView`).
    #[serde(default)]
    pub notes_view: NotesView,
    /// Whether notes show their Markdown as written, marks and all (see `notes::markdown::Shown`), not as it reads.
    #[serde(default)]
    pub notes_source: bool,
    /// The times of day a to-do's time is chosen from (`HH:MM`, in order), as the user keeps them (see `ui::todo`).
    #[serde(default = "todo_times")]
    pub todo_times: Vec<String>,
    /// Whether a to-do with a day is told of by a notification of Windows' as it comes due, while Glance runs (see
    /// `remind`).
    pub todo_remind: bool,
    /// How many minutes before its time a to-do with a time of day is told of (one of `TODO_LEADS`).
    pub todo_lead: u32,
    /// When on its day a to-do of the whole day is told of (`HH:MM`).
    pub todo_day_at: String,
    /// How many minutes before it begins an event with times is told of by a notification of Windows' (one of
    /// `EVENT_LEADS`), while Glance runs (none: not told of, see `remind`).
    pub event_lead: Option<u32>,
    /// Whether an event of whole days is told of on its first day, when a to-do of the whole day is.
    pub event_all_day: bool,
    /// Whether an edge that opens what plays opens it only while music plays (see `panel::edge_opens`).
    #[serde(default)]
    pub music_when_playing: bool,
    /// The PCs paired in the order the user put them (by their fingerprints: see `pcs::follow_settings`), each list of
    /// them in that order. Those not in it follow, in the order they were paired.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pcs_order: Vec<String>,
    /// The calendars whose events are not shown, by their keys (see `calendar::store`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calendars_hidden: Vec<String>,
    /// The calendar a new event goes to, by its key, where the user chose one (none: see `calendar::store::home`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar_home: Option<String>,
    /// The calendars subscribed to by their addresses, in the order they were added (see `calendar::subscribe`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calendar_subscriptions: Vec<CalendarSubscription>,
    /// The Google and Outlook accounts connected for their calendars, in the order they were added (see
    /// `calendar::account`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calendar_accounts: Vec<CalendarAccount>,
    /// The city the weather is shown for, where the user chose one (none: where Windows' location service says this PC
    /// is, see `weather`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather_place: Option<WeatherPlace>,
    /// Whether what a device nearby sends is told at the screen's edge while the panel is put away (see `ui::peek`): a
    /// device asking to send is asked about there either way.
    pub nearby_notice: bool,
    /// Where what devices nearby send goes, under the names it came with, where the user chose a folder for it (none:
    /// kept by the station, see `station::keep`).
    #[serde(default)]
    pub nearby_folder: Option<std::path::PathBuf>,
    /// Whether AI tools on this PC may read what Glance knows, through `glance-cli.exe` (see `agent`).
    pub agent_interface: bool,
    /// Whether the files of this PC's drives are indexed (see `search`): what search finds files by, and what the disk
    /// organizer, the storage panel's folders and AI tools' file tools read. Off, no drive is listed or kept current
    /// (what was kept of each stays on disk, read on from as it is turned on again).
    pub file_index: bool,
    /// Whether the readings of the last day are kept on disk as they are taken (see `history`).
    pub history: bool,
    /// The readings whose lines the history's page lays over its chart, in the order they were chosen (by
    /// `history::Field::key`).
    pub history_lines: Vec<String>,
    pub view: serde_json::Value,
}

/// How a page of the station shows what is on it: as cards (a picture, its name and what it is under it), three
/// across, or larger, two across; or a list (a line each). (Larger cards were pictures alone, by that name.)
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShelfView {
    #[default]
    Cards,
    #[serde(alias = "pictures")]
    Large,
    List,
}

/// How many minutes before its time a to-do with a time of day may be told of: as it comes, or so many before.
pub const TODO_LEADS: [u32; 5] = [0, 5, 10, 15, 30];

/// How many minutes before it begins an event with times may be told of: as it begins, or so many before.
pub const EVENT_LEADS: [u32; 5] = [0, 5, 10, 15, 30];

/// The times of day a to-do of the whole day may be told of on its day: each hour of the day, from midnight to eleven at
/// night (from six to ten, one who works at night could not be told of theirs at night).
pub fn todo_day_times() -> Vec<String> {
    (0..=23).map(|hour| format!("{hour:02}:00")).collect()
}

/// The times of day a to-do's time is chosen from, till the user keeps others: the morning's and the evening's.
fn todo_times() -> Vec<String> {
    vec!["09:00".into(), "18:00".into()]
}

/// The panel at `edge` of the screen `point` is on pinned there along it at `point`, or (not `pinned`) no longer, in
/// `pinned_panels` (see `Settings::panels_pinned`): that edge's of that screen alone (`same_screen` tells two points
/// on one), the others' as they are (one kept with no edge, from before, is that screen's).
pub fn pin(pinned_panels: &mut Vec<((i32, i32), Option<Edge>)>, point: (i32, i32), edge: Edge, pinned: bool, same_screen: impl Fn((i32, i32), (i32, i32)) -> bool) {
    pinned_panels.retain(|(at, at_edge)| !(at_edge.is_none_or(|at_edge| at_edge == edge) && same_screen(*at, point)));
    if pinned {
        pinned_panels.push((point, Some(edge)));
    }
}

/// A drive whose files Recent files does not list: its volume, as Windows names it whatever letter it is given
/// (`\\?\Volume{…}\`: an external disk plugged in under another letter is still left out, and a disk formatted
/// anew keeps it, where its serial number changes), and its label and letter as last seen, to name it while it is away.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HiddenDrive {
    pub volume: String,
    pub label: String,
    pub letter: char,
}

/// A drive searched (and shown by the disk organizer) though it lies on no disk this PC tells (see `drives::Backing`),
/// as its user asked: by its letter and its label, as a drive of a program's own file system has no volume Windows
/// names, and may be given another serial number each time it is mounted.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct AddedDrive {
    pub letter: char,
    pub label: String,
}

/// The station's pages, each shown its own way (see `ShelfView`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum StationPage {
    Shelf,
    Copies,
    Recent,
}

/// How the notes show: as a deck (the last written whole, the others' titles over it), as small cards, or a list.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotesView {
    #[default]
    Deck,
    Cards,
    List,
}

/// How the station keeps what is put on it, and what is copied.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StationSettings {
    /// What is copied kept in Recently copied.
    pub history: bool,
    /// The files come lately listed (see `station::recent`).
    pub recent: bool,
    /// How what is on it is shown, what was copied, and the files come lately (see `ShelfView`).
    pub view: ShelfView,
    pub copies_view: ShelfView,
    pub recent_view: ShelfView,
    /// What is pinned folded away where it is listed first (see `station::shelf::listed`), on each page.
    pub folded: PinsFolded,
    /// How many days what is neither pinned nor tagged stays.
    pub keep_days: u32,
    /// Files put on it kept as a copy too (else only where they are).
    pub always_copy: bool,
    /// What is dragged off it taken off it.
    pub remove_after_drag: bool,
}

impl Default for StationSettings {
    fn default() -> Self {
        StationSettings { history: true, recent: true, view: ShelfView::Cards, copies_view: ShelfView::List, recent_view: ShelfView::List, folded: PinsFolded { shelf: false, copies: false, recent: false }, keep_days: 7, always_copy: false, remove_after_drag: false }
    }
}

/// On which of the station's pages what is pinned is folded away where it is listed first.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PinsFolded {
    pub shelf: bool,
    pub copies: bool,
    pub recent: bool,
}

impl PinsFolded {
    /// Whether it is on `page`.
    pub fn on(&self, page: StationPage) -> bool {
        match page {
            StationPage::Shelf => self.shelf,
            StationPage::Copies => self.copies,
            StationPage::Recent => self.recent,
        }
    }

    /// Folded on `page` where it was not, and shown where it was folded.
    pub fn turn(&mut self, page: StationPage) {
        let folded = match page {
            StationPage::Shelf => &mut self.shelf,
            StationPage::Copies => &mut self.copies,
            StationPage::Recent => &mut self.recent,
        };
        *folded ^= true;
    }
}

/// The most the station keeps of its own (GB): past it, what is oldest and neither pinned nor tagged goes first.
const STATION_MOST_GB: u64 = 2;

impl StationSettings {
    /// What the shelf keeps to (see `station::shelf::Rules`).
    pub fn rules(&self) -> crate::station::shelf::Rules {
        crate::station::shelf::Rules { keep_days: self.keep_days, most_bytes: STATION_MOST_GB << 30 }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            places: Some(Places::default()),
            edge: Edge::default(),
            pushed: true,
            seam: false,
            screens: Vec::new(),
            skin: "paper".into(),
            anchor: Anchor::default(),
            columns: None,
            workbench_columns: None,
            ai_columns: None,
            ai_form: AiForm::default(),
            ai_folded: Vec::new(),
            columns_apart: true,
            panel_size: 1.0,
            part_sizes: PanelSizes::default(),
            panel_sizes: BTreeMap::new(),
            sensitivity: Sensitivity::default(),
            close_delay_ms: 200,
            interval_ms: 1000,
            live_backdrop: false,
            tear_off: true,
            check_updates: true,
            shortcut: Some(Shortcut::default()),
            search_shortcut: Some(Shortcut::search()),
            preview_shortcut: Some(Shortcut::preview()),
            search_order: Default::default(),
            disk_drive: None,
            web_search: WebSearch::default(),
            look_volume: 0.7,
            look_muted: false,
            hotkey: None,
            over_fullscreen: OverFullscreen::default(),
            heat_alert: false,
            tray_hidden: false,
            netease_loader: false,
            last_version: None,
            guided: false,
            began: None,
            asked_as: None,
            notices_told: Vec::new(),
            notices_read: Vec::new(),
            overlay: OverlaySettings::default(),
            panel_at: None,
            panel_pinned: None,
            panel_pinned_edge: None,
            panels_pinned: Vec::new(),
            gpu_slots: Vec::new(),
            ai_found: None,
            ai_keys_found: None,
            music_rooms: MusicRooms::default(),
            widgets: Vec::new(),
            music_source: None,
            station: StationSettings::default(),
            recent_hidden: Vec::new(),
            recent_hidden_drives: Vec::new(),
            search_added_drives: Vec::new(),
            recent_only: false,
            recent_folders: Vec::new(),
            storage_folders: Vec::new(),
            apps: Vec::new(),
            apps_named: false,
            notes_folder: None,
            notes_view: NotesView::Deck,
            notes_source: false,
            todo_times: todo_times(),
            todo_remind: true,
            todo_lead: 10,
            todo_day_at: "09:00".into(),
            event_lead: Some(5),
            event_all_day: false,
            music_when_playing: false,
            pcs_order: Vec::new(),
            calendars_hidden: Vec::new(),
            calendar_home: None,
            calendar_subscriptions: Vec::new(),
            calendar_accounts: Vec::new(),
            weather_place: None,
            nearby_notice: true,
            nearby_folder: None,
            agent_interface: false,
            file_index: true,
            history: true,
            history_lines: ["cpu.celsius", "cpu.watts", "cpu.ghz"].map(String::from).to_vec(),
            view: serde_json::Value::Null,
        }
    }
}

impl Settings {
    /// What each screen edge opens.
    pub fn places(&self) -> &Places {
        self.places.as_ref().expect("places carried over as the settings were read")
    }

    /// What each screen edge opens, to be changed.
    pub fn places_mut(&mut self) -> &mut Places {
        self.places.as_mut().expect("places carried over as the settings were read")
    }

    /// How large `part`'s panel is drawn on the screen named `screen` (none: a screen not known by a name of its own).
    pub fn panel_size_on(&self, part: Part, screen: Option<&str>) -> f32 {
        self.part_sizes.on(part, screen, self.panel_size)
    }

    /// `part`'s panel sized `size` on the screen named `screen` (none: one not known by a name of its own), other
    /// screens and other components' panels as they are. (What plays is not sized so: see `PanelSizes`.)
    pub fn size_panel(&mut self, part: Part, screen: Option<&str>, size: f32) {
        let sized = match part {
            Part::Monitor => &mut self.part_sizes.monitor,
            Part::Workbench => &mut self.part_sizes.workbench,
            Part::Ai => &mut self.part_sizes.ai,
            Part::Music => return,
        };
        sized.insert(screen.unwrap_or_default().to_string(), size);
    }

    /// How many columns `part`'s panel's lanes are dealt into; none chosen, as few as fit.
    pub fn columns_of(&self, part: Part) -> Option<usize> {
        match part {
            Part::Workbench => self.workbench_columns,
            Part::Ai => self.ai_columns,
            Part::Monitor | Part::Music => self.columns,
        }
    }

    /// `part`'s panel's lanes dealt into `columns`, the other's as they are.
    pub fn set_columns(&mut self, part: Part, columns: Option<usize>) {
        match part {
            Part::Workbench => self.workbench_columns = columns,
            Part::Ai => self.ai_columns = columns,
            Part::Monitor | Part::Music => self.columns = columns,
        }
    }

    pub fn close_delay(&self) -> Duration {
        Duration::from_millis(self.close_delay_ms)
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms)
    }
}

/// A calendar subscribed to by its address (see `calendar::subscribe`): what it is known by, its name and colour as it
/// was added, and the site it is read from (its address, which may hold its key, is kept on this PC alone).
#[derive(Clone, PartialEq, Eq, Debug, Deserialize, Serialize)]
pub struct CalendarSubscription {
    pub key: String,
    pub name: String,
    pub colour: u32,
    pub site: String,
}

/// A city the weather is shown for (see `weather::search`): its name as shown, where it lies (its city or province: see
/// `weather::Found`), and where it is.
#[derive(Clone, PartialEq, Debug, Deserialize, Serialize)]
pub struct WeatherPlace {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub within: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// A Google or Outlook account connected for its calendars (see `calendar::account`): what it is known by, whose it is
/// (the provider), the address it is known by (a label), and whose account it is made one way (so the same account is
/// not connected twice). Its token is kept on this PC alone.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize, Serialize)]
pub struct CalendarAccount {
    pub key: String,
    pub provider: crate::calendar::oauth::Provider,
    pub email: String,
    pub who: String,
    /// Whether its card on the calendar's page was last left open, where it was opened or closed (else open where it
    /// is the only account, closed among several).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<bool>,
}

/// Where Glance keeps its settings: the user's roaming application data,
/// under Glance's identifier (a debug build's, under its own, so it never
/// rewrites an installed Glance's).
#[cfg(windows)]
pub fn config_dir() -> PathBuf {
    own_folder_in(&FOLDERID_RoamingAppData)
}

/// Where Glance keeps what it can fetch again (what it has fetched, so as not to ask again): the user's local
/// application data, which goes with no roaming profile, under Glance's identifier as `config_dir`.
#[cfg(windows)]
pub fn local_dir() -> PathBuf {
    own_folder_in(&FOLDERID_LocalAppData)
}

/// In a test, a folder of this test process's own, where both are (a test never reads or writes the user's: run as
/// a release, as tests are, they are the installed Glance's). There, as Glance's own are for it, whichever test asks
/// first (in the test process's own folder: see `test_folder`).
#[cfg(all(windows, test))]
fn own_folder_in(known: &windows::core::GUID) -> PathBuf {
    let folder = crate::test_path(if *known == FOLDERID_RoamingAppData { "roaming" } else { "local" });
    std::fs::create_dir_all(&folder).expect("a test's own folder");
    folder
}

#[cfg(all(windows, not(test)))]
fn own_folder_in(known: &windows::core::GUID) -> PathBuf {
    let folder = unsafe { SHGetKnownFolderPath(known, KF_FLAG_DEFAULT, None) }.expect("application data folder");
    let path = PathBuf::from(unsafe { folder.to_string() }.expect("folder path"));
    unsafe { CoTaskMemFree(Some(folder.0 as *const _)) };
    crate::elevation::where_it_is(&path).join(if cfg!(debug_assertions) { "dev.weiyi.glance.debug" } else { "dev.weiyi.glance" })
}

#[cfg(windows)]
impl Settings {
    /// Those kept in `dir`: a missing file means defaults, as does one that is not Glance's (too large, not text, a link),
    /// put aside as it is (`UNREAD`). An error: they are there and cannot be read now (see `held_back`). A file that does
    /// not read whole (written by a later version, or edited by hand) keeps every part of it that does read, the rest as
    /// it would be without it (see `salvaged`); what was left out is noted, and the file as it was kept beside it
    /// (`UNREAD`), as the next save writes over it. Numbers outside what the settings offer are brought within it. Read
    /// and written so that Glance, running elevated, never follows a link someone put in the user's folder (see
    /// `elevation::read_in_place`).
    pub fn load(dir: &Path) -> std::io::Result<Self> {
        let was = saved(dir);
        let mut settings = match crate::elevation::kept_in_place(dir, FILE, MOST, UNREAD, |text| Some(text.to_string()))? {
            None => {
                let mut settings = Settings::begun();
                if was {
                    crate::journal::note(format!("settings: the file not read (not one Glance writes), put aside as {UNREAD}"));
                    settings.keep_longest();
                }
                settings
            }
            Some(text) => {
                let (mut settings, left_out) = read(&text);
                if !left_out.is_empty() {
                    crate::journal::note(format!("settings: read without {} (the file as it was kept as {UNREAD})", left_out.join(", ")));
                    if let Err(error) = crate::elevation::write_in_place(dir, UNREAD, text.as_bytes()) {
                        crate::journal::note(format!("settings: the file as it was not kept ({error})"));
                    }
                }
                if left_out.iter().any(|part| part.starts_with("all of it") || part == "station" || part == "station.keep_days") {
                    settings.keep_longest();
                }
                settings
            }
        };
        settings.interval_ms = settings.interval_ms.clamp(250, 10_000);
        settings.close_delay_ms = settings.close_delay_ms.min(10_000);
        settings.overlay.clear = settings.overlay.clear.clamp(0.0, 1.0);
        settings.station.keep_days = settings.station.keep_days.clamp(1, 365);
        if !TODO_LEADS.contains(&settings.todo_lead) {
            settings.todo_lead = Settings::default().todo_lead;
        }
        if settings.event_lead.is_some_and(|lead| !EVENT_LEADS.contains(&lead)) {
            settings.event_lead = Settings::default().event_lead;
        }
        if crate::todo::clock(&settings.todo_day_at).is_none() || settings.todo_day_at.len() != 5 {
            settings.todo_day_at = Settings::default().todo_day_at;
        }
        settings.carry_over();
        Ok(settings)
    }

    /// Those Glance begins with here, today.
    pub fn begun() -> Self {
        Settings {
            began: Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() / 86400)),
            // (Where Glance begins, each AI source there is to be found is found first now.)
            ai_found: Some(Vec::new()),
            ..Settings::default()
        }
    }

    /// How long the user has the station keep things is lost: as long as it can be chosen to, that nothing goes for days
    /// they did not choose.
    fn keep_longest(&mut self) {
        self.station.keep_days = STATION_DAYS[STATION_DAYS.len() - 1];
    }

    /// Settings from before, in today's terms; a shortcut that cannot be one
    /// (a file not written by Glance) is the default.
    fn carry_over(&mut self) {
        if !self.columns_apart {
            self.workbench_columns = self.columns;
            self.columns_apart = true;
        }
        for (screen, size) in std::mem::take(&mut self.panel_sizes) {
            self.part_sizes.monitor.entry(screen.clone()).or_insert(size);
            self.part_sizes.workbench.entry(screen).or_insert(size);
        }
        if let Some(items) = self.overlay.items.take() {
            self.overlay.groups = crate::ui::overlay::carried_over(&items);
        }
        crate::ui::overlay::complete(&mut self.overlay.groups);
        if self.sensitivity == Sensitivity::Off {
            self.pushed = false;
            self.sensitivity = Sensitivity::default();
        }
        if self.places.is_none() {
            self.places = Some(self.places_before());
        }
        // (From before each AI source was turned on only as it is found: those on by default then, kept on.)
        if self.ai_found.is_none() {
            self.view = crate::ui::prefs::ai_as_before(&self.view);
        }
        if let Some(point) = self.panel_pinned.take() {
            self.panels_pinned.push((point, self.panel_pinned_edge.take()));
        }
        if self.hotkey.take() == Some(false) {
            self.shortcut = None;
        }
        if self.shortcut.is_some_and(|shortcut| !shortcut.usable()) {
            self.shortcut = Some(Shortcut::default());
        }
        if self.search_shortcut.is_some_and(|shortcut| !shortcut.usable()) {
            self.search_shortcut = Some(Shortcut::search());
        }
        if self.preview_shortcut.is_some_and(|shortcut| !shortcut.previews()) {
            self.preview_shortcut = Some(Shortcut::preview());
        }
        for widget in &mut self.widgets {
            if let Some(before) = widget.before.take() {
                widget.layout = before;
            }
        }
    }

    /// What each screen edge opens, as settings up to 0.3.13 had the panel open: the readings, at the edges that
    /// opened it (pushed into, or rested on where screens meet).
    fn places_before(&self) -> Places {
        let holds = |edges: &[Edge]| edges.iter().map(|edge| Hold { edge: *edge, part: Part::Monitor }).collect::<Vec<_>>();
        let opened = |screen: &ScreenEdges| {
            let mut edges: Vec<Edge> = screen.edges.clone();
            edges.extend(screen.seams.iter().filter(|edge| !screen.edges.contains(edge)));
            edges
        };
        Places {
            same: self.screens.is_empty(),
            every: if self.pushed || self.seam { holds(&[self.edge]) } else { Vec::new() },
            screens: self.screens.iter().map(|screen| ScreenHolds { screen: screen.screen.clone(), holds: holds(&opened(screen)) }).collect(),
        }
    }

    /// Saved in `dir`, whole or not at all; never larger than Glance reads (see `load`): such settings are not saved.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).unwrap();
        if text.len() as u64 > MOST {
            return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, format!("{} bytes, more than Glance reads", text.len())));
        }
        crate::elevation::ensure_folder(dir)?;
        crate::elevation::write_in_place(dir, FILE, text.as_bytes())
    }
}

/// The days the station keeps what is not pinned, as its settings offer them.
pub const STATION_DAYS: [u32; 3] = [1, 7, 30];

/// The settings Glance runs with while its own cannot be read, as they were before anything was changed: nothing is saved
/// meanwhile, nor is anything let go of that the user's own may say is to stay.
#[cfg(windows)]
static HELD_BACK: std::sync::Mutex<Option<Settings>> = std::sync::Mutex::new(None);

/// The settings kept cannot be read: Glance runs with `begun` till they are (see `read_at_last`).
#[cfg(windows)]
pub fn hold_back(begun: &Settings) {
    *HELD_BACK.lock().unwrap() = Some(begun.clone());
}

/// Whether the settings kept could not be read yet.
#[cfg(windows)]
pub fn held_back() -> bool {
    HELD_BACK.lock().unwrap().is_some()
}

/// The settings kept in `dir` read at last, where they can be now, with what was changed in `held` meanwhile: `held` from
/// now on. An error: not yet.
#[cfg(windows)]
pub fn read_at_last(dir: &Path, held: &mut Settings) -> std::io::Result<()> {
    let kept = Settings::load(dir)?;
    if let Some(begun) = HELD_BACK.lock().unwrap().take() {
        *held = merged(&kept, &begun, &added_to(&kept, &begun, held));
    }
    Ok(())
}

/// `mine` with each list changed in it since `begun` as `kept` has that list, what is new in `mine` after it: added to while
/// the user's own was not known (a calendar account, a program kept at hand), and not to be taken for all of it.
#[cfg(windows)]
fn added_to(kept: &Settings, begun: &Settings, mine: &Settings) -> Settings {
    use serde_json::Value;
    let of = |settings: &Settings| serde_json::to_value(settings).expect("settings as JSON");
    let (kept, begun, mut with) = (of(kept), of(begun), of(mine));
    for (name, list) in with.as_object_mut().expect("an object") {
        if let (Value::Array(list), Value::Array(kept), Value::Array(begun)) = (list, &kept[name.as_str()], &begun[name.as_str()]) {
            if list != begun {
                let new: Vec<Value> = list.drain(..).filter(|one| !begun.contains(one) && !kept.contains(one)).collect();
                *list = kept.iter().cloned().chain(new).collect();
            }
        }
    }
    serde_json::from_value(with).expect("settings as they were written")
}

/// The station's settings as it goes by them: while the user's own cannot be read, nothing goes for its days, which may be
/// more than those Glance begins with.
#[cfg(windows)]
pub fn station(settings: &Settings) -> StationSettings {
    let keep_days = if held_back() { u32::MAX } else { settings.station.keep_days };
    StationSettings { keep_days, ..settings.station }
}

/// The lanes of `found` (the AI sources found here now, by their lanes) not found before, as `kept` remembers them,
/// kept with it: to be turned on. With none kept (settings from before it was kept), all are taken as found before,
/// their lanes left as they are, and so are those found `before` (the providers' keys found by the Glance before it,
/// though they are not there now).
pub fn first_found(found: &[&str], kept: &mut Option<Vec<String>>, before: Option<Vec<String>>) -> Vec<String> {
    let Some(kept) = kept else {
        let mut all = before.unwrap_or_default();
        for lane in found {
            if !all.iter().any(|had| had == lane) {
                all.push(lane.to_string());
            }
        }
        *kept = Some(all);
        return Vec::new();
    };
    let first: Vec<String> = found.iter().filter(|lane| !kept.iter().any(|had| had == *lane)).map(|lane| lane.to_string()).collect();
    kept.extend(first.iter().cloned());
    first
}

/// The AI source's `lane` switched on or off by hand: kept as found (`kept`, once it is kept), that its being found
/// after never turns it on (as it would one not found yet: see `first_found`).
pub fn switched_by_hand(lane: &str, kept: &mut Option<Vec<String>>) {
    if let Some(kept) = kept.as_mut().filter(|kept| !kept.iter().any(|had| had == lane)) {
        kept.push(lane.to_string());
    }
}

/// Gives each GPU of `gpus` its number in the module that shows it: the one it was given before, by what it is
/// (`kept`); a GPU not seen before, the lowest no other was given, and is kept with it. (Numbered as Windows listed
/// them, a GPU took another's number, and its settings, as a screen's cable moved from one to the other or an
/// external one came: they were listed in another order.) With none kept yet, each keeps the number counted as before
/// (the order Windows lists them in), that the settings made for it stay its own. Whether any was new.
pub fn slot_gpus(gpus: &mut [crate::reading::GpuInfo], kept: &mut Vec<(String, usize)>) -> bool {
    let first = kept.is_empty();
    let mut new = false;
    for gpu in gpus.iter_mut() {
        if let Some((_, slot)) = kept.iter().find(|(identity, _)| *identity == gpu.identity) {
            gpu.slot = *slot;
            continue;
        }
        if !first {
            gpu.slot = (0..).find(|slot| !kept.iter().any(|(_, taken)| taken == slot)).unwrap();
        }
        kept.push((gpu.identity.clone(), gpu.slot));
        new = true;
    }
    new
}

/// `held` (the settings as they are now) with what `mine` changed from
/// `base` (as they were when `mine` was taken from them): a change made
/// elsewhere meanwhile stands unless `mine` changed the same setting.
/// Compared setting by setting, down to each preference in `view`.
pub fn merged(held: &Settings, base: &Settings, mine: &Settings) -> Settings {
    fn merge(held: &mut serde_json::Value, base: &serde_json::Value, mine: &serde_json::Value) {
        use serde_json::Value;
        match (held, base, mine) {
            (Value::Object(held), Value::Object(base), Value::Object(mine)) => {
                for (key, value) in mine {
                    match (held.get_mut(key), base.get(key)) {
                        (Some(held), Some(base)) => merge(held, base, value),
                        (_, Some(base)) if base == value => {}
                        _ => {
                            held.insert(key.clone(), value.clone());
                        }
                    }
                }
                // Taken out by `mine`.
                for key in base.keys().filter(|key| !mine.contains_key(*key)) {
                    held.remove(key);
                }
            }
            (held, base, mine) => {
                if base != mine {
                    *held = mine.clone();
                }
            }
        }
    }
    let mut value = serde_json::to_value(held).unwrap();
    merge(&mut value, &serde_json::to_value(base).unwrap(), &serde_json::to_value(mine).unwrap());
    // (A number that is none, as one infinite or not a number is written, reads not at all: left as it is held,
    // the rest taken. Read whole, Glance stopped.)
    let (settings, left_out) = read_value(value, held);
    if !left_out.is_empty() {
        #[cfg(windows)]
        crate::journal::note(format!("settings: changed without {}, which could not be kept", left_out.join(", ")));
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widget showing one lane alone says which (its module's id, kept in its form), merged into another or not: what
    /// is read for it whatever the panel's switches say.
    #[test]
    fn a_widget_says_the_lane_it_shows_alone() {
        let layout = |form: &str, lanes| PanelLayout { form: form.into(), scale: 1.0, extra: (0.0, 0.0), lanes, ai_source: None };
        let widget = |layout, parts| WidgetAt { at: (0, 0), layout, pinned: false, click_through: false, game_only: false, ..serde_json::from_value(serde_json::json!({"at": [0, 0], "layout": {"form": "full-1", "scale": 1.0, "extra": [0.0, 0.0]}})).map(|w: WidgetAt| WidgetAt { parts, ..w }).unwrap() };
        assert_eq!(layout("only:devices|full-1", Part::Monitor).alone(), Some("devices"));
        assert_eq!(layout("only:note:7|full-1", Part::Workbench).alone(), Some("note:7"));
        assert_eq!(layout("full-2", Part::Monitor).alone(), None);
        let devices = widget(layout("only:devices|full-1", Part::Monitor), None);
        assert!(devices.shows_alone(Part::Monitor, "devices"));
        assert!(!devices.shows_alone(Part::Monitor, "wsl") && !devices.shows_alone(Part::Workbench, "devices"));
        assert!(!widget(layout("full-2", Part::Monitor), None).shows_alone(Part::Monitor, "devices"));
        let merged = widget(layout(MUSIC_FORM, Part::Monitor), Some(vec![layout(MUSIC_FORM, Part::Monitor), layout("only:time|corner", Part::Workbench)]));
        assert!(merged.shows_alone(Part::Workbench, "time"));
    }

    /// The overlay shows when it is asked to, each way read back as it was set, and offered once it was.
    #[test]
    fn the_overlay_shows_when_asked() {
        for (on, in_game) in [(false, false), (false, true), (true, false), (true, true)] {
            for when in [OverlayShown::Off, OverlayShown::InGame, OverlayShown::Always] {
                let mut overlay = OverlaySettings { on, in_game, ..OverlaySettings::default() };
                overlay.show(when);
                assert_eq!(overlay.shown(), when, "from {on} {in_game}");
                assert!(overlay.offered);
                assert_eq!(overlay.on, when == OverlayShown::Always);
                if when != OverlayShown::Always {
                    assert_eq!(overlay.in_game, when == OverlayShown::InGame);
                }
            }
        }
    }

    /// Each edge's panel is pinned or not on its own: pinned at the left and the top at once, the left unpinned, the
    /// top stays; pinned again along its edge elsewhere, the one before is replaced; another screen's left is its own.
    /// One kept from before with no edge is its screen's and goes as any of that screen's is pinned anew.
    #[test]
    fn pins_each_edges_panel_on_its_own() {
        // (Two screens: x below 1000, and from it.)
        let same = |a: (i32, i32), b: (i32, i32)| (a.0 < 1000) == (b.0 < 1000);
        let mut pinned = Vec::new();
        pin(&mut pinned, (0, 300), Edge::Left, true, same);
        pin(&mut pinned, (500, 0), Edge::Top, true, same);
        assert_eq!(pinned, vec![((0, 300), Some(Edge::Left)), ((500, 0), Some(Edge::Top))]);
        pin(&mut pinned, (1000, 300), Edge::Left, true, same);
        assert_eq!(pinned.len(), 3);
        pin(&mut pinned, (0, 300), Edge::Left, false, same);
        assert_eq!(pinned, vec![((500, 0), Some(Edge::Top)), ((1000, 300), Some(Edge::Left))]);
        pin(&mut pinned, (700, 0), Edge::Top, true, same);
        assert_eq!(pinned, vec![((1000, 300), Some(Edge::Left)), ((700, 0), Some(Edge::Top))]);
        let mut from_before = vec![((0, 300), None)];
        pin(&mut from_before, (0, 500), Edge::Right, true, same);
        assert_eq!(from_before, vec![((0, 500), Some(Edge::Right))]);
    }

    /// A file that does not read whole keeps every part that does: a field of the wrong kind and a widget that does
    /// not read leave the others, and only they are named. (Before, every setting went back to its default, and the
    /// next save wrote over the file.)
    #[test]
    fn a_file_that_does_not_read_whole_keeps_what_does() {
        let widget = |x: i32| serde_json::json!({ "at": [x, 0], "layout": { "form": "music", "scale": 1.0, "extra": [0.0, 0.0] } });
        let mut broken = widget(30);
        broken["layout"]["scale"] = serde_json::json!("large");
        let text = serde_json::json!({
            "skin": "glass",
            "interval_ms": "fast",
            "panel_size": 1.5,
            "widgets": [widget(10), broken, widget(20)],
        })
        .to_string();
        // (Read whole, as it was before, it reads not at all: every setting went back to its default.)
        assert!(serde_json::from_str::<Settings>(&text).is_err());
        let (settings, left_out) = read(&text);
        assert_eq!((settings.skin.as_str(), settings.panel_size), ("glass", 1.5));
        assert_eq!(settings.interval_ms, Settings::default().interval_ms);
        assert_eq!(settings.widgets.iter().map(|widget| widget.at.0).collect::<Vec<_>>(), vec![10, 20]);
        assert_eq!(left_out, vec!["interval_ms".to_string(), "widgets[1]".to_string()]);
        // A file that reads whole names nothing.
        let (_, none) = read(&serde_json::to_string(&settings).unwrap());
        assert!(none.is_empty(), "{none:?}");
    }

    /// Each GPU keeps its number by what it is, listed in whatever order; the first time, each keeps the number
    /// counted from Windows' order; one new takes the lowest free.
    #[test]
    fn a_gpu_keeps_its_number_whatever_order_it_comes_in() {
        let gpu = |identity: &str, slot| crate::reading::GpuInfo { slot, identity: identity.into(), name: String::new(), mem_total: 0, shared_total: 0, integrated: false };
        let slots = |gpus: &[crate::reading::GpuInfo]| gpus.iter().map(|gpu| (gpu.identity.clone(), gpu.slot)).collect::<Vec<_>>();
        let mut kept = Vec::new();
        let mut gpus = [gpu("discrete", 0), gpu("integrated", 2)];
        assert!(slot_gpus(&mut gpus, &mut kept));
        assert_eq!(slots(&gpus), [("discrete".into(), 0), ("integrated".into(), 2)]);
        // Listed the other way round, with an external one: each its own, the new one the lowest free.
        let mut gpus = [gpu("integrated", 0), gpu("external", 1), gpu("discrete", 2)];
        assert!(slot_gpus(&mut gpus, &mut kept));
        assert_eq!(slots(&gpus), [("integrated".into(), 2), ("external".into(), 1), ("discrete".into(), 0)]);
        let mut gpus = [gpu("discrete", 0)];
        assert!(!slot_gpus(&mut gpus, &mut kept));
        assert_eq!(gpus[0].slot, 0);
    }

    /// A source's lane is turned on as it is first found, never again; settings from before keep their lanes.
    #[test]
    fn a_lane_is_turned_on_as_its_source_is_first_found_alone() {
        let mut kept = None;
        assert!(first_found(&["ai:deepseek"], &mut kept, None).is_empty());
        assert_eq!(kept.as_deref(), Some(&["ai:deepseek".to_string()][..]));
        assert_eq!(first_found(&["ai:deepseek", "ai:glm"], &mut kept, None), vec!["ai:glm".to_string()]);
        // (Its lane turned off since, or its key gone and back: found before.)
        assert!(first_found(&["ai:glm"], &mut kept, None).is_empty());
        assert!(first_found(&["ai:deepseek", "ai:glm"], &mut kept, None).is_empty());
        let mut begun = Some(Vec::new());
        assert_eq!(first_found(&["ai:kimi"], &mut begun, None), vec!["ai:kimi".to_string()]);
        // Settings of the Glance before, which kept the providers' keys found: those found before, though their keys
        // are not there now (as they come back, not turned on), with what is found now.
        let mut carried = None;
        assert!(first_found(&["ai:codex"], &mut carried, Some(vec!["ai:deepseek".into()])).is_empty());
        assert!(first_found(&["ai:codex", "ai:deepseek"], &mut carried, None).is_empty());
        assert_eq!(first_found(&["ai:glm"], &mut carried, None), vec!["ai:glm".to_string()]);
    }

    /// A lane switched by hand (off, or on) before its source is found is not turned on as it is found after.
    #[test]
    fn a_lane_switched_by_hand_is_not_turned_on_as_it_is_found() {
        let mut kept = Some(vec!["ai:codex".to_string()]);
        switched_by_hand("ai:claude", &mut kept);
        switched_by_hand("ai:codex", &mut kept);
        assert_eq!(kept.as_deref(), Some(&["ai:codex".to_string(), "ai:claude".to_string()][..]));
        assert!(first_found(&["ai:claude", "ai:codex"], &mut kept, None).is_empty());
        // (Not looked for yet: nothing kept, the lanes as the user left them once it is.)
        let mut unlooked = None;
        switched_by_hand("ai:claude", &mut unlooked);
        assert_eq!(unlooked, None);
    }

    /// Read from its file as Glance reads it: numbers outside what the settings offer brought within it; a file that
    /// does not read whole read in part, the file as it was kept beside it.
    #[test]
    #[cfg(windows)]
    fn loads_from_its_file_as_glance_reads_it() {
        let dir = crate::test_path("settings-load");
        crate::elevation::ensure_folder(&dir).unwrap();
        crate::elevation::write_in_place(&dir, FILE, br#"{ "interval_ms": 1, "close_delay_ms": 99999, "skin": "glass" }"#).unwrap();
        let settings = Settings::load(&dir).unwrap();
        assert_eq!((settings.interval_ms, settings.close_delay_ms, settings.skin.as_str()), (250, 10_000, "glass"));
        assert!(!dir.join(UNREAD).exists());
        let broken = br#"{ "skin": "glass", "interval_ms": "fast" }"#;
        crate::elevation::write_in_place(&dir, FILE, broken).unwrap();
        let settings = Settings::load(&dir).unwrap();
        assert_eq!(settings.skin, "glass");
        assert_eq!(std::fs::read(dir.join(UNREAD)).unwrap(), broken);
        // One not read at all (too large to be one Glance wrote): put aside, not written over by the next save.
        let large = format!(r#"{{ "skin": "glass", "x": "{}" }}"#, "x".repeat(MOST as usize));
        crate::elevation::write_in_place(&dir, FILE, large.as_bytes()).unwrap();
        let settings = Settings::load(&dir).unwrap();
        assert_eq!(settings.skin, Settings::default().skin);
        assert_eq!(settings.station.keep_days, 30, "nothing goes sooner than the user may have said");
        assert!(std::fs::read(dir.join(UNREAD)).unwrap() == large.as_bytes(), "put aside as it was");
        assert!(!saved(&dir));
        // And Glance writes none such.
        let wide = Settings { skin: "x".repeat(MOST as usize), ..Settings::default() };
        assert_eq!(wide.save(&dir).unwrap_err().kind(), std::io::ErrorKind::FileTooLarge);
        assert!(!saved(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Settings another program holds as Glance starts are neither put aside nor written over: they are taken up once they
    /// can be read, with what was changed meanwhile, and nothing on the station goes for its days till then.
    #[test]
    fn settings_that_cannot_be_read_are_taken_up_once_they_can() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = crate::test_path("settings-held");
        let mut own = Settings::begun();
        (own.skin, own.station.keep_days, own.close_delay_ms) = ("paper".into(), 60, 900);
        own.storage_folders = vec!["D:\\Kept".into()];
        own.save(&dir).unwrap();
        // (As a program reads a file it copies: no other may write it or take it away.)
        for sharing in [0, 1] {
            let held = std::fs::File::options().read(true).share_mode(sharing).open(dir.join(FILE)).unwrap();
            assert!(Settings::load(&dir).is_err());
            drop(held);
            assert!(saved(&dir) && !dir.join(UNREAD).exists());
        }
        let held = std::fs::File::options().read(true).share_mode(0).open(dir.join(FILE)).unwrap();
        let mut now = Settings::begun();
        hold_back(&now);
        assert!(station(&now).keep_days > 60);
        now.close_delay_ms = 700;
        now.storage_folders.push("D:\\Added".into());
        assert!(read_at_last(&dir, &mut now).is_err() && held_back());
        drop(held);
        read_at_last(&dir, &mut now).unwrap();
        assert!(!held_back());
        assert_eq!((now.skin.as_str(), now.close_delay_ms, station(&now).keep_days), ("paper", 700, 60));
        assert_eq!(now.storage_folders, ["D:\\Kept", "D:\\Added"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Settings from before the workbench had columns of its own, with a part that does not read: what does read is
    /// carried over as it is from a whole file, the workbench keeping the columns it showed, on the second start too;
    /// and a file written since is not carried over again.
    #[test]
    fn a_damaged_file_from_before_is_carried_over_too() {
        let (mut first, left_out) = read(r#"{ "columns": 3, "interval_ms": "not a number" }"#);
        assert_eq!(left_out, ["interval_ms"]);
        first.carry_over();
        assert_eq!((first.columns, first.workbench_columns), (Some(3), Some(3)));
        assert!(first.places.is_some());
        first.set_columns(Part::Workbench, Some(1));
        let (mut second, left_out) = read(&serde_json::to_string(&first).unwrap());
        assert!(left_out.is_empty(), "{left_out:?}");
        second.carry_over();
        assert_eq!((second.columns, second.workbench_columns), (Some(3), Some(1)));
        // One of today's, damaged, is not taken to be from before.
        let (mut today, _) = read(r#"{ "columns": 3, "workbench_columns": 2, "columns_apart": true, "interval_ms": "not a number" }"#);
        today.carry_over();
        assert_eq!((today.columns, today.workbench_columns), (Some(3), Some(2)));
    }

    /// What Recent files lists, from settings kept before it could be told (0.4's: folders not listed alone) and as
    /// it is kept now: every drive and every folder listed but those not listed. The drives left out, and the folders
    /// listed only, read back as they were written (the folders kept while the switch is off).
    #[test]
    fn reads_what_recent_files_lists() {
        let (older, _) = read_value(serde_json::json!({ "recent_hidden": [r"D:\Private"], "station": { "recent": true } }), &Settings::default());
        assert_eq!((older.recent_hidden.clone(), older.recent_hidden_drives.clone(), older.recent_only, older.recent_folders.clone()), (vec![PathBuf::from(r"D:\Private")], Vec::new(), false, Vec::new()));
        let mut now = older;
        now.recent_hidden_drives.push(HiddenDrive { volume: r"\\?\Volume{1b2c}\".into(), label: "Phone backup".into(), letter: 'E' });
        now.recent_folders.push(PathBuf::from(r"D:\Photos"));
        let (again, left_out) = read_value(serde_json::to_value(&now).unwrap(), &Settings::default());
        assert!(left_out.is_empty());
        assert_eq!((again.recent_hidden_drives, again.recent_only, again.recent_folders), (now.recent_hidden_drives, false, vec![PathBuf::from(r"D:\Photos")]));
    }

    /// A change that is not a number (not kept: written as none at all) is left as it is held, the others taken
    /// (Glance stopped).
    #[test]
    fn a_change_not_a_number_is_left_as_held() {
        let held = Settings { panel_size: 1.25, ..Settings::default() };
        let base = held.clone();
        let mine = Settings { panel_size: f32::NAN, skin: "glass".into(), ..base.clone() };
        let settings = merged(&held, &base, &mine);
        assert_eq!((settings.panel_size, settings.skin.as_str()), (1.25, "glass"));
    }

    /// A number too large to be one (infinite as an f32, written as none at all) is left out alone, not the whole file.
    #[test]
    fn a_number_too_large_is_left_out_alone() {
        let (settings, left_out) = read(r#"{ "skin": "glass", "panel_size": 1e39 }"#);
        assert_eq!(settings.skin, "glass");
        assert_eq!(settings.panel_size, Settings::default().panel_size);
        assert_eq!(left_out, vec!["panel_size".to_string()]);
    }

    /// Each screen keeps a panel's size as it was made there: sized on the small one, the large one stays as it was.
    /// Settings from before have every screen at their one size, and so has a screen not sized apart.
    #[test]
    fn each_screen_keeps_its_own_panel_size() {
        let on = |settings: &Settings, screen| settings.panel_size_on(Part::Monitor, screen);
        let mut settings: Settings = serde_json::from_str(r#"{ "panel_size": 1.25 }"#).unwrap();
        assert_eq!((on(&settings, Some("large")), on(&settings, Some("small")), on(&settings, None)), (1.25, 1.25, 1.25));
        settings.size_panel(Part::Monitor, Some("small"), 0.8);
        assert_eq!((on(&settings, Some("large")), on(&settings, Some("small")), on(&settings, Some("new"))), (1.25, 0.8, 1.25));
        settings.size_panel(Part::Monitor, Some("large"), 1.0);
        let read: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!((on(&read, Some("large")), on(&read, Some("small")), on(&read, Some("new"))), (1.0, 0.8, 1.25));
    }

    /// On one screen the readings and the workbench are each as large as they were made: one sized, the other stays as
    /// it was (on a screen known by no name of its own too). What plays is made larger or smaller by its edges, and has
    /// no such size, whatever the others'.
    #[test]
    fn each_component_keeps_its_own_size_on_a_screen() {
        let mut settings: Settings = serde_json::from_str(r#"{ "panel_size": 1.25 }"#).unwrap();
        for screen in [Some("a"), None] {
            settings.size_panel(Part::Workbench, screen, 0.8);
            assert_eq!((settings.panel_size_on(Part::Workbench, screen), settings.panel_size_on(Part::Monitor, screen)), (0.8, 1.25));
            settings.size_panel(Part::Monitor, screen, 1.5);
            assert_eq!((settings.panel_size_on(Part::Workbench, screen), settings.panel_size_on(Part::Monitor, screen)), (0.8, 1.5));
        }
        settings.size_panel(Part::Music, Some("a"), 1.5);
        assert_eq!(settings.panel_size_on(Part::Music, Some("a")), 1.0);
        let read: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!((read.panel_size_on(Part::Workbench, Some("a")), read.panel_size_on(Part::Monitor, Some("a")), read.panel_size_on(Part::Workbench, None)), (0.8, 1.5, 0.8));
    }

    /// A screen's one size for all it opened (on the way to 0.4.3) is both components' there till each is sized.
    #[test]
    fn a_screens_one_size_is_each_components_till_sized() {
        let mut settings: Settings = serde_json::from_str(r#"{ "panel_size": 1.25, "panel_sizes": { "a": 0.8 } }"#).unwrap();
        settings.carry_over();
        assert_eq!((settings.panel_size_on(Part::Monitor, Some("a")), settings.panel_size_on(Part::Workbench, Some("a")), settings.panel_size_on(Part::Workbench, Some("b"))), (0.8, 0.8, 1.25));
        settings.size_panel(Part::Workbench, Some("a"), 1.5);
        let mut read: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        read.carry_over();
        assert_eq!((read.panel_size_on(Part::Monitor, Some("a")), read.panel_size_on(Part::Workbench, Some("a"))), (0.8, 1.5));
    }

    /// Two screens sized at once from two places (the panel by its corner, the settings window's slider), or two
    /// components on one: all stand.
    #[test]
    fn sizes_made_at_once_all_stand() {
        let base = Settings::default();
        let mut held = base.clone();
        held.size_panel(Part::Workbench, Some("a"), 0.8);
        held.size_panel(Part::Monitor, Some("a"), 0.9);
        let mut mine = base.clone();
        mine.size_panel(Part::Workbench, Some("b"), 1.5);
        let merged = merged(&held, &base, &mine);
        assert_eq!((merged.panel_size_on(Part::Workbench, Some("a")), merged.panel_size_on(Part::Workbench, Some("b")), merged.panel_size_on(Part::Monitor, Some("a"))), (0.8, 1.5, 0.9));
    }

    /// The readings and the workbench are each dealt into the columns chosen for them: the readings' no longer deal the
    /// workbench's unasked. Settings from before have the workbench as it showed, and that once: chosen apart since,
    /// "automatic" among them, it stands.
    #[test]
    fn each_component_keeps_its_own_columns() {
        let mut settings = Settings::default();
        settings.set_columns(Part::Monitor, Some(2));
        assert_eq!((settings.columns_of(Part::Monitor), settings.columns_of(Part::Workbench)), (Some(2), None));
        settings.set_columns(Part::Workbench, Some(3));
        assert_eq!((settings.columns_of(Part::Monitor), settings.columns_of(Part::Workbench)), (Some(2), Some(3)));
        let mut before: Settings = serde_json::from_str(r#"{ "columns": 2 }"#).unwrap();
        before.carry_over();
        assert_eq!(before.columns_of(Part::Workbench), Some(2));
        before.set_columns(Part::Workbench, None);
        let mut read: Settings = serde_json::from_str(&serde_json::to_string(&before).unwrap()).unwrap();
        read.carry_over();
        assert_eq!((read.columns_of(Part::Monitor), read.columns_of(Part::Workbench)), (Some(2), None));
        // (New settings, the readings' chosen and read again: not taken for settings from before.)
        let mut new = Settings::default();
        new.set_columns(Part::Monitor, Some(2));
        let mut read: Settings = serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
        read.carry_over();
        assert_eq!(read.columns_of(Part::Workbench), None);
    }

    #[test]
    fn music_rooms_kept_per_edge() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.music_rooms.at(true), crate::ui::music::PANEL_TOP);
        settings.music_rooms.set(false, (300.0, 120.0));
        let read: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!((read.music_rooms.at(false), read.music_rooms.at(true)), ((300.0, 120.0), crate::ui::music::PANEL_TOP));
    }

    #[test]
    fn a_change_made_elsewhere_stands() {
        let base = Settings::default();
        // The overlay moved from the overlay, a preference changed from the
        // panel, while the settings window, from `base`, changed the size.
        let mut held = base.clone();
        held.overlay.at = (0.25, 0.75);
        held.view = serde_json::json!({ "language": "zh" });
        let mut mine = base.clone();
        mine.panel_size = 1.5;
        let merged = merged(&held, &base, &mine);
        assert_eq!((merged.overlay.at, merged.panel_size), ((0.25, 0.75), 1.5));
        assert_eq!(merged.view["language"], "zh");
        // The same setting changed in both: the window's, made last, stands.
        mine.overlay.at = (1.0, 0.0);
        assert_eq!(super::merged(&held, &base, &mine).overlay.at, (1.0, 0.0));
    }

    /// The file index is on in settings from before it could be turned off, and stays as it is turned.
    #[test]
    fn the_file_index_is_on_unless_turned_off() {
        assert!(Settings::default().file_index);
        assert!(Settings::default().history);
        assert!(serde_json::from_str::<Settings>(r#"{"agent_interface":true}"#).unwrap().history);
        let before: Settings = serde_json::from_str(r#"{"agent_interface":true}"#).unwrap();
        assert!(before.file_index, "settings kept before it was a setting");
        let off: Settings = serde_json::from_str(r#"{"file_index":false}"#).unwrap();
        assert!(!off.file_index);
        let kept: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!kept.file_index);
    }

    /// Search's shortcut is Win+Alt+Space in settings from before it was one; cleared, it stays so; one that cannot be
    /// a shortcut is Win+Alt+Space again.
    #[test]
    fn search_keeps_the_order_last_chosen() {
        use crate::search::{Order, Sort};
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.search_order, Order::default());
        let settings: Settings = serde_json::from_str(r#"{"search_order":{"by":"name","reversed":true}}"#).unwrap();
        assert_eq!(settings.search_order, Order { by: Sort::Name, reversed: true });
        let kept: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(kept.search_order, settings.search_order);
    }

    #[test]
    fn search_keeps_the_engine_chosen() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.web_search, WebSearch::Bing);
        let settings: Settings = serde_json::from_str(r#"{"web_search":"duckduckgo"}"#).unwrap();
        assert_eq!(settings.web_search, WebSearch::DuckDuckGo);
        let kept: Settings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(kept.web_search, settings.web_search);
    }

    #[test]
    fn search_has_its_own_shortcut() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        settings.carry_over();
        assert_eq!(settings.search_shortcut, Some(Shortcut { ctrl: false, alt: true, shift: false, win: true, key: 0x20 }));
        let mut settings: Settings = serde_json::from_str(r#"{"search_shortcut":null}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.search_shortcut, None);
        let mut settings: Settings = serde_json::from_str(r#"{"search_shortcut":{"ctrl":false,"alt":false,"shift":true,"win":false,"key":32}}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.search_shortcut, Some(Shortcut::search()));
    }

    /// The preview's shortcut is Ctrl+Q in settings from before it was one; cleared, it stays so; one without Ctrl or
    /// Alt is Ctrl+Q again.
    #[test]
    fn preview_has_its_own_shortcut() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        settings.carry_over();
        assert_eq!(settings.preview_shortcut, Some(Shortcut { ctrl: true, alt: false, shift: false, win: false, key: u16::from(b'Q') }));
        let mut settings: Settings = serde_json::from_str(r#"{"preview_shortcut":null}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.preview_shortcut, None);
        let mut settings: Settings = serde_json::from_str(r#"{"preview_shortcut":{"ctrl":false,"alt":false,"shift":false,"win":true,"key":81}}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.preview_shortcut, Some(Shortcut::preview()));
        assert!(Shortcut { ctrl: false, alt: true, shift: true, win: false, key: 0x20 }.previews());
    }

    #[test]
    fn takes_only_shortcuts_that_leave_typing_alone() {
        let key = |ctrl, alt, shift, win, key| Shortcut { ctrl, alt, shift, win, key }.usable();
        assert!(Shortcut::default().usable());
        assert!(key(true, false, true, false, u16::from(b'K')));
        assert!(key(false, false, false, true, 0x70));
        // A key alone, or with Shift alone, is typing.
        assert!(!key(false, false, false, false, u16::from(b'K')));
        assert!(!key(false, false, true, false, u16::from(b'K')));
        // Modifiers alone are no shortcut.
        assert!(!key(true, true, false, false, 0x12));
        assert!(!key(true, false, false, false, 0x5B));
    }

    #[test]
    fn each_edge_opens_what_it_holds() {
        use Part::{Monitor, Music, Workbench};
        // At first, every component on an edge of every screen, and opened by hand, the readings.
        let first = Places::default();
        assert_eq!([Edge::Right, Edge::Left, Edge::Top].map(|edge| first.part("a", edge)), [Some(Monitor), Some(Workbench), Some(Music)]);
        assert_eq!(first.by_hand(), (Edge::Right, Monitor));
        // The readings alone, at the right edge.
        let mut places = Places { same: true, every: vec![Hold { edge: Edge::Right, part: Monitor }], screens: Vec::new() };
        assert_eq!(places.part("a", Edge::Right), Some(Monitor));
        assert_eq!(places.lit("b"), Lit::of(&[Edge::Right]));
        // Every screen alike: what one is given, all are.
        places.put("a", Edge::Left, Music, None);
        assert_eq!(places.part("b", Edge::Left), Some(Music));
        // Put on an edge that held something: in its place.
        places.put("a", Edge::Right, Workbench, None);
        assert_eq!(places.part("a", Edge::Right), Some(Workbench));
        assert_eq!(places.holds("a").len(), 2);
        // Moved from another edge onto one that held something: the two change places; onto an empty one, it leaves.
        places.put("a", Edge::Right, Music, Some(("a", Edge::Left)));
        assert_eq!((places.part("a", Edge::Right), places.part("a", Edge::Left)), (Some(Music), Some(Workbench)));
        places.put("a", Edge::Top, Workbench, Some(("a", Edge::Left)));
        assert_eq!((places.part("a", Edge::Top), places.part("a", Edge::Left)), (Some(Workbench), None));
        // Each set apart: one screen changed, the others as they were (one not named, as every screen is).
        places.set_same(false, "a");
        places.take("a", Edge::Top);
        assert_eq!(places.part("a", Edge::Top), None);
        assert_eq!(places.part("b", Edge::Top), Some(Workbench));
        places.put("b", Edge::Left, Monitor, Some(("a", Edge::Right)));
        assert_eq!((places.part("b", Edge::Left), places.part("a", Edge::Right)), (Some(Monitor), None));
        assert!(places.anywhere(Edge::Left));
        assert!(places.shows(Monitor) && places.shows(Music));
        // Alike again, as the screen it was made so from.
        places.set_same(true, "b");
        assert_eq!(places.lit("a"), Lit::of(&[Edge::Left, Edge::Top, Edge::Right]));
        // Opened by hand where no edge opens anything: as the first edge that does.
        assert_eq!(Places { same: true, every: Vec::new(), screens: Vec::new() }.by_hand(), (Edge::Right, Monitor));
        // Opened by hand: from the nearest edge.
        let both = Lit::of(&[Edge::Left, Edge::Right]);
        assert_eq!(both.nearest((0, 0, 1000, 500), (700, 20)), Some(Edge::Right));
        assert_eq!(both.nearest((0, 0, 1000, 500), (300, 20)), Some(Edge::Left));
        assert_eq!(Lit::default().nearest((0, 0, 1000, 500), (300, 20)), None);
    }

    /// A widget made a rail as it was stuck to an edge (up to 0.3.13) shows again what it showed before (stuck now, a
    /// widget keeps what it shows: kept a rail, pulled away it stayed one, and what it showed was lost).
    #[test]
    fn a_widget_made_a_rail_shows_what_it_did() {
        let json = r#"{"widgets":[{"at":[10,20],"layout":{"form":"rail","scale":1.0,"extra":[0.0,0.0]},"stuck":"right","before":{"form":"full-2","scale":1.2,"extra":[4.0,0.0]}}]}"#;
        let mut settings: Settings = serde_json::from_str(json).unwrap();
        settings.carry_over();
        let widget = &settings.widgets[0];
        assert_eq!((widget.layout.form.as_str(), widget.layout.scale, widget.stuck), ("full-2", 1.2, Some(WidgetSide::Right)));
        assert!(!serde_json::to_string(&settings).unwrap().contains("\"before\""));
    }

    /// A widget keeps whose lanes it shows: the readings' as before (nothing said), the workbench's as an older
    /// Glance reads them, the AI component's apart from both; and reads them back so. The AI component's keeps the
    /// source it shows first, said only where it is one.
    #[test]
    fn a_widget_keeps_whose_lanes_it_shows() {
        let kept = |lanes| serde_json::to_value(PanelLayout { form: "full-2".into(), scale: 1.0, extra: (0.0, 0.0), lanes, ai_source: None }).unwrap();
        let source = serde_json::to_value(PanelLayout { form: "across-1".into(), scale: 1.5, extra: (0.0, 0.0), lanes: Part::Ai, ai_source: Some("ai:codex".into()) }).unwrap();
        assert_eq!(source["ai_source"], "ai:codex");
        assert_eq!(serde_json::from_value::<PanelLayout>(source).unwrap().ai_source.as_deref(), Some("ai:codex"));
        assert_eq!(kept(Part::Monitor), serde_json::json!({"form": "full-2", "scale": 1.0, "extra": [0.0, 0.0]}));
        assert_eq!(kept(Part::Workbench)["workbench"], true);
        assert_eq!((kept(Part::Ai)["ai"].clone(), kept(Part::Ai).get("workbench").is_none()), (serde_json::json!(true), true));
        for lanes in [Part::Monitor, Part::Workbench, Part::Ai] {
            assert_eq!(serde_json::from_value::<PanelLayout>(kept(lanes)).unwrap().lanes, lanes);
        }
        let read: WidgetAt = serde_json::from_str(r#"{"at":[10,20],"layout":{"form":"full-2","scale":1.0,"extra":[0.0,0.0],"workbench":true}}"#).unwrap();
        assert_eq!(read.layout.lanes, Part::Workbench);
        assert!(!read.shows_ai());
        let read: WidgetAt = serde_json::from_str(r#"{"at":[10,20],"layout":{"form":"music","scale":1.0,"extra":[0.0,0.0]},"parts":[{"form":"music","scale":1.0,"extra":[0.0,0.0]},{"form":"full-1","scale":1.0,"extra":[0.0,0.0],"ai":true}]}"#).unwrap();
        assert!(read.shows_ai());
    }

    /// A widget showing another PC keeps which (its fingerprint); one showing this PC writes none, and one kept before
    /// there was any reads as showing this PC.
    #[test]
    fn a_widget_keeps_the_pc_it_shows() {
        let read: WidgetAt = serde_json::from_str(r#"{"at":[10,20],"layout":{"form":"full-2","scale":1.0,"extra":[0.0,0.0]}}"#).unwrap();
        assert_eq!(read.pc, None);
        assert!(serde_json::to_value(&read).unwrap().get("pc").is_none());
        let there = WidgetAt { pc: Some("ab12".into()), ..read };
        let kept = serde_json::to_value(&there).unwrap();
        assert_eq!(kept["pc"], "ab12");
        assert_eq!(serde_json::from_value::<WidgetAt>(kept).unwrap(), there);
    }

    #[test]
    fn edges_chosen_before_open_the_readings() {
        let read = |json: &str| {
            let mut settings: Settings = serde_json::from_str(json).unwrap();
            settings.carry_over();
            settings
        };
        // The one edge every screen had.
        let settings = read(r#"{"edge":"left"}"#);
        assert_eq!(settings.places(), &Places { same: true, every: vec![Hold { edge: Edge::Left, part: Part::Monitor }], screens: Vec::new() });
        // Pushing turned off, and screens' seams not: nothing.
        let settings = read(r#"{"edge":"top","sensitivity":"off"}"#);
        assert!(settings.places().every.is_empty());
        assert!(settings.sensitivity == Sensitivity::default());
        // Where screens meet, alone: it opens there.
        let settings = read(r#"{"edge":"top","sensitivity":"off","seam":true}"#);
        assert_eq!(settings.places().part("a", Edge::Top), Some(Part::Monitor));
        // Screens chosen apart, their edges and seams together.
        let settings = read(r#"{"screens":[{"screen":"a","edges":["left"],"seams":["right"]}]}"#);
        assert!(!settings.places().same);
        assert_eq!(settings.places().lit("a"), Lit::of(&[Edge::Left, Edge::Right]));
        assert_eq!(settings.places().lit("b"), Lit::of(&[Edge::Right]));
        // Written as places, the old fields not again; read back as written.
        let written = serde_json::to_string(&settings).unwrap();
        assert!(written.contains("\"places\"") && !written.contains("\"pushed\""));
        assert_eq!(read(&written).places(), settings.places());
        assert!(Settings::default().places().shows(Part::Monitor));
    }

    /// The overlay's outline is on in settings written before it could be turned off, and stays off once turned off.
    #[test]
    fn the_overlay_outline_is_on_unless_turned_off() {
        let before: Settings = serde_json::from_str(r#"{"overlay":{"clear":0.5}}"#).unwrap();
        assert!(before.overlay.outline);
        let off: Settings = serde_json::from_str(r#"{"overlay":{"outline":false}}"#).unwrap();
        assert!(!off.overlay.outline);
        let again: Settings = serde_json::from_value(serde_json::to_value(&off).unwrap()).unwrap();
        assert!(!again.overlay.outline);
    }

    #[test]
    fn a_number_too_large_is_none_glance_wrote() {
        // Read as infinite, it would be written as nothing, and what was
        // written not read again (see `merged`).
        let settings: Settings = serde_json::from_str(r#"{"overlay":{"clear":1e39}}"#).unwrap();
        assert!(serde_json::to_value(&settings).and_then(serde_json::from_value::<Settings>).is_err());
        let sound = Settings::default();
        assert!(serde_json::to_value(&sound).and_then(serde_json::from_value::<Settings>).is_ok());
    }

    #[test]
    fn settings_from_before_take_the_defaults() {
        let mut settings: Settings = serde_json::from_str(r#"{"edge":"right","hotkey":true}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.shortcut, Some(Shortcut::default()));
        assert!(settings.over_fullscreen == OverFullscreen::Shortcut);
        assert_eq!(settings.columns, None);
        // The shortcut switched off before is cleared; one cleared stays so,
        // and its switch is not written again.
        let mut settings: Settings = serde_json::from_str(r#"{"hotkey":false}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.shortcut, None);
        let mut settings: Settings = serde_json::from_str(r#"{"shortcut":null}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.shortcut, None);
        assert!(!serde_json::to_string(&settings).unwrap().contains("hotkey"));
        // The overlay's readings chosen by name, in groups now; the names
        // not written again.
        let mut settings: Settings = serde_json::from_str(r#"{"overlay":{"items":["gpu","network"],"style":"plate"}}"#).unwrap();
        settings.carry_over();
        assert_eq!(settings.overlay.chosen(&[]), ["gpu", "down", "up"]);
        assert!(!serde_json::to_string(&settings).unwrap().contains("\"items\":[\""));
    }
}
