//! The panel as a picture: laid out for a screen, and drawn wherever and at
//! whatever size it is wanted, on screen or in the settings' preview.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, D2D1_LAYER_PARAMETERS1};
use windows_numerics::{Matrix3x2, Vector2};

use super::canvas::Canvas;
use super::forms::{self, Small};
use super::morph::{Part, Recorder};
use super::gfx::{Frame, Layer};
use super::skins;
use super::theme::Skin;
use super::view::{self, HitBox, Lane, Layout, Pass, Rect, Scene};
use crate::settings::Edge;

/// What one drawing of the panel shows.
pub struct Picture<'a> {
    pub scene: &'a Scene<'a>,
    pub lanes: &'a [Lane],
    pub layout: &'a Layout,
    /// The small layout it shows instead of its lanes, if it does, and how
    /// large that is drawn (DIPs).
    pub small: Option<(Small, (f32, f32))>,
    /// The size of its surface (DIPs): as large as what it shows, or (while
    /// it is sized, and settling after) the room it is given, what it shows
    /// at `at` in it.
    pub size: (f32, f32),
    pub at: (f32, f32),
    /// The screen edge it is against; none for a panel moved away from it.
    pub edge: Option<Edge>,
    /// The desktop behind, with the panel's corner at the given point in it,
    /// what tells one desktop from another, and how many of the desktop's
    /// pixels a panel DIP covers (whatever the scale it is drawn at).
    pub backdrop: Option<(&'a ID2D1Bitmap1, Vector2, u64, f32)>,
    pub frost: f32,
    /// Moving (in hand, flung): what the skin puts behind it drawn at half
    /// the resolution, a quarter of the work; blurred, it looks the same.
    pub rough: bool,
}

/// What a drawing of the panel did: where clicks land, if the readings were
/// drawn again, and whether the skin's surface was.
pub struct Drawn {
    pub hits: Option<Vec<HitBox>>,
    /// Where clicks land on what moves with the charts' paper, where it is this frame (see `Hit::Stop`), drawn afresh
    /// every frame as the charts are: kept apart from `hits`, which are only drawn again with the readings.
    pub moving: Vec<HitBox>,
    pub grounded: bool,
}

/// The panel's cached layers: what the skin puts behind the readings, in
/// the parts it has (see `skins::Part`: only the desktop it shows is drawn
/// again as it moves over the desktop), and the readings but for the
/// charts, which alone move between samples.
#[derive(Default)]
pub struct PanelLayers {
    ground: GroundLayers,
    content: Layer,
    /// Its readings coming in as a widget turns to another PC (see `widget::Widget::switch_pc`): how far across they
    /// are still from where they come to (DIPs), and how far they show yet (0 to 1); kept within what it is drawn in.
    /// None at rest.
    pub coming: Option<(f32, f32)>,
    /// What it showed before it turned, kept as it was drawn (and what that is kept by: see `Layer::draw`), going the
    /// way the readings come, as far across as it went (DIPs) and as much of it as shows still (0 to 1): see `going`.
    /// None at rest.
    went: Option<(Layer, u64)>,
    pub going: Option<(f32, f32)>,
}

/// What the skin puts behind something, in the parts it has (see `skins::Part`), each drawn again only as what it
/// shows changes: under the panel's readings, or under what plays drawn on the skin (one piece, as large as all of it).
#[derive(Default)]
pub struct GroundLayers([Layer; 3]);

impl GroundLayers {
    /// Draws `below` with its corner placed by `local`, at `scale` physical pixels a DIP (`rough`, moving: the desktop
    /// at half of that), `digest` telling the desktop behind from another; whether any of it was drawn afresh.
    fn draw(&mut self, frame: &Frame, below: &skins::Ground, digest: Option<u64>, local: Matrix3x2, scale: f32, rough: bool) -> Result<bool> {
        let theme = below.theme;
        let (width, height) = below.size;
        // What every part of it shows: its shape, as the theme has it.
        let mut shape = DefaultHasher::new();
        (theme.skin, theme.dark, below.edge, width.to_bits(), height.to_bits()).hash(&mut shape);
        below.lanes.iter().chain([&below.bar]).for_each(|r| [r.x, r.y, r.w, r.h].map(f32::to_bits).hash(&mut shape));
        let mut grounded = false;
        let margin = theme.margin;
        for (layer, part) in self.0.iter_mut().zip(skins::parts(theme.skin)) {
            // When none of what a part shows changed, the one drawn for
            // an earlier frame serves again: the desktop, and how frosted it
            // is, for the part that shows it; how tinted, for what is over
            // it; under it, nothing more.
            let mut key = shape.clone();
            let scale = match part {
                skins::Part::Desktop if rough => scale / 2.0,
                _ => scale,
            };
            (part, scale.to_bits()).hash(&mut key);
            match part {
                skins::Part::Under => {}
                skins::Part::Desktop => (below.frost.to_bits(), below.backdrop.zip(digest).map(|((_, at, covers), digest)| (digest, at.X.to_bits(), at.Y.to_bits(), covers.to_bits()))).hash(&mut key),
                skins::Part::Over => below.frost.to_bits().hash(&mut key),
            }
            layer.draw(frame, key.finish(), local, (-margin, -margin, width + 2.0 * margin, height + 2.0 * margin), scale, None, |frame| {
                grounded = true;
                skins::draw(frame, below, *part)
            })?;
        }
        Ok(grounded)
    }

    /// Draws what the skin puts behind something drawn whole on it (what plays, as the skin draws it): one piece, as
    /// large as `size`, away from any edge; the desktop behind as `Picture::backdrop` gives it.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_whole(&mut self, frame: &Frame, theme: &super::theme::Theme, size: (f32, f32), backdrop: Option<(&ID2D1Bitmap1, Vector2, u64, f32)>, frost: f32, rough: bool, local: Matrix3x2, scale: f32) -> Result<bool> {
        let whole = [Rect { x: 0.0, y: 0.0, w: size.0, h: size.1 }];
        let below = skins::Ground {
            theme,
            edge: None,
            size,
            lanes: &whole,
            bar: Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
            backdrop: backdrop.map(|(bitmap, at, _, covers)| (bitmap, at, covers)),
            frost,
        };
        self.draw(frame, &below, backdrop.map(|(_, _, digest, _)| digest), local, scale, rough)
    }

    pub fn release(&mut self) {
        self.0.iter_mut().for_each(Layer::release);
    }
}

impl PanelLayers {
    /// Draws what the skin puts behind the panel's readings (see `draw`);
    /// whether any of it was drawn afresh.
    fn ground(&mut self, frame: &Frame, picture: &Picture, local: Matrix3x2, scale: f32, others: &[Rect]) -> Result<bool> {
        let theme = picture.scene.theme;
        let (width, height) = picture.size;
        let (ax, ay) = picture.at;
        let shifted = |r: Rect| Rect { x: r.x + ax, y: r.y + ay, ..r };
        // A small layout is one piece; lanes, a piece each and the bar (and on glass, the piece under them naming the PC
        // a widget shows: see `Layout::named_piece`).
        let (boxes, bar) = match picture.small {
            Some(_) => (vec![Rect { x: 0.0, y: 0.0, w: width, h: height }], Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }),
            None => (picture.layout.lanes().into_iter().chain(picture.layout.named_piece().filter(|_| theme.skin == Skin::Glass)).map(shifted).collect::<Vec<_>>(), shifted(picture.layout.bar())),
        };
        // (And the parts of what is merged with it, grounded as its lanes are.)
        let boxes: Vec<Rect> = boxes.into_iter().chain(others.iter().copied()).collect();
        let below = skins::Ground {
            theme,
            edge: picture.edge,
            size: (width, height),
            lanes: &boxes,
            bar,
            backdrop: picture.backdrop.map(|(bitmap, at, _, covers)| (bitmap, at, covers)),
            frost: picture.frost,
        };
        self.ground.draw(frame, &below, picture.backdrop.map(|(_, _, digest, _)| digest), local, scale, picture.rough)
    }

    /// Draws only what the skin puts behind the readings, for readings
    /// drawn otherwise (as one layout turns into another, see `morph`).
    pub fn draw_ground(&mut self, frame: &Frame, picture: &Picture, local: Matrix3x2, scale: f32) -> Result<bool> {
        self.ground(frame, picture, local, scale, &[])
    }

    /// Draws the panel with its corner placed by `local` within the frame's
    /// current transform, at `scale` physical pixels per panel DIP.
    pub fn draw(&mut self, frame: &Frame, picture: &Picture, local: Matrix3x2, scale: f32) -> Result<Drawn> {
        self.draw_on(frame, picture, local, scale, Some(&[]))
    }

    /// As `draw`, its skin's ground under its readings and under `others` too (the parts of what is merged with it,
    /// from its corner); or (`None`) on no ground of its own (merged into what has its own).
    pub fn draw_on(&mut self, frame: &Frame, picture: &Picture, local: Matrix3x2, scale: f32, others: Option<&[Rect]>) -> Result<Drawn> {
        let (scene, layout) = (picture.scene, picture.layout);
        let theme = scene.theme;
        let (ax, ay) = picture.at;
        // What each layer shows: when none of it changed, the one drawn for
        // an earlier frame serves again.
        let grounded = match others {
            Some(others) => self.ground(frame, picture, local, scale, others)?,
            None => false,
        };
        let content_key = content_key(picture, scale);
        let halo = (theme.skin == Skin::Glass).then_some(theme.legibility);
        let drawn = picture.small.map_or((layout.width(), layout.height()), |(_, drawn)| drawn);
        // Coming in (a widget turned to another PC): moved across as far as it is still to come, as seen as it has come,
        // within what it is drawn in.
        let (across, seen) = self.coming.unwrap_or((0.0, 1.0));
        let content = Matrix3x2::translation(ax + across, ay) * local;
        let _within = self.coming.map(|_| {
            let _at = frame.moved(Matrix3x2::translation(ax, ay) * local);
            frame.clipped(0.0, 0.0, drawn.0, drawn.1)
        });
        // Another PC's readings not current (see `PcStatus::dim`): its lanes (or its small layout) dimmed, as lit as they
        // are faded to (see `Pcs::lit`), but for where it is named (a widget's: see `Theme::named`) and its bar, those as
        // they are (see `lit_apart`). (The same picture of them drawn again for each, kept once.)
        let lit = lit_of(scene);
        let dim = lit < 1.0;
        let apart: Vec<Rect> = match picture.small {
            Some((small, drawn)) => small.named_apart(drawn, view::named_pc(scene).map_or(0.0, |_| theme.named)).1.into_iter().collect(),
            None => layout.named().into_iter().chain(Some(layout.bar()).filter(|bar| bar.h > 0.0)).collect(),
        };
        let (dimmed, lit_bands) = lit_apart(drawn, &apart);
        let paint_content = |frame: &Frame| match picture.small {
            Some((small, drawn)) => forms::paint(frame, scene, small, drawn),
            None => view::paint(frame, scene, picture.lanes, layout, Pass::Content),
        };
        // What showed before it turned, going: as it was drawn, ahead of what comes in its place, within what it is drawn
        // in. (Gone once it went: let go.)
        match (&mut self.went, self.going) {
            (Some((went, key)), Some((across, seen))) if seen > 0.0 => {
                let _within = {
                    let _at = frame.moved(Matrix3x2::translation(ax, ay) * local);
                    frame.clipped(0.0, 0.0, drawn.0, drawn.1)
                };
                let key = *key;
                frame.faded(seen, || went.draw(frame, key, Matrix3x2::translation(ax + across, ay) * local, (0.0, 0.0, drawn.0, drawn.1), scale, halo, |_| Ok(())))?;
            }
            _ => self.went = None,
        }
        let content_layer = &mut self.content;
        let mut hits = None;
        let mut moving = Vec::new();
        frame.faded(seen, || -> Result<()> {
            if dim {
                let _content = frame.moved(content);
                frame.clip(dimmed.x, dimmed.y, dimmed.w, dimmed.h);
                let everything = D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX };
                let layer = D2D1_LAYER_PARAMETERS1 { contentBounds: everything, opacity: lit, ..Default::default() };
                unsafe { frame.dc.PushLayer(&layer, None) };
            }
            content_layer.draw(frame, content_key, content, (0.0, 0.0, drawn.0, drawn.1), scale, halo, |frame| {
                hits = Some(paint_content(frame));
                Ok(())
            })?;
            // The lanes' charts, drawn afresh every frame.
            if picture.small.is_none() {
                let _content = frame.moved(content);
                moving = view::paint(frame, scene, picture.lanes, layout, Pass::Plots);
            }
            if dim {
                unsafe { frame.dc.PopLayer() };
                {
                    let _content = frame.moved(content);
                    frame.unclip();
                }
                for band in &lit_bands {
                    {
                        let _content = frame.moved(content);
                        frame.clip(band.x, band.y, band.w, band.h);
                    }
                    content_layer.draw(frame, content_key, content, (0.0, 0.0, drawn.0, drawn.1), scale, halo, |frame| {
                        hits = Some(paint_content(frame));
                        Ok(())
                    })?;
                    let _content = frame.moved(content);
                    frame.unclip();
                }
            }
            Ok(())
        })?;
        Ok(Drawn { hits, moving, grounded })
    }

    pub fn release(&mut self) {
        self.ground.release();
        self.content.release();
        self.went = None;
    }

    /// What it drew of the readings let go of: drawn next, they are drawn anew (and where each is pressed told again).
    pub fn draw_anew(&mut self) {
        self.content.release();
    }

    /// Turning to another PC: what shows kept to go as the other's readings come (see `going`), where it is kept.
    pub fn turn(&mut self) {
        let content = std::mem::take(&mut self.content);
        self.went = content.kept().map(|key| (content, key));
    }
}

/// What the readings of `picture` drawn at `scale` show, as the key their layer is kept by (see `Layer::draw`): not the
/// desktop behind them, which moves under a widget moved over it while the readings stay as they were. What `picture`
/// holds (see `picture_key`), and what else is drawn in them, read as it is now from what Glance follows.
fn content_key(picture: &Picture, scale: f32) -> u64 {
    let mut key = DefaultHasher::new();
    picture_key(picture, scale).hash(&mut key);
    // (What plays and how loud change between samples: as they are pressed.)
    crate::playing::stamp().hash(&mut key);
    // (What AI tools spent, read by the AI component's dock as it is drawn: as it is read anew.)
    crate::ai::stamp().hash(&mut key);
    // (A thing on a station's lane pressed, carried off it, springing back as it is put back.)
    view::tiles_drawn().hash(&mut key);
    // (A reading going to what was read last: see `view::eased`.)
    view::easing().then(Instant::now).hash(&mut key);
    key.finish()
}

/// What of the readings `picture` drawn at `scale` holds: the same for the same picture, whatever else changes.
fn picture_key(picture: &Picture, scale: f32) -> u64 {
    let (scene, layout) = (picture.scene, picture.layout);
    let theme = scene.theme;
    let mut key = DefaultHasher::new();
    (theme.skin, theme.dark, scale.to_bits()).hash(&mut key);
    layout.lanes().iter().chain([&layout.bar()]).for_each(|r| [r.x, r.y, r.w, r.h].map(f32::to_bits).hash(&mut key));
    (picture.lanes, &layout.cuts, layout.columns).hash(&mut key);
    // (All the scene holds that is drawn in them but its data, each as it is now: see `Scene::hash_drawn`.)
    scene.hash_drawn(&mut key);
    // Drawn afresh as a sample comes (a small layout's charts are part
    // of it, and the bar's uptime is), and as what is chosen to show
    // changes.
    (scene.history.len(), scene.history.last().map(|sample| sample.t)).hash(&mut key);
    scene.prefs.hash_drawn(&mut key);
    if let Some((small, drawn)) = picture.small {
        (small, drawn.0.to_bits(), drawn.1.to_bits()).hash(&mut key);
    }
    key.finish()
}

/// Where a picture of readings `drawn` large (DIPs) is dimmed, and where it is drawn as it is (see `lit_of`): all of it
/// dimmed but `apart` (where a widget names the PC, the bar), each from where it begins out past the picture's edge it
/// is at: a band across it (as wide as it is) all from its top down, one at its start all before its end, one at its
/// end all after its start. (What is drawn round an edge, a halo, a ring, is on the side it is on.)
pub fn lit_apart((w, h): (f32, f32), apart: &[Rect]) -> (Rect, Vec<Rect>) {
    let (mut left, mut right, mut bottom) = (-w, 2.0 * w, 2.0 * h);
    for band in apart {
        if band.w >= w - 0.5 {
            bottom = bottom.min(band.y);
        } else if band.x <= 0.5 {
            left = left.max(band.x + band.w);
        } else {
            right = right.min(band.x);
        }
    }
    let mut lit = Vec::new();
    if bottom < 2.0 * h {
        lit.push(Rect { x: -w, y: bottom, w: 3.0 * w, h: 2.0 * h - bottom });
    }
    if left > -w {
        lit.push(Rect { x: -w, y: -h, w: left + w, h: bottom + h });
    }
    if right < 2.0 * w {
        lit.push(Rect { x: right, y: -h, w: 2.0 * w - right, h: bottom + h });
    }
    (Rect { x: left, y: -h, w: right - left, h: bottom + h }, lit)
}

/// How strongly another PC's readings show while they are not current (see `view::PcStatus::dim`).
pub const DIMMED: f32 = 0.45;

/// How lit `scene`'s readings are drawn: another PC's as lit as they are (see `Pcs::lit`), this PC's whole.
pub fn lit_of(scene: &Scene) -> f32 {
    scene.pcs.filter(|pcs| pcs.remote()).map_or(1.0, |pcs| pcs.lit)
}

/// A panel turned to another PC: what it showed sliding out to one side as what it shows now comes in from the other,
/// over `widget::MORPH`; the bar, which stays, turning from how it was into how it is (its long dot moving to the PC
/// shown). Readings not current are drawn as dimmed as they are at rest. (Nothing to press mid-slide.) Turned again
/// mid-slide, the next slides on from where this one got to (see `under_way`).
pub struct Slide {
    began: Instant,
    /// Turned to the next PC: what showed goes out to the left, the next comes in from the right; else the other way.
    ahead: bool,
    /// What showed, as it was drawn.
    from: Vec<Part>,
    /// What it drew last.
    drawn: Vec<Part>,
    /// Whether the one fades into the other where they are (Windows' animation effects off), neither moving.
    faded: bool,
    layer: Layer,
}

impl Slide {
    /// Slides from `from` (what showed, recorded, or drawn last by a slide under way: see `under_way`), to the next PC
    /// (`ahead`) or the one before, from `now`.
    pub fn new(now: Instant, ahead: bool, from: Vec<Part>) -> Slide {
        Slide { began: now, ahead, from, drawn: Vec::new(), faded: super::motion::reduced(), layer: Layer::default() }
    }

    /// What `slide` drew last, where it is under way as of `now` (drawn at least once): what the next slide slides on
    /// from, each thing from where it got to.
    pub fn under_way(slide: Option<Slide>, now: Instant) -> Option<Vec<Part>> {
        slide.filter(|slide| slide.at(now).is_some() && !slide.drawn.is_empty()).map(|slide| slide.drawn)
    }

    /// How far it has slid as of `now` (eased); none once it is done.
    pub fn at(&self, now: Instant) -> Option<f32> {
        let long = if self.faded { super::motion::REDUCED } else { crate::widget::MORPH };
        let t = now.saturating_duration_since(self.began).as_secs_f32() / long.as_secs_f32();
        (t < 1.0).then(|| if self.faded { t } else { super::motion::MOVE.at(t) })
    }

    /// Draws `picture` slid `t` of the way in: the skin's ground as it is now (in `layers`), over it what showed and what
    /// shows now. Its arguments as `PanelLayers::draw`'s.
    pub fn draw(&mut self, frame: &Frame, picture: &Picture, layers: &mut PanelLayers, local: Matrix3x2, scale: f32, t: f32) -> Result<Drawn> {
        let grounded = layers.draw_ground(frame, picture, local, scale)?;
        let now_drawn = record(frame, picture.scene, picture.lanes, picture.layout, None, 1.0, (0.0, 0.0));
        let lit = |parts: Vec<Part>, lit: f32| if lit < 1.0 { parts.iter().map(|part| part.faded(lit)).collect() } else { parts };
        let now_lit = lit_of(picture.scene);
        let (bar_from, from): (Vec<Part>, Vec<Part>) = self.from.iter().cloned().partition(Part::of_bar);
        let (bar_to, to): (Vec<Part>, Vec<Part>) = now_drawn.into_iter().partition(Part::of_bar);
        let width = picture.layout.width();
        let away = if self.ahead { -width } else { width };
        // (The bar stays: what is on it turns where it is. The names take turns, the one going gone before the other
        // comes, two names over each other being neither.)
        let is_name = |part: &Part| part.key.as_deref() == Some(view::PC_NAME);
        let (name_from, bar_from): (Vec<Part>, Vec<Part>) = bar_from.into_iter().partition(is_name);
        let (name_to, bar_to): (Vec<Part>, Vec<Part>) = bar_to.into_iter().partition(is_name);
        let mut parts = super::morph::between(&bar_from, &bar_to, t);
        parts.extend(name_from.iter().map(|part| part.faded((1.0 - 2.0 * t).max(0.0))));
        parts.extend(name_to.iter().map(|part| part.faded((2.0 * t - 1.0).max(0.0))));
        if self.faded {
            parts.extend(from.iter().map(|part| part.faded(1.0 - t)));
            parts.extend(lit(to, now_lit).iter().map(|part| part.faded(t)));
        } else {
            parts.extend(from.iter().map(|part| part.moved((away * t, 0.0))));
            parts.extend(lit(to, now_lit).iter().map(|part| part.moved((-away * (1.0 - t), 0.0))));
        }
        let halo = (picture.scene.theme.skin == Skin::Glass).then_some(picture.scene.theme.legibility);
        let content = Matrix3x2::translation(picture.at.0, picture.at.1) * local;
        self.layer.draw(frame, t.to_bits() as u64 + 1, content, (0.0, 0.0, width, picture.layout.height()), scale, halo, |frame| {
            super::morph::draw(frame, &parts);
            Ok(())
        })?;
        self.drawn = parts;
        Ok(Drawn { hits: None, moving: Vec::new(), grounded })
    }
}

/// What a picture's readings draw, recorded as named parts (see `morph`):
/// its lanes laid out as `layout`, or `small` at its size; scaled by
/// `scale` and moved by `at`, measured on `frame`.
pub fn record(frame: &dyn Canvas, scene: &Scene, lanes: &[Lane], layout: &Layout, small: Option<(Small, (f32, f32))>, scale: f32, at: (f32, f32)) -> Vec<Part> {
    let recorder = Recorder::new(frame, scale, at);
    match small {
        Some((small, size)) => {
            forms::paint(&recorder, scene, small, size);
        }
        None => {
            view::paint(&recorder, scene, lanes, layout, Pass::Content);
            view::paint(&recorder, scene, lanes, layout, Pass::Plots);
        }
    }
    recorder.parts()
}

/// What a turn between layouts starts from: a layout drawn (at its zoom), with the lanes drawn in it as they were
/// (none: those drawn now). Or what a turn under way drew last.
pub enum Before {
    Shown(Layout, f32, Option<Vec<Lane>>),
    Drawn(Vec<Part>),
}

/// A panel's lanes laid out anew (it is sized, what it shows grows or shrinks, a lane comes or goes) turning into the
/// new layout, each reading moved from where it was to where it goes, those of a lane come coming in and those of one
/// gone going: over `widget::MORPH` into other columns, as a widget turns between its forms (see `morph`), else over
/// `motion::STANDARD`, as room is made in a list. Or what is on a station moved (see `begin`), over
/// `motion::STANDARD`, as a list reordered. One turning already turns on from where it got to. The panel on the
/// screen and the one the settings and the guide show on their stage turn alike.
#[derive(Default)]
pub struct Turn {
    /// What it drew last (see `follow`), its lanes', laid out how, at what zoom.
    last: Option<(u64, Vec<String>, Layout, f32)>,
    /// The lanes it drew last, as they were (see `keep`).
    kept: Vec<Lane>,
    /// Since when, for how long, from what.
    turning: Option<(Instant, Duration, Before)>,
    /// What the turn under way drew last.
    turned: Vec<Part>,
    layer: Layer,
}

impl Turn {
    /// Follows what is drawn now: `what` (another thing drawn in its place is not turned into) with its `lanes`, laid
    /// out as `layout` at `zoom`. Laid out otherwise than it was (in other columns, its lanes other or as tall as they
    /// are no longer), it turns, unless `moves` is false (motion reduced): how far it has turned (eased), while it
    /// does. What it turns from is its last layout drawn with the lanes drawn in it as they were (see `keep`: none
    /// kept, with those drawn now where they are the same, else no turn), each lane's parts moving from where they
    /// were to where they go.
    pub fn follow(&mut self, what: u64, lanes: &[Lane], layout: &Layout, zoom: f32, now: Instant, moves: bool) -> Option<f32> {
        let kept = std::mem::take(&mut self.kept);
        let ids: Vec<String> = lanes.iter().map(|lane| lane.id().to_string()).collect();
        match self.last.take() {
            Some((was, was_ids, last, last_zoom)) if was == what => {
                let same = was_ids == ids;
                let anew = !same || last.columns != layout.columns || last.cuts != layout.cuts || last.heights != layout.heights;
                // (The lanes it drew in its last layout as they were, kept: what one grown or shrunk holds now was not
                // in it. None kept, the lanes drawn now where they are the same.)
                let drawn = if kept.iter().map(Lane::id).eq(was_ids.iter().map(String::as_str)) { Some(Some(kept)) } else { same.then_some(None) };
                match (anew && moves, drawn) {
                    (true, Some(drawn)) => {
                        let lasts = if last.columns != layout.columns { crate::widget::MORPH } else { super::motion::STANDARD };
                        let before = match self.turning.take() {
                            Some(_) => Before::Drawn(std::mem::take(&mut self.turned)),
                            None => Before::Shown(last, last_zoom, drawn),
                        };
                        self.turning = Some((now, lasts, before));
                    }
                    (true, None) => self.end(),
                    (false, _) if !same => self.end(),
                    (false, _) => {}
                }
            }
            Some(_) => self.end(),
            None => {}
        }
        self.last = Some((what, ids, layout.clone(), zoom));
        if !self.turning(now) {
            self.end();
        }
        self.turning.as_ref().map(|(since, lasts, _)| super::motion::MOVE.at(now.duration_since(*since).as_secs_f32() / lasts.as_secs_f32()))
    }

    /// Turns from `drawn` (what was drawn otherwise: a lane as a thing was carried off it, a station as it was), from
    /// now, over `motion::STANDARD` (what is on it moved, as a list is reordered).
    pub fn begin(&mut self, now: Instant, drawn: Vec<Part>) {
        self.turning = Some((now, super::motion::STANDARD, Before::Drawn(drawn)));
    }

    /// Whether it turns as of `now`: one begun no longer ago than it lasts. (Ended by `follow` alone, one left as what
    /// it drew is no longer drawn has ended all the same, and nothing is to be drawn again for it.)
    pub fn turning(&self, now: Instant) -> bool {
        self.turning.as_ref().is_some_and(|(since, lasts, _)| now.duration_since(*since) < *lasts)
    }

    fn end(&mut self) {
        self.turning = None;
        self.turned.clear();
        self.layer.release();
    }

    /// What it drew let go of: drawn again, it starts afresh.
    pub fn release(&mut self) {
        self.last = None;
        self.kept.clear();
        self.end();
    }

    /// The lanes it drew as it followed them last (see `follow`), kept as they were to be drawn where they were, as it
    /// turns into lanes other than those.
    pub fn keep(&mut self, lanes: Vec<Lane>) {
        self.kept = lanes;
    }

    /// Draws `picture` turned `t` of the way from what it turns from: the skin's ground as it is now (in `layers`), and
    /// over it each reading between where it was and where it goes. `old_at` says where the layout it turns from (at
    /// its zoom) has its corner, in the units of the one it turns into (that is, which side of it each keeps to). Its
    /// arguments as `PanelLayers::draw`'s. (Nothing to press mid-turn: where each thing is comes as it ends.)
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, frame: &Frame, picture: &Picture, layers: &mut PanelLayers, local: Matrix3x2, scale: f32, t: f32, old_at: impl FnOnce(&Layout, f32) -> (f32, f32)) -> Result<Drawn> {
        let (Some((_, _, before)), Some(&(_, _, _, zoom))) = (self.turning.as_mut(), self.last.as_ref()) else { unreachable!("drawn turning only after `follow` says it turns") };
        let grounded = layers.draw_ground(frame, picture, local, scale)?;
        if let Before::Shown(old, old_zoom, drawn) = before {
            *before = Before::Drawn(view::as_was(|| record(frame, picture.scene, drawn.as_deref().unwrap_or(picture.lanes), old, None, *old_zoom / zoom, old_at(old, *old_zoom))));
        }
        let Before::Drawn(from) = before else { unreachable!() };
        let now_drawn = record(frame, picture.scene, picture.lanes, picture.layout, None, 1.0, (0.0, 0.0));
        let parts = super::morph::between(from, &now_drawn, t);
        let halo = (picture.scene.theme.skin == Skin::Glass).then_some(picture.scene.theme.legibility);
        let content = Matrix3x2::translation(picture.at.0, picture.at.1) * local;
        self.layer.draw(frame, t.to_bits() as u64 + 1, content, (0.0, 0.0, picture.layout.width(), picture.layout.height()), scale, halo, |frame| {
            super::morph::draw(frame, &parts);
            Ok(())
        })?;
        self.turned = parts;
        Ok(Drawn { hits: None, moving: Vec::new(), grounded })
    }
}

/// What shows a station's lane, as things are carried off it (see `carry`): what it drew meanwhile, kept, and those of
/// them it drew.
#[derive(Default)]
pub struct Away(Option<(Vec<view::Hit>, Vec<Part>)>);

impl Away {
    /// What it draws now recorded by `record` (as it turns, see `morph`): kept while things are carried off the lane
    /// in it, those put down and gone from it (taken off the station, as its settings may say), what it drew while
    /// they were carried, for it to turn from into what it draws now (the rooms left closing, the rest moving up).
    pub fn follow(&mut self, record: impl Fn() -> Vec<Part>) -> Option<Vec<Part>> {
        let drawn = |parts: &[Part], hit: view::Hit| {
            let key = view::tile_key(hit);
            parts.iter().any(|part| part.key.as_deref() == Some(key.as_str()))
        };
        let away = view::away_tiles();
        if !away.is_empty() {
            let parts = record();
            let shown: Vec<view::Hit> = away.into_iter().filter(|hit| drawn(&parts, *hit)).collect();
            self.0 = (!shown.is_empty()).then_some((shown, parts));
            return None;
        }
        let (shown, parts) = self.0.take()?;
        let now = record();
        shown.iter().any(|hit| !drawn(&now, *hit)).then_some(parts)
    }
}

/// A thing on a station's lane where it is drawn: what it is pressed as, and its box's corner.
pub type TileBox = (view::Hit, (f32, f32));

/// What a thing on a station's lane draws (see `record_tiles`): what it is pressed as, what it draws at rest from its
/// box's corner, and what its room draws of it where that is otherwise.
pub type Recorded = (view::Hit, Vec<Part>, Option<Vec<Part>>);

/// What each of the things on a station's lane in `boxes` (each pressed as it is, and its box's corner as drawn) draws,
/// recorded as `record` does, from its own box's corner: at rest (not lit, nor pressed, nor marked chosen: as it is
/// lifted off its room, see `carry`), and as its room draws it where that is otherwise (its mark chosen with others:
/// as it lands back there). Those not drawn, none.
#[allow(clippy::too_many_arguments)]
pub fn record_tiles(frame: &dyn Canvas, scene: &Scene, lanes: &[Lane], layout: &Layout, small: Option<(Small, (f32, f32))>, scale: f32, at: (f32, f32), boxes: &[TileBox]) -> Vec<Recorded> {
    let at_rest = Scene { hover: None, hint: None, thumbs: &view::RESTING, ..*scene };
    let marked = scene.thumbs.chosen_alone();
    let in_room = Scene { hover: None, hint: None, thumbs: &marked, ..*scene };
    let homes = tiles_of(&record(frame, &in_room, lanes, layout, small, scale, at), boxes);
    tiles_of(&record(frame, &at_rest, lanes, layout, small, scale, at), boxes)
        .into_iter()
        .map(|(hit, parts)| {
            let home = homes.iter().find(|(one, _)| *one == hit).map(|(_, home)| home).filter(|home| **home != parts).cloned();
            (hit, parts, home)
        })
        .collect()
}

/// What each of `boxes` (each a thing on a station's lane, and its box's corner in what was drawn) drew in `parts`, from
/// its own box's corner, whole (not cut to the lane's room it is lifted out of): those that drew anything, in their
/// order.
fn tiles_of(parts: &[Part], boxes: &[TileBox]) -> Vec<(view::Hit, Vec<Part>)> {
    boxes
        .iter()
        .map(|&(hit, (x, y))| {
            let key = view::tile_key(hit);
            (hit, parts.iter().filter(|part| part.key.as_deref() == Some(key.as_str())).map(|part| part.unclipped().moved((-x, -y))).collect::<Vec<Part>>())
        })
        .filter(|(_, parts)| !parts.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::morph::{Op, Part};
    use super::super::view::{self, Hit};
    use super::{Away, Turn};
    use std::time::{Duration, Instant};

    /// A remote widget's readings dimmed as they stop coming, not what names the PC nor its bar (see `lit_apart`): the
    /// dimmed part the rest, from the edge of each band apart to past the far edges (what reaches out past the widget,
    /// its shadow, dimmed with it), each band lit past its own edges.
    #[test]
    fn what_names_a_pc_is_kept_lit_as_its_readings_dim() {
        use super::lit_apart;
        use view::Rect;
        let size = (200.0, 100.0);
        // (Nothing apart: all of it dimmed, nothing lit.)
        let (dimmed, lit) = lit_apart(size, &[]);
        assert_eq!((dimmed, lit), (Rect { x: -200.0, y: -100.0, w: 600.0, h: 300.0 }, vec![]));
        // (A foot band and a bar: cut off the bottom from the first; lit to past the bottom.)
        let (dimmed, lit) = lit_apart(size, &[Rect { x: 0.0, y: 70.0, w: 200.0, h: 30.0 }, Rect { x: 0.0, y: 90.0, w: 200.0, h: 10.0 }]);
        assert_eq!(dimmed, Rect { x: -200.0, y: -100.0, w: 600.0, h: 170.0 });
        assert_eq!(lit, vec![Rect { x: -200.0, y: 70.0, w: 600.0, h: 130.0 }]);
        // (A strip's cell at its start: cut off the left, lit to past the left.)
        let (dimmed, lit) = lit_apart(size, &[Rect { x: 0.0, y: 0.0, w: 60.0, h: 100.0 }]);
        assert_eq!(dimmed, Rect { x: 60.0, y: -100.0, w: 340.0, h: 300.0 });
        assert_eq!(lit, vec![Rect { x: -200.0, y: -100.0, w: 260.0, h: 300.0 }]);
        // (A micro's mark at its end: cut off the right.)
        let (dimmed, lit) = lit_apart(size, &[Rect { x: 170.0, y: 0.0, w: 30.0, h: 100.0 }]);
        assert_eq!(dimmed, Rect { x: -200.0, y: -100.0, w: 370.0, h: 300.0 });
        assert_eq!(lit, vec![Rect { x: 170.0, y: -100.0, w: 230.0, h: 300.0 }]);
    }

    /// What the readings show drawn afresh as anything the scene holds that is drawn in them changes, kept as nothing
    /// does: the preview's shortcut as it comes in (it stayed as it was first drawn, faint, till a sample came), the
    /// settings' button as it grows, the dot of a newer Glance, the page shown.
    #[test]
    fn the_readings_are_drawn_afresh_as_what_is_drawn_of_them_changes() {
        use super::super::theme::{Skin, Theme};
        use super::super::seen::Seen;
        use super::super::view::{Layout, Scene, Scrolls, Tab, RESTING};
        use super::Picture;
        let theme = Theme::new(Skin::Glass, true);
        let (info, prefs) = (view::tests::info(), super::super::prefs::Prefs::resolve(&serde_json::Value::Null, &[]));
        let history = [std::sync::Arc::new(view::tests::sample(None, None, None))];
        let seen = Seen::of(&history);
        let lanes = [view::Lane::empty("station", &theme)];
        let layout = Layout::with_columns(vec![200.0], 1, &theme);
        let at_rest = Scene { music_apart: false, hint: None, info: &info, prefs: &prefs, theme: &theme, lang: super::super::text::Lang::Zh, history: &history, seen: &seen, pen_ms: 0.0, scrolls: Scrolls::default(), tab: Tab::default(), hover: Some(Hit::Shelf(1)), thumbs: &RESTING, pinned: false, overlay: false, buttons: true, newer: false, settings_lit: None, sound_open: false, naming: None, pcs: None };
        // (What the picture holds: what Glance follows besides, moved by the tests run beside this, is not its.)
        let key = |scene: &Scene| super::picture_key(&Picture { scene, lanes: &lanes, layout: &layout, small: None, size: (300.0, 200.0), at: (0.0, 0.0), edge: None, backdrop: None, frost: 1.0, rough: false }, 1.0);
        let rest = key(&at_rest);
        assert_eq!(key(&Scene { pen_ms: 500.0, ..at_rest }), rest, "only the charts follow the pen: kept");
        let coming = key(&Scene { hint: Some((Hit::Shelf(1), 0.1, "Ctrl+Q")), ..at_rest });
        let come = key(&Scene { hint: Some((Hit::Shelf(1), 1.0, "Ctrl+Q")), ..at_rest });
        assert!(coming != rest && come != coming, "the shortcut said as it comes in");
        assert_ne!(key(&Scene { settings_lit: Some(1.2), ..at_rest }), key(&Scene { settings_lit: Some(1.0), ..at_rest }), "the settings' button as it grows");
        assert_ne!(key(&Scene { sound_open: true, ..at_rest }), rest, "the sound's page opened from it: its output's name shows so");
        assert_ne!(key(&Scene { newer: true, ..at_rest }), rest, "a newer Glance's dot");
        assert_ne!(key(&Scene { buttons: false, ..at_rest }), rest, "the bar with no buttons");
        assert_ne!(key(&Scene { music_apart: true, ..at_rest }), rest, "what plays drawn apart");
        assert_ne!(key(&Scene { tab: Tab::Copies(Default::default()), ..at_rest }), rest, "another page");
    }

    /// Laid out in other columns than it was drawn in last, a panel turns into the new layout for `widget::MORPH`,
    /// from the start; laid out in the same columns, or drawn as something else in its place, or with motion reduced,
    /// it does not; one let go of starts afresh.
    #[test]
    fn a_panel_laid_out_in_other_columns_turns_into_them() {
        use super::super::theme::{Skin, Theme};
        let theme = Theme::new(Skin::Paper, false);
        let laid = |columns: usize| super::super::arrange::arrange(&theme, crate::settings::Edge::Right, vec![300.0; 6], 0.0, (2560.0, 1440.0), Some(columns), 1.0, None).0;
        let (two, three) = (laid(2), laid(3));
        assert_eq!((two.columns, three.columns), (2, 3));
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let lanes = [super::view::Lane::empty("cpu", &theme), super::view::Lane::empty("gpu", &theme)];
        let mut turn = Turn::default();
        assert_eq!(turn.follow(1, &lanes, &two, 1.0, at(0), true), None, "drawn first");
        assert_eq!(turn.follow(1, &lanes, &two, 1.0, at(10), true), None, "the same columns");
        assert_eq!(turn.follow(1, &lanes, &three, 1.0, at(20), true), Some(0.0), "into three columns");
        let half = turn.follow(1, &lanes, &three, 1.0, at(20 + crate::widget::MORPH.as_millis() as u64 / 2), true).unwrap();
        assert!(half > 0.5 && half < 1.0, "{half}");
        assert_eq!(turn.follow(1, &lanes, &three, 1.0, at(20 + crate::widget::MORPH.as_millis() as u64), true), None, "turned");
        assert_eq!(turn.follow(2, &lanes, &two, 1.0, at(400), true), None, "something else drawn in its place");
        assert_eq!(turn.follow(2, &lanes, &three, 1.0, at(410), false), None, "motion reduced");
        turn.release();
        assert_eq!(turn.follow(2, &lanes, &two, 1.0, at(420), true), None, "let go of");
        assert!(!turn.turning(at(420)));
        // Other lanes (a module taken away, another put first), the lanes drawn before not kept: no turn, each would
        // start from where another lane was.
        let fewer = [super::view::Lane::empty("gpu", &theme)];
        assert_eq!(turn.follow(3, &lanes, &two, 1.0, at(430), true), None);
        assert_eq!(turn.follow(3, &fewer, &three, 1.0, at(440), true), None, "another lane where the first was");
        let swapped = [super::view::Lane::empty("gpu", &theme), super::view::Lane::empty("cpu", &theme)];
        assert_eq!(turn.follow(3, &swapped, &two, 1.0, at(450), true), None, "the lanes in another order");
        // Kept as they were drawn: it turns, as room is made in a list, each from where it was.
        turn.keep(swapped.to_vec());
        assert_eq!(turn.follow(3, &fewer, &two, 1.0, at(460), true), Some(0.0), "a lane taken away");
        assert!(matches!(turn.turning, Some((_, lasts, super::Before::Shown(_, _, Some(ref drawn)))) if lasts == crate::ui::motion::STANDARD && drawn.len() == 2));
        turn.release();
        // The same lanes, one of them taller: it turns, the lanes drawn now drawn in the layout before.
        let laid_tall = |tall: f32| super::super::arrange::arrange(&theme, crate::settings::Edge::Right, vec![300.0, tall], 0.0, (2560.0, 1440.0), Some(1), 1.0, None).0;
        assert_eq!(turn.follow(4, &lanes, &laid_tall(300.0), 1.0, at(470), true), None);
        assert_eq!(turn.follow(4, &lanes, &laid_tall(340.0), 1.0, at(480), true), Some(0.0), "a lane grown");
        assert!(matches!(turn.turning, Some((_, _, super::Before::Shown(_, _, None)))));
        assert_eq!(turn.follow(4, &lanes, &laid_tall(340.0), 1.0, at(480 + crate::ui::motion::STANDARD.as_millis() as u64), true), None, "grown");
        // One begun (what is on a station moved), and what it drew then no longer drawn (no `follow` to end it):
        // turning till `motion::STANDARD` has passed, and no longer.
        turn.begin(at(500), Vec::new());
        assert!(turn.turning(at(500 + crate::ui::motion::STANDARD.as_millis() as u64 - 1)));
        assert!(!turn.turning(at(500 + crate::ui::motion::STANDARD.as_millis() as u64)));
    }

    /// What each thing carried together drew is taken from what was drawn by its name, from its own box's corner: each
    /// from its own, those that drew nothing left out.
    #[test]
    fn each_thing_carried_is_taken_from_its_own_room() {
        let fill = |x: f32, y: f32| Op::Fill { color: super::super::canvas::Color::hex(0, 1.0), x, y, w: 10.0, h: 10.0 };
        let (one, two, gone) = (Hit::Shelf(1), Hit::Copied(2), Hit::Shelf(3));
        let drawn = vec![
            Part { key: Some(format!("tile.{one:?}")), ops: vec![fill(104.0, 52.0)] },
            Part { key: Some("cpu".into()), ops: vec![fill(0.0, 0.0)] },
            Part { key: Some(format!("tile.{two:?}")), ops: vec![fill(14.0, 302.0), fill(30.0, 310.0)] },
        ];
        let tiles = super::tiles_of(&drawn, &[(one, (100.0, 50.0)), (gone, (0.0, 0.0)), (two, (10.0, 300.0))]);
        assert_eq!(tiles.iter().map(|(hit, _)| *hit).collect::<Vec<_>>(), [one, two]);
        assert_eq!(tiles[0].1[0].ops, [fill(4.0, 2.0)]);
        assert_eq!(tiles[1].1[0].ops, [fill(4.0, 2.0), fill(20.0, 10.0)]);
    }

    /// What shows a station's lane, a thing carried off it: put back, nothing turns; taken off the station, what was
    /// drawn as it was carried is turned from, once, none of it drawn there, nothing kept. Things carried off it
    /// together alike: any of them taken off, it turns.
    #[test]
    fn what_shows_a_thing_carried_off_turns_as_it_is_taken_off() {
        let _holding = view::HOLDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let part = |key: &str, x: f32| Part { key: Some(key.into()), ops: vec![Op::Fill { color: super::super::canvas::Color::hex(0, 1.0), x, y: 0.0, w: 10.0, h: 10.0 }] };
        let (one, two) = (Hit::Shelf(0x5EED_0011), Hit::Shelf(0x5EED_0012));
        let both = || vec![part(&format!("tile.{one:?}"), 0.0), part(&format!("tile.{two:?}"), 20.0)];
        let (mut away, mut elsewhere) = (Away::default(), Away::default());
        view::carry_tiles(vec![one]);
        assert_eq!(away.follow(both), None);
        assert_eq!(elsewhere.follow(|| vec![part("cpu", 0.0)]), None);
        view::carry_tiles(Vec::new());
        assert_eq!(away.follow(both), None);
        assert_eq!(elsewhere.follow(|| vec![part("cpu", 0.0)]), None);
        view::carry_tiles(vec![one]);
        assert_eq!(away.follow(both), None);
        view::carry_tiles(Vec::new());
        let after = || vec![part(&format!("tile.{two:?}"), 0.0)];
        assert_eq!(away.follow(after), Some(both()));
        assert_eq!(away.follow(after), None);
        // Both carried, both put back: nothing turns, both taken off: what was drawn is turned from.
        view::carry_tiles(vec![one, two]);
        assert_eq!(away.follow(both), None);
        view::carry_tiles(Vec::new());
        assert_eq!(away.follow(both), None);
        view::carry_tiles(vec![two, one]);
        assert_eq!(away.follow(both), None);
        view::carry_tiles(Vec::new());
        assert_eq!(away.follow(|| vec![part("cpu", 0.0)]), Some(both()));
        // Both carried, the one pressed first, the other alone taken off: it turns.
        view::carry_tiles(vec![two, one]);
        assert_eq!(away.follow(both), None);
        view::carry_tiles(Vec::new());
        assert_eq!(away.follow(|| vec![part(&format!("tile.{two:?}"), 0.0)]), Some(both()));
    }
}
