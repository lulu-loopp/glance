//! One layout turning into another, as a slide show's morph does: each
//! drawing recorded as named parts (the CPU's figure, the network's chart),
//! and between two drawings each part they share moved and resized from the
//! one to the other, what only one has faded in or out where it is.

use std::cell::RefCell;

use super::canvas::{Align, Canvas, Color, Fill, Font, Inks, Picture, Point};
use super::icons::Icon;

/// One thing drawn, in the coordinates it was recorded at.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `inked`: how wide the text drew (for where it is); `scale`: how much
    /// larger than its font it is drawn (moving between two sizes, it is
    /// drawn larger or smaller rather than set in a font for each).
    Text { text: String, font: Font, color: Color, x: f32, y: f32, width: f32, align: Align, inked: f32, scale: f32 },
    /// A note's words in Markdown, written in lines in their box (see `Canvas::markdown`).
    Markdown { text: String, font: Font, inks: Inks, x: f32, y: f32, w: f32, h: f32, scrolled: f32 },
    /// To a box, or (`part`) the part of it a fraction fills, from its bottom or its left (see `Canvas::clip_part`), what
    /// is drawn fading out over its last `fades` at its left and its right (see `Canvas::clip_fading`). `own`: begun by
    /// the thing drawn itself (what is filled of a bar), not by what it is drawn in: it goes where the thing goes.
    Clip { x: f32, y: f32, w: f32, h: f32, part: Option<(f32, bool)>, fades: (f32, f32), own: bool },
    Unclip,
    Fill { color: Color, x: f32, y: f32, w: f32, h: f32 },
    Rounded { color: Color, x: f32, y: f32, w: f32, h: f32, radius: f32 },
    Circle { color: Color, centre: Point, radius: f32 },
    Stroke { points: Vec<Point>, color: Color, width: f32, dashed: bool },
    Shape { points: Vec<Point>, fill: Fill },
    Outline { fill: Fill, x: f32, y: f32, w: f32, h: f32, radius: f32, line: f32 },
    Shadow { color: Color, x: f32, y: f32, w: f32, h: f32, radius: f32, blur: f32, drop: f32 },
    /// Frosted glass over what `below` draws (see `Canvas::frosted`).
    Frosted { x: f32, y: f32, w: f32, h: f32, radius: f32, blur: f32, below: Vec<Op> },
    Arc { centre: Point, radius: f32, from: f32, sweep: f32, color: Color, width: f32 },
    Icon { icon: Icon, centre: Point, size: f32, color: Color },
    Mark { mark: super::marks::Mark, centre: Point, size: f32, text: Color, opacity: f32 },
    Picture { picture: Picture, at: Bounds, within: Bounds, radius: f32, opacity: f32 },
}

/// A part of a drawing: what was drawn under one name, or one thing drawn
/// under none.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub key: Option<String>,
    pub ops: Vec<Op>,
}

/// A box: left, top, width, height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Bounds {
    fn lerp(self, to: Bounds, t: f32) -> Bounds {
        Bounds { x: lerp(self.x, to.x, t), y: lerp(self.y, to.y, t), w: lerp(self.w, to.w, t), h: lerp(self.h, to.h, t) }
    }

    fn union(self, other: Bounds) -> Bounds {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Bounds { x, y, w: (self.x + self.w).max(other.x + other.w) - x, h: (self.y + self.h).max(other.y + other.h) - y }
    }

    /// What of it is in `room`: none where they are apart.
    fn within(self, room: Bounds) -> Option<Bounds> {
        let (x, y) = (self.x.max(room.x), self.y.max(room.y));
        let (w, h) = ((self.x + self.w).min(room.x + room.w) - x, (self.y + self.h).min(room.y + room.h) - y);
        (w >= 0.0 && h >= 0.0).then_some(Bounds { x, y, w, h })
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_point(a: Point, b: Point, t: f32) -> Point {
    Point { x: lerp(a.x, b.x, t), y: lerp(a.y, b.y, t) }
}

fn lerp_fill(a: Fill, b: Fill, t: f32) -> Fill {
    match (a, b) {
        (Fill::Solid(a), Fill::Solid(b)) => Fill::Solid(a.mix(b, t)),
        (Fill::Down { top: at, from: af, bottom: ab, to: ato }, Fill::Down { top: bt, from: bf, bottom: bb, to: bto }) => {
            Fill::Down { top: lerp(at, bt, t), from: af.mix(bf, t), bottom: lerp(ab, bb, t), to: ato.mix(bto, t) }
        }
        (_, b) => b,
    }
}

/// From one box to another: each point scaled about the first's corner,
/// then moved to the second's; sizes (a font's, a line's width, a ring's
/// radius) scaled by `sizes`, so nothing is drawn squashed: a whole drawing
/// scaled evenly scales them with it, a part moved into another's box
/// keeps its own.
#[derive(Clone, Copy)]
struct Map {
    from: Bounds,
    to: Bounds,
    sizes: f32,
}

impl Map {
    fn sx(&self) -> f32 {
        if self.from.w > 0.01 { self.to.w / self.from.w } else { 1.0 }
    }

    fn sy(&self) -> f32 {
        if self.from.h > 0.01 { self.to.h / self.from.h } else { 1.0 }
    }

    fn point(&self, p: Point) -> Point {
        Point { x: self.to.x + (p.x - self.from.x) * self.sx(), y: self.to.y + (p.y - self.from.y) * self.sy() }
    }

    fn length(&self, l: f32) -> f32 {
        l * self.sizes
    }
}

impl Op {
    /// Where it draws; none for a clip's end.
    fn bounds(&self) -> Option<Bounds> {
        let of_points = |points: &[Point]| {
            let first = points.first()?;
            let b = points.iter().fold(Bounds { x: first.x, y: first.y, w: 0.0, h: 0.0 }, |b, p| b.union(Bounds { x: p.x, y: p.y, w: 0.0, h: 0.0 }));
            Some(b)
        };
        Some(match self {
            Op::Text { font, x, y, width, align, inked, scale, .. } => {
                let left = if *align == Align::End { x + width - inked } else { *x };
                Bounds { x: left, y: *y, w: *inked, h: font.size * scale * 1.25 }
            }
            Op::Clip { x, y, w, h, .. } | Op::Fill { x, y, w, h, .. } | Op::Rounded { x, y, w, h, .. } | Op::Outline { x, y, w, h, .. } | Op::Shadow { x, y, w, h, .. } | Op::Frosted { x, y, w, h, .. } | Op::Markdown { x, y, w, h, .. } => {
                Bounds { x: *x, y: *y, w: *w, h: *h }
            }
            Op::Circle { centre, radius, .. } | Op::Arc { centre, radius, .. } => Bounds { x: centre.x - radius, y: centre.y - radius, w: 2.0 * radius, h: 2.0 * radius },
            Op::Icon { centre, size, .. } | Op::Mark { centre, size, .. } => Bounds { x: centre.x - size / 2.0, y: centre.y - size / 2.0, w: *size, h: *size },
            Op::Picture { at, .. } => *at,
            Op::Stroke { points, .. } | Op::Shape { points, .. } => of_points(points)?,
            Op::Unclip => return None,
        })
    }

    /// Drawn `alpha` as strong.
    fn faded(mut self, alpha: f32) -> Op {
        let fade = |c: &mut Color| *c = c.alpha(alpha);
        let fade_fill = |f: &mut Fill| match f {
            Fill::Solid(c) => *c = c.alpha(alpha),
            Fill::Down { from, to, .. } => {
                *from = from.alpha(alpha);
                *to = to.alpha(alpha);
            }
        };
        match &mut self {
            Op::Text { color, .. } | Op::Fill { color, .. } | Op::Rounded { color, .. } | Op::Circle { color, .. } | Op::Stroke { color, .. } => fade(color),
            Op::Shadow { color, .. } | Op::Arc { color, .. } | Op::Icon { color, .. } => fade(color),
            Op::Shape { fill, .. } | Op::Outline { fill, .. } => fade_fill(fill),
            Op::Picture { opacity, .. } | Op::Mark { opacity, .. } => *opacity *= alpha,
            Op::Markdown { inks, .. } => *inks = Inks { words: inks.words.alpha(alpha), faint: inks.faint.alpha(alpha), accent: inks.accent.alpha(alpha) },
            Op::Frosted { below, .. } => *below = std::mem::take(below).into_iter().map(|op| op.faded(alpha)).collect(),
            Op::Clip { .. } | Op::Unclip => {}
        }
        self
    }

    /// Whether it shows at all: faded out past what a pixel can show, it
    /// does not (a clip, which shows nothing itself, always counts).
    fn shows(&self) -> bool {
        const LEAST: f32 = 0.5 / 255.0;
        let fill = |f: &Fill| match f {
            Fill::Solid(c) => c.a >= LEAST,
            Fill::Down { from, to, .. } => from.a >= LEAST || to.a >= LEAST,
        };
        match self {
            Op::Text { color, .. } | Op::Fill { color, .. } | Op::Rounded { color, .. } | Op::Circle { color, .. } | Op::Stroke { color, .. } => color.a >= LEAST,
            Op::Shadow { color, .. } | Op::Arc { color, .. } | Op::Icon { color, .. } => color.a >= LEAST,
            Op::Shape { fill: f, .. } | Op::Outline { fill: f, .. } => fill(f),
            Op::Picture { opacity, .. } | Op::Mark { opacity, .. } => *opacity >= LEAST,
            Op::Markdown { inks, .. } => inks.words.a >= LEAST,
            Op::Frosted { below, .. } => below.iter().any(|op| op.bounds().is_some() && op.shows()),
            Op::Clip { .. } | Op::Unclip => true,
        }
    }

    /// Moved from one box to another (see `Map`).
    fn mapped(&self, map: &Map) -> Op {
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            let p = map.point(Point { x, y });
            (p.x, p.y, w * map.sx(), h * map.sy())
        };
        match self.clone() {
            Op::Text { text, font, color, x, y, width, align, inked, scale } => {
                // Its box's start kept where the map puts it, its size kept true.
                let start = map.point(Point { x: if align == Align::End { x + width - inked } else { x }, y });
                let inked = map.length(inked);
                let width = width * map.sx();
                let x = if align == Align::End { start.x + inked - width } else { start.x };
                Op::Text { text, font, color, x, y: start.y, width, align, inked, scale: map.length(scale) }
            }
            Op::Clip { x, y, w, h, part, fades, own } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Clip { x, y, w, h, part, fades: (map.length(fades.0), map.length(fades.1)), own }
            }
            Op::Markdown { text, font, inks, x, y, w, h, scrolled } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Markdown { text, font: Font { size: map.length(font.size), ..font }, inks, x, y, w, h, scrolled: map.length(scrolled) }
            }
            Op::Unclip => Op::Unclip,
            Op::Fill { color, x, y, w, h } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Fill { color, x, y, w, h }
            }
            Op::Rounded { color, x, y, w, h, radius } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Rounded { color, x, y, w, h, radius: map.length(radius) }
            }
            Op::Outline { fill, x, y, w, h, radius, line } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Outline { fill, x, y, w, h, radius: map.length(radius), line: map.length(line) }
            }
            Op::Shadow { color, x, y, w, h, radius, blur, drop } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Shadow { color, x, y, w, h, radius: map.length(radius), blur: map.length(blur), drop: map.length(drop) }
            }
            Op::Frosted { x, y, w, h, radius, blur, below } => {
                let (x, y, w, h) = rect(x, y, w, h);
                Op::Frosted { x, y, w, h, radius: map.length(radius), blur: map.length(blur), below: below.iter().map(|op| op.mapped(map)).collect() }
            }
            Op::Circle { color, centre, radius } => Op::Circle { color, centre: map.point(centre), radius: map.length(radius) },
            Op::Arc { centre, radius, from, sweep, color, width } => Op::Arc { centre: map.point(centre), radius: map.length(radius), from, sweep, color, width: map.length(width) },
            Op::Icon { icon, centre, size, color } => Op::Icon { icon, centre: map.point(centre), size: map.length(size), color },
            Op::Mark { mark, centre, size, text, opacity } => Op::Mark { mark, centre: map.point(centre), size: map.length(size), text, opacity },
            Op::Picture { picture, at, within, radius, opacity } => {
                let bounds = |b: Bounds| {
                    let corner = map.point(Point { x: b.x, y: b.y });
                    Bounds { x: corner.x, y: corner.y, w: map.length(b.w), h: map.length(b.h) }
                };
                Op::Picture { picture, at: bounds(at), within: bounds(within), radius: map.length(radius), opacity }
            }
            Op::Stroke { points, color, width, dashed } => Op::Stroke { points: points.iter().map(|p| map.point(*p)).collect(), color, width: map.length(width), dashed },
            Op::Shape { points, fill } => {
                let fill = match fill {
                    Fill::Down { top, from, bottom, to } => Fill::Down { top: map.point(Point { x: 0.0, y: top }).y, from, bottom: map.point(Point { x: 0.0, y: bottom }).y, to },
                    solid => solid,
                };
                Op::Shape { points: points.iter().map(|p| map.point(*p)).collect(), fill }
            }
        }
    }

    /// Between `self` (at 0) and `to` (at 1), where the two are the same
    /// thing at two places and sizes: none where they are not. Words that
    /// changed fade from the old to the new on the box moving between.
    fn between(&self, to: &Op, t: f32) -> Option<Vec<Op>> {
        Some(match (self, to) {
            (
                Op::Text { text: at, font: af, color: ac, x: ax, y: ay, width: aw, align: aa, inked: ai, scale: asc },
                Op::Text { text: bt, font: bf, color: bc, x: bx, y: by, width: bw, align: ba, inked: bi, scale: bsc },
            ) if aa == ba => {
                let (x, y, width) = (lerp(*ax, *bx, t), lerp(*ay, *by, t), lerp(*aw, *bw, t));
                // The size it has on the way, each drawn at its own font
                // scaled to it.
                let size = lerp(af.size * asc, bf.size * bsc, t);
                if at == bt && af.family == bf.family && af.weight == bf.weight {
                    // In the font of the end it is nearer: either end drawn as it is.
                    let (color, inked) = ((*ac).mix(*bc, t), lerp(*ai, *bi, t));
                    let font = if t < 0.5 { *af } else { *bf };
                    vec![Op::Text { text: bt.clone(), font, color, x, y, width, align: *ba, inked, scale: size / font.size }]
                } else {
                    // Both on the box moving between, at the size it has there.
                    let old = Op::Text { text: at.clone(), font: *af, color: *ac, x, y, width, align: *aa, inked: *ai, scale: size / af.size };
                    let new = Op::Text { text: bt.clone(), font: *bf, color: *bc, x, y, width, align: *ba, inked: *bi, scale: size / bf.size };
                    vec![old.faded(1.0 - t), new.faded(t)]
                }
            }
            (Op::Clip { x: ax, y: ay, w: aw, h: ah, part: ap, fades: af, .. }, Op::Clip { x: bx, y: by, w: bw, h: bh, part: bp, fades: bf, own }) => {
                // (A part of the same kind each way, filled between; else as it comes to be.)
                let part = match (ap, bp) {
                    (Some((from, aup)), Some((to, bup))) if aup == bup => Some((lerp(*from, *to, t), *bup)),
                    _ => *bp,
                };
                vec![Op::Clip { x: lerp(*ax, *bx, t), y: lerp(*ay, *by, t), w: lerp(*aw, *bw, t), h: lerp(*ah, *bh, t), part, fades: (lerp(af.0, bf.0, t), lerp(af.1, bf.1, t)), own: *own }]
            }
            (Op::Unclip, Op::Unclip) => vec![Op::Unclip],
            // (The same words in the same inks: their box and size between; other words, each faded on its own way.)
            (Op::Markdown { text: at, font: af, inks: ai, x: ax, y: ay, w: aw, h: ah, scrolled: a_scrolled }, Op::Markdown { text: bt, font: bf, inks: bi, x: bx, y: by, w: bw, h: bh, scrolled: b_scrolled }) if at == bt && ai == bi && af.family == bf.family => {
                vec![Op::Markdown { text: bt.clone(), font: Font { size: lerp(af.size, bf.size, t), ..*bf }, inks: *bi, x: lerp(*ax, *bx, t), y: lerp(*ay, *by, t), w: lerp(*aw, *bw, t), h: lerp(*ah, *bh, t), scrolled: lerp(*a_scrolled, *b_scrolled, t) }]
            }
            (Op::Fill { color: ac, x: ax, y: ay, w: aw, h: ah }, Op::Fill { color: bc, x: bx, y: by, w: bw, h: bh }) => {
                vec![Op::Fill { color: (*ac).mix(*bc, t), x: lerp(*ax, *bx, t), y: lerp(*ay, *by, t), w: lerp(*aw, *bw, t), h: lerp(*ah, *bh, t) }]
            }
            (Op::Rounded { color: ac, x: ax, y: ay, w: aw, h: ah, radius: ar }, Op::Rounded { color: bc, x: bx, y: by, w: bw, h: bh, radius: br }) => vec![Op::Rounded {
                color: (*ac).mix(*bc, t),
                x: lerp(*ax, *bx, t),
                y: lerp(*ay, *by, t),
                w: lerp(*aw, *bw, t),
                h: lerp(*ah, *bh, t),
                radius: lerp(*ar, *br, t),
            }],
            (Op::Circle { color: ac, centre: acen, radius: ar }, Op::Circle { color: bc, centre: bcen, radius: br }) => {
                vec![Op::Circle { color: (*ac).mix(*bc, t), centre: lerp_point(*acen, *bcen, t), radius: lerp(*ar, *br, t) }]
            }
            (Op::Arc { centre: acen, radius: ar, from: af, sweep: asw, color: ac, width: aw }, Op::Arc { centre: bcen, radius: br, from: bf, sweep: bsw, color: bc, width: bw }) => {
                vec![Op::Arc {
                    centre: lerp_point(*acen, *bcen, t),
                    radius: lerp(*ar, *br, t),
                    from: lerp(*af, *bf, t),
                    sweep: lerp(*asw, *bsw, t),
                    color: (*ac).mix(*bc, t),
                    width: lerp(*aw, *bw, t),
                }]
            }
            (Op::Icon { icon: ai, centre: ac, size: asz, color: acol }, Op::Icon { icon: bi, centre: bc, size: bsz, color: bcol }) if ai == bi => {
                vec![Op::Icon { icon: *bi, centre: lerp_point(*ac, *bc, t), size: lerp(*asz, *bsz, t), color: (*acol).mix(*bcol, t) }]
            }
            (Op::Mark { mark: am, centre: ac, size: asz, text: at, opacity: ao }, Op::Mark { mark: bm, centre: bc, size: bsz, text: bt, opacity: bo }) if am == bm => {
                vec![Op::Mark { mark: *bm, centre: lerp_point(*ac, *bc, t), size: lerp(*asz, *bsz, t), text: (*at).mix(*bt, t), opacity: lerp(*ao, *bo, t) }]
            }
            (Op::Picture { picture: ap, at: aa, within: aw, radius: ar, opacity: ao }, Op::Picture { picture: bp, at: ba, within: bw, radius: br, opacity: bo }) if ap == bp => {
                let bounds = |a: &Bounds, b: &Bounds| Bounds { x: lerp(a.x, b.x, t), y: lerp(a.y, b.y, t), w: lerp(a.w, b.w, t), h: lerp(a.h, b.h, t) };
                vec![Op::Picture { picture: bp.clone(), at: bounds(aa, ba), within: bounds(aw, bw), radius: lerp(*ar, *br, t), opacity: lerp(*ao, *bo, t) }]
            }
            (Op::Stroke { points: ap, color: ac, width: aw, dashed: ad }, Op::Stroke { points: bp, color: bc, width: bw, dashed: bd }) if ad == bd => {
                let color = (*ac).mix(*bc, t);
                let width = lerp(*aw, *bw, t);
                if ap.len() == bp.len() {
                    vec![Op::Stroke { points: ap.iter().zip(bp).map(|(a, b)| lerp_point(*a, *b, t)).collect(), color, width, dashed: *bd }]
                } else {
                    // The same line, sampled otherwise: the new one, on its way
                    // from where the old one was.
                    let (from, to) = (self.bounds()?, to.bounds()?);
                    let map = Map { from: to, to: from.lerp(to, t), sizes: 1.0 };
                    vec![Op::Stroke { points: bp.iter().map(|p| map.point(*p)).collect(), color, width, dashed: *bd }]
                }
            }
            (Op::Shape { points: ap, fill: af }, Op::Shape { points: bp, fill: bf }) => {
                let fill = lerp_fill(*af, *bf, t);
                if ap.len() == bp.len() {
                    vec![Op::Shape { points: ap.iter().zip(bp).map(|(a, b)| lerp_point(*a, *b, t)).collect(), fill }]
                } else {
                    let (from, to) = (self.bounds()?, to.bounds()?);
                    let map = Map { from: to, to: from.lerp(to, t), sizes: 1.0 };
                    vec![Op::Shape { points: bp.iter().map(|p| map.point(*p)).collect(), fill }]
                }
            }
            (Op::Outline { fill: af, x: ax, y: ay, w: aw, h: ah, radius: ar, line: al }, Op::Outline { fill: bf, x: bx, y: by, w: bw, h: bh, radius: br, line: bl }) => {
                vec![Op::Outline {
                    fill: lerp_fill(*af, *bf, t),
                    x: lerp(*ax, *bx, t),
                    y: lerp(*ay, *by, t),
                    w: lerp(*aw, *bw, t),
                    h: lerp(*ah, *bh, t),
                    radius: lerp(*ar, *br, t),
                    line: lerp(*al, *bl, t),
                }]
            }
            (Op::Shadow { color: ac, x: ax, y: ay, w: aw, h: ah, radius: ar, blur: ab, drop: ad }, Op::Shadow { color: bc, x: bx, y: by, w: bw, h: bh, radius: br, blur: bb, drop: bd }) => vec![Op::Shadow {
                color: (*ac).mix(*bc, t),
                x: lerp(*ax, *bx, t),
                y: lerp(*ay, *by, t),
                w: lerp(*aw, *bw, t),
                h: lerp(*ah, *bh, t),
                radius: lerp(*ar, *br, t),
                blur: lerp(*ab, *bb, t),
                drop: lerp(*ad, *bd, t),
            }],
            // (The same pane each way, over the same things: they move between with it.)
            (Op::Frosted { x: ax, y: ay, w: aw, h: ah, radius: ar, blur: ab, below: abelow }, Op::Frosted { x: bx, y: by, w: bw, h: bh, radius: br, blur: bb, below: bbelow }) if abelow.len() == bbelow.len() => {
                let below = abelow.iter().zip(bbelow).map(|(a, b)| a.between(b, t)).collect::<Option<Vec<Vec<Op>>>>()?.concat();
                vec![Op::Frosted { x: lerp(*ax, *bx, t), y: lerp(*ay, *by, t), w: lerp(*aw, *bw, t), h: lerp(*ah, *bh, t), radius: lerp(*ar, *br, t), blur: lerp(*ab, *bb, t), below }]
            }
            _ => return None,
        })
    }

    fn draw(&self, canvas: &dyn Canvas) {
        match self {
            Op::Text { text, font, color, x, y, width, align, scale, .. } if (scale - 1.0).abs() < 1e-3 => canvas.text(text, *font, *color, *x, *y, *width, *align),
            Op::Text { text, font, color, x, y, width, align, scale, .. } => canvas.text_scaled(text, *font, *color, *x, *y, *width, *align, *scale),
            Op::Markdown { text, font, inks, x, y, w, h, scrolled } => canvas.markdown(text, *font, *inks, *x, *y, *w, *h, *scrolled),
            Op::Clip { x, y, w, h, part: None, fades, .. } => canvas.clip_fading(*x, *y, *w, *h, *fades),
            Op::Clip { x, y, w, h, part: Some((fraction, up)), .. } => canvas.clip_part(*x, *y, *w, *h, *fraction, *up),
            Op::Unclip => canvas.unclip(),
            Op::Fill { color, x, y, w, h } => canvas.fill(*color, *x, *y, *w, *h),
            Op::Rounded { color, x, y, w, h, radius } => canvas.fill_rounded(*color, *x, *y, *w, *h, *radius),
            Op::Circle { color, centre, radius } => canvas.fill_circle(*color, *centre, *radius),
            Op::Stroke { points, color, width, dashed: false } => canvas.stroke(points, *color, *width),
            Op::Stroke { points, color, width, dashed: true } => canvas.stroke_dashed(points, *color, *width),
            Op::Shape { points, fill } => canvas.fill_shape(points, *fill),
            Op::Outline { fill, x, y, w, h, radius, line } => canvas.stroke_rounded(*fill, *x, *y, *w, *h, *radius, *line),
            Op::Shadow { color, x, y, w, h, radius, blur, drop } => canvas.shadow(*color, *x, *y, *w, *h, *radius, *blur, *drop),
            Op::Frosted { x, y, w, h, radius, blur, below } => canvas.frosted(*x, *y, *w, *h, *radius, *blur, &|canvas| below.iter().for_each(|op| op.draw(canvas))),
            Op::Arc { centre, radius, from, sweep, color, width } => canvas.arc(*centre, *radius, *from, *sweep, *color, *width),
            Op::Icon { icon, centre, size, color } => canvas.icon(*icon, *centre, *size, *color),
            Op::Mark { mark, centre, size, text, opacity } => canvas.mark(*mark, *centre, *size, *text, *opacity),
            Op::Picture { picture, at, within, radius, opacity } => canvas.picture_within(picture, (at.x, at.y, at.w, at.h), (within.x, within.y, within.w, within.h, *radius), *opacity),
        }
    }
}

impl Part {
    /// Where it draws (what it draws, not the room it is cut to).
    fn bounds(&self) -> Option<Bounds> {
        self.ops.iter().filter(|op| !matches!(op, Op::Clip { .. })).filter_map(Op::bounds).reduce(Bounds::union)
    }

    /// It with no clip: drawn whole, out of the room it was cut to (a thing carried off its lane, see `carry`).
    pub fn unclipped(&self) -> Part {
        Part { key: self.key.clone(), ops: self.ops.iter().filter(|op| !matches!(op, Op::Clip { .. } | Op::Unclip)).cloned().collect() }
    }

    /// It moved by `map`, the rooms it is drawn in where they are, what it is cut to itself with it. (Left where that was,
    /// what is filled of a bar was cut away till the bar had come there: the cores' bars stood empty.)
    fn mapped_within(&self, map: &Map) -> Part {
        Part { key: self.key.clone(), ops: self.ops.iter().map(|op| if matches!(op, Op::Clip { own: false, .. }) { op.clone() } else { op.mapped(map) }).collect() }
    }

    /// Where it draws: left, top, width, height (for tests of where things are).
    #[cfg(test)]
    pub(crate) fn extent(&self) -> Option<(f32, f32, f32, f32)> {
        self.bounds().map(|b| (b.x, b.y, b.w, b.h))
    }

    /// The words it writes, each with where it writes them: left, top, width, height (for tests of where things are).
    #[cfg(test)]
    pub(crate) fn words(&self) -> Vec<(String, (f32, f32, f32, f32))> {
        self.ops
            .iter()
            .filter_map(|op| match op {
                Op::Text { text, .. } if !text.is_empty() => op.bounds().map(|b| (text.clone(), (b.x, b.y, b.w, b.h))),
                _ => None,
            })
            .collect()
    }

    /// What of it shows (see `Op::shows`), clips left round nothing
    /// dropped; nothing, if none of it does. A turn broken off by another
    /// starts from what showed, so what has faded out is not carried on
    /// from turn to turn.
    fn shown(self) -> Option<Part> {
        let mut ops: Vec<Op> = Vec::with_capacity(self.ops.len());
        for op in self.ops.into_iter().filter(Op::shows) {
            if matches!(op, Op::Unclip) && matches!(ops.last(), Some(Op::Clip { .. })) {
                ops.pop();
                continue;
            }
            ops.push(op);
        }
        ops.iter().any(|op| !matches!(op, Op::Clip { .. } | Op::Unclip)).then_some(Part { key: self.key, ops })
    }

    /// Whether it is the panel's bar or a part of it (see `view::paint_bar`).
    pub fn of_bar(&self) -> bool {
        self.key.as_deref().is_some_and(|key| key == "bar" || key.starts_with("bar/"))
    }

    pub fn faded(&self, alpha: f32) -> Part {
        Part { key: self.key.clone(), ops: self.ops.iter().map(|op| op.clone().faded(alpha)).collect() }
    }

    fn mapped(&self, map: &Map) -> Part {
        Part { key: self.key.clone(), ops: self.ops.iter().map(|op| op.mapped(map)).collect() }
    }

    /// It drawn `by` (across, down) from where it is.
    pub fn moved(&self, by: (f32, f32)) -> Part {
        self.mapped(&Map { from: Bounds { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, to: Bounds { x: by.0, y: by.1, w: 1.0, h: 1.0 }, sizes: 1.0 })
    }

    /// Between `self` (at 0) and `to` (at 1): thing by thing where the two
    /// are drawn alike; else the whole of each on its way from its box to
    /// the other's, the one fading out as the other fades in.
    fn between(&self, to: &Part, t: f32) -> Part {
        if self.ops.len() == to.ops.len() {
            let alike: Option<Vec<Vec<Op>>> = self.ops.iter().zip(&to.ops).map(|(a, b)| a.between(b, t)).collect();
            if let Some(ops) = alike {
                return Part { key: to.key.clone(), ops: ops.into_iter().flatten().collect() };
            }
        }
        let (Some(from), Some(into)) = (self.bounds(), to.bounds()) else { return to.faded(t) };
        let midway = from.lerp(into, t);
        let mut ops = self.mapped_within(&Map { from, to: midway, sizes: 1.0 }).faded(1.0 - t).ops;
        ops.extend(to.mapped_within(&Map { from: into, to: midway, sizes: 1.0 }).faded(t).ops);
        Part { key: to.key.clone(), ops }
    }
}

/// The drawing between `from` (at 0) and `to` (at 1): each part `to` has
/// on its way from where `from` had it, or fading in; each part only
/// `from` had fading out where it was.
pub fn between(from: &[Part], to: &[Part], t: f32) -> Vec<Part> {
    let t = t.clamp(0.0, 1.0);
    let mut used = vec![false; from.len()];
    let mut parts: Vec<Part> = to
        .iter()
        .map(|part| {
            let mine = part.key.as_ref().and_then(|key| (0..from.len()).find(|&i| !used[i] && from[i].key.as_ref() == Some(key)));
            match mine {
                Some(i) => {
                    used[i] = true;
                    from[i].between(part, t)
                }
                None => part.faded(t),
            }
        })
        .collect();
    parts.extend(from.iter().zip(&used).filter(|(_, used)| !**used).map(|(part, _)| part.faded(1.0 - t)));
    parts.into_iter().filter_map(Part::shown).collect()
}

/// Draws `parts`, every clip ended.
pub fn draw(canvas: &dyn Canvas, parts: &[Part]) {
    let mut clips = 0usize;
    for op in parts.iter().flat_map(|part| &part.ops) {
        match op {
            Op::Clip { .. } => clips += 1,
            Op::Unclip if clips == 0 => continue,
            Op::Unclip => clips -= 1,
            _ => {}
        }
        op.draw(canvas);
    }
    for _ in 0..clips {
        canvas.unclip();
    }
}

/// A canvas that draws nothing but records what is drawn on it, by the
/// names it is told (see `Canvas::key`), scaled by `scale` and moved by
/// `at`; it measures with `measure`. What is drawn unnamed is named by the
/// scope it is drawn in (see `Canvas::scope`).
///
/// Each part is whole by itself: what it draws within a clip is drawn within it in the part itself, whatever part the
/// clip was begun in (a lane's things, each a part of its own, are cut to the lane's room as it is begun in the lane's
/// part). Parts are drawn one after another, each name's things together, so a clip recorded only where it was begun
/// cut nothing of another part's (a turning panel drew a station's things over the lanes round it).
pub struct Recorder<'a> {
    measure: &'a dyn Canvas,
    scale: f32,
    at: (f32, f32),
    key: RefCell<Option<String>>,
    /// The scopes it is drawn in, each named whole (within those it is in).
    scopes: RefCell<Vec<String>>,
    parts: RefCell<Vec<Part>>,
    /// The clips drawn within now, outermost first, each with the name it was begun under.
    clips: RefCell<Vec<(Option<String>, Op)>>,
    /// The clips each part (by its place in `parts`) has begun and not ended.
    begun: RefCell<Vec<Vec<(Option<String>, Op)>>>,
}

impl<'a> Recorder<'a> {
    pub fn new(measure: &'a dyn Canvas, scale: f32, at: (f32, f32)) -> Self {
        Recorder { measure, scale, at, key: RefCell::new(None), scopes: RefCell::new(Vec::new()), parts: RefCell::new(Vec::new()), clips: RefCell::new(Vec::new()), begun: RefCell::new(Vec::new()) }
    }

    /// What was drawn: each name's things together, as one part, where the
    /// name was first used, each clip it begun ended in it.
    pub fn parts(self) -> Vec<Part> {
        let mut parts = self.parts.into_inner();
        for (part, begun) in parts.iter_mut().zip(self.begun.into_inner()) {
            part.ops.extend(begun.iter().map(|_| Op::Unclip));
        }
        parts
    }

    fn mapped(&self, op: Op) -> Op {
        let map = Map { from: Bounds { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, to: Bounds { x: self.at.0, y: self.at.1, w: self.scale, h: self.scale }, sizes: self.scale };
        op.mapped(&map)
    }

    /// The name drawn under now.
    fn name(&self) -> Option<String> {
        self.key.borrow().clone().or_else(|| self.scopes.borrow().last().cloned())
    }

    /// `op` (a clip) drawn within from here on.
    fn begin(&self, op: Op) {
        let clip = (self.name(), self.mapped(op));
        self.clips.borrow_mut().push(clip);
    }

    /// `op` (drawn, not a clip) recorded in the part of the name drawn under, within the clips drawn within now: those
    /// that part has begun that are not ended there first, and those it has not begun there.
    fn push(&self, op: Op) {
        let op = self.mapped(op);
        let key = self.name();
        let mut parts = self.parts.borrow_mut();
        let mut begun = self.begun.borrow_mut();
        let at = match key.as_ref().and_then(|key| parts.iter().position(|part| part.key.as_ref() == Some(key))) {
            Some(at) => at,
            None => {
                parts.push(Part { key, ops: Vec::new() });
                begun.push(Vec::new());
                parts.len() - 1
            }
        };
        let clips = self.clips.borrow();
        let kept = begun[at].iter().zip(clips.iter()).take_while(|(a, b)| a == b).count();
        let part = &mut parts[at];
        part.ops.extend((kept..begun[at].len()).map(|_| Op::Unclip));
        part.ops.extend(clips[kept..].iter().map(|(by, clip)| match clip {
            Op::Clip { x, y, w, h, part: filled, fades, .. } => Op::Clip { x: *x, y: *y, w: *w, h: *h, part: *filled, fades: *fades, own: *by == part.key },
            other => other.clone(),
        }));
        begun[at] = clips.clone();
        part.ops.push(op);
    }
}

impl Canvas for Recorder<'_> {
    fn text(&self, text: &str, font: Font, color: Color, x: f32, y: f32, width: f32, align: Align) {
        let inked = self.measure.measure(text, font).min(width);
        self.push(Op::Text { text: text.into(), font, color, x, y, width, align, inked, scale: 1.0 });
    }

    fn text_scaled(&self, text: &str, font: Font, color: Color, x: f32, y: f32, width: f32, align: Align, scale: f32) {
        let inked = (self.measure.measure(text, font) * scale).min(width);
        self.push(Op::Text { text: text.into(), font, color, x, y, width, align, inked, scale });
    }

    fn markdown(&self, text: &str, font: Font, inks: Inks, x: f32, y: f32, w: f32, h: f32, scrolled: f32) {
        self.push(Op::Markdown { text: text.into(), font, inks, x, y, w, h, scrolled });
    }

    fn markdown_tall(&self, text: &str, font: Font, width: f32) -> f32 {
        self.measure.markdown_tall(text, font, width)
    }

    fn measure(&self, text: &str, font: Font) -> f32 {
        self.measure.measure(text, font)
    }

    fn baseline(&self, font: Font) -> (f32, f32) {
        self.measure.baseline(font)
    }

    fn ink(&self, text: &str, font: Font) -> (f32, f32) {
        self.measure.ink(text, font)
    }

    // (A clip is begun in each part as that part draws within it: see `push`.)
    fn clip(&self, x: f32, y: f32, w: f32, h: f32) {
        self.begin(Op::Clip { x, y, w, h, part: None, fades: (0.0, 0.0), own: false });
    }

    fn clip_part(&self, x: f32, y: f32, w: f32, h: f32, fraction: f32, up: bool) {
        self.begin(Op::Clip { x, y, w, h, part: Some((fraction, up)), fades: (0.0, 0.0), own: false });
    }

    fn clip_fading(&self, x: f32, y: f32, w: f32, h: f32, fades: (f32, f32)) {
        self.begin(Op::Clip { x, y, w, h, part: None, fades, own: false });
    }

    fn unclip(&self) {
        self.clips.borrow_mut().pop();
    }

    fn fill(&self, color: Color, x: f32, y: f32, w: f32, h: f32) {
        self.push(Op::Fill { color, x, y, w, h });
    }

    fn fill_rounded(&self, color: Color, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        self.push(Op::Rounded { color, x, y, w, h, radius });
    }

    fn fill_circle(&self, color: Color, centre: Point, radius: f32) {
        self.push(Op::Circle { color, centre, radius });
    }

    fn stroke(&self, points: &[Point], color: Color, width: f32) {
        self.push(Op::Stroke { points: points.to_vec(), color, width, dashed: false });
    }

    fn stroke_dashed(&self, points: &[Point], color: Color, width: f32) {
        self.push(Op::Stroke { points: points.to_vec(), color, width, dashed: true });
    }

    fn fill_shape(&self, points: &[Point], fill: Fill) {
        self.push(Op::Shape { points: points.to_vec(), fill });
    }

    fn stroke_rounded(&self, fill: Fill, x: f32, y: f32, w: f32, h: f32, radius: f32, line: f32) {
        self.push(Op::Outline { fill, x, y, w, h, radius, line });
    }

    fn shadow(&self, color: Color, x: f32, y: f32, w: f32, h: f32, radius: f32, blur: f32, drop: f32) {
        self.push(Op::Shadow { color, x, y, w, h, radius, blur, drop });
    }

    fn frosted(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, blur: f32, below: &dyn Fn(&dyn Canvas)) {
        // (What is under recorded where it is drawn, unmoved: moved with the pane, as it is pushed. Put on pixels as
        // this is.)
        let under = Recorder::new(self, 1.0, (0.0, 0.0));
        below(&under);
        let below = under.parts().into_iter().flat_map(|part| part.ops).collect();
        self.push(Op::Frosted { x, y, w, h, radius, blur, below });
    }

    fn arc(&self, centre: Point, radius: f32, from: f32, sweep: f32, color: Color, width: f32) {
        self.push(Op::Arc { centre, radius, from, sweep, color, width });
    }

    fn icon(&self, icon: Icon, centre: Point, size: f32, color: Color) {
        self.push(Op::Icon { icon, centre, size, color });
    }

    fn mark(&self, mark: super::marks::Mark, centre: Point, size: f32, text: Color, opacity: f32) {
        self.push(Op::Mark { mark, centre, size, text, opacity });
    }

    fn pixels_per_dip(&self) -> f32 {
        self.measure.pixels_per_dip() * self.scale
    }

    /// As the canvas it is played on puts the box on pixels, where that is in what is recorded: what is drawn from it
    /// (words centred in a box, a track's parts) played back where it is drawn as it is.
    fn on_pixels(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let ((at_x, at_y), scale) = (self.at, self.scale);
        let (x, y, w, h) = self.measure.on_pixels(at_x + x * scale, at_y + y * scale, w * scale, h * scale);
        ((x - at_x) / scale, (y - at_y) / scale, w / scale, h / scale)
    }

    fn picture_within(&self, picture: &Picture, at: (f32, f32, f32, f32), within: (f32, f32, f32, f32, f32), opacity: f32) {
        let at = Bounds { x: at.0, y: at.1, w: at.2, h: at.3 };
        self.push(Op::Picture { picture: picture.clone(), at, within: Bounds { x: within.0, y: within.1, w: within.2, h: within.3 }, radius: within.4, opacity });
    }

    fn key(&self, key: &str) {
        *self.key.borrow_mut() = (!key.is_empty()).then(|| key.to_string());
    }

    fn scope(&self, name: &str) {
        let mut scopes = self.scopes.borrow_mut();
        let whole = match scopes.last() {
            Some(within) => format!("{within}/{name}"),
            None => name.to_string(),
        };
        scopes.push(whole);
    }

    fn unscope(&self) {
        self.scopes.borrow_mut().pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::canvas::Family;

    const INK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

    /// Measures text as so many DIPs a byte, its pixels one and a half DIPs (a 150% screen): what is put on pixels is.
    struct Measure;
    impl Canvas for Measure {
        fn text(&self, _: &str, _: Font, _: Color, _: f32, _: f32, _: f32, _: Align) {}
        fn markdown(&self, _: &str, _: Font, _: Inks, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn markdown_tall(&self, _: &str, _: Font, _: f32) -> f32 {
            0.0
        }
        fn measure(&self, text: &str, _: Font) -> f32 {
            text.len() as f32
        }
        fn baseline(&self, _: Font) -> (f32, f32) {
            (10.0, 2.0)
        }
        fn ink(&self, _: &str, _: Font) -> (f32, f32) {
            (2.0, 10.0)
        }
        fn clip(&self, _: f32, _: f32, _: f32, _: f32) {}
        fn unclip(&self) {}
        fn fill(&self, _: Color, _: f32, _: f32, _: f32, _: f32) {}
        fn fill_rounded(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn fill_circle(&self, _: Color, _: Point, _: f32) {}
        fn stroke(&self, _: &[Point], _: Color, _: f32) {}
        fn stroke_dashed(&self, _: &[Point], _: Color, _: f32) {}
        fn fill_shape(&self, _: &[Point], _: Fill) {}
        fn stroke_rounded(&self, _: Fill, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn shadow(&self, _: Color, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn frosted(&self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32, _: &dyn Fn(&dyn Canvas)) {}
        fn arc(&self, _: Point, _: f32, _: f32, _: f32, _: Color, _: f32) {}
        fn icon(&self, _: Icon, _: Point, _: f32, _: Color) {}
        fn mark(&self, _: super::super::marks::Mark, _: Point, _: f32, _: Color, _: f32) {}
        fn picture_within(&self, _: &Picture, _: (f32, f32, f32, f32), _: (f32, f32, f32, f32, f32), _: f32) {}
        fn on_pixels(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
            let on = |v: f32| (v * 1.5).round() / 1.5;
            (on(x), on(y), on(x + w) - on(x), on(y + h) - on(y))
        }
    }

    fn text(key: &str, text: &str, x: f32, y: f32, size: f32) -> Part {
        let font = Font::new(Family::Inter, size, 600.0);
        Part { key: Some(key.into()), ops: vec![Op::Text { text: text.into(), font, color: INK, x, y, width: 100.0, align: Align::Start, inked: size * text.len() as f32 * 0.5, scale: 1.0 }] }
    }

    #[test]
    fn a_part_both_have_moves_and_resizes_between_them() {
        let from = [text("cpu.value", "18", 10.0, 20.0, 40.0)];
        let to = [text("cpu.value", "18", 110.0, 60.0, 14.0)];
        let half = between(&from, &to, 0.5);
        let Op::Text { x, y, font, color, scale, .. } = &half[0].ops[0] else { panic!() };
        // Drawn at 27, from the font of an end made larger or smaller.
        assert_eq!((*x, *y, font.size * scale, color.a), (60.0, 40.0, 27.0, 1.0));
        assert_eq!(between(&from, &to, 1.0), to);
        assert_eq!(between(&from, &to, 0.0)[0].ops[0], from[0].ops[0]);
    }

    #[test]
    fn turns_broken_off_again_and_again_carry_on_only_what_shows() {
        // Two drawings of one part that do not match thing by thing: each
        // turn between them holds both; one broken off at its middle again
        // and again starts from what showed, the faded out let go of.
        let one = text("cpu.value", "18", 0.0, 0.0, 20.0);
        let two = Part { key: one.key.clone(), ops: vec![one.ops[0].clone(), Op::Fill { color: INK, x: 0.0, y: 30.0, w: 40.0, h: 4.0 }] };
        let mut drawn = vec![one.clone()];
        let mut most = 0;
        for turn in 0..200 {
            let to = if turn % 2 == 0 { &two } else { &one };
            drawn = between(&drawn, std::slice::from_ref(to), 0.5);
            most = most.max(drawn.iter().map(|part| part.ops.len()).sum::<usize>());
        }
        assert!(most < 40, "{most} things drawn");
    }

    #[test]
    fn every_kind_of_thing_drawn_alike_each_way_stays_as_it_is_on_the_way() {
        // (A kind with no way between fell back to the whole part fading out and in again: drawn alike at both ends, the
        // volume's knob, shadowed, showed through itself halfway as a panel turned.)
        let font = Font::new(Family::Inter, 12.0, 500.0);
        let at = Point { x: 10.0, y: 20.0 };
        let fill = Fill::Down { top: 0.0, from: INK, bottom: 10.0, to: INK };
        let picture = Picture { key: 7, size: (1, 1), pixels: std::sync::Arc::new(vec![0; 4]) };
        let within = Bounds { x: 0.0, y: 0.0, w: 10.0, h: 10.0 };
        let ops = [
            Op::Text { text: "18".into(), font, color: INK, x: 1.0, y: 2.0, width: 40.0, align: Align::Start, inked: 10.0, scale: 1.0 },
            Op::Markdown { text: "**18**".into(), font, inks: Inks { words: INK, faint: INK, accent: INK }, x: 1.0, y: 2.0, w: 40.0, h: 20.0, scrolled: 0.0 },
            Op::Clip { x: 0.0, y: 0.0, w: 40.0, h: 20.0, part: Some((0.5, false)), fades: (0.0, 4.0), own: false },
            Op::Fill { color: INK, x: 0.0, y: 0.0, w: 4.0, h: 4.0 },
            Op::Rounded { color: INK, x: 0.0, y: 0.0, w: 4.0, h: 4.0, radius: 2.0 },
            Op::Circle { color: INK, centre: at, radius: 3.0 },
            Op::Stroke { points: vec![at, Point { x: 30.0, y: 40.0 }], color: INK, width: 1.0, dashed: true },
            Op::Shape { points: vec![at, Point { x: 30.0, y: 40.0 }, Point { x: 10.0, y: 40.0 }], fill },
            Op::Outline { fill, x: 0.0, y: 0.0, w: 4.0, h: 4.0, radius: 2.0, line: 1.0 },
            Op::Shadow { color: INK, x: 0.0, y: 0.0, w: 20.0, h: 14.0, radius: 7.0, blur: 5.0, drop: 1.5 },
            Op::Frosted { x: 0.0, y: 0.0, w: 20.0, h: 14.0, radius: 7.0, blur: 20.0, below: vec![Op::Fill { color: INK, x: 0.0, y: 0.0, w: 4.0, h: 4.0 }] },
            Op::Arc { centre: at, radius: 8.0, from: 0.0, sweep: 1.0, color: INK, width: 2.0 },
            Op::Icon { icon: Icon::Volume, centre: at, size: 16.0, color: INK },
            Op::Mark { mark: super::super::marks::Mark::Claude, centre: at, size: 16.0, text: INK, opacity: 1.0 },
            Op::Picture { picture, at: within, within, radius: 4.0, opacity: 1.0 },
        ];
        // (Every kind there is: one not listed here is not told of. A clip is ended as it is drawn, round something.)
        for op in &ops {
            match op {
                Op::Text { .. } | Op::Markdown { .. } | Op::Clip { .. } | Op::Unclip | Op::Fill { .. } | Op::Rounded { .. } | Op::Circle { .. } | Op::Stroke { .. } | Op::Shape { .. } | Op::Outline { .. } | Op::Shadow { .. } | Op::Frosted { .. } | Op::Arc { .. } | Op::Icon { .. } | Op::Mark { .. } | Op::Picture { .. } => {}
            }
        }
        let dot = Op::Fill { color: INK, x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
        for op in ops {
            let drawn = if matches!(op, Op::Clip { .. }) { vec![op.clone(), dot.clone(), Op::Unclip] } else { vec![dot.clone(), op.clone()] };
            let part = [Part { key: Some("volume.track".into()), ops: drawn }];
            assert_eq!(between(&part, &part, 0.5), part, "{op:?}");
        }
    }

    #[test]
    fn what_only_one_has_fades_where_it_is() {
        let from = [text("cpu.label", "CPU", 0.0, 0.0, 12.0)];
        let to = [text("gpu.label", "GPU", 50.0, 0.0, 12.0)];
        let quarter = between(&from, &to, 0.25);
        let alpha = |part: &Part| match &part.ops[0] {
            Op::Text { color, x, .. } => (color.a, *x),
            _ => panic!(),
        };
        assert_eq!(alpha(&quarter[0]), (0.25, 50.0));
        assert_eq!(alpha(&quarter[1]), (0.75, 0.0));
    }

    #[test]
    fn changed_words_fade_from_one_to_the_other_as_they_move() {
        let from = [text("cpu.detail", "52 °C", 0.0, 0.0, 12.0)];
        let to = [text("cpu.detail", "52°", 40.0, 10.0, 12.0)];
        let half = between(&from, &to, 0.5);
        assert_eq!(half[0].ops.len(), 2);
        let place = |op: &Op| match op {
            Op::Text { text, color, x, y, .. } => (text.clone(), color.a, *x, *y),
            _ => panic!(),
        };
        assert_eq!(place(&half[0].ops[0]), ("52 °C".into(), 0.5, 20.0, 5.0));
        assert_eq!(place(&half[0].ops[1]), ("52°".into(), 0.5, 20.0, 5.0));
    }

    #[test]
    fn parts_drawn_otherwise_move_whole_from_box_to_box() {
        let line = |points: &[(f32, f32)]| Op::Stroke { points: points.iter().map(|&(x, y)| Point { x, y }).collect(), color: INK, width: 2.0, dashed: false };
        let from = [Part { key: Some("cpu.chart".into()), ops: vec![Op::Fill { color: INK, x: 0.0, y: 0.0, w: 1.0, h: 100.0 }, line(&[(0.0, 0.0), (100.0, 100.0)])] }];
        let to = [Part { key: Some("cpu.chart".into()), ops: vec![line(&[(200.0, 0.0), (220.0, 10.0), (240.0, 20.0)])] }];
        let half = between(&from, &to, 0.5);
        // The old (the rule and the line) and the new, each mapped onto the
        // box halfway between: from (0, 0, 100, 100) and (200, 0, 40, 20).
        let Op::Stroke { points, .. } = &half[0].ops.last().unwrap() else { panic!() };
        assert_eq!(points[0], Point { x: 100.0, y: 0.0 });
        assert_eq!(points[2], Point { x: 170.0, y: 60.0 });
    }

    #[test]
    fn words_moved_with_a_part_into_another_box_keep_their_size() {
        let font = Font::new(Family::Inter, 12.0, 500.0);
        let words = |text: &str, x: f32| Op::Text { text: text.into(), font, color: INK, x, y: 0.0, width: 40.0, align: Align::Start, inked: 10.0, scale: 1.0 };
        let from = [Part { key: Some("network.a.mark".into()), ops: vec![words("↓", 0.0)] }];
        let to = [Part { key: Some("network.a.mark".into()), ops: vec![Op::Fill { color: INK, x: 100.0, y: 6.0, w: 10.0, h: 2.0 }, words("下载", 115.0)] }];
        for part in between(&from, &to, 0.7) {
            for op in part.ops {
                if let Op::Text { font, scale, .. } = op {
                    assert_eq!(font.size * scale, 12.0);
                }
            }
        }
    }

    #[test]
    fn what_is_recorded_is_put_on_the_pixels_it_is_played_on() {
        // (Recorded unput, words centred in a box stood up to a pixel off where they are drawn as they are, and went
        // back as the turn ended: the search's words, as a panel turned when a thing was pinned.)
        let font = Font::new(Family::Inter, 14.0, 400.0);
        let recorder = Recorder::new(&Measure, 1.0, (5.0, 5.3));
        recorder.text("搜索", font, INK, 0.0, recorder.line_in(font, 10.2, 36.0), 50.0, Align::Start);
        let (x, y, w, h) = recorder.on_pixels(0.1, 20.4, 30.0, 3.3);
        recorder.fill(INK, x, y, w, h);
        let ops = recorder.parts().into_iter().flat_map(|part| part.ops).collect::<Vec<_>>();
        let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        let Op::Text { y, .. } = ops[0] else { panic!() };
        assert!(near(&[y], &[Measure.line_in(font, 15.5, 36.0)]), "{y}");
        let Op::Fill { x, y, w, h, .. } = ops[1] else { panic!() };
        let (px, py, pw, ph) = Measure.on_pixels(5.1, 25.7, 30.0, 3.3);
        assert!(near(&[x, y, w, h], &[px, py, pw, ph]), "{:?}", (x, y, w, h));
    }

    #[test]
    fn records_each_name_as_one_part_scaled_and_moved() {
        let recorder = Recorder::new(&Measure, 2.0, (5.0, 5.0));
        recorder.key("cpu.chart");
        recorder.fill(INK, 1.0, 1.0, 10.0, 10.0);
        recorder.key("");
        recorder.fill(INK, 0.0, 0.0, 1.0, 1.0);
        recorder.key("cpu.chart");
        recorder.fill_circle(INK, Point { x: 1.0, y: 1.0 }, 3.0);
        let parts = recorder.parts();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].ops[0], Op::Fill { color: INK, x: 7.0, y: 7.0, w: 20.0, h: 20.0 });
        assert_eq!(parts[0].ops[1], Op::Circle { color: INK, centre: Point { x: 7.0, y: 7.0 }, radius: 6.0 });
        assert_eq!(parts[1].key, None);
    }

    /// What is drawn within a clip is cut to it in its own part, whatever part the clip was begun in: a lane's things
    /// (parts of their own) cut to the lane's room, what is drawn after the clip's end not; a part begun and ended in
    /// another clip ends the one and begins the other. A part that drew nothing within a clip is not cut by it.
    #[test]
    fn each_part_is_cut_to_the_clips_it_is_drawn_within() {
        let recorder = Recorder::new(&Measure, 1.0, (0.0, 0.0));
        let room = Op::Clip { x: 0.0, y: 10.0, w: 100.0, h: 50.0, part: None, fades: (0.0, 0.0), own: false };
        let its_own = Op::Clip { x: 0.0, y: 80.0, w: 100.0, h: 20.0, part: None, fades: (0.0, 0.0), own: true };
        let fill = |y: f32| Op::Fill { color: INK, x: 0.0, y, w: 10.0, h: 10.0 };
        recorder.key("lane");
        recorder.fill(INK, 0.0, 0.0, 10.0, 10.0);
        recorder.clip(0.0, 10.0, 100.0, 50.0);
        recorder.key("tile.1");
        recorder.fill(INK, 0.0, 5.0, 10.0, 10.0);
        recorder.key("tile.2");
        recorder.fill(INK, 0.0, 30.0, 10.0, 10.0);
        recorder.key("lane");
        recorder.unclip();
        recorder.fill(INK, 0.0, 70.0, 10.0, 10.0);
        recorder.key("tile.1");
        recorder.clip(0.0, 80.0, 100.0, 20.0);
        recorder.fill(INK, 0.0, 85.0, 10.0, 10.0);
        recorder.unclip();
        let parts = recorder.parts();
        let of = |key: &str| parts.iter().find(|part| part.key.as_deref() == Some(key)).unwrap().ops.clone();
        assert_eq!(of("lane"), vec![fill(0.0), fill(70.0)]);
        assert_eq!(of("tile.1"), vec![room.clone(), fill(5.0), Op::Unclip, its_own, fill(85.0), Op::Unclip]);
        assert_eq!(of("tile.2"), vec![room, fill(30.0), Op::Unclip]);
        // (Drawn one part after another, each is cut to its own room: the clips begun are ended.)
        let mut open = 0i32;
        for op in parts.iter().flat_map(|part| &part.ops) {
            open += match op { Op::Clip { .. } => 1, Op::Unclip => -1, _ => 0 };
            assert!(open >= 0);
        }
        assert_eq!(open, 0);
        // (Carried off its lane: whole.)
        assert_eq!(parts.iter().find(|part| part.key.as_deref() == Some("tile.2")).unwrap().unclipped().ops, vec![fill(30.0)]);
    }

    /// A part drawn otherwise at either end moves whole from box to box in the room it is cut to, which does not move
    /// with it; where it is is where it draws, not its room.
    #[test]
    fn a_part_moving_whole_stays_cut_to_its_room() {
        let room = Op::Clip { x: 0.0, y: 0.0, w: 100.0, h: 100.0, part: None, fades: (0.0, 0.0), own: false };
        let from = Part { key: Some("t".into()), ops: vec![room.clone(), Op::Fill { color: INK, x: 0.0, y: 0.0, w: 10.0, h: 10.0 }, Op::Unclip] };
        let to = Part { key: Some("t".into()), ops: vec![room.clone(), Op::Rounded { color: INK, x: 50.0, y: 50.0, w: 10.0, h: 10.0, radius: 2.0 }, Op::Unclip] };
        let mid = between(&[from], &[to], 0.5);
        assert_eq!(mid.len(), 1);
        assert_eq!(mid[0].ops.iter().filter(|op| **op == room).count(), 2, "{:?}", mid[0].ops);
        let drawn: Vec<Bounds> = mid[0].ops.iter().filter(|op| !matches!(op, Op::Clip { .. } | Op::Unclip)).filter_map(Op::bounds).collect();
        assert!(drawn.iter().all(|b| (b.x - 25.0).abs() < 1e-3 && (b.y - 25.0).abs() < 1e-3), "{drawn:?}");
    }

    /// What is filled of a bar goes with the bar, drawn otherwise at either end (one more of the bars is filled there, as a
    /// reading came while the panel turned): all through the way, it shows as much of the bar as at rest.
    #[test]
    fn what_is_filled_of_a_bar_goes_with_it_as_another_fills() {
        let bars = |left: f32, loads: [f32; 2]| {
            let recorder = Recorder::new(&Measure, 1.0, (0.0, 0.0));
            recorder.clip(0.0, 0.0, 300.0, 100.0);
            recorder.key("cpu.cells");
            for (n, load) in loads.into_iter().enumerate() {
                let x = left + 30.0 * n as f32;
                recorder.fill_rounded(INK.alpha(0.1), x, 0.0, 12.0, 15.0, 2.0);
                if load > 0.0 {
                    recorder.clip_part(x, 0.0, 12.0, 15.0, load, true);
                    recorder.fill_rounded(INK, x, 0.0, 12.0, 15.0, 2.0);
                    recorder.unclip();
                }
            }
            recorder.unclip();
            recorder.parts()
        };
        for t in [0.0, 0.2, 0.5, 0.9, 1.0] {
            let mid = between(&bars(0.0, [0.4, 0.0]), &bars(150.0, [0.6, 0.2]), t);
            let ops: Vec<&Op> = mid.iter().flat_map(|part| &part.ops).collect();
            let mut filled = 0;
            for pair in ops.windows(2) {
                if let [Op::Clip { x, y, w, h, part: Some(_), .. }, bar @ Op::Rounded { .. }] = pair {
                    let bar = bar.bounds().unwrap();
                    assert!((bar.x - x).abs() < 1e-3 && (bar.y - y).abs() < 1e-3 && (bar.w - w).abs() < 1e-3 && (bar.h - h).abs() < 1e-3, "at {t}: {pair:?}");
                    filled += 1;
                }
            }
            assert_eq!(filled, match t { 0.0 => 1, 1.0 => 2, _ => 3 }, "at {t}");
            // (And the room they are drawn in stays.)
            assert!(ops.iter().filter(|op| matches!(op, Op::Clip { part: None, .. })).all(|op| matches!(op, Op::Clip { x: 0.0, w: 300.0, .. })));
        }
    }
}
