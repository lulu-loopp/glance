//! The calendar's lane (see `crate::calendar`): its head (the month shown, the buttons that turn it, back to this
//! month where another is shown, and a plus to add), a month's cells (each day's number, its lunar day or festival,
//! its holiday mark, a dot for each of its first events), and under them the day chosen: its events and the to-dos due
//! that day, in the order they come, a meeting's join button from a little before it begins till it ends.
//!
//! The month shown and the day chosen are the lane's own, in every window that shows it alike (see `SHOWN`).

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::ui::motion::Pages;

use super::*;
use crate::calendar::events::When;
use crate::calendar::holidays::Holiday;
use crate::calendar::meeting::Meeting;
use crate::calendar::store::{self, Shown};
use crate::calendar::values;
use crate::calendar::zone::{self, Zone};
use crate::todo::Day;

/// A cell of the month (DIPs: as tall as its number, its lunar day and its dots), the row of weekdays, the line saying
/// the day chosen, and an event's or to-do's row.
const CELL: f32 = 50.0;
/// A cell with no lunar day under its number.
const CELL_PLAIN: f32 = 38.0;
const WEEKDAYS: f32 = 22.0;
const DAY_HEAD: f32 = 34.0;
const ROW: f32 = 47.0;
/// The time's column, the colour's bar (wide, and the gap after it) and a to-do's box.
const TIME: f32 = 46.0;
const BAR: f32 = 3.0;
const BAR_GAP: f32 = 12.0;
const BOX: f32 = todo::BOX;
/// How many rows the day's list is laid out for, whole, the small lane's one.
const LIST_ROWS: usize = 4;
/// The most dots a cell shows.
const DOTS: usize = 3;
/// How far in from a cell's edges the box of the day chosen (or lit) is.
const CELL_INSET: f32 = 3.0;
/// How long before a meeting begins its join button is in the accent (s): before, it is there, grey.
const JOIN_BEFORE: i64 = 10 * 60;

/// What a press on the lane lands on: the buttons of its head, a day's cell (its day number, see `Day::number`), an
/// event's row (its key, see `EventRow`) and its join button, a to-do's row and its box (its place among the note's,
/// and what it is), the mark saying a calendar could not be read.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CalendarHit {
    Before,
    After,
    Back,
    Add,
    Day(i64),
    Event(u64),
    Join(u64),
    Todo(u32, u64),
    Tick(u32, u64),
    Problem,
    /// The event just taken away put back.
    Undo,
    /// The form to add (see `Form`): its words, its segments (an event, else a to-do), its time's chip and its
    /// calendar's.
    Field,
    Kind(bool),
    When,
    Calendars,
    /// The chip of how an event being added repeats.
    Repeat,
}

/// A cell of the month: its day, whether it is of the month shown, its lunar day (and whether that is a festival or
/// term), its holiday mark, the colours of its first events.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct MonthCell {
    day: Day,
    inside: bool,
    lunar: Option<(String, bool)>,
    mark: Option<Holiday>,
    dots: Vec<u32>,
}

/// What a row of the day's list is of.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum RowOf {
    /// An event: its calendar's key, its UID, the slot of the occurrence (see `events::Slot`), and when it is.
    Event { calendar: String, uid: String, slot: crate::calendar::events::Slot, when: crate::calendar::events::When },
    /// A to-do: its place among the note's, what it is known by (see `todo::key_of`), whether it is done.
    Todo { n: u32, key: u64, done: bool },
}

/// A row of the day's list: what it is of (and its key), its time (two lines: when it begins and ends, one, of a whole
/// day), its title, what it says under it (an icon and words), its colour, whether it is over, its meeting.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct EventRow {
    pub of: RowOf,
    pub key: u64,
    time: (String, String),
    title: String,
    under: Option<(Icon, String)>,
    colour: u32,
    past: bool,
    pub meeting: Option<Meeting>,
    /// Where it is, where that is written (its row shows its meeting in its stead, its card both).
    place: Option<String>,
    /// Its meeting's join button, while the meeting has not ended: whether it begins soon or has begun (`JOIN_BEFORE`),
    /// the button then lit.
    join: Option<bool>,
    /// What its card says (see `card`): when it is, in words, and its calendar's colour and name. None for a to-do.
    told: Option<(String, u32, String)>,
    /// When it begins and ends (seconds since 1970: a to-do's due time, both), and whether it takes the whole day.
    span: (i64, i64),
    whole: bool,
}

/// The lane as it shows: the month shown and the day chosen, today, the month's cells, the day's line and its rows,
/// whether a calendar could not be read, and whether it is whole (else small: the head and the next thing alone).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct CalendarLane {
    month: (i32, u32),
    chosen: Day,
    today: Day,
    cells: Vec<MonthCell>,
    /// How many weeks tall its cells are drawn (see `made`), as bits.
    weeks: u32,
    weekdays: [&'static str; 7],
    day_said: (String, String),
    rows: Vec<EventRow>,
    problem: bool,
    pub(super) full: bool,
    /// How tall its cells are (as they hold a lunar day or not: see `CELL`).
    cell: u32,
    /// The title of the event just taken away, while it may be put back (see `deleted`).
    undo: Option<Undone>,
    /// The form to add an event or a to-do, where it is up (see `write_in`).
    pub form: Option<Form>,
    /// Another day of the month shown just chosen: since when, and the one chosen before, while the box glides from it
    /// (see `choosing`).
    glide: Option<(Instant, Day)>,
    /// Where the month shown is as the months slide (see `MONTHS`): how far from its place, in pages, and how clear, as
    /// bits, none while it is not yet in view (the row passing months on its way). The other months in view.
    month_at: Option<(u32, u32)>,
    months: Vec<MonthPage>,
    /// Where the day chosen is as the days chosen slide (see `DAYS`), and the other days in view.
    day_at: Option<(u32, u32)>,
    days: Vec<DayPage>,
    /// Where each of its rows is drawn as rows come and go (see `ROWS_PLACED`), by its place among them: how far down,
    /// in rows, and how clear, as bits. The rows taken away, each fading where it was.
    rows_at: Vec<(u32, u32)>,
    rows_going: Vec<(EventRow, u32, u32)>,
    /// When it was made while any of these move (drawn again).
    moving: u64,
}

/// A month in view beside the month shown as the months slide: how far from its place, in pages, and how clear, as
/// bits, the day chosen in it, and its cells.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct MonthPage {
    off: u32,
    opacity: u32,
    chosen: Day,
    cells: Vec<MonthCell>,
}

/// A day in view beside the day chosen as the days chosen slide: how far from its place, in pages, and how clear, as
/// bits, its line (and lunar day), its rows, and the days listed from it (where they are: see `Shaped`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct DayPage {
    off: u32,
    opacity: u32,
    said: (String, String),
    rows: Vec<EventRow>,
    listed: Vec<ListedDay>,
}

/// A month as the months slide: its year and month, and the day chosen in it.
type MonthKey = ((i32, u32), Day);

/// Where a page is in place, whole.
const IN_PLACE: (u32, u32) = (0, 0x3F80_0000);

/// How far apart pages side by side are, the months' and the days' (as cards in a row: see `motion::Pages`).
const PAGE_GAP: f32 = 16.0;

/// `draw` drawn as clear as `opacity`.
fn faded(frame: &dyn Canvas, opacity: f32, draw: impl FnOnce()) {
    if opacity < 1.0 {
        frame.fade(opacity);
        draw();
        frame.unfade();
    } else {
        draw();
    }
}

/// The form to add an event or a to-do on the day chosen, as it shows (see `ui::calendar::add`): whether it is written
/// in, what it adds (an event, else a to-do), its words (UTF-16), the caret and where the selection began, whether the
/// caret shows now, its time as its chip says it, an event's calendar (its colour and name), since when what it adds
/// was switched and where its thumb is (0 on an event, 1 on a to-do, as bits), when its time changed, and, while either
/// moves, when it was made (its motion drawn again).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Form {
    writing: bool,
    event: bool,
    text: Vec<u16>,
    caret: usize,
    anchor: usize,
    caret_on: bool,
    /// Its time, said: an event's, and a to-do's.
    when: (String, String),
    calendar: Option<(u32, String)>,
    /// How an event repeats, said (none: it does not).
    repeat: Option<String>,
    thumb: u32,
    timed: Option<Instant>,
    repeated: Option<Instant>,
    moving: u64,
}

/// How long the form's thumb slides to what it adds (see `add::SWITCH`), and its time's chip swells and settles as the
/// time changes (as a layout changes).
const SWITCH: Duration = crate::ui::calendar::add::SWITCH;
const POP: Duration = crate::ui::motion::STANDARD;
/// How much larger its time's chip is as it swells most (of its size): as far as anything of Glance's goes past.
const SWELLS: f32 = 0.02;

impl Form {
    /// The form `adding` as it shows on `today` at `now` in `lang`: written in where `writing`, its caret shown where
    /// `caret_on`.
    pub fn of(adding: &crate::ui::calendar::add::Adding, writing: bool, caret_on: bool, today: Day, lang: Lang, now: Instant) -> Form {
        let snapshot = store::snapshot();
        let calendar = adding.calendar.as_deref().and_then(|key| snapshot.calendars.iter().find(|c| c.key == key)).map(|c| (c.colour, c.name.clone()));
        let within = |since: Option<Instant>, long: Duration| since.is_some_and(|since| now.saturating_duration_since(since) < long);
        let moving = if within(adding.switched.map(|(since, _)| since), SWITCH) || within(adding.timed, POP) || within(adding.repeated, POP) { crate::station::now_ms() } else { 0 };
        Form {
            writing,
            event: adding.event,
            text: adding.typing.text.clone(),
            caret: adding.typing.caret,
            anchor: adding.typing.anchor,
            caret_on,
            when: (adding.when_said(true, today, lang), adding.when_said(false, today, lang)),
            calendar,
            repeat: adding.repeat_said(lang),
            thumb: adding.thumb(now).to_bits(),
            timed: adding.timed,
            repeated: adding.repeated,
            moving,
        }
    }
}

/// The form: its room down the lane (its margins round it), how far its words and chips are in from its edges, its
/// rows' heights and the gap between them, how round its chips are.
const FORM: f32 = FORM_TOP + FORM_PAD + FORM_ROW + FORM_GAP + CHIP + FORM_PAD + FORM_BOTTOM;
const FORM_TOP: f32 = 2.0;
const FORM_BOTTOM: f32 = 8.0;
const FORM_PAD: f32 = 10.0;
const FORM_ROW: f32 = 30.0;
const FORM_GAP: f32 = 8.0;
const CHIP: f32 = 26.0;

thread_local! {
    /// How many events the lane was last made with could not be told as written (see `problem_card`).
    static PROBLEMS: Cell<usize> = const { Cell::new(0) };
    /// The month shown (its year and month) and the day chosen, none, this month and today.
    static SHOWN: Cell<Option<((i32, u32), Day)>> = const { Cell::new(None) };
    /// The months as they slide, each the day chosen in it, the month shown turned to last (see `motion::Pages`).
    static MONTHS: std::cell::RefCell<Option<Pages<MonthKey>>> = const { std::cell::RefCell::new(None) };
    /// The days chosen as they slide, the day chosen chosen last: the day's line and rows with them.
    static DAYS: std::cell::RefCell<Option<Pages<Day>>> = const { std::cell::RefCell::new(None) };
    /// When another day of the month shown was last chosen, and the one chosen before: the box glides from the one to
    /// the other (see `choosing`).
    static CHOSE: Cell<Option<(Instant, Day)>> = const { Cell::new(None) };
    /// Where the box of the day chosen was drawn last, in cells from the grid's corner (see `paint_month`), and, as it
    /// glides, where it glides from (by when it began: see `CHOSE`).
    static BOX_DRAWN: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    static BOX_GLIDE: Cell<Option<(Instant, (f32, f32))>> = const { Cell::new(None) };
    /// The rows the lane was last made with (see `drawn`).
    static DRAWN: std::cell::RefCell<Vec<EventRow>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The day chosen's rows as drawn, for that day (see `rows_placed`): each row with its place (in rows, gliding as
    /// rows before it come and go) and how much of it shows (coming in as it is added, going as it is taken away).
    static ROWS_PLACED: std::cell::RefCell<Option<(Day, Vec<(EventRow, crate::ui::motion::Transition, crate::ui::motion::Transition)>)>> = const { std::cell::RefCell::new(None) };
    /// The event just taken away: what puts it back, its title, till when it may be.
    static DELETED: std::cell::RefCell<Option<(store::Before, Undone, std::time::Instant)>> = const { std::cell::RefCell::new(None) };
}

/// Where the rows `rows` of the day `day` are drawn at `now` (see `ROWS_PLACED`): each listed's place and how clear (in
/// its order), the rows no longer listed fading where they were, and whether any is on its way. Another day chosen,
/// each in its place at once (the days slide as pages: see `DAYS`).
fn rows_placed(day: Day, rows: &[EventRow], now: Instant) -> (Vec<(u32, u32)>, Vec<(EventRow, u32, u32)>, bool) {
    use crate::ui::motion::Transition;
    let (rise, fall) = crate::ui::motion::opening();
    let reduced = crate::ui::motion::reduced();
    ROWS_PLACED.with_borrow_mut(|placed| {
        // (A day first listed is there at once, one with nothing on it too: what is added to it then comes in.)
        let first = placed.as_ref().is_none_or(|kept| kept.0 != day);
        let kept = if first { placed.insert((day, Vec::new())) } else { placed.as_mut().expect("kept") };
        let mut moving = false;
        for (row, _, seen) in &mut kept.1 {
            if !rows.iter().any(|now| now.key == row.key) {
                moving |= seen.toward(0.0, now, rise, fall);
            }
        }
        for (at, row) in rows.iter().enumerate() {
            let place = at as f32;
            match kept.1.iter_mut().find(|(each, ..)| each.key == row.key) {
                Some((each, way, seen)) => {
                    each.clone_from(row);
                    if reduced {
                        way.jump(place);
                    } else {
                        moving |= way.toward(place, now, rise, rise);
                    }
                    moving |= seen.toward(1.0, now, rise, fall);
                }
                None => {
                    let mut seen = Transition::settled(if first { 1.0 } else { 0.0 });
                    moving |= seen.toward(1.0, now, rise, fall);
                    kept.1.push((row.clone(), Transition::settled(place), seen));
                }
            }
        }
        kept.1.retain(|(row, _, seen)| rows.iter().any(|now| now.key == row.key) || seen.value(now) > 0.0);
        let bits = |way: &Transition, seen: &Transition| (way.value(now).to_bits(), seen.value(now).to_bits());
        let listed = rows.iter().map(|row| kept.1.iter().find(|(each, ..)| each.key == row.key).map_or((0, 0), |(_, way, seen)| bits(way, seen))).collect();
        let going = kept.1.iter().filter(|(row, ..)| !rows.iter().any(|now| now.key == row.key)).map(|(row, way, seen)| {
            let (at, clear) = bits(way, seen);
            (row.clone(), at, clear)
        });
        (listed, going.collect(), moving)
    })
}

/// What the lane says may be put back: an event taken away (its title), one made not to repeat, one that repeats otherwise
/// (how many of its times changed on their own went with it).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Undone {
    Deleted(String),
    Once,
    Repeats(usize),
}

/// How long an event taken away may be put back.
const UNDO: std::time::Duration = std::time::Duration::from_secs(5);

/// The event titled `title` taken away (`before`: what puts it back): the lane says so (see `undoing`).
pub fn deleted(before: store::Before, title: String) {
    undoing(before, Undone::Deleted(title));
}

/// `what` done to an event (`before`: what puts it back): the lane says so, with "撤销", for `UNDO`.
pub fn undoing(before: store::Before, what: Undone) {
    DELETED.with_borrow_mut(|deleted| *deleted = Some((before, what, std::time::Instant::now() + UNDO)));
    // (Drawn again as it may be put back no more.)
    std::thread::spawn(|| {
        std::thread::sleep(UNDO + std::time::Duration::from_millis(50));
        if let Some(app) = crate::running() {
            app.controller.calendar_changed();
        }
    });
}

/// The event `uid` of the calendar `key` changed again: what was done to it before is not put back over that.
pub fn changed_since(key: &str, uid: &str) {
    DELETED.with_borrow_mut(|deleted| {
        if deleted.as_ref().is_some_and(|(before, ..)| before.is_of(key, uid)) {
            *deleted = None;
        }
    });
}

/// The event just taken away put back, where it still may be.
pub fn undo() {
    if let Some((before, _, until)) = DELETED.with_borrow_mut(Option::take) {
        if std::time::Instant::now() < until {
            store::undo(before);
        }
    }
}

/// The title of the event just taken away, while it may be put back.
/// Whether the line that puts back an event just taken away shows (see `undoable`).
pub fn undo_shown() -> bool {
    undoable().is_some()
}

/// What the line that puts back an event just taken away said last, for it to fade with it as it goes.
fn undo_said(now: Option<&Undone>) -> Option<Undone> {
    thread_local! {
        static SAID: std::cell::RefCell<Option<Undone>> = const { std::cell::RefCell::new(None) };
    }
    SAID.with_borrow_mut(|said| {
        if let Some(now) = now {
            *said = Some(now.clone());
        }
        said.clone()
    })
}

fn undoable() -> Option<Undone> {
    DELETED.with_borrow_mut(|deleted| {
        if deleted.as_ref().is_some_and(|(_, _, until)| std::time::Instant::now() >= *until) {
            *deleted = None;
        }
        deleted.as_ref().map(|(_, what, _)| what.clone())
    })
}

/// The month shown and the day chosen.
pub fn shown() -> ((i32, u32), Day) {
    let today = Day::today();
    SHOWN.with(Cell::get).unwrap_or(((today.year, today.month), today))
}

/// The day `day` chosen, its month shown.
pub fn choose(day: Day) {
    show(Some(((day.year, day.month), day)));
}

/// `month` (none: this month, today chosen) shown: another month slid in from its side, joined to the month it takes
/// the place of, as a page turned (see `MONTHS`), and another day's line and rows slid in so beside the other's (see
/// `DAYS`), the box gliding to it where it is of the same month.
fn show(month: Option<((i32, u32), Day)>) {
    let (was, was_chosen) = shown();
    SHOWN.with(|shown| shown.set(month));
    let (now, chosen) = shown();
    let at = Instant::now();
    if now != was {
        MONTHS.with_borrow_mut(|months| *months = Some(Pages::after(months.as_ref(), (was, was_chosen), (now, chosen), now > was, at, MONTH_TURN, |a, b| a.0 == b.0)));
    }
    if chosen != was_chosen {
        DAYS.with_borrow_mut(|days| *days = Some(Pages::after(days.as_ref(), was_chosen, chosen, chosen.number() > was_chosen.number(), at, DAY_SWITCH, |a, b| a == b)));
        // (The box moves where it stays in view: with Windows' animation effects off, at once.)
        CHOSE.set((now == was && !crate::ui::motion::reduced()).then_some((at, was_chosen)));
    }
}

/// How long the box of the day chosen glides from where it was (as a mark chosen), and the day's line and rows slide in.
const DAY_SWITCH: Duration = crate::ui::motion::STANDARD;

/// Another day of the month just chosen: when, and the one chosen before (see `CHOSE`), while the box glides.
fn choosing(now: Instant) -> Option<(Instant, Day)> {
    CHOSE.get().filter(|(since, _)| now.saturating_duration_since(*since) < DAY_SWITCH)
}

/// How a thing moves where it is (see `motion::MOVE`), `t` of the way (0 to 1).
fn eased(t: f32) -> f32 {
    crate::ui::motion::MOVE.at(t)
}

/// How long the months take to slide to another (as a page turns).
const MONTH_TURN: Duration = crate::ui::motion::LARGE;

/// The month `by` months after the one shown (before, negative), the day chosen in it the same day of the month (or
/// its last), today where it is this month.
pub fn turn(by: i32) {
    let ((year, month), chosen) = shown();
    let at = year * 12 + month as i32 - 1 + by;
    let (year, month) = (at.div_euclid(12), at.rem_euclid(12) as u32 + 1);
    let today = Day::today();
    let day = if (year, month) == (today.year, today.month) { today } else { Day { year, month, day: chosen.day.min(Day::month_days(year, month)) } };
    show(Some(((year, month), day)));
}

/// This month shown again, today chosen.
pub fn back() {
    show(None);
}

/// What a key of a row is made from.
/// What the row of the event `of` (as an event's card is of it: see `calendar::edit::Of`) is known by.
pub(crate) fn event_key(of: &crate::ui::calendar::edit::Of) -> u64 {
    key_of(&RowOf::Event { calendar: of.calendar.clone(), uid: of.uid.clone(), slot: of.slot, when: of.when })
}

fn key_of(of: &RowOf) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

/// The time of day `utc` is here, `HH:MM`.
fn clock(here: &dyn Zone, utc: i64) -> String {
    let seconds = values::seconds_of(zone::wall_of(here, utc));
    format!("{:02}:{:02}", seconds / 3600, seconds / 60 % 60)
}

/// The weekdays as the cells' heads say them, Monday's first (see `ui::calendar::weekdays_from`).
const WEEK_ZH: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
const WEEK_EN: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

/// The calendar alone in a widget, drawn by its size in all the room it has (see `paint_shaped`): its lane (the month,
/// the day chosen), the days listed from today and from the day chosen (see `Made::days_from`), and what comes next
/// and after it, each with when, as near as now (see `next_said`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Shaped {
    title: String,
    lane: CalendarLane,
    from_today: Vec<ListedDay>,
    from_chosen: Vec<ListedDay>,
    next: Vec<(String, EventRow)>,
}

impl Shaped {
    /// Its add form, where it is up (see `todo::write_in`).
    pub(super) fn form_mut(&mut self) -> &mut Option<Form> {
        &mut self.lane.form
    }
}

/// The calendar alone in a widget (see `Shaped`).
pub(super) fn shaped(prefs: &Prefs, lang: Lang) -> Shaped {
    let (title, mut lane, lists) = made(true, prefs, lang, true);
    let (from_today, from_chosen) = lists.unwrap_or_default();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let here = crate::calendar::zone::windows_zones::this_pc();
    let next = from_today.iter().flat_map(|day| day.rows.iter().map(move |row| (day.day, row))).take(2).map(|(day, row)| (next_said(day, row, lane.today, now, here.as_ref(), lang), row.clone())).collect();
    // (Its rows' cards and presses found among all it lists.)
    DRAWN.with_borrow_mut(|drawn| {
        for row in from_today.iter().chain(&from_chosen).flat_map(|day| &day.rows) {
            if !drawn.iter().any(|kept| kept.key == row.key) {
                drawn.push(row.clone());
            }
        }
    });
    let at = Instant::now();
    let (from_today, today_moving) = listed(0, lane.today, from_today, at);
    let (from_chosen, chosen_moving) = listed(1, lane.chosen, from_chosen, at);
    if today_moving || chosen_moving {
        lane.moving = crate::station::now_ms();
    }
    Shaped { title, lane, from_today, from_chosen, next }
}

/// When what comes next on `day` is, as near as now: going on ("进行中，至 09:35"), today ("08:00 · 35 分钟后" within
/// an hour and a half, else "08:00 · 今天"), tomorrow ("明天 08:00"), else its date ("12月3日 08:00").
fn next_said(day: Day, row: &EventRow, today: Day, now: i64, here: &dyn Zone, lang: Lang) -> String {
    let zh = lang == Lang::Zh;
    let (begins, ends) = row.span;
    if !row.whole && begins <= now && now < ends {
        return if zh { format!("进行中，至 {}", clock(here, ends)) } else { format!("Now, until {}", clock(here, ends)) };
    }
    let time = if row.whole { lang.pick("全天", "All day").to_string() } else { clock(here, begins) };
    match day.number() - today.number() {
        0 if !row.whole && begins - now <= 90 * 60 => {
            let minutes = ((begins - now) as f32 / 60.0).ceil().max(1.0) as i64;
            if zh { format!("{time} · {minutes} 分钟后") } else { format!("{time} · in {minutes} min") }
        }
        0 => format!("{time} · {}", lang.pick("今天", "Today")),
        1 => format!("{} {time}", lang.pick("明天", "Tomorrow")),
        _ if zh => format!("{}月{}日 {time}", day.month, day.day),
        _ => format!("{} {} {time}", &MONTHS_EN[day.month as usize - 1][..3], day.day),
    }
}

/// How the calendar alone in a widget is laid out, from what shows least to what shows most: what comes next on one
/// line (and what after it, wide enough), the days from today on, the month over the days from the day chosen on, the
/// month beside them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Look {
    Strip,
    Today,
    Month,
    Beside,
}

/// The least room a month's grid is drawn in across, its cells as wide as three characters of a lunar day's line (a
/// month's name, 十一月) want with room beside them (the line 10 DIPs in every skin), and the days listed beside it.
const MONTH_LEAST: f32 = 7.0 * 36.0;
const LIST_LEAST: f32 = 200.0;
/// How far apart the month and the days beside it are, and the most the month takes across there.
const BESIDE_GAP: f32 = 20.0;
const MONTH_MOST: f32 = 380.0;
/// How many rows the days under the month hold at least (fewer, the days are listed alone).
const UNDER_MONTH: f32 = 3.0;
/// How wide a column of the days listed is at least, and how far apart columns are.
const LIST_COLUMN: f32 = 280.0;
const LIST_GAP: f32 = 24.0;
/// What comes after what comes next is said beside it from this wide on.
const STRIP_AFTER: f32 = 520.0;

/// How tall the room of the calendar laid out on one line is as it rests (see `view::calendar_rests_at`), and whether
/// a room `tall` lays it out so.
pub const STRIP_TALL: f32 = 44.0;

pub fn on_one_line(tall: f32) -> bool {
    tall < DAY_HEAD + ROW
}

/// How the calendar is laid out in `room` (w, h), its month's grid `grid` tall: the most of it that fits.
fn look_of((w, h): (f32, f32), grid: f32) -> Look {
    let month = HEAD_BAND + grid;
    if w >= MONTH_LEAST + BESIDE_GAP + LIST_LEAST && h >= month {
        Look::Beside
    } else if w >= MONTH_LEAST && h >= month + DAY_HEAD + UNDER_MONTH * ROW {
        Look::Month
    } else if !on_one_line(h) {
        Look::Today
    } else {
        Look::Strip
    }
}

/// How `shaped` is laid out in a room `w` by `h` (a test's).
#[cfg(test)]
pub fn look_at(w: f32, h: f32, shaped: &Shaped) -> Look {
    look_of((w, h), grid_tall(&shaped.lane))
}

/// How tall the month's weekdays and cells are.
fn grid_tall(lane: &CalendarLane) -> f32 {
    WEEKDAYS + (lane.cells.len() / 7) as f32 * lane.cell as f32
}

/// Draws the calendar alone in all of `room`, laid out as it fits (see `look_of`).
pub(super) fn paint_shaped(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), shaped: &Shaped, hits: &mut Vec<HitBox>) {
    let lane = &shaped.lane;
    // (Drawn on as its rows come and go, however it is laid out.)
    if lane.moving != 0 {
        GLIDING.with(|gliding| gliding.set(true));
    }
    frame.clip(x - 4.0, y, w + 8.0, h);
    match look_of((w, h), grid_tall(lane)) {
        Look::Strip => paint_strip(frame, scene, (x, y, w, h), &shaped.next, hits),
        Look::Today => paint_days(frame, scene, (x, y, w, h), &shaped.from_today, None, hits),
        Look::Month => {
            paint_head(frame, scene, (x, y, w), &shaped.title, Some(lane), hits);
            let top = paint_grid(frame, scene, (x, y + HEAD_BAND, w), lane, hits);
            paint_chosen_days(frame, scene, (x, top, w, y + h - top), shaped, hits);
        }
        Look::Beside => {
            let month = ((w - BESIDE_GAP) / 2.0).clamp(MONTH_LEAST, MONTH_MOST);
            paint_head(frame, scene, (x, y, month), &shaped.title, Some(lane), hits);
            paint_grid(frame, scene, (x, y + HEAD_BAND, month), lane, hits);
            let list = x + month + BESIDE_GAP;
            paint_chosen_days(frame, scene, (list, y, x + w - list, h), shaped, hits);
        }
    }
    frame.unclip();
}

/// The days listed from the day chosen in `room`: another just chosen, slid in from its side, joined to those from the
/// one it takes the place of (see `DAYS`).
fn paint_chosen_days(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), shaped: &Shaped, hits: &mut Vec<HitBox>) {
    let lane = &shaped.lane;
    let page = w + PAGE_GAP;
    let sliding = !lane.days.is_empty() || lane.day_at != Some(IN_PLACE);
    if sliding {
        frame.clip(x - 4.0, y, w + 8.0, h);
    }
    for other in &lane.days {
        let (off, opacity) = (f32::from_bits(other.off), f32::from_bits(other.opacity));
        faded(frame, opacity, || paint_days(frame, scene, (x + off * page, y, w, h), &other.listed, Some((lane, false)), &mut Vec::new()));
    }
    if let Some((off, opacity)) = lane.day_at.map(|(off, opacity)| (f32::from_bits(off), f32::from_bits(opacity))) {
        faded(frame, opacity, || paint_days(frame, scene, (x + off * page, y, w, h), &shaped.from_chosen, Some((lane, true)), hits));
    }
    if sliding {
        frame.unclip();
    }
}

/// What comes next on one line: its colour's bar, its title over when it is, its meeting's join button, and what comes
/// after it beside, wide enough.
fn paint_strip(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), next: &[(String, EventRow)], hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let (small, middle) = (theme.small, y + h / 2.0);
    let Some((when, row)) = next.first() else {
        frame.text(scene.lang.pick("近期没有日程", "Nothing coming up"), small, theme.text3, x, frame.line_top(small, middle), w, Align::Start);
        return;
    };
    let hit = match row.of {
        RowOf::Event { .. } => Hit::Calendar(CalendarHit::Event(row.key)),
        RowOf::Todo { n, key, .. } => Hit::Calendar(CalendarHit::Todo(n, key)),
    };
    let mut right = x + w;
    // (What comes after, at its right, a rule before it.)
    if w >= STRIP_AFTER {
        if let Some((after_when, after)) = next.get(1) {
            let wide = (w * 0.34).min(220.0);
            let left = right - wide;
            frame.fill(theme.rule, left, middle - 16.0, 1.0, 32.0);
            frame.text(scene.lang.pick("之后", "Next"), small, theme.text2, left + 12.0, frame.line_top(small, middle - 9.0), wide - 12.0, Align::Start);
            let says = format!("{after_when}  {}", after.title);
            frame.text(&fitted(frame, &says, small, wide - 12.0), small, theme.text, left + 12.0, frame.line_top(small, middle + 9.0), wide - 11.0, Align::Start);
            right = left - 12.0;
        }
    }
    if let Some(soon) = row.join {
        right = paint_join(frame, (scene.theme, scene.lang, &|hit| scene.lit(hit), &|hit| scene.pressed(hit)), (right, middle), row.key, soon, hits) - 10.0;
    }
    let lit = scene.lit(hit);
    if lit > 0.0 {
        frame.fill_rounded(theme.hover.alpha(lit), x - 4.0, middle - ROW / 2.0 + 2.0, right - x + 8.0, ROW - 4.0, theme.control_radius.min(10.0));
    }
    let bar = if row.colour == 0 { theme.text2 } else { Color::hex(row.colour, 1.0) };
    frame.fill_rounded(bar, x, middle - 17.0, BAR, 34.0, BAR / 2.0);
    let words = x + BAR + BAR_GAP;
    let room = (right - words).max(0.0);
    let title = Font { weight: 600.0, ..theme.body };
    frame.text(&fitted(frame, &row.title, title, room), title, theme.text, words, frame.line_top(title, middle - 9.0), room + 1.0, Align::Start);
    frame.text(&fitted(frame, when, small, room), small, theme.text2, words, frame.line_top(small, middle + 10.0), room + 1.0, Align::Start);
    hits.push((x - 4.0, middle - ROW / 2.0, right - x + 8.0, ROW, hit));
}

/// The days `days` listed down `room`, each its line (and lunar day) over its rows, as many as fit, none where they
/// are empty but the first (the day chosen: "没有日程" under it), each line and row as it comes and goes (see `listed`).
/// Where `lane` is the lane's (the days from a day chosen) and they are its own (from the day chosen, not one sliding
/// out), under the first day's line the add form, where it is up, and at the foot the line putting back an event just
/// taken away.
fn paint_days(frame: &dyn Canvas, scene: &Scene, (x, y, w, h): (f32, f32, f32, f32), days: &[ListedDay], lane: Option<(&CalendarLane, bool)>, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let small = theme.small;
    let bold = Font { weight: 600.0, ..small };
    let own = lane.filter(|(_, own)| *own).map(|(lane, _)| lane);
    let lane = lane.map(|(lane, _)| lane);
    if lane.is_some_and(|lane| lane.moving != 0) {
        GLIDING.with(|gliding| gliding.set(true));
    }
    // (The line coming and going: see `undo_said`.)
    let undo_on = if own.is_some() { scene.on(Hit::Calendar(CalendarHit::Undo), own.is_some_and(|lane| lane.undo.is_some())) } else { 0.0 };
    let undo = if undo_on > 0.0 { undo_said(own.and_then(|lane| lane.undo.as_ref())) } else { None };
    let foot = y + h - if undo.is_some() { ROW } else { 0.0 };
    let mut top = y;
    // (Today chosen with nothing left on it, the days after it alone, unless it is being added to: its line going with
    // the last of its rows.)
    let form = own.and_then(|lane| lane.form.as_ref());
    let (opened, form_room) = form_opened(scene, form);
    let left_out = days.first().is_some_and(|day| lane.is_some_and(|lane| day.day == lane.today) && form_room == 0.0 && !day.rows.iter().any(|row| row.there && row.row.is_some()));
    let going = |day: &ListedDay| day.rows.iter().filter(|row| !row.there).fold((0.0f32, 0.0f32), |most, row| (most.0.max(row.way.room()), most.1.max(row.way.shows())));
    let head_way = |n: usize, day: &ListedDay| if n == 0 && left_out { going(day) } else { (day.way.room(), day.way.shows()) };
    if days.iter().enumerate().all(|(n, day)| head_way(n, day).0 <= 0.0) {
        frame.text(scene.lang.pick("近期没有日程", "Nothing coming up"), small, theme.text3, x + 4.0, frame.line_in(small, top, ROW), w, Align::Start);
    }
    // In columns as many as are as wide as a row wants, each filled down before the next: a day going on into the next
    // its line said again at its top.
    let columns = ((w + LIST_GAP) / (LIST_COLUMN + LIST_GAP)).floor().max(1.0);
    let wide = (w - (columns - 1.0) * LIST_GAP) / columns;
    let mut column = 0.0;
    let line = |frame: &dyn Canvas, day: &ListedDay, left: f32, top: f32| {
        frame.text(&day.said.0, bold, theme.text, left + 4.0, frame.line_in(bold, top, DAY_HEAD), wide, Align::Start);
        if !day.said.1.is_empty() {
            let after = left + 12.0 + frame.measure(&day.said.0, bold);
            frame.text(&day.said.1, small, theme.text2, after, frame.line_in(small, top, DAY_HEAD), (left + wide - after).max(0.0), Align::Start);
        }
    };
    'days: for (n, day) in days.iter().enumerate() {
        let (head, shows) = head_way(n, day);
        if head <= 0.0 {
            continue;
        }
        // (A day's line only with room for a row after it.)
        let first = if n == 0 { form_room } else { 0.0 };
        while top + (DAY_HEAD + ROW) * head + first > foot + 0.01 {
            column += 1.0;
            top = y;
            if column >= columns || (DAY_HEAD + ROW) * head + first > foot - y + 0.01 {
                break 'days;
            }
        }
        let left = x + column * (wide + LIST_GAP);
        faded(frame, shows, || line(frame, day, left, top));
        top += DAY_HEAD * head;
        if n == 0 {
            paint_form_opening(frame, scene, (left - 4.0, top, wide + 8.0), form, opened, hits);
            top += form_room;
        }
        for ListedRow { row, there, way } in &day.rows {
            let tall = ROW * way.room();
            if tall <= 0.0 || (n == 0 && left_out && *there) {
                continue;
            }
            if top + tall > foot + 0.01 {
                column += 1.0;
                top = y;
                if column >= columns || DAY_HEAD + tall > foot - y + 0.01 {
                    break 'days;
                }
                line(frame, day, x + column * (wide + LIST_GAP), top);
                top += DAY_HEAD;
            }
            let left = x + column * (wide + LIST_GAP);
            let mut drawn = Vec::new();
            faded(frame, way.shows(), || match row {
                Some(row) => paint_row(frame, scene, (left, top, wide), row, &mut drawn),
                None => frame.text(scene.lang.pick("没有日程", "No events"), small, theme.text3, left + 4.0, frame.line_in(small, top, ROW), wide, Align::Start),
            });
            if *there {
                hits.extend(drawn);
            }
            top += tall;
        }
    }
    if let Some(title) = &undo {
        frame.fade(undo_on);
        paint_undo(frame, scene, (x, foot, w.min(LIST_COLUMN.max(w / 2.0))), title, hits);
        frame.unfade();
    }
}

/// How far a line of a list has come (see `motion::Roster`), as bits: how much of its room it takes, and how clear it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Way(u32, u32);

impl Way {
    fn room(self) -> f32 {
        f32::from_bits(self.0)
    }

    fn shows(self) -> f32 {
        f32::from_bits(self.1)
    }
}

/// A day of the days listed as it is drawn, and a row of it (none: that it has none), each as far as it has come or gone,
/// a row with whether it is listed still.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct ListedDay {
    day: Day,
    said: (String, String),
    way: Way,
    rows: Vec<ListedRow>,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct ListedRow {
    row: Option<EventRow>,
    there: bool,
    way: Way,
}

/// A line of the days listed: a day's own, or a row of it (none: that it has none).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum LineOf {
    Day(i64),
    Row(i64, Option<u64>),
}

/// What a line of the days listed says.
enum Said {
    Day(Day, (String, String)),
    Row(Option<EventRow>),
}

/// The days `days` as they are drawn, resting (those of a day sliding out).
fn at_rest(days: Vec<DayRows>) -> Vec<ListedDay> {
    let mut roster = crate::ui::motion::Roster::new();
    let mut said = std::collections::HashMap::new();
    let (days, _) = listed_in(&mut roster, &mut said, days, Instant::now());
    days
}

/// The days `days` of the list `list` (from today, from the day chosen), from `day` on, as they are drawn at `now`, each
/// line making its room as it comes and giving it back as it goes: and whether any is on its way. From another day, all
/// at once.
fn listed(list: usize, day: Day, days: Vec<DayRows>, now: Instant) -> (Vec<ListedDay>, bool) {
    type Kept = (Day, crate::ui::motion::Roster<LineOf>, std::collections::HashMap<LineOf, Said>);
    thread_local! {
        static LISTS: std::cell::RefCell<[Option<Kept>; 2]> = const { std::cell::RefCell::new([None, None]) };
    }
    LISTS.with_borrow_mut(|lists| {
        let kept = &mut lists[list];
        if kept.as_ref().is_none_or(|kept| kept.0 != day) {
            *kept = Some((day, crate::ui::motion::Roster::new(), std::collections::HashMap::new()));
        }
        let (_, roster, said) = kept.as_mut().expect("kept");
        listed_in(roster, said, days, now)
    })
}

/// As `listed` says, by the lines kept in `roster` and what each `said` last.
fn listed_in(roster: &mut crate::ui::motion::Roster<LineOf>, said: &mut std::collections::HashMap<LineOf, Said>, days: Vec<DayRows>, now: Instant) -> (Vec<ListedDay>, bool) {
    let mut lines = Vec::new();
    for DayRows { day, said: line, rows } in days {
        let n = day.number();
        lines.push(LineOf::Day(n));
        said.insert(LineOf::Day(n), Said::Day(day, line));
        if rows.is_empty() {
            lines.push(LineOf::Row(n, None));
            said.insert(LineOf::Row(n, None), Said::Row(None));
        }
        for row in rows {
            let of = LineOf::Row(n, Some(row.key));
            lines.push(of);
            said.insert(of, Said::Row(Some(row)));
        }
    }
    let moving = roster.list(now, lines.into_iter().map(|line| (line, false)));
    let mut shown: Vec<ListedDay> = Vec::new();
    for (line, there) in roster.rows() {
        let way = Way(roster.room(line).to_bits(), roster.shows(line).to_bits());
        match said.get(line) {
            Some(Said::Day(day, said)) => shown.push(ListedDay { day: *day, said: said.clone(), way, rows: Vec::new() }),
            Some(Said::Row(row)) => {
                if let Some(day) = shown.last_mut() {
                    day.rows.push(ListedRow { row: row.clone(), there, way });
                }
            }
            None => {}
        }
    }
    if !moving {
        let kept: std::collections::HashSet<LineOf> = roster.rows().map(|(line, _)| *line).collect();
        said.retain(|line, _| kept.contains(line));
    }
    (shown, moving)
}

/// How open the add form is drawn (0 to 1: the room made for it as it opens, taken back as it closes, see
/// `todo::switched`), and how tall that room is.
fn form_opened(scene: &Scene, form: Option<&Form>) -> (f32, f32) {
    let opened = scene.on(Hit::Calendar(CalendarHit::Add), form.is_some());
    (opened, FORM * opened)
}

/// The add form at (`x`, `y`), `width` across, in the room made for it as it opens (see `form_opened`): clipped to it,
/// fading in with it, and, closed, out with it, as it was last drawn, pressed nowhere.
fn paint_form_opening(frame: &dyn Canvas, scene: &Scene, (x, y, width): (f32, f32, f32), form: Option<&Form>, opened: f32, hits: &mut Vec<HitBox>) {
    thread_local! {
        static LAST: std::cell::RefCell<Option<Form>> = const { std::cell::RefCell::new(None) };
    }
    let Some(form) = form else {
        let last = LAST.with_borrow_mut(|last| if opened > 0.0 { last.clone() } else { last.take() });
        if let Some(last) = last {
            frame.clip(x - 4.0, y, width + 8.0, FORM * opened);
            frame.fade(opened);
            paint_form(frame, scene, (x, y + FORM_TOP, width), &last, &mut Vec::new());
            frame.unfade();
            frame.unclip();
        }
        return;
    };
    LAST.with_borrow_mut(|last| *last = Some(Form { writing: false, moving: 0, ..form.clone() }));
    if opened >= 1.0 {
        return paint_form(frame, scene, (x, y + FORM_TOP, width), form, hits);
    }
    frame.clip(x - 4.0, y, width + 8.0, FORM * opened);
    frame.fade(opened);
    paint_form(frame, scene, (x, y + FORM_TOP, width), form, hits);
    frame.unfade();
    frame.unclip();
}

/// The calendar's lane: whole (`full`), the head, the month and the day chosen, small, the head and what comes next.
pub(super) fn calendar_lane(full: bool, prefs: &Prefs, lang: Lang) -> Vec<Block> {
    let (title, lane, _) = made(full, prefs, lang, false);
    vec![head(title, String::new(), String::new(), false), Block::Calendar(Box::new(lane))]
}

/// What the lane is made of (see `calendar_lane`), its title and itself, and where `listed`, the days listed from today
/// and from the day chosen (see `Shaped`).
fn made(full: bool, prefs: &Prefs, lang: Lang, listed: bool) -> (String, CalendarLane, Option<(Vec<DayRows>, Vec<DayRows>)>) {
    let zh = lang == Lang::Zh;
    let today = Day::today();
    let ((year, month), chosen) = shown();
    let here = crate::calendar::zone::windows_zones::this_pc();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let snapshot = store::seen();
    let week_start = crate::ui::calendar::grid(prefs, lang).week_start;
    let lunar_on = crate::ui::calendar::shows(prefs, "lunar", lang);
    let holidays = crate::ui::calendar::holidays(prefs, lang);
    let todos_on = crate::ui::calendar::shows(prefs, "todos", lang);
    let list = crate::todo::list();
    let items = list.items();
    let made = Made { snapshot: &snapshot, here: here.as_ref(), now, items: &items, todos_on, lunar_on, holidays, lang, today };
    let (days, cells) = made.month((year, month), week_start);
    // The day chosen: its events (of the cells', where it is among them) and the to-dos due that day.
    let chosen_days = match cells.iter().position(|cell| cell.day == chosen) {
        Some(n) => days.days[n].clone(),
        None => made.day(chosen),
    };
    let rows = made.rows(&chosen_days, chosen);
    // The months and the days chosen in view as they slide (see `MONTHS`, `DAYS`): the other months' cells, the other
    // days' lines and rows.
    let at = Instant::now();
    fn place<K>(page: &crate::ui::motion::Page<K>) -> (u32, u32) {
        (page.off.to_bits(), page.opacity.to_bits())
    }
    let (mut month_at, mut months) = (Some(IN_PLACE), Vec::new());
    let mut weeks = (cells.len() / 7) as f32;
    let (mut day_at, mut other_days) = (Some(IN_PLACE), Vec::new());
    let mut moving = choosing(at).is_some();
    if full {
        if let Some(pages) = MONTHS.with_borrow(|pages| pages.as_ref().map(|pages| (pages.shown(at), pages.settled(at)))) {
            moving |= !pages.1;
            month_at = None;
            // (As many weeks tall as each month in view has, as far as it is in view: the grid growing or shrinking as
            // they slide, what is under it with it.)
            let (mut seen, mut tall) = (0.0, 0.0);
            for page in pages.0 {
                let share = page.opacity * (1.0 - page.off.abs()).max(0.0);
                seen += share;
                if page.key.0 == (year, month) {
                    month_at = Some(place(&page));
                    tall += share * (cells.len() / 7) as f32;
                } else {
                    let (off, opacity) = place(&page);
                    let cells = made.month(page.key.0, week_start).1;
                    tall += share * (cells.len() / 7) as f32;
                    months.push(MonthPage { off, opacity, chosen: page.key.1, cells });
                }
            }
            if seen > 0.0 {
                weeks = tall / seen;
            }
        }
        if let Some(pages) = DAYS.with_borrow(|pages| pages.as_ref().map(|pages| (pages.shown(at), pages.settled(at)))) {
            moving |= !pages.1;
            day_at = None;
            for page in pages.0 {
                if page.key == chosen {
                    day_at = Some(place(&page));
                } else {
                    let (off, opacity) = place(&page);
                    let day = page.key;
                    let said = (day_said(day, today, lang), day_noted(day, lunar_on, holidays, lang));
                    let listed = if listed { at_rest(made.days_from(day, true)) } else { Vec::new() };
                    other_days.push(DayPage { off, opacity, said, rows: made.rows(&made.day(day), day), listed });
                }
            }
        }
    }
    DRAWN.with_borrow_mut(|drawn| drawn.clone_from(&rows));
    // (The day's rows as they come and go: whole, its rows' list shows.)
    let (rows_at, rows_going) = if full {
        let (at, going, rows_moving) = rows_placed(chosen, &rows, at);
        moving |= rows_moving;
        (at, going)
    } else {
        (Vec::new(), Vec::new())
    };
    PROBLEMS.set(days.problems.len());
    let problem = !days.problems.is_empty() || snapshot.calendars.iter().any(|c| c.shown && matches!(c.state, store::State::Stale(_) | store::State::Problem(_)));
    let said_day = day_said(chosen, today, lang);
    let lunar_said = day_noted(chosen, lunar_on, holidays, lang);
    let title = month_title(year, month, lang);
    let lists = listed.then(|| (made.days_from(today, false), made.days_from(chosen, true)));
    let lane = CalendarLane {
        month: (year, month),
        chosen,
        today,
        cells: if full { cells } else { Vec::new() },
        weeks: weeks.to_bits(),
        weekdays: crate::ui::calendar::weekdays_from(if zh { WEEK_ZH } else { WEEK_EN }, week_start),
        day_said: (said_day, lunar_said),
        rows: if full {
            rows
        } else {
            // Small: what comes next today (else the first of the day).
            rows.iter().find(|row| !row.past).or(rows.first()).cloned().into_iter().collect()
        },
        problem,
        full,
        // (A line under each number where lunar days show, or the United States' holidays named under theirs.)
        cell: if lunar_on || holidays.us { CELL as u32 } else { CELL_PLAIN as u32 },
        undo: undoable(),
        form: None,
        glide: choosing(at),
        month_at,
        months,
        day_at,
        days: other_days,
        rows_at,
        rows_going,
        moving: if moving { crate::station::now_ms() } else { 0 },
    };
    (title, lane, lists)
}

/// What the rows of a day are made with: the calendars as shown, this PC's zone, now, the to-dos (where they show on
/// the calendar), whether lunar days show, the language, today.
struct Made<'a> {
    snapshot: &'a store::Snapshot,
    here: &'a dyn Zone,
    now: i64,
    items: &'a [&'a crate::todo::Item],
    todos_on: bool,
    lunar_on: bool,
    holidays: crate::ui::prefs::Holidays,
    lang: Lang,
    today: Day,
}

impl Made<'_> {
    /// The month `(year, month)` as its grid shows it, its weeks starting on `week_start`: the events of its cells, and
    /// the cells, from the first day of the week its 1st is in, whole weeks to its last day.
    fn month(&self, (year, month): (i32, u32), week_start: u32) -> (store::Days, Vec<MonthCell>) {
        let start = Day { year, month, day: 1 }.week_from(week_start);
        let last = Day { year, month, day: Day::month_days(year, month) };
        let weeks = ((last.number() - start.number()) / 7 + 1) as usize;
        let days = store::project(self.snapshot, start, start.plus(weeks as i64 * 7), self.here);
        let due = |day: Day| self.todos_on && self.items.iter().any(|item| !item.done && item.due.is_some_and(|due| due.day == day));
        let cells = (0..weeks * 7)
            .map(|n| {
                let day = start.plus(n as i64);
                let mut dots: Vec<u32> = days.days[n].iter().map(|shown| shown.colour).take(DOTS).collect();
                if dots.len() < DOTS && due(day) {
                    dots.push(0);
                }
                MonthCell {
                    day,
                    inside: day.month == month,
                    lunar: under_number(day, self.lunar_on, self.holidays.us, self.lang),
                    mark: if self.holidays.china { crate::calendar::holidays::mark(day) } else { None },
                    dots,
                }
            })
            .collect();
        (days, cells)
    }

    /// The events of `day` as they show.
    fn day(&self, day: Day) -> Vec<Shown> {
        store::project(self.snapshot, day, day.plus(1), self.here).days.remove(0)
    }

    /// The rows of `day`, whose events are `shown`: its events and the to-dos due that day, those of the whole day first
    /// (as calendars put them, over the day's hours), then the timed in order.
    fn rows(&self, shown: &[Shown], day: Day) -> Vec<EventRow> {
        let (here, lang) = (self.here, self.lang);
        // (One being added is told by its dots alone: its row is the form's.)
        let mut rows: Vec<(i64, EventRow)> = shown.iter().filter(|shown| shown.occurrence.uid != store::DRAFT).map(|shown| event_row(self.snapshot, shown, day, here, self.now, lang == Lang::Zh)).collect();
        if self.todos_on {
            for (n, item) in self.items.iter().enumerate() {
                let Some(due) = item.due.filter(|due| due.day == day) else { continue };
                let of = RowOf::Todo { n: n as u32, key: todo::key_of(self.items, n), done: item.done };
                let midnight = |d: Day| zone::instant(here, values::wall(d, 0));
                let (time, at, span) = match due.time {
                    Some((h, m)) => {
                        let at = zone::instant(here, values::wall(day, (h * 3600 + m * 60) as i64));
                        ((format!("{h:02}:{m:02}"), String::new()), at, (at, at))
                    }
                    None => ((lang.pick("全天", "All day").to_string(), String::new()), i64::MAX, (midnight(day), midnight(day.plus(1)))),
                };
                let row = EventRow {
                    key: key_of(&of),
                    of,
                    time,
                    title: item.text.clone(),
                    under: Some((Icon::SquareCheck, lang.pick("待办", "To-do").to_string())),
                    colour: 0,
                    past: item.done,
                    meeting: None,
                    join: None,
                    place: None,
                    told: None,
                    span,
                    whole: due.time.is_none(),
                };
                rows.push((at, row));
            }
        }
        rows.sort_by_key(|(at, row)| (!row.whole, *at));
        rows.into_iter().map(|(_, row)| row).collect()
    }

    /// The days from `from` on (three weeks) that hold something still to come, each with what it holds: those over
    /// and the to-dos done left out. `from` itself listed even empty where `whole_first` (the day chosen), and, a day
    /// gone by, with all it held.
    fn days_from(&self, from: Day, whole_first: bool) -> Vec<DayRows> {
        let days = store::project(self.snapshot, from, from.plus(LISTED_DAYS), self.here);
        (0..LISTED_DAYS)
            .filter_map(|n| {
                let day = from.plus(n);
                let rows = self.rows(&days.days[n as usize], day);
                let first = whole_first && n == 0;
                let gone = day.number() < self.today.number();
                let rows: Vec<EventRow> = rows.into_iter().filter(|row| !row.past || (first && gone)).collect();
                let lunar = day_noted(day, self.lunar_on, self.holidays, self.lang);
                (first || !rows.is_empty()).then(|| DayRows { day, said: (day_said(day, self.today, self.lang), lunar), rows })
            })
            .collect()
    }
}

/// What a day's cell says under its number: its lunar festival or solar term, else the United States' holiday it is
/// (where they show), else its lunar day; none where neither shows.
fn under_number(day: Day, lunar_on: bool, us: bool, lang: Lang) -> Option<(String, bool)> {
    let lunar = lunar_on.then(|| crate::lunar::Lunar::of(day)).flatten();
    if let Some(marked) = lunar.and_then(|lunar| lunar.marked(lang)) {
        return Some((marked.to_string(), true));
    }
    if let Some(holiday) = crate::calendar::federal::on(day).filter(|_| us) {
        return Some((lang.pick(holiday.short.0, holiday.short.1).to_string(), true));
    }
    lunar.map(|lunar| lunar.in_cell(lang))
}

/// What is said of a day beside its date: its lunar day (where lunar days show), the holiday of China's it is a day
/// off of, and the United States' it is or is the day off in place of (where they show).
fn day_noted(day: Day, lunar_on: bool, holidays: crate::ui::prefs::Holidays, lang: Lang) -> String {
    let mut said: Vec<String> = Vec::new();
    said.extend(lunar_on.then(|| crate::lunar::Lunar::of(day).map(|lunar| lunar.told(lang))).flatten());
    if holidays.china && crate::calendar::holidays::mark(day) == Some(crate::calendar::holidays::Holiday::Off) {
        said.extend(crate::calendar::holidays::name(day, lang == Lang::Zh));
    }
    if holidays.us {
        let name = |holiday: crate::calendar::federal::Federal| lang.pick(holiday.name.0, holiday.name.1).to_string();
        match (crate::calendar::federal::on(day), crate::calendar::federal::observed(day)) {
            (Some(holiday), _) => said.push(name(holiday)),
            (None, Some(holiday)) => said.push(match lang {
                Lang::Zh => format!("{}补假", name(holiday)),
                Lang::En => format!("{} observed", name(holiday)),
            }),
            (None, None) => {}
        }
    }
    // (A name said twice, as New Year's Day in both countries, once.)
    said.dedup();
    said.join(" · ")
}

/// How many days are listed from a day on (see `Made::days_from`).
const LISTED_DAYS: i64 = 21;

/// A day listed, as its line says it (and its lunar day), with its rows.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct DayRows {
    day: Day,
    said: (String, String),
    rows: Vec<EventRow>,
}

const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// The day chosen as its line says it: "12月1日 周二 · 今天", "Tue, Dec 1 · Today".
fn day_said(day: Day, today: Day, lang: Lang) -> String {
    let zh = lang == Lang::Zh;
    let weekday = if zh { ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][day.weekday() as usize] } else { ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][day.weekday() as usize] };
    let base = if zh { format!("{}月{}日 {weekday}", day.month, day.day) } else { format!("{weekday}, {} {}", &MONTHS_EN[day.month as usize - 1][..3], day.day) };
    let near = match day.number() - today.number() {
        0 => Some(lang.pick("今天", "Today")),
        1 => Some(lang.pick("明天", "Tomorrow")),
        -1 => Some(lang.pick("昨天", "Yesterday")),
        _ => None,
    };
    match near {
        Some(near) => format!("{base} · {near}"),
        None => base,
    }
}

/// An event's row on `day`: its time as that day sees it (one begun before it "至 10:00", one going on past it its
/// beginning and "次日"), what it says under its title (its meeting, else its place), whether it is over, and whether
/// its meeting may be joined now. With where it sorts among the timed (its beginning: those of whole days go first, see `Made::rows`).
fn event_row(snapshot: &store::Snapshot, shown: &Shown, day: Day, here: &dyn Zone, now: i64, zh: bool) -> (i64, EventRow) {
    let calendar = &snapshot.calendars[shown.calendar];
    let occurrence = &shown.occurrence;
    let of = RowOf::Event { calendar: calendar.key.clone(), uid: occurrence.uid.clone(), slot: occurrence.slot, when: occurrence.when };
    let pick = |a: &'static str, b: &'static str| if zh { a } else { b };
    let midnight = |d: Day| zone::instant(here, values::wall(d, 0));
    let (time, at, end) = match occurrence.when {
        When::Days { end, .. } => ((pick("全天", "All day").to_string(), String::new()), i64::MAX, midnight(end)),
        When::Timed { start, end } => {
            let (open, close) = (midnight(day), midnight(day.plus(1)));
            match (start < open, end > close) {
                (true, true) => ((pick("全天", "All day").to_string(), String::new()), i64::MAX - 1, end),
                (true, false) => ((pick("至", "Until").to_string(), clock(here, end)), open, end),
                (false, true) => ((clock(here, start), pick("次日", "Next day").to_string()), start, end),
                (false, false) if start == end => ((clock(here, start), String::new()), start, end),
                (false, false) => ((clock(here, start), clock(here, end)), start, end),
            }
        }
        When::Floating { start, end } => {
            let (start, end) = (zone::instant(here, start), zone::instant(here, end));
            ((clock(here, start), if end > start { clock(here, end) } else { String::new() }), start, end)
        }
    };
    let begins = match occurrence.when {
        When::Days { first, .. } => midnight(first),
        When::Timed { start, .. } => start,
        When::Floating { start, .. } => zone::instant(here, start),
    };
    let under = match (&occurrence.meeting, occurrence.place.is_empty()) {
        (Some(meeting), _) => Some((Icon::Video, meeting.service.name(zh).to_string())),
        (None, false) => Some((Icon::MapPin, occurrence.place.clone())),
        (None, true) => None,
    };
    let join = (occurrence.meeting.is_some() && now < end).then_some(now >= begins - JOIN_BEFORE);
    let when_said = when_said(&occurrence.when, here, zh);
    let calendar_said = match calendar.kind {
        store::Kind::Google => format!("{} · {}", calendar.name, pick("Google 日历", "Google Calendar")),
        store::Kind::Outlook => format!("{} · {}", calendar.name, pick("Outlook 日历", "Outlook Calendar")),
        store::Kind::Local | store::Kind::Subscription => calendar.name.clone(),
    };
    let title = if occurrence.title.is_empty() { pick("（无标题）", "(No title)").to_string() } else { occurrence.title.clone() };
    let whole = at >= i64::MAX - 1;
    let row = EventRow { key: key_of(&of), of, time, title, under, colour: shown.colour, past: end <= now, meeting: occurrence.meeting.clone(), place: (!occurrence.place.is_empty() && !occurrence.meeting.as_ref().is_some_and(|meeting| crate::calendar::meeting::only_link(&occurrence.place, meeting))).then(|| occurrence.place.clone()), join, told: Some((when_said, calendar.colour, calendar_said)), span: (begins, end), whole };
    (at, row)
}

/// When an occurrence is, in words, as its card says it: "12月1日 周二 19:30 至 21:00", "12月17日 周四 至 12月19日 周六",
/// "Tue, Dec 1, 19:30 to 21:00".
pub(crate) fn when_said(when: &When, here: &dyn Zone, zh: bool) -> String {
    let lang = if zh { Lang::Zh } else { Lang::En };
    let date = |day: Day| {
        let weekday = if zh { ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][day.weekday() as usize] } else { ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][day.weekday() as usize] };
        if zh {
            format!("{}月{}日 {weekday}", day.month, day.day)
        } else {
            format!("{weekday}, {} {}", &MONTHS_EN[day.month as usize - 1][..3], day.day)
        }
    };
    let to = " – ";
    match *when {
        When::Days { first, end } => {
            let last = end.plus(-1);
            if last == first {
                format!("{} · {}", date(first), lang.pick("全天", "All day"))
            } else {
                format!("{}{to}{}", date(first), date(last))
            }
        }
        When::Timed { start, end } => {
            let (from_day, to_day) = (values::day_of(zone::wall_of(here, start)), values::day_of(zone::wall_of(here, end)));
            if start == end {
                format!("{}{} {}", date(from_day), lang.pick("", ","), clock(here, start))
            } else if from_day == to_day {
                format!("{}{} {}{to}{}", date(from_day), lang.pick("", ","), clock(here, start), clock(here, end))
            } else {
                format!("{}{} {}{to}{}{} {}", date(from_day), lang.pick("", ","), clock(here, start), date(to_day), lang.pick("", ","), clock(here, end))
            }
        }
        When::Floating { start, end } => {
            let (start, end) = (zone::instant(here, start), zone::instant(here, end));
            when_said(&When::Timed { start, end }, here, zh)
        }
    }
}

/// The card of the event keyed `key` (as the lane last made it): its title, when it is, its meeting, where, its
/// calendar. None for one shown no more.
pub fn card(scene: &Scene, key: u64) -> Option<Lane> {
    let row = drawn(key)?;
    let (when, colour, calendar) = row.told.clone()?;
    // (Its rows as its card opened pressed has them, in their order: see `CARD_WIDTH`.)
    let mut lines = vec![(Icon::Clock, None, when)];
    if let RowOf::Event { calendar, uid, slot, .. } = &row.of {
        if let Some(repeat) = store::series(calendar, uid, *slot, false).and_then(|series| Some(series.repeat?.said(series.first, scene.lang))) {
            lines.push((Icon::Repeat, None, repeat));
        }
    }
    if let Some(place) = &row.place {
        lines.push((Icon::MapPin, None, place.clone()));
    }
    if let Some(meeting) = &row.meeting {
        lines.push((Icon::Video, None, meeting.service.name(scene.lang == Lang::Zh).to_string()));
    }
    lines.push((Icon::Calendar, Some(colour), calendar));
    Some(Lane { id: "calendar".into(), blocks: vec![Block::EventCard(EventCard { title: row.title.clone(), lines })], ink: scene.theme.ink("calendar") })
}

/// What the card of the calendar's red dot says: which calendars were not read as they last were, and why (each by its
/// colour), and how many events could not be told as written. None while nothing is wrong.
pub fn problem_card(scene: &Scene) -> Option<Lane> {
    let lines = problems_told(scene.lang);
    (!lines.is_empty()).then(|| Lane { id: "calendar".into(), blocks: vec![Block::EventCard(EventCard { title: scene.lang.pick("日历未能更新", "Calendars not updated").to_string(), lines })], ink: scene.theme.ink("calendar") })
}

/// A card told as an event's is, of something else: its title and its lines, in the ink of the lane `id`.
pub(crate) fn told_card(id: &str, title: String, lines: Vec<(Icon, Option<u32>, String)>, ink: Ink) -> Lane {
    Lane { id: id.into(), blocks: vec![Block::EventCard(EventCard { title, lines })], ink }
}

/// The lines of that card, in `lang`.
fn problems_told(lang: Lang) -> Vec<(Icon, Option<u32>, String)> {
    let snapshot = store::snapshot();
    let mut lines = Vec::new();
    let mut stale = false;
    for calendar in snapshot.calendars.iter().filter(|calendar| calendar.shown) {
        let (store::State::Stale(why) | store::State::Problem(why)) = &calendar.state else { continue };
        stale |= matches!(calendar.state, store::State::Stale(_));
        lines.push((Icon::Calendar, Some(calendar.colour), format!("{} · {why}", calendar.name)));
    }
    // (What was read before shown meanwhile.)
    if stale {
        lines.push((Icon::Info, None, lang.pick("显示的是上次读取的日程", "Showing what was last read").to_string()));
    }
    let unplaced = PROBLEMS.get();
    if unplaced > 0 {
        lines.push((Icon::Info, None, if lang == Lang::Zh { format!("本月有 {unplaced} 个日程无法按原样显示时间") } else { format!("{unplaced} events this month can't be shown at their times as written") }));
    }
    lines
}

/// What an event's card says: its title, and its lines (each an icon, or a colour's square in its stead, and words).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct EventCard {
    title: String,
    lines: Vec<(Icon, Option<u32>, String)>,
}

/// An event's card, the pointer resting on its row, and the card it opens pressed (see `ui::calendar::edit`), are one
/// card, the one grown by what may be changed: as wide, their titles, their rows and what is in each alike (DIPs). Its
/// sheet's width; its title's line and the room under it; a row's height; how far in its icon is from where the card's
/// words begin (the pressed card's rows are as far in again, as its title is), how large, and how far its words are past
/// it.
pub(crate) const CARD_WIDTH: f32 = 300.0;
pub(crate) const CARD_TITLE: f32 = 34.0;
pub(crate) const CARD_TITLE_GAP: f32 = 4.0;
pub(crate) const CARD_ROW: f32 = 34.0;
pub(crate) const CARD_ICON: f32 = 15.0;
pub(crate) const CARD_ICON_GAP: f32 = 10.0;
/// The fonts of an event's card: its title's, its rows'.
pub(crate) fn card_title_font(theme: &Theme) -> Font {
    Font { size: 16.0, weight: 700.0, ..theme.body }
}
pub(crate) fn card_font(theme: &Theme) -> Font {
    Font { size: 13.5, weight: 400.0, ..theme.body }
}
/// Where the pressed card's title and rows begin, in from its sheet's edge, and the resting card's, in from its own
/// (the sheet's corners' room, see `hover_card::sheet_of`): the resting card's begin as far in as the other's.
const CARD_IN: f32 = 22.0 - 16.0;

impl EventCard {
    pub fn height(&self) -> f32 {
        CARD_TITLE + CARD_TITLE_GAP + self.lines.len() as f32 * CARD_ROW
    }

    pub fn paint(&self, frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32)) {
        let theme = scene.theme;
        let left = left + CARD_IN;
        let width = width - 2.0 * CARD_IN;
        let title = card_title_font(theme);
        frame.text(&fitted(frame, &self.title, title, width), title, theme.text, left, frame.line_in(title, y, CARD_TITLE), width + 1.0, Align::Start);
        let font = card_font(theme);
        let words = left + CARD_ICON + CARD_ICON_GAP;
        for (n, (icon, colour, said)) in self.lines.iter().enumerate() {
            let top = y + CARD_TITLE + CARD_TITLE_GAP + n as f32 * CARD_ROW;
            let middle = top + CARD_ROW / 2.0;
            match colour {
                Some(colour) => frame.fill_rounded(Color::hex(*colour, 1.0), left + 3.0, middle - 4.5, 9.0, 9.0, 3.0),
                None => frame.icon(*icon, Point { x: left + CARD_ICON / 2.0, y: middle }, CARD_ICON, theme.text2),
            }
            let room = left + width - words;
            frame.text(&fitted(frame, said, font, room), font, theme.text, words, frame.line_in(font, top, CARD_ROW), room + 1.0, Align::Start);
        }
    }
}

/// What a day's card tells, the pointer resting on its cell (see `day_card`): the day, what is noted of it (its lunar day,
/// its holidays) and how many things it holds, and its rows, scrolled in the card where they are more than
/// `DAY_CARD_ROWS` (see `List::DayCard`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct DayCard {
    title: String,
    said: String,
    rows: Vec<EventRow>,
}

/// How many of a day's rows its card has room for, how tall each is (one line: it is glanced at as the pointer goes
/// from day to day, never gone onto), and its head with the room under it.
const DAY_CARD_ROWS: usize = 8;
pub(crate) const DAY_ITEM: f32 = 26.0;
const DAY_CARD_HEAD: f32 = 22.0;
const DAY_HEAD_ROOM: f32 = 28.0;

/// The card of the day of `number` (see `Day::number`), the pointer resting on its cell: its events and the to-dos due
/// then, as its list would show them chosen. None for a day that holds nothing and is no holiday.
pub fn day_card(scene: &Scene, number: i64) -> Option<Lane> {
    let (lang, prefs) = (scene.lang, scene.prefs);
    let day = Day::from_number(number);
    let today = Day::today();
    let here = crate::calendar::zone::windows_zones::this_pc();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let snapshot = store::snapshot();
    let lunar_on = crate::ui::calendar::shows(prefs, "lunar", lang);
    let holidays = crate::ui::calendar::holidays(prefs, lang);
    let todos_on = crate::ui::calendar::shows(prefs, "todos", lang);
    let list = crate::todo::list();
    let items = list.items();
    let shown = store::project(&snapshot, day, day.plus(1), here.as_ref()).days.remove(0);
    let made = Made { snapshot: &snapshot, here: here.as_ref(), now, items: &items, todos_on, lunar_on, holidays, lang, today };
    let rows = made.rows(&shown, day);
    let holiday = day_noted(day, false, holidays, lang);
    if rows.is_empty() && holiday.is_empty() {
        return None;
    }
    let count = match (rows.len(), lang) {
        (0, _) => String::new(),
        (n, Lang::Zh) => format!("{n} 项"),
        (1, Lang::En) => "1 event".to_string(),
        (n, Lang::En) => format!("{n} events"),
    };
    let said = [day_noted(day, lunar_on, holidays, lang), count].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
    let card = DayCard { title: day_said(day, today, lang), said, rows };
    Some(Lane { id: "calendar".into(), blocks: vec![Block::DayCard(card)], ink: scene.theme.ink("calendar") })
}

impl DayCard {
    /// How far its rows scroll.
    pub fn most(&self) -> f32 {
        self.rows.len().saturating_sub(DAY_CARD_ROWS) as f32 * DAY_ITEM
    }

    /// Its head, and its rows with the room over them where it has any (a holiday that holds nothing: its head alone,
    /// with no more room under it than over it).
    pub fn height(&self) -> f32 {
        if self.rows.is_empty() { DAY_CARD_HEAD } else { DAY_HEAD_ROOM + self.rows.len().min(DAY_CARD_ROWS) as f32 * DAY_ITEM }
    }

    /// Its head: the day, bold, what is noted of it after; under it its rows, a line each (when it starts, its colour's
    /// bar, its title: where it is, and when it ends, are in the day's list, chosen), scrolled as the card's list is (see `List::DayCard`), a bar beside them where they scroll.
    pub fn paint(&self, frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32)) {
        let theme = scene.theme;
        let small = theme.small;
        let bold = Font { weight: 600.0, ..theme.body };
        let head = frame.line_in(bold, y, DAY_CARD_HEAD);
        frame.text(&self.title, bold, theme.text, left, head, width, Align::Start);
        let after = left + frame.measure(&self.title, bold) + 8.0;
        frame.text(&fitted(frame, &self.said, small, (left + width - after).max(0.0)), small, theme.text2, after, frame.line_in(small, y, DAY_CARD_HEAD), (left + width - after).max(0.0) + 1.0, Align::Start);
        let top = y + DAY_HEAD_ROOM;
        let room = self.rows.len().min(DAY_CARD_ROWS) as f32 * DAY_ITEM;
        let most = self.most();
        let scroll = scene.scrolls.at(List::DayCard).clamp(0.0, most);
        let strong = Font { weight: 600.0, ..small };
        // (The times' column as wide as the widest of them, "All day" among them, and no narrower than a time.)
        let times = self.rows.iter().map(|row| frame.measure(&row.time.0, strong)).fold(DAY_TIME, f32::max) + 8.0;
        frame.clip(left - 2.0, top, width + 4.0, room);
        for (n, row) in self.rows.iter().enumerate() {
            let at = top + n as f32 * DAY_ITEM - scroll;
            if at + DAY_ITEM <= top || at >= top + room {
                continue;
            }
            let fade = if row.past { 0.5 } else { 1.0 };
            let middle = at + DAY_ITEM / 2.0;
            frame.text(&row.time.0, strong, theme.text.alpha(fade), left, frame.line_top(strong, middle), times, Align::Start);
            let bar = left + times;
            match row.of {
                RowOf::Event { .. } => frame.fill_rounded(Color::hex(row.colour, fade), bar, middle - 8.0, BAR, 16.0, BAR / 2.0),
                RowOf::Todo { .. } => frame.icon(Icon::SquareCheck, Point { x: bar + 1.5, y: middle }, 12.0, theme.text2.alpha(fade)),
            }
            let words = bar + BAR + 10.0;
            let wide = (left + width - words).max(0.0);
            frame.text(&fitted(frame, &row.title, small, wide), small, theme.text.alpha(fade), words, frame.line_top(small, middle), wide + 1.0, Align::Start);
        }
        frame.unclip();
        scroll_bar(frame, theme, List::DayCard, (left, top, width, room), scroll, most, &mut Vec::new());
    }
}

/// The time's column on a day's card at the least, before the room after it.
const DAY_TIME: f32 = 34.0;

/// The row keyed `key` as the lane last made it, for a press on it to be answered (see `ui::calendar`).
/// The key of the row titled `title` as the lane last made it (a test's).
#[cfg(test)]
pub fn titled(title: &str) -> Option<u64> {
    DRAWN.with_borrow(|rows| rows.iter().find(|row| row.title == title).map(|row| row.key))
}

pub fn drawn(key: u64) -> Option<EventRow> {
    DRAWN.with_borrow(|rows| rows.iter().find(|row| row.key == key).cloned())
}

/// How tall the lane's block is: the month's weekdays and cells, the day's line and its list's room (small: one row).
pub(super) fn height(lane: &CalendarLane) -> f32 {
    if !lane.full {
        return SHELF_GAP + ROW;
    }
    let weeks = lane.cells.len() / 7;
    WEEKDAYS + weeks as f32 * lane.cell as f32 + DAY_HEAD + LIST_ROWS as f32 * ROW
}

/// How tall the day's list is laid out (what of it gives way, as a widget is sized down), none in a small lane.
pub(super) fn list_tall(lane: &CalendarLane) -> Option<f32> {
    lane.full.then_some(LIST_ROWS as f32 * ROW)
}

/// Whether its day's list shows more given more room: where it holds more than it was laid out for.
pub(super) fn list_grows(lane: &CalendarLane) -> bool {
    lane.full && lane.rows.len() > LIST_ROWS
}

/// `text` in the middle of the room `width` across from `x`.
#[allow(clippy::too_many_arguments)]
fn centred(frame: &dyn Canvas, text: &str, font: Font, color: Color, x: f32, y: f32, width: f32) {
    let wide = frame.measure(text, font);
    frame.text(text, font, color, x + (width - wide) / 2.0, y, wide + 1.0, Align::Start);
}

/// The title of month `month` of `year` in `lang`: "2026年12月", "December 2026".
fn month_title(year: i32, month: u32, lang: Lang) -> String {
    match lang {
        Lang::Zh => format!("{year}年{month}月"),
        Lang::En => format!("{} {year}", MONTHS_EN[month as usize - 1]),
    }
}

/// How wide the widest of the months' titles is in `font` and `lang` (see `made`): the longest month's name, every
/// figure as wide as the widest.
fn widest_title(frame: &dyn Canvas, font: Font, lang: Lang) -> f32 {
    let wide = |text: &str| frame.measure(text, font);
    let figure = ('0'..='9').map(String::from).max_by(|a, b| wide(a).total_cmp(&wide(b))).unwrap_or_default();
    let year = figure.repeat(4);
    match lang {
        Lang::Zh => wide(&format!("{year}年{}月", figure.repeat(2))),
        Lang::En => MONTHS_EN.iter().map(|month| wide(&format!("{month} {year}"))).fold(0.0, f32::max),
    }
}

/// The calendar's head: the month shown, the buttons that turn it (and back to this month, where another is shown),
/// the mark of a calendar not read, and the plus.
pub(super) fn paint_head(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), title: &str, lane: Option<&CalendarLane>, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let row = y + (HEAD - theme.title.size) / 2.0 - 1.0;
    frame.text(title, theme.title, theme.text, left, row, width, Align::Start);
    let button = y + (HEAD - MEDIA_ROW) / 2.0;
    if lane.is_some_and(|lane| lane.full) {
        // (Where they are whatever month shows: after the widest of its titles.)
        let mut x = left + widest_title(frame, theme.title, scene.lang) + 8.0;
        pressed(frame, scene, hits, Hit::Calendar(CalendarHit::Before), Icon::ChevronLeft, x, button, false);
        x += MEDIA_ROW;
        pressed(frame, scene, hits, Hit::Calendar(CalendarHit::After), Icon::ChevronRight, x, button, false);
        x += MEDIA_ROW + 6.0;
        if let Some(lane) = lane.filter(|lane| lane.month != (lane.today.year, lane.today.month)) {
            let says = if scene.lang == Lang::Zh { format!("回到 {} 月", lane.today.month) } else { "Today".to_string() };
            let small = theme.small;
            let wide = frame.measure(&says, small) + 16.0;
            let hit = Hit::Calendar(CalendarHit::Back);
            let lit = scene.lit(hit);
            frame.zoomed(x + wide / 2.0, button + MEDIA_ROW / 2.0, scene.pressed(hit), &mut || {
                frame.fill_rounded(theme.track.mix(theme.hover, lit), x, button + 2.0, wide, MEDIA_ROW - 4.0, (MEDIA_ROW - 4.0) / 2.0);
                frame.text(&says, small, theme.text, x + 8.0, frame.line_in(small, button, MEDIA_ROW), wide, Align::Start);
            });
            hits.push((x, button, wide, MEDIA_ROW, hit));
        }
    }
    // (The plus where the day chosen shows, lit while its form is up.)
    let mut right = left + width - MEDIA_ROW;
    if lane.is_none_or(|lane| lane.full) {
        pressed(frame, scene, hits, Hit::Calendar(CalendarHit::Add), Icon::Add, right, button, lane.is_some_and(|lane| lane.form.is_some()));
    }
    if lane.is_some_and(|lane| lane.problem) {
        right -= MEDIA_ROW;
        let hit = Hit::Calendar(CalendarHit::Problem);
        frame.icon(Icon::Calendar, Point { x: right + MEDIA_ROW / 2.0, y: button + MEDIA_ROW / 2.0 }, 15.0, theme.text2);
        frame.fill_circle(theme.signal, Point { x: right + MEDIA_ROW / 2.0 + 6.0, y: button + MEDIA_ROW / 2.0 - 6.0 }, 3.5);
        hits.push((right, button, MEDIA_ROW, MEDIA_ROW, hit));
    }
}

/// What the join button is drawn by: the theme, the language, and how lit and how pressed a thing is (see `Scene::lit`).
type JoinLooks<'a> = (&'a Theme, Lang, &'a dyn Fn(Hit) -> f32, &'a dyn Fn(Hit) -> f32);

/// The join button of the meeting of the event `key`, its right edge at `right`, centred on `middle`, in the list's own
/// tones (a solid accent pill stood out of the rows round it): the accent's ink on a tint of it where it begins `soon`
/// or has begun, else grey on the grey a button under the pointer has. Where its left edge is.
fn paint_join(frame: &dyn Canvas, (theme, lang, lit, pressed): JoinLooks, (right, middle): (f32, f32), key: u64, soon: bool, hits: &mut Vec<HitBox>) -> f32 {
    let says = lang.pick("加入", "Join");
    let font = Font { weight: 600.0, ..theme.small };
    let (wide, tall) = (frame.measure(says, font) + 38.0, 26.0);
    let at = right - wide;
    let hit = Hit::Calendar(CalendarHit::Join(key));
    let lit = lit(hit);
    let (fill, ink) = if soon {
        tinted(theme, lit)
    } else {
        (theme.text.alpha(0.06 + 0.06 * lit), theme.text2)
    };
    frame.zoomed(at + wide / 2.0, middle, pressed(hit), &mut || {
        frame.fill_rounded(fill, at, middle - tall / 2.0, wide, tall, tall / 2.0);
        frame.icon(Icon::Video, Point { x: at + 16.0, y: middle }, 14.0, ink);
        frame.text(says, font, ink, at + 28.0, frame.line_top(font, middle), wide - 28.0, Align::Start);
    });
    hits.push((at, middle - tall / 2.0, wide, tall, hit));
    at
}

/// A join button's ground and ink in the accent, `lit` under the pointer: the accent's ink on a tint of it, as the
/// rows and the cards round it are (a solid accent ground stood out of them, its words dark on it).
pub(crate) fn tinted(theme: &Theme, lit: f32) -> (Color, Color) {
    let accent = accent(theme);
    (accent.alpha(0.14 + 0.10 * lit), accent)
}

/// The colour that marks what is chosen and today's number: Glance's accent.
pub(crate) fn accent(theme: &Theme) -> Color {
    super::todo::soon(theme)
}

/// The month and the day chosen, from (`left`, `y`), `width` across, in room `tall` high.
pub(super) fn paint(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), lane: &CalendarLane, tall: f32, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let mut top = y;
    if !lane.full {
        top += SHELF_GAP;
        match lane.rows.first() {
            Some(row) => paint_row(frame, scene, (left, top, width), row, hits),
            None => frame.text(scene.lang.pick("今天没有日程", "Nothing today"), theme.small, theme.text3, left, frame.line_in(theme.small, top, ROW), width, Align::Start),
        }
        return;
    }
    top = paint_grid(frame, scene, (left, top, width), lane, hits);
    // The day chosen, its line over its rows: another just chosen, slid in from its side, joined to the one it takes
    // the place of (see `DAYS`).
    let room = (tall - (top - y)).max(0.0);
    let page = width + PAGE_GAP;
    let sliding = !lane.days.is_empty() || lane.day_at != Some(IN_PLACE);
    if sliding {
        // (Wide enough for the list's scroll bar.)
        frame.clip(left - 4.0, top, width + 12.0, room);
    }
    for other in &lane.days {
        let (off, opacity) = (f32::from_bits(other.off), f32::from_bits(other.opacity));
        faded(frame, opacity, || paint_day(frame, scene, (left + off * page, top, width, room), (&other.said, &other.rows), None, &mut Vec::new()));
    }
    if let Some((off, opacity)) = lane.day_at.map(|(off, opacity)| (f32::from_bits(off), f32::from_bits(opacity))) {
        faded(frame, opacity, || paint_day(frame, scene, (left + off * page, top, width, room), (&lane.day_said, &lane.rows), Some(lane), hits));
    }
    if sliding {
        frame.unclip();
    }
}

/// A day's line over its rows, from (`left`, `top`), `width` across, in room `tall` high: the day chosen's where `own`
/// is the lane (its add form under its line, its rows scrolled, the line that puts back an event just taken away at
/// their foot).
fn paint_day(frame: &dyn Canvas, scene: &Scene, (left, y, width, tall): (f32, f32, f32, f32), (said, rows): (&(String, String), &[EventRow]), own: Option<&CalendarLane>, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let small = theme.small;
    let bold = Font { weight: 600.0, ..small };
    let said_x = left + 4.0;
    let mut top = y;
    frame.text(&said.0, bold, theme.text, said_x, frame.line_in(bold, top, DAY_HEAD), width, Align::Start);
    if !said.1.is_empty() {
        let after = said_x + frame.measure(&said.0, bold) + 8.0;
        frame.text(&said.1, small, theme.text2, after, frame.line_in(small, top, DAY_HEAD), width, Align::Start);
    }
    top += DAY_HEAD;
    // The form to add, under the day's line: what of the list there is room for after it.
    if own.is_some() {
        let form = own.and_then(|lane| lane.form.as_ref());
        let (opened, form_room) = form_opened(scene, form);
        paint_form_opening(frame, scene, (left - 4.0, top, width + 8.0), form, opened, hits);
        top += form_room;
    }
    let room = (tall - (top - y)).max(0.0);
    // (The last row's room the line that puts back the event just taken away, while it shows, coming and going: see
    // `undo_said`.)
    let undo_on = if own.is_some() { scene.on(Hit::Calendar(CalendarHit::Undo), own.is_some_and(|lane| lane.undo.is_some())) } else { 0.0 };
    let undo = if undo_on > 0.0 { undo_said(own.and_then(|lane| lane.undo.as_ref())) } else { None };
    let list = if undo.is_some() { ((room / ROW).floor() - 1.0).max(1.0) * ROW } else { room };
    frame.clip(left - 4.0, top, width + 8.0, room);
    // (That there are none, coming in as the last goes and going as the first comes.)
    let clearest = match own {
        Some(lane) => lane.rows_at.iter().map(|(_, clear)| *clear).chain(lane.rows_going.iter().map(|(.., clear)| *clear)).map(f32::from_bits).fold(0.0, f32::max),
        None if rows.is_empty() => 0.0,
        None => 1.0,
    };
    if clearest < 1.0 {
        faded(frame, 1.0 - clearest, || frame.text(scene.lang.pick("没有日程", "No events"), small, theme.text3, left + 4.0, frame.line_in(small, top, ROW), width, Align::Start));
    }
    // The rows, scrolled where they are more than their room holds (each taking presses only where it shows).
    let most = (rows.len() as f32 * ROW - list).max(0.0);
    let scroll = if own.is_some() { scene.scrolls.at(List::Events).clamp(0.0, most) } else { 0.0 };
    let seen = (left - 4.0, top, width + 8.0, list);
    frame.clip(seen.0, seen.1, seen.2, seen.3);
    // (The day chosen's rows where they are drawn as rows come and go, those taken away fading where they were and
    // pressed nowhere: see `rows_placed`. Another day's in their places.)
    let placed = |at: usize| own.and_then(|lane| lane.rows_at.get(at)).map_or((at as f32, 1.0), |(place, clear)| (f32::from_bits(*place), f32::from_bits(*clear)));
    let going = own.map_or(&[][..], |lane| &lane.rows_going[..]).iter().map(|(row, place, clear)| (row, f32::from_bits(*place), f32::from_bits(*clear), false));
    for (row, place, clear, listed) in rows.iter().enumerate().map(|(at, row)| (row, placed(at).0, placed(at).1, true)).chain(going) {
        let row_top = top + place * ROW - scroll;
        if row_top + ROW <= top || row_top >= top + list || clear <= 0.0 {
            continue;
        }
        let mut drawn = Vec::new();
        faded(frame, clear, || paint_row(frame, scene, (left, row_top, width), row, &mut drawn));
        if listed {
            hits.extend(drawn.into_iter().filter_map(|hit| shown_in(hit, seen)));
        }
    }
    frame.unclip();
    // (After its rows: a press finds a row before the list they are on.)
    if most > 0.0 && own.is_some() {
        hits.push((left, top, width, list, Hit::List(List::Events, most.to_bits())));
    }
    if let Some(title) = &undo {
        frame.fade(undo_on);
        paint_undo(frame, scene, (left, (top + list).min(y + tall - ROW), width), title, hits);
        frame.unfade();
    }
    frame.unclip();
    if own.is_some() {
        scroll_bar(frame, theme, List::Events, (left, top, width, list), scroll, most, hits);
    }
}

/// The month's weekdays and cells from `top` down, `width` across: where they end. Another month just turned to slides
/// in from its side, joined to the one it takes the place of, the cells taking presses where they rest (see `MONTHS`).
fn paint_grid(frame: &dyn Canvas, scene: &Scene, (left, mut top, width): (f32, f32, f32), lane: &CalendarLane, hits: &mut Vec<HitBox>) -> f32 {
    let theme = scene.theme;
    let column = width / 7.0;
    let small = theme.small;
    for (n, name) in lane.weekdays.iter().enumerate() {
        centred(frame, name, small, theme.text3, left + n as f32 * column, frame.line_in(small, top, WEEKDAYS), column);
    }
    top += WEEKDAYS;
    if lane.moving != 0 {
        GLIDING.with(|gliding| gliding.set(true));
    }
    let cell_tall = lane.cell as f32;
    let grid_tall = f32::from_bits(lane.weeks) * cell_tall;
    let page = width + PAGE_GAP;
    let sliding = !lane.months.is_empty() || lane.month_at != Some(IN_PLACE);
    if sliding {
        frame.clip(left, top, width, grid_tall);
    }
    for other in &lane.months {
        let (off, opacity) = (f32::from_bits(other.off), f32::from_bits(other.opacity));
        faded(frame, opacity, || paint_month(frame, scene, (left + off * page, top, width), lane, (&other.cells, other.chosen), (false, false)));
    }
    if let Some((off, opacity)) = lane.month_at.map(|(off, opacity)| (f32::from_bits(off), f32::from_bits(opacity))) {
        faded(frame, opacity, || paint_month(frame, scene, (left + off * page, top, width), lane, (&lane.cells, lane.chosen), (true, !sliding)));
    }
    if sliding {
        frame.unclip();
    }
    for (n, cell) in lane.cells.iter().enumerate() {
        hits.push((left + (n % 7) as f32 * column, top + (n / 7) as f32 * cell_tall, column, cell_tall, Hit::Calendar(CalendarHit::Day(cell.day.number()))));
    }
    top + grid_tall
}

/// A month's cells `cells`, the day `chosen` in its box, from (`left`, `top`), `width` across: the month shown's where
/// `own` (its box gliding from the day chosen before: see `choosing`), its days lit under the pointer where `lighting`
/// (in place).
fn paint_month(frame: &dyn Canvas, scene: &Scene, (left, top, width): (f32, f32, f32), lane: &CalendarLane, (cells, chosen): (&[MonthCell], Day), (own, lighting): (bool, bool)) {
    let theme = scene.theme;
    let column = width / 7.0;
    let small = theme.small;
    let cell_tall = lane.cell as f32;
    let number = Font { weight: 600.0, ..theme.body };
    let tiny = Font { size: (small.size - 2.0).max(9.0), ..small };
    let tiny_bold = Font { weight: 700.0, ..tiny };
    let (mark, _) = super::todo::mark(theme);
    let now = Instant::now();
    let round = theme.control_radius.min(10.0);
    let inset = CELL_INSET;
    let box_of = |n: usize| (left + (n % 7) as f32 * column + inset, top + (n / 7) as f32 * cell_tall + inset);
    // The box of the day chosen: gliding from where it was drawn (on its way still from one chosen before: from there),
    // just after another was. (Where, in cells, as any size of the lane draws it.)
    let to = cells.iter().position(|cell| cell.day == chosen);
    let gliding = lane.glide.filter(|_| own).and_then(|(since, from)| Some((since, cells.iter().position(|cell| cell.day == from)?)));
    let in_cells = |(x, y): (f32, f32)| ((x - left - inset) / column, (y - top - inset) / cell_tall);
    let of_cells = |(across, down): (f32, f32)| (left + inset + across * column, top + inset + down * cell_tall);
    if let Some(to) = to {
        let ((bx, by), along) = match gliding {
            Some((since, from)) => {
                let start = match BOX_GLIDE.get() {
                    Some((began, start)) if began == since => start,
                    _ => {
                        let start = BOX_DRAWN.get().unwrap_or_else(|| in_cells(box_of(from)));
                        BOX_GLIDE.set(Some((since, start)));
                        start
                    }
                };
                let along = eased(now.saturating_duration_since(since).as_secs_f32() / DAY_SWITCH.as_secs_f32());
                let ((fx, fy), (tx, ty)) = (of_cells(start), box_of(to));
                ((fx + (tx - fx) * along, fy + (ty - fy) * along), along)
            }
            None => (box_of(to), 1.0),
        };
        if own {
            BOX_DRAWN.set(Some(in_cells((bx, by))));
        }
        if along < 1.0 {
            GLIDING.with(|gliding| gliding.set(true));
        }
        let (bw, bh) = (column - 2.0 * inset, cell_tall - 2.0 * inset);
        frame.fill_rounded(mark.alpha(if theme.dark { 0.22 } else { 0.16 }), bx, by, bw, bh, round);
        frame.stroke_rounded(Fill::Solid(mark.alpha(0.35)), bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, round, 1.0);
    } else if own {
        // (None drawn: a glide after starts from the day it leaves.)
        BOX_DRAWN.set(None);
    }
    for (n, cell) in cells.iter().enumerate() {
        let (x, cy) = (left + (n % 7) as f32 * column, top + (n / 7) as f32 * cell_tall);
        let hit = Hit::Calendar(CalendarHit::Day(cell.day.number()));
        let chosen = cell.day == chosen;
        // (The box of the day lit as far in from the cell's top and bottom as from its sides: those of two days one over
        // the other apart as those side by side are. Fading in as the pointer comes onto it, and out as it leaves.)
        let lit = if !chosen && lighting { scene.lit(hit) } else { 0.0 };
        if lit > 0.0 {
            frame.fill_rounded(theme.hover.alpha(lit), x + inset, cy + inset, column - 2.0 * inset, cell_tall - 2.0 * inset, round);
        }
        let today = cell.day == lane.today;
        let fade = if cell.inside { 1.0 } else { 0.4 };
        let ink = if today && !chosen { accent(theme) } else { theme.text };
        centred(frame, &cell.day.day.to_string(), number, ink.alpha(fade), x, cy + 5.0, column);
        if let Some((lunar, strong)) = &cell.lunar {
            let font = if *strong { tiny_bold } else { tiny };
            let ink = if *strong { theme.text } else { theme.text2 };
            centred(frame, &fitted(frame, lunar, font, column - 4.0), font, ink.alpha(fade), x, cy + 9.0 + number.size, column);
        }
        if let Some(holiday) = cell.mark {
            // Solid, so that it reads the same on the chosen day's tint as off it, and within the chosen day's box (its
            // top clear of the box's edge): a round one round one character, else as wide as its word.
            let (says, ground) = match holiday {
                Holiday::Off => (scene.lang.pick("休", "Off"), Color::hex(0xE5484D, 1.0)),
                Holiday::Work => (scene.lang.pick("班", "Work"), Color::hex(0x8A8F98, 1.0)),
            };
            let badge = Font { size: 9.0, weight: 600.0, ..small };
            let tall = BADGE;
            let wide = if says.chars().count() == 1 { tall } else { frame.measure(says, badge) + 8.0 };
            // (At the box's right, 2 in from its edge, never over the number.)
            let after_number = x + column / 2.0 + frame.measure(&cell.day.day.to_string(), number) / 2.0 + 1.0;
            let (bx, by) = ((x + column - inset - 2.0 - wide).max(after_number), cy + 3.0);
            frame.fill_rounded(ground.alpha(fade), bx, by, wide, tall, tall / 2.0);
            centred(frame, says, badge, Color::hex(0xFFFFFF, fade), bx, frame.line_in(badge, by, tall), wide);
        }
        // The dots: its first events' colours (a to-do's in the text's), side by side under its words.
        // (4 across, 4 apart: smaller, closer, a light colour faded to the ground under them.)
        let gap = 8.0;
        let first = x + column / 2.0 - (cell.dots.len().saturating_sub(1)) as f32 * gap / 2.0;
        for (at, colour) in cell.dots.iter().enumerate() {
            let ink = if *colour == 0 { theme.text2 } else { Color::hex(*colour, 1.0) };
            // (Inside the box of the day chosen or lit, clear of its edge.)
            frame.fill_circle(ink.alpha(fade), Point { x: first + at as f32 * gap, y: cy + cell_tall - CELL_INSET - 6.0 }, 2.0);
        }
    }
}

/// How tall (and, round one character, how wide) a day's holiday mark is.
const BADGE: f32 = 15.0;

/// The line that puts back an event as it was before `what` was done to it: "已删除「…」" and its button.
fn paint_undo(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), what: &Undone, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let small = theme.small;
    let (x, top, w, h) = (left - 4.0, y + 4.0, width + 8.0, ROW - 8.0);
    frame.fill_rounded(theme.track, x, top, w, h, theme.control_radius.min(12.0));
    let label = scene.lang.pick("撤销", "Undo");
    let button_w = frame.measure(label, small) + 24.0;
    let (bx, by, bh) = (x + w - button_w - 5.0, top + 5.0, h - 10.0);
    let hit = Hit::Calendar(CalendarHit::Undo);
    frame.zoomed(bx + button_w / 2.0, by + bh / 2.0, scene.pressed(hit), &mut || {
        frame.fill_rounded(theme.track.mix(theme.hover, scene.lit(hit)), bx, by, button_w, bh, theme.plate_round(bh));
        centred(frame, label, small, theme.text, bx, frame.line_in(small, by, bh), button_w);
    });
    hits.push((bx, by, button_w, bh, hit));
    let room = bx - x - 22.0;
    let quoted = |title: &str| if scene.lang == Lang::Zh { format!("已删除「{title}」") } else { format!("Deleted “{title}”") };
    let said = match what {
        Undone::Once => scene.lang.pick("已改为不重复", "No longer repeats").to_string(),
        Undone::Repeats(lost) => {
            let said = match (scene.lang, lost) {
                (Lang::Zh, _) => format!("已更改重复，{lost} 次单独改过的日程已移除"),
                (Lang::En, 1) => "Repeat changed, 1 edited event removed".to_string(),
                (Lang::En, _) => format!("Repeat changed, {lost} edited events removed"),
            };
            fitted(frame, &said, small, room).into_owned()
        }
        // (A long title cut, the words round it kept.)
        Undone::Deleted(title) => {
            let mut said = quoted(title);
            if frame.measure(&said, small) > room {
                let mut cut: Vec<char> = title.chars().collect();
                while !cut.is_empty() && frame.measure(&quoted(&format!("{}…", cut.iter().collect::<String>())), small) > room {
                    cut.pop();
                }
                said = quoted(&format!("{}…", cut.iter().collect::<String>()));
            }
            said
        }
    };
    frame.text(&said, small, theme.text, x + 14.0, frame.line_in(small, top, h), room, Align::Start);
}

/// The form to add at (`x`, `y`), `width` across (see `Form`): on a field's ground (ringed while it is written in),
/// its segments (an event, a to-do: the thumb sliding to the one chosen) and its words (what to write where none are,
/// the caret and what is chosen where it is written in) on its first row. Its time's chip, how an event
/// repeats in it (popping as either changes), and an event's calendar's on its second.
fn paint_form(frame: &dyn Canvas, scene: &Scene, (x, y, width): (f32, f32, f32), form: &Form, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let now = Instant::now();
    let tall = FORM - FORM_TOP - FORM_BOTTOM;
    let round = theme.control_radius.min(14.0);
    let ring = scene.on(Hit::Calendar(CalendarHit::Field), form.writing);
    let lit = scene.lit(Hit::Calendar(CalendarHit::Field)) * (1.0 - ring);
    crate::ui::view::paint_ground(frame, theme, (x, y, width, tall), round, lit, ring);
    let small = theme.small;
    // The segments, on their track: as wide as their words, the thumb under the one chosen.
    let row = y + FORM_PAD;
    let inner = x + FORM_PAD;
    let says = [(true, scene.lang.pick("日程", "Event")), (false, scene.lang.pick("待办", "To-do"))];
    let pad = 2.0;
    let line = FORM_ROW - 2.0 * pad;
    let wide: Vec<f32> = says.iter().map(|(_, words)| frame.measure(words, small) + 20.0).collect();
    let track = pad * 2.0 + wide.iter().sum::<f32>();
    frame.fill_rounded(theme.track, inner, row, track, FORM_ROW, crate::ui::plate::track_round(theme, line, pad));
    let span = |i: usize| (inner + pad + wide[..i].iter().sum::<f32>(), wide[i]);
    let chosen = usize::from(!form.event);
    // (Where its thumb is, 0 on what adds an event, 1 on what adds a to-do: see `add::Adding::thumb`.)
    let (event_x, event_w) = span(0);
    let (todo_x, todo_w) = span(1);
    let at = f32::from_bits(form.thumb);
    let (thumb_x, thumb_w) = (event_x + (todo_x - event_x) * at, event_w + (todo_w - event_w) * at);
    crate::ui::pick::thumb(frame, theme, (thumb_x, row + pad, thumb_w, line), theme.plate_round(line), 0.0);
    for (i, (event, words)) in says.iter().enumerate() {
        let (bx, bw) = span(i);
        let hit = Hit::Calendar(CalendarHit::Kind(*event));
        let lit = if i != chosen { scene.lit(hit) } else { 0.0 };
        if lit > 0.0 {
            frame.fill_rounded(theme.hover.alpha(lit), bx, row + pad, bw, line, theme.plate_round(line));
        }
        let ink = if i == chosen { theme.text } else { theme.text2.mix(theme.text, lit) };
        frame.zoomed(bx + bw / 2.0, row + FORM_ROW / 2.0, scene.pressed(hit), &mut || centred(frame, words, small, ink, bx, frame.line_in(small, row, FORM_ROW), bw));
        hits.push((bx, row, bw, FORM_ROW, hit));
    }
    // Its words, after the segments, scrolled so that the caret shows.
    let words_left = inner + track + 10.0;
    let room = (x + width - FORM_PAD - words_left).max(0.0);
    let font = theme.body;
    let middle = row + FORM_ROW / 2.0;
    let line_y = frame.line_top(font, middle);
    let (caret_top, caret_tall) = (middle - font.size * 0.65, font.size * 1.3);
    // (What is an event's alone goes with the thumb to a to-do, what is said of the one before that of the other comes.)
    let of_event = 1.0 - at;
    let (event_words, todo_words) = ((1.0 - 2.0 * at).clamp(0.0, 1.0), (2.0 * at - 1.0).clamp(0.0, 1.0));
    if form.text.is_empty() {
        for (says, clear) in [(scene.lang.pick("添加日程，回车保存", "Add an event, Enter to save"), event_words), (scene.lang.pick("添加待办，回车保存", "Add a to-do, Enter to save"), todo_words)] {
            if clear > 0.0 {
                faded(frame, clear, || frame.text(&fitted(frame, says, font, room), font, theme.text3, words_left, line_y, room + 1.0, Align::Start));
            }
        }
    }
    let text = String::from_utf16_lossy(&form.text);
    let before = |at: usize| frame.measure(&String::from_utf16_lossy(&form.text[..at.min(form.text.len())]), font);
    let caret_x = before(form.caret);
    let shift = (caret_x - room + 2.0).max(0.0);
    frame.clip(words_left, row, room, FORM_ROW);
    if form.caret != form.anchor {
        let (mark, _) = super::todo::mark(theme);
        let (from, to) = (before(form.caret.min(form.anchor)), before(form.caret.max(form.anchor)));
        frame.fill(mark.alpha(0.3), words_left + from - shift, caret_top, to - from, caret_tall);
    }
    frame.text(&text, font, theme.text, words_left - shift, line_y, room + shift + 200.0, Align::Start);
    if form.writing && form.caret_on {
        frame.fill(theme.text, words_left + caret_x - shift, caret_top, 1.2, caret_tall);
    }
    frame.unclip();
    if form.writing {
        super::todo::caret_drawn((caret_x - shift, caret_top - row, caret_tall, font.size));
    }
    if !form.text.is_empty() {
        super::todo::words_drawn(Hit::Calendar(CalendarHit::Field), -shift);
    }
    // The chips: when it is, and after it an event's calendar.
    let chips = row + FORM_ROW + FORM_GAP;
    let line = |middle: f32| frame.line_top(small, middle);
    let middle = chips + CHIP / 2.0;
    // (Swelling a little as it changes, and back.)
    let since = form.timed.max(form.repeated);
    let swell = since.filter(|_| !crate::ui::motion::reduced()).map_or(0.0, |since| (now.saturating_duration_since(since).as_secs_f32() / POP.as_secs_f32()).min(1.0));
    let swell = 1.0 + SWELLS * (std::f32::consts::PI * swell).sin();
    // Its time, and how an event repeats, are one chip, a line between them (each says when it is, each pressed for its
    // own): how it repeats by its mark alone where it does not. The time's words as far as they fit beside the others
    // at their least, then those of how it repeats, the calendar's name giving way to both, down to its colour alone.
    const MARK: f32 = 9.0 + 13.0 + 9.0;
    const COLOUR: f32 = 9.0 + 9.0 + 9.0;
    const CLOCK: f32 = 9.0 + 14.0 + 5.0;
    let all = width - 2.0 * FORM_PAD;
    let calendar_least = if form.calendar.is_some() { 6.0 + COLOUR } else { 0.0 };
    let when_of = |said: &str, others: f32| {
        let words = fitted(frame, said, small, (all - CLOCK - 9.0 - others).max(0.0)).into_owned();
        let wide = CLOCK + frame.measure(&words, small) + 9.0;
        (words, wide)
    };
    let (event_when, event_wide) = when_of(&form.when.0, MARK + calendar_least);
    let (todo_when, todo_wide) = when_of(&form.when.1, 0.0);
    let repeat = form.repeat.as_ref().map(|said| fitted(frame, said, small, (all - event_wide - MARK - 5.0 - calendar_least).max(0.0)));
    let repeat_wide = MARK + repeat.as_ref().map_or(0.0, |said| 5.0 + frame.measure(said, small));
    // (As wide as what is said on it, on its way from the one to the other.)
    let when_wide = event_wide + (todo_wide - event_wide) * at;
    let whole = when_wide + repeat_wide * of_event;
    let round = theme.plate_round(CHIP);
    let when_hit = Hit::Calendar(CalendarHit::When);
    let repeat_hit = Hit::Calendar(CalendarHit::Repeat);
    let scale = scene.pressed(when_hit) * scene.pressed(repeat_hit) * swell;
    frame.zoomed(inner + whole / 2.0, middle, scale, &mut || {
        for (left, wide, hit) in [(inner, when_wide, when_hit), (inner + when_wide, whole - when_wide, repeat_hit)] {
            if wide > 0.0 {
                frame.clip(left, chips, wide, CHIP);
                frame.fill_rounded(theme.track.mix(theme.hover, scene.lit(hit)), inner, chips, whole, CHIP, round);
                frame.unclip();
            }
        }
        frame.icon(Icon::Clock, Point { x: inner + 9.0 + 7.0, y: middle }, 13.0, theme.text2);
        // (Each within its own part, the chip narrower than what it is to say as it grows.)
        frame.clip(inner, chips, (when_wide - 4.0).max(0.0), CHIP);
        for (words, clear) in [(&event_when, event_words), (&todo_when, todo_words)] {
            if clear > 0.0 {
                faded(frame, clear, || frame.text(words, small, theme.text, inner + CLOCK, line(middle), frame.measure(words, small) + 2.0, Align::Start));
            }
        }
        frame.unclip();
        frame.clip(inner, chips, whole, CHIP);
        if of_event > 0.0 {
            faded(frame, of_event, || {
                let left = inner + when_wide;
                frame.fill(theme.text3.alpha(0.5), left, chips + 6.0, 1.0, CHIP - 12.0);
                frame.icon(Icon::Repeat, Point { x: left + 9.0 + 6.5, y: middle }, 13.0, theme.text2);
                if let Some(said) = &repeat {
                    frame.text(said, small, theme.text, left + 9.0 + 13.0 + 5.0, line(middle), repeat_wide, Align::Start);
                }
            });
        }
        frame.unclip();
    });
    hits.push((inner, chips, when_wide, CHIP, when_hit));
    if form.event {
        hits.push((inner + when_wide, chips, whole - when_wide, CHIP, repeat_hit));
    }
    if let Some((colour, name)) = form.calendar.as_ref().filter(|_| of_event > 0.0) {
        let left = inner + whole + 6.0;
        let room = all - event_wide - repeat_wide - 6.0 - COLOUR - 6.0;
        // (A letter and a mark that it was cut are no name.)
        let name = if room >= frame.measure(name, small).min(28.0) { fitted(frame, name, small, room) } else { "".into() };
        let wide = COLOUR + if name.is_empty() { 0.0 } else { 6.0 + frame.measure(&name, small) };
        let hit = Hit::Calendar(CalendarHit::Calendars);
        faded(frame, of_event, || {
            frame.zoomed(left + wide / 2.0, middle, scene.pressed(hit), &mut || {
                frame.fill_rounded(theme.track.mix(theme.hover, scene.lit(hit)), left, chips, wide, CHIP, round);
                // (A calendar's square, as its events' card and the settings mark it.)
                frame.fill_rounded(Color::hex(*colour, 1.0), left + 9.0, middle - 4.5, 9.0, 9.0, 3.0);
                frame.text(&name, small, theme.text, left + 9.0 + 9.0 + 6.0, line(middle), wide, Align::Start);
            });
        });
        if form.event {
            hits.push((left, chips, wide, CHIP, hit));
        }
    }
    if form.moving != 0 {
        GLIDING.with(|gliding| gliding.set(true));
    }
    hits.push((words_left, row, room, FORM_ROW, Hit::Calendar(CalendarHit::Field)));
    hits.push((x, y, width, tall, Hit::Calendar(CalendarHit::Field)));
}

/// A row of the day's list at (`left`, `y`), `width` across: its time, its colour's bar (a to-do's box), its title and
/// what it says under it, its join button where its meeting may be joined now, faded, where it is over.
fn paint_row(frame: &dyn Canvas, scene: &Scene, (left, y, width): (f32, f32, f32), row: &EventRow, hits: &mut Vec<HitBox>) {
    let theme = scene.theme;
    let small = theme.small;
    let fade = if row.past { 0.5 } else { 1.0 };
    let row_hit = match row.of {
        RowOf::Event { .. } => Hit::Calendar(CalendarHit::Event(row.key)),
        RowOf::Todo { n, key, .. } => Hit::Calendar(CalendarHit::Todo(n, key)),
    };
    let lit = scene.lit(row_hit);
    if lit > 0.0 {
        frame.fill_rounded(theme.hover.alpha(lit), left - 4.0, y + 2.0, width + 8.0, ROW - 4.0, theme.control_radius.min(10.0));
    }
    let bold = Font { weight: 600.0, ..small };
    let tiny = Font { size: (small.size - 1.0).max(9.0), ..small };
    let middle = y + ROW / 2.0;
    if row.time.1.is_empty() {
        frame.text(&row.time.0, bold, theme.text2.alpha(fade), left + 4.0, frame.line_top(bold, middle), TIME, Align::Start);
    } else {
        frame.text(&row.time.0, bold, theme.text.alpha(fade), left + 4.0, frame.line_top(bold, middle - 8.0), TIME, Align::Start);
        frame.text(&row.time.1, tiny, theme.text3.alpha(fade), left + 4.0, frame.line_top(tiny, middle + 8.0), TIME, Align::Start);
    }
    let mark_x = left + TIME;
    match row.of {
        RowOf::Event { .. } => frame.fill_rounded(Color::hex(row.colour, fade), mark_x, y + 8.0, BAR, ROW - 16.0, BAR / 2.0),
        RowOf::Todo { n, key, done } => {
            let hit = Hit::Calendar(CalendarHit::Tick(n, key));
            let bx = mark_x - (BOX - BAR) / 2.0;
            super::todo::paint_box(frame, theme, (bx, middle - BOX / 2.0), if done { 1.0 } else { 0.0 }, scene.lit(hit), scene.pressed(hit), fade);
            hits.push((bx - 6.0, y, BOX + 12.0, ROW, hit));
        }
    }
    let words = mark_x + BAR + BAR_GAP;
    let mut right = left + width;
    if let Some(soon) = row.join {
        right = paint_join(frame, (scene.theme, scene.lang, &|hit| scene.lit(hit), &|hit| scene.pressed(hit)), (right, middle), row.key, soon, hits) - 8.0;
    }
    let room = (right - words).max(0.0);
    let title_font = Font { weight: 600.0, ..theme.body };
    let struck = matches!(row.of, RowOf::Todo { done: true, .. });
    let title_ink = if struck { theme.text3 } else { theme.text.alpha(fade) };
    let title = fitted(frame, &row.title, title_font, room);
    let has_under = row.under.is_some();
    let title_middle = if has_under { middle - 8.0 } else { middle };
    frame.text(&title, title_font, title_ink, words, frame.line_top(title_font, title_middle), room + 1.0, Align::Start);
    if struck {
        frame.fill(title_ink, words, title_middle + 0.5, frame.measure(&title, title_font).min(room), 1.2);
    }
    if let Some((icon, says)) = &row.under {
        let under_middle = middle + 9.0;
        frame.icon(*icon, Point { x: words + 6.0, y: under_middle }, 12.0, theme.text3.alpha(fade));
        frame.text(&fitted(frame, says, tiny, room - 16.0), tiny, theme.text2.alpha(fade), words + 16.0, frame.line_top(tiny, under_middle), room - 16.0, Align::Start);
    }
    hits.push((left, y, width, ROW, row_hit));
}

/// The whole lane with `rows` to-dos on the day chosen, as a test lays it out.
#[cfg(test)]
pub(crate) fn lane_of_rows(rows: u32) -> CalendarLane {
    let prefs = Prefs::resolve(&serde_json::Value::Null, &[]).holding(crate::settings::Part::Workbench);
    let Some(Block::Calendar(mut lane)) = calendar_lane(true, &prefs, Lang::En).pop() else { panic!("no calendar") };
    lane.rows = (0..rows)
        .map(|n| EventRow {
            of: RowOf::Todo { n, key: n.into(), done: false },
            key: n.into(),
            time: (String::new(), String::new()),
            title: format!("{n}"),
            under: None,
            colour: 0,
            past: false,
            meeting: None,
            join: None,
            place: None,
            told: None,
            span: (0, 0),
            whole: false,
        })
        .collect();
    *lane
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A meeting's join button, grey and in the accent, at rest and under the pointer, in each skin, light and dark:
    /// `cargo test --features studio --lib -- --ignored join_buttons` writes `target/join-buttons.png`.
    #[test]
    #[ignore = "writes a picture to look at"]
    #[cfg(feature = "studio")]
    fn join_buttons() {
        use crate::ui::theme::{Skin, Theme};
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let rows = [(Skin::Glass, false), (Skin::Glass, true), (Skin::Fluent, false), (Skin::Fluent, true), (Skin::Paper, false), (Skin::Paper, true)];
        let (w, h) = (420.0, 60.0 * rows.len() as f32);
        let pixels = gfx
            .draw_offscreen(((w * 2.0) as u32, (h * 2.0) as u32), 2.0, |frame| {
                for (n, (skin, dark)) in rows.iter().enumerate() {
                    let theme = Theme::new(*skin, *dark);
                    let y = n as f32 * 60.0;
                    let ground = if *skin == Skin::Paper { theme.paper } else if *dark { Color::hex(0x24262A, 1.0) } else { Color::hex(0xF6F7F9, 1.0) };
                    frame.fill(ground, 0.0, y, w, 60.0);
                    let title = Font { weight: 600.0, ..theme.body };
                    frame.text("Group Meeting", title, theme.text, 12.0, frame.line_top(title, y + 30.0), 140.0, Align::Start);
                    let mut right = w - 12.0;
                    for (key, soon, hover) in [(1u64, true, true), (2, true, false), (3, false, true), (4, false, false)] {
                        let lit = move |_: Hit| if hover { 1.0 } else { 0.0 };
                        right = paint_join(frame, (&theme, Lang::Zh, &lit, &|_| 1.0), (right, y + 30.0), key, soon, &mut Vec::new()) - 8.0;
                    }
                }
            })
            .expect("drawn");
        crate::studio::save_png(&std::path::PathBuf::from(format!("{}/target/join-buttons.png", env!("CARGO_MANIFEST_DIR"))), (w * 2.0) as u32, (h * 2.0) as u32, &pixels).unwrap();
    }

    /// A meeting's row has its join button till it ends, in the accent from a while before it begins: one coming later in the day
    /// is joined from its row too, not only from its card.
    #[test]
    fn a_meeting_is_joined_from_its_row_till_it_ends() {
        let text = "BEGIN:VCALENDAR
VERSION:2.0
BEGIN:VEVENT
UID:meet
SUMMARY:Group
DTSTART:20261204T030000Z
DTEND:20261204T043000Z
LOCATION:https://zoom.us/j/123456789
END:VEVENT
BEGIN:VEVENT
UID:talk
SUMMARY:Talk
DTSTART:20261204T050000Z
DTEND:20261204T060000Z
END:VEVENT
END:VCALENDAR
";
        let component = &crate::calendar::ics::read(text.as_bytes()).unwrap()[0];
        let calendar = store::Calendar::of("a", "a", 0x123456, store::Kind::Subscription, false, component, store::State::Ready);
        let snapshot = store::Snapshot { calendars: vec![calendar], generation: 1 };
        // Here +8: the meeting is 11:00 to 12:30, the talk 13:00 to 14:00.
        let here = zone::Changes::fixed(8 * 3600);
        let day = Day::of(2026, 12, 4).unwrap();
        let days = store::project(&snapshot, day, day.plus(1), &here);
        let join = |title: &str, at: (u32, u32)| {
            let shown = days.days[0].iter().find(|shown| shown.occurrence.title == title).unwrap();
            let now = values::wall(day, at.0 as i64 * 3600 + at.1 as i64 * 60) - 8 * 3600;
            event_row(&snapshot, shown, day, &here, now, true).1.join
        };
        assert_eq!(join("Group", (9, 0)), Some(false), "hours before: there, grey");
        assert_eq!(join("Group", (10, 55)), Some(true), "minutes before: in the accent");
        assert_eq!(join("Group", (12, 0)), Some(true), "under way");
        assert_eq!(join("Group", (12, 30)), None, "ended");
        assert_eq!(join("Talk", (9, 0)), None, "no meeting");
        // (The card of an event lights its row as its own: known by the same key.)
        let shown = &days.days[0][0];
        let of = crate::ui::calendar::edit::Of { calendar: "a".into(), uid: shown.occurrence.uid.clone(), slot: shown.occurrence.slot, when: shown.occurrence.when };
        assert_eq!(event_key(&of), event_row(&snapshot, shown, day, &here, 0, true).1.key);
    }

    #[test]
    fn the_day_chosen_is_said_as_near_as_it_is() {
        let today = Day::of(2026, 12, 1).unwrap();
        assert_eq!(day_said(today, today, Lang::Zh), "12月1日 周二 · 今天");
        assert_eq!(day_said(today.plus(1), today, Lang::Zh), "12月2日 周三 · 明天");
        assert_eq!(day_said(today.plus(5), today, Lang::En), "Sun, Dec 6");
    }

    #[test]
    fn a_month_turned_keeps_the_day_where_it_can() {
        choose(Day::of(2027, 1, 31).unwrap());
        turn(1);
        assert_eq!(shown(), ((2027, 2), Day::of(2027, 2, 28).unwrap()));
        turn(-14);
        assert_eq!(shown().0, (2025, 12));
        back();
        assert_eq!(shown().1, Day::today());
    }

    /// The lane's weeks start on Sunday where that is chosen, its heads and its first cell alike. Its switches are
    /// those of the workbench's calendar, as a panel showing the workbench holds them.
    #[test]
    fn the_lane_s_weeks_start_on_the_day_chosen_and_its_switches_are_the_workbench_s() {
        let lane = |prefs: &Prefs| match calendar_lane(true, prefs, Lang::Zh).pop() {
            Some(Block::Calendar(lane)) => lane,
            _ => panic!("no calendar"),
        };
        let mut prefs = Prefs::resolve(&serde_json::Value::Null, &[]).holding(crate::settings::Part::Workbench);
        let monday = lane(&prefs);
        assert_eq!(monday.weekdays[0], "一");
        assert_eq!(monday.cells[0].day.weekday(), 0);
        assert!(monday.cells.iter().any(|cell| cell.lunar.is_some()));
        prefs.calendar.sunday_first = true;
        crate::ui::prefs::set_item_in(&mut prefs.modules, "calendar", "lunar", false);
        // (No country's holidays named under the numbers either: the United States' are by default where this PC's
        // region is there.)
        prefs.calendar.holidays = Some(crate::ui::prefs::Holidays::default());
        let sunday = lane(&prefs);
        assert_eq!(sunday.weekdays, ["日", "一", "二", "三", "四", "五", "六"]);
        assert_eq!(sunday.cells[0].day.weekday(), 6);
        assert!(sunday.cells.iter().all(|cell| cell.lunar.is_none()));
    }

    /// The buttons that turn the month stay where they are whatever month shows: after the widest of the titles,
    /// none of which is wider.
    #[test]
    fn the_month_s_buttons_stay_where_they_are() {
        let frame = crate::ui::view::tests::Nothing;
        let font = crate::ui::theme::Theme::new(crate::ui::theme::Skin::Fluent, false).title;
        for lang in [Lang::Zh, Lang::En] {
            let widest = widest_title(&frame, font, lang);
            for year in [1999, 2026, 2027, 2100] {
                for month in 1..=12 {
                    assert!(frame.measure(&month_title(year, month, lang), font) <= widest, "{year}-{month}");
                }
            }
        }
    }

    /// A month turned to slides in from its side (a later one from the right), joined to the month it takes the place
    /// of, which keeps its day chosen as it goes, and the month shown again is not turned to where it is the one shown.
    /// The lane made meanwhile has both months, the month shown's cells its own.
    #[test]
    fn a_month_turned_to_comes_in_from_its_side() {
        let pages = || MONTHS.with_borrow(|months| months.as_ref().map(|months| months.shown(Instant::now())).unwrap_or_default());
        back();
        MONTHS.set(None);
        let (this, today) = shown();
        turn(1);
        let (next, _) = shown();
        let shown = pages();
        if !crate::ui::motion::reduced() {
            assert_eq!(shown.iter().map(|page| page.key).collect::<Vec<_>>(), [(this, today), shown[1].key]);
            assert_eq!(shown[1].key.0, next);
            assert!(shown[1].off > 0.0 && (shown[1].off - shown[0].off - 1.0).abs() < 1e-4);
            let prefs = Prefs::resolve(&serde_json::Value::Null, &[]).holding(crate::settings::Part::Workbench);
            let Some(Block::Calendar(lane)) = calendar_lane(true, &prefs, Lang::Zh).pop() else { panic!("no calendar") };
            assert_eq!(lane.months.iter().map(|month| month.chosen).collect::<Vec<_>>(), [today]);
            assert!(lane.months[0].cells.iter().any(|cell| cell.day == today));
            assert!(lane.cells.iter().all(|cell| cell.day.month == next.1 || !cell.inside));
            assert_ne!(lane.moving, 0);
        }
        back();
        MONTHS.set(None);
        back();
        assert!(pages().is_empty());
    }

    /// A day's card of a holiday that holds nothing is its head alone, as much room under its words as over them; one
    /// that holds something has its rows under the head, the room between.
    #[test]
    fn a_holiday_s_card_with_nothing_in_it_is_its_head_alone() {
        let empty = DayCard { title: "1月2日 周六".into(), said: "元旦".into(), rows: Vec::new() };
        assert_eq!(empty.height(), DAY_CARD_HEAD);
        assert_eq!(empty.most(), 0.0);
    }

    /// Another day of the month shown chosen: its box glides from the one chosen before, for `DAY_SWITCH`, and the
    /// day's line and rows slide in from its side (a later day from the right), joined to the other's. A day of another
    /// month turns the month, the box going with it, not gliding.
    #[test]
    fn another_day_chosen_glides_to_it() {
        let today = Day::today();
        let day = |n: u32| Day { year: today.year, month: today.month, day: n };
        let days = || DAYS.with_borrow(|days| days.as_ref().map(|days| days.shown(Instant::now()).iter().map(|page| (page.key, page.off)).collect::<Vec<_>>()).unwrap_or_default());
        let animated = !crate::ui::motion::reduced();
        choose(day(10));
        CHOSE.set(None);
        DAYS.set(None);
        choose(day(12));
        let (since, from) = choosing(Instant::now()).unwrap_or((Instant::now(), day(10)));
        assert_eq!(from, day(10));
        assert_eq!(choosing(Instant::now()).is_some(), animated);
        assert!(choosing(since + DAY_SWITCH).is_none());
        if animated {
            let shown = days();
            assert_eq!(shown.iter().map(|(day, _)| *day).collect::<Vec<_>>(), [day(10), day(12)]);
            assert!(shown[1].1 > 0.0);
        }
        choose(day(5));
        assert_eq!(choosing(Instant::now()).map(|(_, from)| from), animated.then_some(day(12)));
        // (Day 5 earlier than those in view: put before them.)
        assert_eq!(DAYS.with_borrow(|days| days.as_ref().and_then(|days| days.row().first().copied())), Some(day(5)));
        CHOSE.set(None);
        MONTHS.set(None);
        choose(day(5).plus(40));
        assert!(choosing(Instant::now()).is_none());
        assert!(MONTHS.with_borrow(|months| months.as_ref().is_some_and(|months| !months.settled(Instant::now()))));
        MONTHS.set(None);
        DAYS.set(None);
        back();
    }

    /// The countries' holidays as chosen: the United States' named under their numbers (before a lunar day, after a
    /// lunar festival or solar term) and beside the date, with the day off in place of one that fell on a weekend;
    /// China's day off named beside the date; a name both say once.
    #[test]
    fn the_holidays_of_the_countries_chosen_are_named() {
        use crate::ui::prefs::Holidays;
        let day = |y, m, d| Day::of(y, m, d).unwrap();
        let both = Holidays { china: true, us: true };
        let us = Holidays { china: false, us: true };
        assert_eq!(under_number(day(2026, 11, 26), true, true, Lang::Zh), Some(("感恩节".into(), true)));
        assert_eq!(under_number(day(2026, 11, 26), false, true, Lang::En), Some(("Thanksgiving".into(), true)));
        assert_eq!(under_number(day(2026, 11, 26), false, false, Lang::Zh), None);
        // 2026-12-22 is the winter solstice: the solar term before none, and no holiday.
        assert_eq!(under_number(day(2026, 12, 22), true, true, Lang::Zh), Some(("冬至".into(), true)));
        assert_eq!(day_noted(day(2026, 7, 3), false, us, Lang::Zh), "独立日补假");
        assert_eq!(day_noted(day(2026, 7, 3), false, us, Lang::En), "Independence Day observed");
        assert_eq!(day_noted(day(2026, 11, 26), false, Holidays::default(), Lang::Zh), "");
        assert_eq!(day_noted(day(2026, 1, 1), false, both, Lang::Zh), "元旦");
        assert_eq!(day_noted(day(2026, 2, 17), false, both, Lang::Zh), "春节");
        assert!(day_noted(day(2026, 12, 25), true, both, Lang::Zh).ends_with(" · 圣诞节"));
    }

    /// The red dot's card says which calendars were not read and why, and that those read before show as they were
    /// (none hidden told of, none read well).
    #[test]
    fn the_red_dot_tells_which_calendars_were_not_read_and_why() {
        let _pretending = crate::pretending();
        let text = "BEGIN:VCALENDAR
END:VCALENDAR
";
        let calendar = |key: &str, colour, state| store::Calendar::of(key, key, colour, store::Kind::Subscription, false, &crate::calendar::ics::read(text.as_bytes()).unwrap()[0], state);
        PROBLEMS.set(0);
        store::pretend(vec![calendar("课程表", 1, store::State::Ready)]);
        assert!(problems_told(Lang::Zh).is_empty());
        let mut hidden = calendar("生日", 3, store::State::Problem("x".into()));
        hidden.shown = false;
        store::pretend(vec![calendar("课程表", 1, store::State::Stale("无法连接到服务器".into())), calendar("假期", 2, store::State::Problem("找不到此日历".into())), hidden]);
        let told: Vec<(Option<u32>, String)> = problems_told(Lang::Zh).into_iter().map(|(_, colour, words)| (colour, words)).collect();
        assert_eq!(told, vec![(Some(1), "课程表 · 无法连接到服务器".into()), (Some(2), "假期 · 找不到此日历".into()), (None, "显示的是上次读取的日程".into())]);
        store::pretend(Vec::new());
    }
}

#[cfg(test)]
mod listing {
    use super::*;

    fn row(key: u64) -> EventRow {
        EventRow { key, title: format!("{key}"), ..lane_of_rows(1).rows.remove(0) }
    }

    /// A day's rows are there at once as it is first listed. One added after makes its room as it comes, "No events"
    /// going, one taken away gives it back, pressed no more. From another day, all at once.
    #[test]
    fn days_listed_come_and_go_row_by_row() {
        let day = Day::of(2026, 12, 25).unwrap();
        let days = |rows: Vec<EventRow>| vec![DayRows { day, said: Default::default(), rows }];
        let start = Instant::now();
        let long = crate::ui::motion::LARGE;
        let (shown, moving) = listed(0, day, days(Vec::new()), start);
        assert!(!moving && shown[0].rows.len() == 1 && shown[0].rows[0].row.is_none() && shown[0].rows[0].way.room() == 1.0);
        let (shown, moving) = listed(0, day, days(vec![row(1)]), start);
        assert!(moving && shown[0].rows.len() == 2);
        let come = shown[0].rows.iter().find(|row| row.row.is_some()).unwrap();
        assert!(come.there && come.way.room() == 0.0 && come.way.shows() == 0.0);
        let (shown, _) = listed(0, day, days(vec![row(1)]), start + long);
        assert!(shown[0].rows.len() == 1 && shown[0].rows[0].way.room() == 1.0, "{shown:?}");
        let (shown, _) = listed(0, day, days(Vec::new()), start + long);
        assert!(shown[0].rows.iter().any(|row| !row.there && row.row.is_some()));
        let (shown, moving) = listed(0, day.plus(1), days(vec![row(2)]), start + long);
        assert!(!moving && shown[0].rows.len() == 1);
    }

    /// The first event of a day already listed with none comes in as the others do.
    #[test]
    fn the_first_of_a_day_comes_in() {
        let day = Day::of(2026, 12, 24).unwrap();
        let start = Instant::now();
        // (Made first: a lane made places the rows of its own day.)
        let added = [row(1)];
        assert!(!rows_placed(day, &[], start).2);
        let (at, _, moving) = rows_placed(day, &added, start);
        assert!(moving && f32::from_bits(at[0].1) < 0.01);
        let (at, _, moving) = rows_placed(day.plus(1), &added, start);
        assert!(!moving && f32::from_bits(at[0].1) == 1.0);
    }
}
