//! How the panel is laid out for a screen, on any platform: how many
//! columns, at what zoom, and the shape it keeps while it is up.

use super::seen::Seen;
use super::theme::Theme;
use super::forms::{Shows, Small};
use super::view::{rail_length, RailSide, RAIL_ROW, RAIL_W};
use super::view::{Detail, Layout, Shape, COLUMN_WIDTH};
use crate::reading::StaticInfo;
use crate::settings::Edge;

/// Closest the panel gets to the ends of the work area (DIPs).
pub const GAP: f32 = 12.0;
/// Columns a panel along a side may spread over before it zooms out instead.
const MAX_COLUMNS: usize = 3;
/// Share of the work area's height a panel opened from the top may take.
const TOP_SHARE: f32 = 0.6;

/// Lays the lanes out for a work area `work` DIPs large, and the zoom that
/// fits the panel into it at the size chosen (`size`, 1 as designed): as
/// many columns as the lanes need to show at that size, up to what the
/// screen allows, and zoomed out from it only if even that is too little.
///
/// The size scales the panel as it shows at 1: one zoomed out to fit the
/// screen at 1 is that much smaller again at less (laid out for more room,
/// it would otherwise be zoomed back to fit the screen, and look the same).
///
/// `columns`, when given (chosen in the settings), is kept instead, as far
/// as the screen's width allows it: chosen, it may be more than a panel
/// along a side takes by itself.
///
/// `rail`: the lane drawn as a rail along the screen's edge instead of in a column (quick launch's), where there is
/// one (see `Layout::with_rail`).
///
/// `wide`: how wide the widest lane is to be drawn (see `view::wide`), its columns as wide where that is wider than
/// they are.
#[allow(clippy::too_many_arguments)]
pub fn arrange(theme: &Theme, edge: Edge, heights: Vec<f32>, wide: f32, work: (f32, f32), columns: Option<usize>, size: f32, rail: Option<usize>) -> (Layout, f32) {
    let (layout, zoom) = fitted(theme, edge, heights.clone(), wide, work, columns, size, rail);
    let (_, at_one) = fitted(theme, edge, heights, wide, work, columns, 1.0, rail);
    (layout, zoom.min(size * at_one))
}

/// The panel laid out at `size` and the zoom that fits it on the screen:
/// laid out for the screen as the panel's own DIPs at that size measure
/// it, the gaps from the screen's ends staying as they are on the screen.
#[allow(clippy::too_many_arguments)]
fn fitted(theme: &Theme, edge: Edge, heights: Vec<f32>, wide: f32, work: (f32, f32), columns: Option<usize>, size: f32, rail: Option<usize>) -> (Layout, f32) {
    let (layout, zoom) = arrange_designed(theme, edge, heights, wide, (work.0 / size, work.1 / size), columns, GAP / size, rail);
    (layout, zoom * size)
}

/// The room a panel has on a work area `work` large, `gap` from its ends:
/// across from its edge it keeps a gap from the far side; along its edge,
/// from both ends. Its width and its height.
/// The largest size, up to `most`, at which the panel still grows: past it
/// the screen holds no more of it (see `arrange`). In hundredths, as sizes
/// are chosen.
#[allow(clippy::too_many_arguments)]
pub fn largest(theme: &Theme, edge: Edge, heights: &[f32], wide: f32, work: (f32, f32), columns: Option<usize>, most: f32, rail: Option<usize>) -> f32 {
    let (_, at_one) = fitted(theme, edge, heights.to_vec(), wide, work, columns, 1.0, rail);
    let grows = |size: f32| size * at_one <= fitted(theme, edge, heights.to_vec(), wide, work, columns, size, rail).1 + 1e-4;
    let mut size = (most * 100.0).round() as i32;
    while size > 100 && !grows(size as f32 / 100.0) {
        size -= 1;
    }
    size as f32 / 100.0
}

fn room(theme: &Theme, edge: Edge, work: (f32, f32), gap: f32) -> (f32, f32) {
    match edge {
        Edge::Left | Edge::Right => (work.0 - gap - theme.inset, work.1 - 2.0 * gap),
        // Along the top the panel grows sideways instead, and no lower than a
        // share of the screen.
        Edge::Top => (work.0 - 2.0 * gap, work.1 * TOP_SHARE - gap - theme.inset),
    }
}

#[allow(clippy::too_many_arguments)]
fn arrange_designed(theme: &Theme, edge: Edge, heights: Vec<f32>, wide: f32, work: (f32, f32), columns: Option<usize>, gap: f32, rail: Option<usize>) -> (Layout, f32) {
    let (room_width, room) = room(theme, edge, work, gap);
    // A rail down a side as long as all quick launch holds takes, as far as the screen allows (scrolled along past
    // that): with few lanes beside it, or none, a thing or two showed and the rest were out of sight.
    let rail_long = rail_length(crate::station::apps::shown().len(), crate::station::apps::always_named()).min(room - theme.outer.0 - theme.outer.2);
    // The rail's lane out of the columns, the room it takes out of theirs.
    let side = match edge {
        Edge::Left => RailSide::Start,
        Edge::Right => RailSide::End,
        Edge::Top => RailSide::Bottom,
    };
    let mut heights = heights;
    let rail = rail.filter(|at| *at < heights.len()).map(|at| {
        heights.remove(at);
        (at, side)
    });
    let (room_width, room) = match rail.map(|(_, side)| side) {
        Some(RailSide::Start | RailSide::End) => (room_width - RAIL_W - theme.column_gap, room + theme.bar_gap + theme.bar_height),
        Some(RailSide::Bottom) => (room_width, room + theme.bar_gap + theme.bar_height - RAIL_ROW - theme.lane_gap),
        None => (room_width, room),
    };
    // As many columns as fit across, and along a side no more than a few.
    let fit = (((room_width + theme.column_gap) / (COLUMN_WIDTH.max(wide) + theme.column_gap)) as usize).max(1);
    let max_columns = if edge == Edge::Top { fit } else { fit.min(MAX_COLUMNS) };
    let layout = match columns {
        Some(columns) => Layout::with_columns(heights, columns.min(fit), theme),
        None => Layout::new(heights, room, max_columns, theme),
    }
    .widened(wide);
    let layout = match rail {
        Some((at, side)) => layout.with_rail(at, side, rail_long),
        None => layout,
    };
    // Zoomed out only if even the most columns are too tall, or one is too wide (the rail's room given back to
    // measure the whole).
    let (whole_width, whole_height) = match rail.map(|(_, side)| side) {
        Some(RailSide::Start | RailSide::End) => (room_width + RAIL_W + theme.column_gap, room - theme.bar_gap - theme.bar_height),
        Some(RailSide::Bottom) => (room_width, room - theme.bar_gap - theme.bar_height + RAIL_ROW + theme.lane_gap),
        None => (room_width, room),
    };
    let zoom = (whole_height / layout.height()).min(whole_width / layout.width()).min(1.0);
    (layout, zoom)
}

/// A lane's height with all of it, and compact.
/// A lane's heights: with all of it, compact, and with all of it given the room to tell more of what it shows (the
/// devices' lane naming its devices: see `view::Devices`), as tall as with all of it where it tells no more.
pub type Heights = [f32; 3];

fn at(heights: &Heights, detail: Detail) -> f32 {
    match detail {
        Detail::Full => heights[0],
        Detail::Compact | Detail::Shape(_) => heights[1],
    }
}

/// What the whole panel is laid out as: its lanes, all of each or compact,
/// in so many columns; or one of the small layouts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Form {
    Lanes { detail: Detail, columns: usize },
    Small(Small),
}

impl Form {
    /// How much it shows, 0 the most: forms of one level show the same,
    /// laid out differently (in columns, tiles across or down, a strip or
    /// a rail).
    pub fn level(self) -> u8 {
        match self {
            Form::Lanes { detail: Detail::Full, .. } => 0,
            Form::Lanes { detail: Detail::Compact | Detail::Shape(_), .. } => 1,
            Form::Small(Small::Tiles { .. }) => 2,
            Form::Small(Small::Corner | Small::Tall) => 3,
            Form::Small(Small::Strip { rich: true } | Small::Rail | Small::Dock { .. }) => 4,
            Form::Small(Small::Strip { rich: false }) => 5,
            Form::Small(Small::Micro) => 6,
        }
    }

    /// The name it is kept under in the settings.
    pub fn key(self) -> String {
        match self {
            Form::Lanes { detail: Detail::Full, columns } => format!("full-{columns}"),
            Form::Lanes { detail: Detail::Compact, columns } => format!("compact-{columns}"),
            Form::Lanes { detail: Detail::Shape(shape), columns } => format!("{}-{columns}", shape.key()),
            Form::Small(small) => small.key(),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let lanes = |detail, columns: &str| Some(Form::Lanes { detail, columns: columns.parse().ok().filter(|&c| c > 0)? });
        if let Some(columns) = key.strip_prefix("full-") {
            return lanes(Detail::Full, columns);
        }
        if let Some(columns) = key.strip_prefix("compact-") {
            return lanes(Detail::Compact, columns);
        }
        for shape in [Shape::Across, Shape::Down, Shape::Least] {
            if let Some(columns) = key.strip_prefix(shape.key()).and_then(|rest| rest.strip_prefix('-')) {
                return lanes(Detail::Shape(shape), columns);
            }
        }
        Small::from_key(key).map(Form::Small)
    }
}

/// A form as the panel shows it: at a scale (1 as designed), and so many
/// DIPs wider and taller than designed, its parts spread over the room.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Choice {
    pub form: Form,
    pub scale: f32,
    pub extra: (f32, f32),
}

impl Choice {
    /// As the settings keep it.
    pub fn kept(self) -> crate::settings::PanelLayout {
        crate::settings::PanelLayout { form: self.form.key(), scale: self.scale, extra: self.extra, lanes: crate::settings::Part::Monitor, ai_source: None }
    }

    /// From the settings; none where its form is not one there is.
    pub fn from_kept(kept: &crate::settings::PanelLayout) -> Option<Self> {
        Some(Choice { form: Form::from_key(&kept.form)?, scale: kept.scale, extra: kept.extra })
    }
}

/// The most a form is scaled up: a larger panel shows more, not larger type.
const MOST_SCALE: f32 = 1.3;
/// The least the lanes are scaled down to before fewer of their parts show:
/// a panel made a little smaller is the same panel, smaller.
const LANES_FLOOR: f32 = 0.8;
/// Within its level, a form shown keeps being shown unless another covers
/// this much more of the room: no flicker between two layouts where they
/// cover about as much. (At a twentieth more, tiles three across and two
/// across swapped back and forth as a corner was dragged across the line
/// between them, the hand never quite still.)
const STICK: f32 = 1.25;
/// A level showing more than the one shown comes back only once one of its
/// forms fits the room at this much more than its least scale: it left as it
/// no longer fitted at that least, and a room about that size keeps whichever
/// level it came with, however the room was reached. (Measured against the
/// room the level shown was taken in instead, a room grown a long way one way
/// and a little less the other kept a narrow form stretched across a wide
/// one; and a hand going to and fro moved that room with it.)
const UP: f32 = 1.15;

/// How much taller a form of lanes may be drawn than designed, at least (its lanes taking more to tell more of what
/// they show: as far as they take).
const STRETCH_DOWN: f32 = 60.0;

/// A form the panel offers, its size as designed, how much wider and
/// taller it may be drawn, and the least it may be scaled to.
#[derive(Clone, Copy, Debug)]
struct Rung {
    form: Form,
    size: (f32, f32),
    stretch: (f32, f32),
    floor: f32,
}

/// Every form the panel offers for its lanes and readings, the most shown
/// first: all of each lane in three columns down to one, compact in three
/// down to one, then the small layouts.
pub struct Ladder {
    rungs: Vec<Rung>,
}

impl Ladder {
    /// The forms for `lanes`, the widest of them `wide` wide (see `arrange`), and the readings `shows`.
    pub fn new(theme: &Theme, lanes: &[Heights], wide: f32, shows: Shows) -> Self {
        let mut rungs = Vec::new();
        for detail in [Detail::Full, Detail::Compact] {
            for columns in (1..=MAX_COLUMNS.min(lanes.len())).rev() {
                let layout = Layout::with_columns(lanes.iter().map(|heights| at(heights, detail)).collect(), columns, theme).widened(wide);
                // (Down, as far as its lanes take to tell more, where that is further: the column taking most.)
                let more = match detail {
                    Detail::Full => (0..layout.columns)
                        .map(|column| {
                            let end = layout.cuts.get(column + 1).copied().unwrap_or(lanes.len());
                            lanes[layout.cuts[column]..end].iter().map(|heights| (heights[2] - heights[0]).max(0.0)).sum::<f32>()
                        })
                        .fold(0.0, f32::max),
                    _ => 0.0,
                };
                rungs.push(Rung {
                    form: Form::Lanes { detail, columns },
                    size: (layout.width(), layout.height()),
                    stretch: (120.0 * columns as f32, STRETCH_DOWN.max(more)),
                    floor: LANES_FLOOR,
                });
            }
        }
        // (The small layouts show readings: with none to show (the workbench's station, notes, quick launch), none
        // offered. Sized down, such a widget went to one, and showed nothing.)
        // (The AI component's sources, as its dock.)
        for small in Small::ladder(shows) {
            // (With room for the PC a widget shows named in it, where it names one: see `Small::named_room`.)
            let ((w, h), (across, down)) = (small.size_within(shows, theme.radius), small.named_room(theme.named));
            rungs.push(Rung { form: Form::Small(small), size: (w + across, h + down), stretch: small.stretch(), floor: small.floor() });
        }
        Ladder { rungs }
    }

    fn rung(&self, form: Form) -> Option<&Rung> {
        self.rungs.iter().find(|rung| rung.form == form)
    }

    /// What shows in `room` (DIPs): as much as fits. Of the forms that fit
    /// in it at their least scale or larger, those of the level showing the
    /// most (see `Form::level`); of these, the one covering the most of the
    /// room, scaled up as far as it fits (to `MOST_SCALE`) and stretched into
    /// what is left, though `shown` (the form shown, as it is sized) stays
    /// unless another covers clearly more (see `STICK`). A level showing
    /// more than `shown`'s counts only where it fits at `UP` times its least
    /// scale. Where none fits, the smallest at its least.
    ///
    /// The less room, the less shows: as the room shrinks (or grows) both
    /// ways, the level only goes down (or up), never back.
    ///
    /// None is drawn shorter than `least` (DIPs) on both sides: a widget's
    /// buttons go in a row along one (see `widget::fit_buttons`). Where none
    /// fits, the smallest of those at the least scale it is that long at.
    pub fn choose(&self, room: (f32, f32), shown: Option<Shown>, least: f32) -> Choice {
        let area = (room.0 * room.1).max(1.0);
        let fitting: Vec<(Choice, f32)> = self
            .rungs
            .iter()
            .filter_map(|rung| {
                let fit = (room.0 / rung.size.0).min(room.1 / rung.size.1);
                let richer = shown.is_some_and(|shown| rung.form.level() < shown.form.level());
                (fit >= rung.floor * if richer { UP } else { 1.0 }).then(|| {
                    let choice = fill(rung, room, fit.min(MOST_SCALE));
                    let (w, h) = self.drawn(choice);
                    (choice, w * h / area)
                })
            })
            .filter(|(choice, _)| self.long_enough(*choice, least))
            .collect();
        let Some(level) = fitting.iter().map(|(choice, _)| choice.form.level()).min() else {
            return self.least(least);
        };
        let mine = fitting.iter().filter(|(choice, _)| choice.form.level() == level);
        let best = mine.clone().fold(None::<&(Choice, f32)>, |best, this| match best {
            Some(best) if best.1 >= this.1 => Some(best),
            _ => Some(this),
        });
        let (best, covered) = *best.unwrap();
        match mine.clone().find(|(choice, _)| shown.is_some_and(|shown| shown.form == choice.form)) {
            Some((kept, kept_covered)) if covered < kept_covered * STICK => *kept,
            _ => best,
        }
    }

    /// Whether `choice` is drawn `least` long (DIPs) on one side at least.
    fn long_enough(&self, choice: Choice, least: f32) -> bool {
        let (w, h) = self.drawn(choice);
        w.max(h) + 0.01 >= least
    }

    /// The smallest form at its least scale drawn `least` long on a side (see `choose`), scaled up to that where its
    /// least is shorter; where none can be, the first.
    fn least(&self, least: f32) -> Choice {
        let at = |rung: &Rung| Choice { form: rung.form, scale: rung.floor.max(least / rung.size.0.max(rung.size.1)), extra: (0.0, 0.0) };
        self.rungs.iter().rev().map(at).find(|choice| choice.scale <= MOST_SCALE).unwrap_or_else(|| at(&self.rungs[0]))
    }

    /// `choice` as this ladder has it, its stretch held to its form's. A
    /// form no longer offered (fewer lanes, other readings) gives way to its
    /// nearest: the lanes in fewer columns, tiles as many across; else the
    /// first form there is.
    pub fn keep(&self, choice: Choice) -> Choice {
        let offered = |form: &Form| self.rung(*form).is_some();
        let form = match choice.form {
            form if offered(&form) => Some(form),
            Form::Lanes { detail, columns } => (1..columns).rev().map(|columns| Form::Lanes { detail, columns }).find(offered),
            Form::Small(Small::Tiles { across, .. }) => self.rungs.iter().map(|rung| rung.form).find(|form| matches!(form, Form::Small(Small::Tiles { across: a, .. }) if *a == across)),
            Form::Small(_) => None,
        }
        .unwrap_or_else(|| self.rungs[0].form);
        let rung = self.rung(form).unwrap();
        Choice { form, scale: choice.scale.clamp(rung.floor, MOST_SCALE), extra: (choice.extra.0.clamp(0.0, rung.stretch.0), choice.extra.1.clamp(0.0, rung.stretch.1)) }
    }

    /// How large `choice` is drawn (the panel's own DIPs at the size chosen).
    pub fn drawn(&self, choice: Choice) -> (f32, f32) {
        let size = self.rung(choice.form).map_or((0.0, 0.0), |rung| rung.size);
        ((size.0 + choice.extra.0) * choice.scale, (size.1 + choice.extra.1) * choice.scale)
    }

    /// The form's size as designed, stretched by `choice`'s extra.
    pub fn stretched(&self, choice: Choice) -> (f32, f32) {
        let size = self.rung(choice.form).map_or((0.0, 0.0), |rung| rung.size);
        (size.0 + choice.extra.0, size.1 + choice.extra.1)
    }
}

/// `rung` at `scale`, stretched as far as it may into `room`.
fn fill(rung: &Rung, room: (f32, f32), scale: f32) -> Choice {
    let extra = (
        (room.0 / scale - rung.size.0).clamp(0.0, rung.stretch.0),
        (room.1 / scale - rung.size.1).clamp(0.0, rung.stretch.1),
    );
    Choice { form: rung.form, scale, extra }
}

/// The form shown and the room (DIPs) it was taken in.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shown {
    pub form: Form,
    pub taken: (f32, f32),
}

impl Shown {
    /// What shows once `form` is chosen in `room`, after `before`.
    pub fn after(before: Option<Shown>, form: Form, room: (f32, f32)) -> Shown {
        match before {
            Some(before) if before.form == form => before,
            _ => Shown { form, taken: room },
        }
    }
}

/// What a panel is laid out as.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    /// By itself: all of each lane, as many columns as the screen needs.
    Itself,
    /// As it was kept (see `Choice`).
    Kept(Choice),
    /// What shows in a room this large (DIPs on the screen), as it is sized
    /// by its edges, and what it showed (see `Ladder::choose`).
    Room((f32, f32), Option<Shown>),
}

/// A panel while it is up: laid out once, as it opened, and held. Its
/// size, its columns, its zoom and each lane's box stay as they were; a
/// reading the machine shows for the first time joins its lane at once
/// only where the lane's box has room for it, and anything that would need
/// more waits for the next opening. A reading gone stays in its place,
/// unread. (Settings changed while it is up lay it out afresh, holding
/// what it held: see `Seen::join`.)
pub struct Opening {
    /// Its lanes laid out (for a small layout, all of each in one column,
    /// unshown).
    pub layout: Layout,
    pub zoom: f32,
    /// What it shows: none, laid out by itself (all of each lane, as many
    /// columns as the screen needs; see `arrange`).
    pub choice: Option<Choice>,
    /// Its size, its own DIPs (as drawn at `zoom`).
    pub size: (f32, f32),
    /// The lanes it opened with, by module.
    lanes: Vec<String>,
    /// What its lanes hold.
    pub seen: Seen,
}

impl Opening {
    /// The same, its lanes able to be drawn shorter by `gives`, those with a list at their foot taking what their column
    /// is made taller by (see `view::gives`, `Layout::giving`).
    pub fn giving(mut self, gives: Vec<super::view::Give>) -> Self {
        self.layout = self.layout.giving(gives);
        self
    }

    /// Its lanes, by module, in the order `layout.lanes()` places them.
    pub fn lane_ids(&self) -> &[String] {
        &self.lanes
    }

    /// Lays out `lanes` (each by module, with its heights when holding what
    /// `seen` holds, the widest `wide` wide: see `arrange`) and what the small
    /// layouts show (`shows`) for a work area `work` DIPs large, at the size
    /// chosen, as `want` says: by itself, in `columns` if chosen (see
    /// `arrange`); else as far as the screen holds what is wanted, and
    /// otherwise what best fills the screen. A form chosen or kept is
    /// drawn `least` long (DIPs on the screen) on a side at least (see
    /// `Ladder::choose`).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        theme: &Theme,
        edge: Edge,
        lanes: &[(&str, Heights)],
        wide: f32,
        shows: Shows,
        work: (f32, f32),
        columns: Option<usize>,
        size: f32,
        want: Want,
        seen: Seen,
        least: f32,
    ) -> Self {
        let heights: Vec<Heights> = lanes.iter().map(|(_, heights)| *heights).collect();
        let ids: Vec<String> = lanes.iter().map(|(id, _)| id.to_string()).collect();
        let ladder = Ladder::new(theme, &heights, wide, shows);
        // As it is laid out itself: quick launch, at the panel's edge, as its rail.
        let itself = |ids: Vec<String>, seen: Seen| {
            let rail = ids.iter().position(|id| id == "apps");
            let (layout, zoom) = arrange(theme, edge, heights.iter().map(|heights| heights[0]).collect(), wide, work, columns, size, rail);
            Opening { size: (layout.width(), layout.height()), layout, zoom, choice: None, lanes: ids, seen }
        };
        let kept = match want {
            Want::Itself => return itself(ids, seen),
            // Nothing to show, no lane nor reading (every one switched off): no form to keep or choose, laid out as
            // itself (the settings' preview of it took the first of no forms, and Glance ended).
            _ if ladder.rungs.is_empty() => return itself(ids, seen),
            // (Kept shorter than that, as it was made before its buttons were held to: chosen again in as much room.)
            Want::Kept(choice) => match ladder.keep(choice) {
                kept if ladder.long_enough(kept, least / size) => kept,
                kept => ladder.choose(ladder.drawn(kept), Some(Shown { form: kept.form, taken: ladder.drawn(kept) }), least / size),
            },
            Want::Room((width, height), shown) => ladder.choose((width / size, height / size), shown.map(|shown| Shown { taken: (shown.taken.0 / size, shown.taken.1 / size), ..shown }), least / size),
        };
        let (room_width, room_height) = room(theme, edge, (work.0 / size, work.1 / size), GAP / size);
        let drawn = ladder.drawn(kept);
        let choice = if drawn.0 <= room_width + 0.5 && drawn.1 <= room_height + 0.5 { kept } else { ladder.choose((room_width, room_height), Some(Shown { form: kept.form, taken: (room_width, room_height) }), least / size) };
        let stretched = ladder.stretched(choice);
        // At its scale, unless the screen cannot hold even the least of it.
        let zoom = size * choice.scale * (room_width / (stretched.0 * choice.scale)).min(room_height / (stretched.1 * choice.scale)).min(1.0);
        let layout = match choice.form {
            Form::Lanes { detail, columns } => {
                let designed = Layout::with_columns(heights.iter().map(|heights| at(heights, detail)).collect(), columns, theme).widened(wide);
                // (Compact, the lanes tell no more.)
                let tells = heights.iter().map(|heights| if detail == Detail::Full { (heights[2] - heights[0]).max(0.0) } else { 0.0 }).collect();
                designed.stretched(choice.extra).telling(tells)
            }
            Form::Small(_) => Layout::with_columns(heights.iter().map(|heights| heights[0]).collect(), 1, theme),
        };
        Opening { layout, zoom, choice: Some(choice), size: stretched, lanes: ids, seen }
    }

    /// How much of each lane it shows.
    pub fn detail(&self) -> Detail {
        match self.choice.map(|choice| choice.form) {
            Some(Form::Lanes { detail, .. }) => detail,
            _ => Detail::Full,
        }
    }

    /// The small layout it shows, if it shows one.
    pub fn small(&self) -> Option<Small> {
        match self.choice?.form {
            Form::Small(small) => Some(small),
            Form::Lanes { .. } => None,
        }
    }

    /// Takes in what the machine has shown since (`now`), lane by lane,
    /// where it fits the lane's box: `height` is a lane's height at a
    /// detail holding a given set of readings.
    /// Whether it lays out the lanes `lanes` (by module, in any order): none come since it was laid out, none gone.
    pub fn lays_out(&self, lanes: &[String]) -> bool {
        let mut laid: Vec<&String> = self.lanes.iter().collect();
        let mut told: Vec<&String> = lanes.iter().collect();
        laid.sort();
        told.sort();
        laid == told
    }

    /// Whether a lane holds more now than its box (`height` as in `grow`): what it held grown with nothing more seen
    /// (devices it held come back, more of them than it was laid out with).
    pub fn overflows(&self, height: impl Fn(&str, &Seen, Detail) -> Option<f32>) -> bool {
        if self.small().is_some() {
            return false;
        }
        let detail = self.detail();
        self.lanes.iter().zip(&self.layout.lanes()).any(|(id, area)| height(id, &self.seen, detail).is_some_and(|height| height > area.h + 0.5))
    }

    pub fn grow(&mut self, now: &Seen, info: &StaticInfo, height: impl Fn(&str, &Seen, Detail) -> Option<f32>) {
        self.seen.rename(now);
        if self.small().is_some() {
            return;
        }
        let detail = self.detail();
        let boxes = self.layout.lanes();
        for (id, area) in self.lanes.iter().zip(&boxes) {
            // A reading at a time: each that fits is taken, whether or not
            // the others do.
            for item in self.seen.news(now, id, info) {
                let grown = self.seen.with(&item, now);
                if height(id, &grown, detail).is_some_and(|height| height <= area.h) {
                    self.seen = grown;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::forms::Tally;
    use crate::ui::theme::Skin;

    #[test]
    fn fits_narrow_and_short_screens() {
        let theme = Theme::new(Skin::Paper, false);
        // A portrait screen 600 DIPs wide holds one column, not three.
        let (layout, zoom) = arrange(&theme, Edge::Right, vec![400.0; 6], 0.0, (600.0, 1000.0), None, 1.0, None);
        assert_eq!(layout.columns, 1);
        assert!(zoom < 1.0 && layout.height() * zoom <= 1000.0 - 2.0 * GAP + 0.01);
        // Narrower than a column: the column is zoomed to fit across.
        let (layout, zoom) = arrange(&theme, Edge::Top, vec![100.0], 0.0, (300.0, 1000.0), None, 1.0, None);
        assert!(layout.width() * zoom <= 300.0 - 2.0 * GAP + 0.01);
        assert!(zoom.is_finite() && zoom > 0.0);
    }

    /// Quick launch alone, as a rail down a side, or with one short lane beside it: tall enough for its foot and a
    /// thing over it, within the panel.
    #[test]
    fn a_rail_alone_has_room_for_its_foot() {
        let theme = Theme::new(Skin::Fluent, false);
        for (heights, rail) in [(vec![120.0], 0), (vec![40.0, 120.0, 40.0], 1)] {
            for edge in [Edge::Left, Edge::Right] {
                let (layout, _) = arrange(&theme, edge, heights.clone(), 0.0, (1920.0, 1080.0), None, 1.0, Some(rail));
                let lanes = layout.lanes();
                let area = lanes[rail];
                assert!(area.h >= crate::ui::view::RAIL_LEAST, "{edge:?} {heights:?}: {area:?}");
                assert!(area.y + area.h <= layout.height() + 0.01, "{edge:?} {heights:?}: {area:?} past {}", layout.height());
            }
        }
    }

    /// Quick launch alone, as a rail down a side: as long as its things take, all of them shown, and on a screen too
    /// short for them, as long as the screen allows (the rest scrolled to), not zoomed out.
    #[test]
    fn a_rail_alone_is_as_long_as_its_things() {
        let theme = Theme::new(Skin::Fluent, false);
        let app = |at: usize| crate::station::apps::App { target: format!("C:\\{at}.exe"), name: at.to_string(), alias: None };
        crate::station::apps::pretend((0..6).map(app).collect());
        for edge in [Edge::Left, Edge::Right] {
            let (layout, zoom) = arrange(&theme, edge, vec![120.0], 0.0, (1920.0, 1080.0), None, 1.0, Some(0));
            assert!(layout.lanes()[0].h >= rail_length(6, false) - 0.01, "{edge:?}: {:?}", layout.lanes()[0]);
            assert_eq!(zoom, 1.0);
        }
        crate::station::apps::pretend((0..60).map(app).collect());
        let (layout, zoom) = arrange(&theme, Edge::Right, vec![120.0], 0.0, (1920.0, 1080.0), None, 1.0, Some(0));
        assert!(layout.height() <= 1080.0 && layout.lanes()[0].h > rail_length(6, false), "{:?} in {}", layout.lanes()[0], layout.height());
        assert_eq!(zoom, 1.0);
        crate::station::apps::pretend(Vec::new());
    }

    #[test]
    fn keeps_the_columns_chosen_as_far_as_the_screen_is_wide() {
        let theme = Theme::new(Skin::Paper, false);
        // Lanes that fit one column on a tall screen: four chosen, four taken,
        // more than a side takes by itself.
        let (layout, _) = arrange(&theme, Edge::Right, vec![100.0; 6], 0.0, (3000.0, 2000.0), Some(4), 1.0, None);
        assert_eq!(layout.columns, 4);
        // On a screen that holds two across, two.
        let two = 2.0 * COLUMN_WIDTH + theme.column_gap + GAP + theme.inset + 1.0;
        let (layout, _) = arrange(&theme, Edge::Right, vec![100.0; 6], 0.0, (two, 2000.0), Some(4), 1.0, None);
        assert_eq!(layout.columns, 2);
        // One chosen and too tall for the screen: one, zoomed out.
        let (layout, zoom) = arrange(&theme, Edge::Right, vec![400.0; 6], 0.0, (3000.0, 1000.0), Some(1), 1.0, None);
        assert_eq!(layout.columns, 1);
        assert!(zoom < 1.0);
    }

    /// On every skin, two columns take the room of two and their gap, and of the panel's inset from its edge: just
    /// that room holds two, a little less holds one. (On paper both are none, and a layout that forgot them passed.)
    #[test]
    fn columns_take_their_gaps_and_inset_on_every_skin() {
        for skin in [Skin::Paper, Skin::Fluent, Skin::Glass] {
            let theme = Theme::new(skin, false);
            let two = 2.0 * COLUMN_WIDTH + theme.column_gap + GAP + theme.inset;
            let (layout, _) = arrange(&theme, Edge::Right, vec![100.0; 6], 0.0, (two + 0.5, 2000.0), Some(4), 1.0, None);
            assert_eq!(layout.columns, 2, "{skin:?}");
            let (layout, _) = arrange(&theme, Edge::Right, vec![100.0; 6], 0.0, (two - 2.0, 2000.0), Some(4), 1.0, None);
            assert_eq!(layout.columns, 1, "{skin:?}");
        }
    }

    #[test]
    fn grows_to_the_size_chosen_as_far_as_the_screen_allows() {
        let theme = Theme::new(Skin::Paper, false);
        // Half again as large, with room for it.
        let (layout, zoom) = arrange(&theme, Edge::Right, vec![300.0], 0.0, (3000.0, 2000.0), None, 1.5, None);
        assert_eq!((layout.columns, zoom), (1, 1.5));
        // Twice as large on a screen with room for less: as large as fits.
        let (layout, zoom) = arrange(&theme, Edge::Right, vec![600.0], 0.0, (400.0, 1000.0), Some(1), 2.0, None);
        assert!(zoom < 2.0 && layout.height() * zoom <= 1000.0 - 2.0 * GAP + 0.01);
    }

    #[test]
    fn a_panel_filling_the_screen_shrinks_with_its_size() {
        let theme = Theme::new(Skin::Paper, false);
        // One column too tall for the screen: zoomed to fit at 1, and three
        // quarters of that at three quarters, not zoomed back to fit.
        let lanes = || vec![400.0; 6];
        let (_, one) = arrange(&theme, Edge::Right, lanes(), 0.0, (3000.0, 1000.0), Some(1), 1.0, None);
        let (_, less) = arrange(&theme, Edge::Right, lanes(), 0.0, (3000.0, 1000.0), Some(1), 0.75, None);
        assert!(one < 1.0);
        assert!((less - 0.75 * one).abs() < 1e-4);
    }

    /// Six lanes 300 DIPs tall with all of each, 150 compact.
    fn lanes() -> Vec<Heights> {
        vec![[300.0, 150.0, 300.0]; 6]
    }

    #[test]
    fn a_large_room_shows_all_of_each_lane_and_a_small_one_rings() {
        let theme = Theme::new(Skin::Paper, false);
        let ladder = Ladder::new(&theme, &lanes(), 0.0, Shows::Readings(Tally::of(6)));
        let three = Ladder::new(&theme, &lanes(), 0.0, Shows::Readings(Tally::of(6))).drawn(Choice { form: Form::Lanes { detail: Detail::Full, columns: 3 }, scale: 1.0, extra: (0.0, 0.0) });
        assert_eq!(ladder.choose(three, None, 0.0).form, Form::Lanes { detail: Detail::Full, columns: 3 });
        assert_eq!(ladder.choose((130.0, 40.0), None, 0.0).form, Form::Small(Small::Micro));
        assert_eq!(ladder.choose((90.0, 320.0), None, 0.0).form, Form::Small(Small::Rail));
        // With no readings to show small (the workbench's lanes), sized down, still its lanes, at their least.
        let none = Ladder::new(&theme, &lanes(), 0.0, Shows::Readings(Tally::of(0)));
        assert!(matches!(none.choose((130.0, 40.0), None, 0.0).form, Form::Lanes { .. }));
        assert!(matches!(ladder.choose((700.0, 36.0), None, 0.0).form, Form::Small(Small::Strip { .. })));
    }

    /// A widget's forms are long enough on a side for its buttons' row: in a room smaller than that both ways, or as a
    /// form kept from before shorter, the least form that is, at the least scale that makes it so.
    #[test]
    fn no_form_is_shorter_both_ways_than_a_widgets_buttons() {
        let theme = Theme::new(Skin::Paper, false);
        let row = 126.0;
        for shows in [Shows::Readings(Tally::of(1)), Shows::Readings(Tally::of(6)), Shows::Ai(1, false), Shows::Ai(3, true)] {
            let ladder = Ladder::new(&theme, &lanes(), 0.0, shows);
            for room in [(40.0, 40.0), (90.0, 90.0), (126.0, 40.0), (40.0, 126.0), (130.0, 60.0), (60.0, 200.0), (300.0, 200.0)] {
                let (w, h) = ladder.drawn(ladder.choose(room, None, row));
                assert!(w.max(h) + 0.01 >= row, "{shows:?} {room:?}: {w} x {h}");
            }
            let opening = Opening::new(&theme, Edge::Right, &[], 0.0, shows, (1600.0, 900.0), None, 1.0, Want::Kept(Choice { form: Form::Small(Small::ladder(shows).last().copied().unwrap()), scale: 0.5, extra: (0.0, 0.0) }), Seen::default(), row);
            assert!(opening.size.0.max(opening.size.1) * opening.zoom + 0.01 >= row, "{shows:?}: {:?} at {}", opening.size, opening.zoom);
        }
    }

    #[test]
    fn between_its_forms_a_panel_grows_with_its_room() {
        let theme = Theme::new(Skin::Paper, false);
        let ladder = Ladder::new(&theme, &lanes(), 0.0, Shows::Readings(Tally::of(6)));
        // Within one form, a little more room is a little larger, stretched
        // and scaled: never a jump.
        let a = ladder.choose((480.0, 230.0), None, 0.0);
        let b = ladder.choose((490.0, 234.0), None, 0.0);
        assert_eq!(a.form, b.form);
        let (wa, ha) = ladder.drawn(a);
        let (wb, hb) = ladder.drawn(b);
        assert!(wb >= wa && hb >= ha && wb - wa <= 10.5 && hb - ha <= 4.5, "{:?} {:?}", (wa, ha), (wb, hb));
        // Never larger than its room, nor scaled past the most.
        for room in [(300.0, 200.0), (1200.0, 900.0), (2000.0, 1400.0), (100.0, 40.0)] {
            let choice = ladder.choose(room, None, 0.0);
            let (w, h) = ladder.drawn(choice);
            assert!(choice.scale <= MOST_SCALE + 1e-4);
            assert!(w <= room.0 + 0.5 && h <= room.1 + 0.5 || matches!(choice.form, Form::Small(Small::Micro)), "{room:?} {choice:?}");
        }
    }

    /// A column stretched as far as its lanes take to tell more: each lane that tells more takes what it takes first (the
    /// devices' named, one under another), the rest shared as before; not the stretch split evenly, the devices' given
    /// half of what they take.
    #[test]
    fn a_lane_that_tells_more_takes_the_stretch_it_tells_more_in() {
        let theme = Theme::new(Skin::Paper, false);
        let lanes = [("devices", [127.0, 127.0, 199.0]), ("cpu", [300.0, 150.0, 300.0])];
        let made = Choice { form: Form::Lanes { detail: Detail::Full, columns: 1 }, scale: 1.0, extra: (0.0, 72.0) };
        let opening = Opening::new(&theme, Edge::Right, &lanes, 0.0, Shows::Readings(Tally::of(6)), (3000.0, 2000.0), None, 1.0, Want::Kept(made), Seen::default(), 0.0);
        let boxes = opening.layout.lanes();
        assert!((boxes[0].h - 199.0).abs() < 0.5 && (boxes[1].h - 300.0).abs() < 0.5, "{boxes:?}");
        // Stretched further: the devices' as far as they tell, the rest shared as before.
        let more = Opening::new(&theme, Edge::Right, &lanes, 0.0, Shows::Readings(Tally::of(6)), (3000.0, 2000.0), None, 1.0, Want::Kept(Choice { extra: (0.0, 60.0), ..made }), Seen::default(), 0.0);
        let boxes = more.layout.lanes();
        assert!((boxes[0].h - 187.0).abs() < 0.5 && (boxes[1].h - 300.0).abs() < 0.5, "{boxes:?}");
    }

    /// A widget's choice kept while what it shows tells less for a while (a device gone): drawn as far as it may be
    /// now, and as it was made again once it tells as much (its kept choice asked of anew, not what was drawn).
    #[test]
    fn a_kept_stretch_comes_back_with_what_it_was_for() {
        let theme = Theme::new(Skin::Paper, false);
        let made = Choice { form: Form::Lanes { detail: Detail::Full, columns: 1 }, scale: 1.0, extra: (0.0, 122.0) };
        let four = Ladder::new(&theme, &[[147.0, 147.0, 269.0]], 0.0, Shows::Readings(Tally::of(6)));
        let three = Ladder::new(&theme, &[[127.0, 127.0, 199.0]], 0.0, Shows::Readings(Tally::of(6)));
        assert_eq!(four.keep(made).extra.1, 122.0);
        assert_eq!(three.keep(made).extra.1, 72.0);
        assert_eq!(four.keep(made).extra.1, 122.0);
    }

    /// A form of all of each lane may be drawn taller by what its lanes take to tell more (the devices' lane, its
    /// devices named, one under another), where that is more than it is stretched by anyway: the column taking most
    /// to. Compact, they tell no more.
    #[test]
    fn a_form_stretches_as_far_as_its_lanes_tell_more() {
        let theme = Theme::new(Skin::Paper, false);
        let full = |ladder: &Ladder, columns| ladder.rung(Form::Lanes { detail: Detail::Full, columns }).unwrap().stretch.1;
        let compact = |ladder: &Ladder| ladder.rung(Form::Lanes { detail: Detail::Compact, columns: 1 }).unwrap().stretch.1;
        // Telling no more: as before.
        let ladder = Ladder::new(&theme, &[[300.0, 150.0, 300.0]], 0.0, Shows::Readings(Tally::of(6)));
        assert_eq!(full(&ladder, 1), 60.0);
        // The owner's devices widget: three devices' rings in 127, named in 199.
        let ladder = Ladder::new(&theme, &[[127.0, 127.0, 199.0]], 0.0, Shows::Readings(Tally::of(6)));
        assert_eq!(full(&ladder, 1), 72.0);
        assert_eq!(compact(&ladder), 60.0);
        // In two columns, each column's lanes together: the devices' with another under it, the other column by itself.
        let ladder = Ladder::new(&theme, &[[127.0, 127.0, 227.0], [300.0, 150.0, 300.0], [200.0, 100.0, 200.0]], 0.0, Shows::Readings(Tally::of(6)));
        let layout = Layout::with_columns(vec![127.0, 300.0, 200.0], 2, &theme);
        let with_devices = (0..layout.columns).find(|&column| layout.cuts[column] == 0).unwrap();
        assert_eq!(with_devices, 0);
        assert_eq!(full(&ladder, 2), 100.0);
        // A widget kept stretched that far keeps it.
        let kept = ladder.keep(Choice { form: Form::Lanes { detail: Detail::Full, columns: 2 }, scale: 1.0, extra: (0.0, 100.0) });
        assert_eq!(kept.extra.1, 100.0);
    }

    #[test]
    fn a_level_left_comes_back_only_with_room_to_spare() {
        let theme = Theme::new(Skin::Paper, false);
        let lanes = [[196.0, 89.0, 196.0], [177.0, 113.0, 177.0], [134.0, 89.0, 134.0], [111.0, 85.0, 111.0], [85.0, 85.0, 85.0], [159.0, 115.0, 159.0], [89.0, 89.0, 89.0]];
        let ladder = Ladder::new(&theme, &lanes, 0.0, Shows::Readings(Tally::of(6)));
        // Narrowed a pixel at a time until the level drops, then widened:
        // a few pixels back keep the level it dropped to; `UP` times the
        // room it dropped at, both ways, brings the other back.
        let mut drops = 0;
        for height in [600.0, 440.0, 320.0, 200.0] {
            let mut shown = Shown::after(None, ladder.choose((1400.0, height), None, 0.0).form, (1400.0, height));
            let mut width = 1400.0;
            while width > 200.0 {
                let room = (width - 1.0, height);
                let next = Shown::after(Some(shown), ladder.choose(room, Some(shown), 0.0).form, room);
                if next.form.level() > shown.form.level() {
                    drops += 1;
                    for back in [width, width + 4.0] {
                        assert_eq!(ladder.choose((back, height), Some(next), 0.0).form.level(), next.form.level(), "{height}: {back} from {next:?}");
                    }
                    let room = (width * UP + 1.0, height * UP + 1.0);
                    assert!(ladder.choose(room, Some(next), 0.0).form.level() <= shown.form.level(), "{height}: {room:?} from {next:?}");
                }
                shown = next;
                width -= 1.0;
            }
        }
        assert!(drops >= 8, "{drops}");
    }

    #[test]
    fn tiles_across_and_down_do_not_swap_as_a_corner_wavers_over_their_line() {
        let theme = Theme::new(Skin::Glass, false);
        let ladder = Ladder::new(&theme, &lanes(), 0.0, Shows::Readings(Tally::of(6)));
        // Where, going from wide to tall, three across gives way to two across: the room before and after.
        let room = |i: usize| (560.0 - 2.0 * i as f32, 300.0 + 1.5 * i as f32);
        let mut shown = Shown::after(None, ladder.choose(room(0), None, 0.0).form, room(0));
        let mut line = None;
        for i in 1..200 {
            let form = ladder.choose(room(i), Some(shown), 0.0).form;
            if form != shown.form && matches!((shown.form, form), (Form::Small(Small::Tiles { .. }), Form::Small(Small::Tiles { .. }))) {
                line = Some(i);
                break;
            }
            shown = Shown::after(Some(shown), form, room(i));
        }
        let line = line.expect("three across gives way to two across somewhere");
        // A hand never quite still there: some 30 DIPs across and 20 down either way of the line, again and again
        // (at a twentieth more for another form to be taken, the form changed at every turn).
        shown = Shown::after(Some(shown), ladder.choose(room(line), Some(shown), 0.0).form, room(line));
        let mut changes = 0;
        for wobble in 0..40 {
            let at = if wobble % 2 == 0 { room(line - 15) } else { room(line + 15) };
            let form = ladder.choose(at, Some(shown), 0.0).form;
            changes += (form != shown.form) as usize;
            shown = Shown::after(Some(shown), form, at);
        }
        assert_eq!(changes, 0, "the form changed {changes} times as the corner wavered");
    }

    #[test]
    fn a_rail_widened_a_long_way_gives_way_though_it_is_a_little_shorter() {
        let theme = Theme::new(Skin::Glass, false);
        let ladder = Ladder::new(&theme, &lanes(), 0.0, Shows::Readings(Tally::of(6)));
        let tall = (130.0, 330.0);
        let shown = Shown::after(None, ladder.choose(tall, None, 0.0).form, tall);
        assert_eq!(shown.form, Form::Small(Small::Rail), "{shown:?}");
        // Dragged by its corner: three times as wide, a little shorter.
        let wide = (410.0, 310.0);
        let now = ladder.choose(wide, Some(shown), 0.0).form;
        assert!(now.level() < shown.form.level(), "still {now:?} in {wide:?}");
    }

    #[test]
    fn a_room_grown_one_way_as_it_shrinks_the_other_turns_its_level_once_at_most() {
        let theme = Theme::new(Skin::Paper, false);
        let lanes = [[196.0, 89.0, 196.0], [177.0, 113.0, 177.0], [134.0, 89.0, 134.0], [111.0, 85.0, 111.0], [85.0, 85.0, 85.0], [159.0, 115.0, 159.0], [89.0, 89.0, 89.0]];
        let ladder = Ladder::new(&theme, &lanes, 0.0, Shows::Readings(Tally::of(6)));
        // Dragged by a corner, wider and shorter at each step: the level only ever goes down, never back up and
        // down again.
        let (mut width, mut height) = (500.0f32, 700.0f32);
        let mut shown = Shown::after(None, ladder.choose((width, height), None, 0.0).form, (width, height));
        let mut levels = vec![shown.form.level()];
        while height > 60.0 {
            width += 6.0;
            height -= 4.0;
            let room = (width, height);
            shown = Shown::after(Some(shown), ladder.choose(room, Some(shown), 0.0).form, room);
            levels.push(shown.form.level());
        }
        // (A richer level may come as the room comes to suit it, and go as it no longer does: once, not to and fro.)
        let turns = levels.windows(2).filter(|pair| pair[0] != pair[1]).map(|pair| pair[1] > pair[0]).collect::<Vec<_>>().windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert!(turns <= 1, "{levels:?}");
    }

    #[test]
    fn a_narrow_tall_room_gets_the_corner_on_end() {
        let theme = Theme::new(Skin::Paper, false);
        let lanes = [[196.0, 89.0, 196.0], [177.0, 113.0, 177.0], [134.0, 89.0, 134.0], [111.0, 85.0, 111.0], [85.0, 85.0, 85.0], [159.0, 115.0, 159.0], [89.0, 89.0, 89.0]];
        let ladder = Ladder::new(&theme, &lanes, 0.0, Shows::Readings(Tally::of(6)));
        assert_eq!(ladder.choose((260.0, 420.0), None, 0.0).form, Form::Small(Small::Tall));
        assert_eq!(ladder.choose((320.0, 190.0), None, 0.0).form, Form::Small(Small::Corner));
    }

    #[test]
    fn the_less_room_the_less_shows_never_back() {
        let theme = Theme::new(Skin::Paper, false);
        let lanes = [[196.0, 89.0, 196.0], [177.0, 113.0, 177.0], [134.0, 89.0, 134.0], [111.0, 85.0, 111.0], [85.0, 85.0, 85.0], [159.0, 115.0, 159.0], [89.0, 89.0, 89.0]];
        let ladder = Ladder::new(&theme, &lanes, 0.0, Shows::Readings(Tally::of(6)));
        // Narrower and narrower, then shorter and shorter, each from the
        // form shown: the level only goes down, and passes the tiles on the
        // way where they fit at all.
        let sweep = |rooms: Vec<(f32, f32)>| {
            let mut shown: Option<Shown> = None;
            let mut levels = Vec::new();
            for room in rooms {
                let choice = ladder.choose(room, shown, 0.0);
                shown = Some(Shown::after(shown, choice.form, room));
                levels.push(choice.form.level());
            }
            levels
        };
        for height in [600.0, 440.0, 320.0, 200.0] {
            let levels = sweep((0..680).map(|i| (1400.0 - 2.0 * i as f32, height)).collect());
            assert!(levels.windows(2).all(|pair| pair[1] >= pair[0]), "{height}: {levels:?}");
        }
        for width in [900.0, 500.0, 300.0] {
            let levels = sweep((0..490).map(|i| (width, 1000.0 - 2.0 * i as f32)).collect());
            assert!(levels.windows(2).all(|pair| pair[1] >= pair[0]), "{width}: {levels:?}");
        }
        let levels = sweep((0..680).map(|i| (1400.0 - 2.0 * i as f32, 440.0)).collect());
        assert!(levels.contains(&2), "{levels:?}");
    }

    /// Nothing to show (every lane and reading switched off), a form kept or room to fill: laid out, nothing in it.
    #[test]
    fn nothing_to_show_is_laid_out_still() {
        let theme = Theme::new(Skin::Paper, false);
        let corner = Choice { form: Form::Small(Small::Corner), scale: 1.0, extra: (0.0, 0.0) };
        for want in [Want::Kept(corner), Want::Room((300.0, 200.0), None)] {
            let opening = Opening::new(&theme, Edge::Right, &[], 0.0, Shows::Readings(Tally::of(0)), (1600.0, 900.0), None, 1.0, want, Seen::default(), 0.0);
            assert_eq!(opening.choice, None);
            assert!(opening.lanes.is_empty());
        }
    }

    #[test]
    fn a_kept_form_is_held_to_the_screen() {
        let theme = Theme::new(Skin::Paper, false);
        let lanes = [("cpu", [300.0, 150.0, 300.0]), ("gpu:0", [300.0, 150.0, 300.0]), ("memory", [300.0, 150.0, 300.0])];
        let three = Choice { form: Form::Lanes { detail: Detail::Full, columns: 3 }, scale: 1.3, extra: (0.0, 0.0) };
        // Room for it: as kept.
        let opening = Opening::new(&theme, Edge::Right, &lanes, 0.0, Shows::Readings(Tally::of(6)), (3000.0, 2000.0), None, 1.0, Want::Kept(three), Seen::default(), 0.0);
        assert_eq!(opening.choice, Some(three));
        // A screen too small for it: what best fills the screen.
        let opening = Opening::new(&theme, Edge::Right, &lanes, 0.0, Shows::Readings(Tally::of(6)), (800.0, 600.0), None, 1.0, Want::Kept(three), Seen::default(), 0.0);
        assert_ne!(opening.choice.unwrap().form, three.form);
        assert!(opening.size.0 * opening.zoom <= 800.0 && opening.size.1 * opening.zoom <= 600.0);
    }

    #[test]
    fn keeps_each_form_under_a_name() {
        for form in [Form::Lanes { detail: Detail::Full, columns: 2 }, Form::Lanes { detail: Detail::Compact, columns: 1 }, Form::Small(Small::Rail)] {
            assert_eq!(Form::from_key(&form.key()), Some(form));
        }
        assert_eq!(Form::from_key("full-0"), None);
    }

    #[test]
    fn holds_its_outline_while_up() {
        use crate::reading::GpuInfo;
        let theme = Theme::new(Skin::Paper, false);
        let info = StaticInfo {
            cpu_name: String::new(),
            memory_modules: None,
            memory_speed: None,
            drives: Vec::new(),
            drive_ids: Vec::new(),
            network_adapter: None,
            board: String::new(),
            threads: 1,
            mem_total: 1,
            gpus: vec![GpuInfo { slot: 0, identity: String::new(), name: String::new(), mem_total: 0, shared_total: 0, integrated: false }],
            found: Vec::new(),
        };
        // The CPU's lane a column of its own; the GPU's and the memory's
        // share the other, and the room it has below them.
        let mut opened = Seen::default();
        opened.gpus.push(crate::ui::seen::GpuSeen { present: true, ..Default::default() });
        let lanes = [("cpu", [700.0; 3]), ("gpu:0", [100.0; 3]), ("memory", [100.0; 3])];
        let mut opening = Opening::new(&theme, Edge::Right, &lanes, 0.0, Shows::Readings(Tally::of(3)), (1400.0, 900.0), None, 1.0, Want::Itself, opened.clone(), 0.0);
        assert_eq!(opening.layout.columns, 2);
        let (layout, zoom) = (opening.layout.height(), opening.zoom);
        // The GPU's clock and power read for the first time together: the
        // clock's row fits its box, both rows would not. The clock is taken,
        // the power waits; the outline never moves.
        let mut now = opened.clone();
        now.gpus[0].clock = true;
        now.gpus[0].power = true;
        let gpu = |seen: &Seen| 100.0 + if seen.gpus[0].clock { 19.0 } else { 0.0 } + if seen.gpus[0].power { 5000.0 } else { 0.0 };
        opening.grow(&now, &info, |id, seen, _| Some(if id == "gpu:0" { gpu(seen) } else { lanes.iter().find(|lane| lane.0 == id).unwrap().1[0] }));
        assert!(opening.seen.gpus[0].clock);
        assert!(!opening.seen.gpus[0].power);
        assert_eq!((opening.layout.height(), opening.zoom), (layout, zoom));
        // Each lane in its box: no lane over it. One that holds more than its box now, with nothing more seen (devices
        // it held come back, more of them than it was laid out with): over it.
        let held = |id: &str, seen: &Seen, _| Some(if id == "gpu:0" { gpu(seen) } else { lanes.iter().find(|lane| lane.0 == id).unwrap().1[0] });
        assert!(!opening.overflows(held));
        assert!(opening.overflows(|id: &str, _: &Seen, _| Some(if id == "gpu:0" { 400.0 } else { 100.0 })));
        // The lanes it was laid out with, in whatever order they are told: the same; one come or gone, not.
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert!(opening.lays_out(&ids(&["memory", "cpu", "gpu:0"])));
        assert!(!opening.lays_out(&ids(&["memory", "cpu", "gpu:0", "devices"])));
        assert!(!opening.lays_out(&ids(&["cpu", "gpu:0"])));
    }
}
