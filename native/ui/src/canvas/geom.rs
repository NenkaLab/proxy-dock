//! The canvas's geometry, pure: the view (pan and zoom) between world and screen coordinates, zooming at a
//! point, fitting a box, and the links' lines (a sideways cubic bézier, as slint-node-editor's `path.rs` draws it,
//! right angles or straight, by way of the points they bend at) with their hit test and the way along them that
//! traffic takes.

use std::ops::RangeInclusive;

use crate::curve::{Cubic, through};

pub type P = (f32, f32);
/// A stretch of a link's line, from and to so far along its pieces: 2.5 is halfway through the third.
pub type Stretch = RangeInclusive<f32>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// The box spanned by two corners in any order.
    pub fn span(a: P, b: P) -> Self {
        Self::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())
    }

    pub fn contains(&self, p: P) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x <= o.x + o.w && o.x <= self.x + self.w && self.y <= o.y + o.h && o.y <= self.y + self.h
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(x, y, (self.x + self.w).max(o.x + o.w) - x, (self.y + self.h).max(o.y + o.h) - y)
    }

    pub fn inflate(&self, by: f32) -> Rect {
        Rect::new(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }
}

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 3.0;

/// screen = world × zoom + pan
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub pan: P,
    pub zoom: f32,
}

impl Default for View {
    fn default() -> Self {
        Self { pan: (0.0, 0.0), zoom: 1.0 }
    }
}

impl View {
    pub fn to_screen(self, w: P) -> P {
        (w.0 * self.zoom + self.pan.0, w.1 * self.zoom + self.pan.1)
    }

    pub fn to_world(self, s: P) -> P {
        ((s.0 - self.pan.0) / self.zoom, (s.1 - self.pan.1) / self.zoom)
    }

    pub fn rect_to_screen(&self, r: &Rect) -> Rect {
        let (x, y) = self.to_screen((r.x, r.y));
        Rect::new(x, y, r.w * self.zoom, r.h * self.zoom)
    }

    /// The world box the screen box `size` shows.
    pub fn visible(&self, size: P) -> Rect {
        let (x, y) = self.to_world((0.0, 0.0));
        Rect::new(x, y, size.0 / self.zoom, size.1 / self.zoom)
    }

    /// Zooms by `factor` keeping the world point under the screen point `at` where it is.
    pub fn zoom_at(&mut self, factor: f32, at: P) {
        let w = self.to_world(at);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan = (at.0 - w.0 * self.zoom, at.1 - w.1 * self.zoom);
    }

    /// The view showing all of `content` in a `size` screen with `margin` around it, no closer than 1:1.
    pub fn fit(content: &Rect, size: P, margin: f32) -> Self {
        let (aw, ah) = ((size.0 - 2.0 * margin).max(1.0), (size.1 - 2.0 * margin).max(1.0));
        let zoom = (aw / content.w.max(1.0)).min(ah / content.h.max(1.0)).clamp(MIN_ZOOM, 1.0);
        let (cx, cy) = (content.x + content.w / 2.0, content.y + content.h / 2.0);
        Self { pan: (size.0 / 2.0 - cx * zoom, size.1 / 2.0 - cy * zoom), zoom }
    }
}

/// Below this many pixels between its ends a link is a straight segment; the bend ramps in up to 4× it.
const STRAIGHT: f32 = 20.0;
/// the least sideways reach of a link's control points (world units)
pub const MIN_REACH: f32 = 50.0;

/// how far a link at right angles goes straight on from a pin before it turns, and at least
pub const STUB: f32 = 24.0;
/// how far from a corner its rounding starts
const ROUND: f32 = 16.0;
/// less than this off is level
const LEVEL: f32 = 0.5;

/// How a link gets from pin to pin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Curve,
    /// level and upright pieces only
    Square,
    Straight,
}

impl Shape {
    pub const ALL: [Shape; 3] = [Shape::Curve, Shape::Square, Shape::Straight];

    /// the core's name for it
    pub fn key(self) -> &'static str {
        match self {
            Shape::Curve => "curve",
            Shape::Square => "square",
            Shape::Straight => "straight",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// One piece of a link. The one of a link with no bends: the control points share their end's height and reach
/// sideways, so it leaves an output to the right and enters an input from the left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bezier {
    pub p0: P,
    pub p1: P,
    pub p2: P,
    pub p3: P,
}

impl Bezier {
    /// The curve from an output at `a` to an input at `b` (both in the same space; `scale` = how many of its
    /// units one world unit is, so the reach looks the same at any zoom).
    pub fn link(a: P, b: P, scale: f32) -> Self {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let dist = (dx * dx + dy * dy).sqrt();
        let t = STRAIGHT * scale;
        if dist < t {
            return Self::line(a, b);
        }
        let reach = (dx.abs() * 0.5).max(MIN_REACH * scale) * ((dist - t) / (3.0 * t)).clamp(0.0, 1.0);
        Self { p0: a, p1: (a.0 + reach, a.1), p2: (b.0 - reach, b.1), p3: b }
    }

    /// This curve, bulging at least `out` past its output and `into` before its input.
    fn bulging(mut self, out: f32, into: f32) -> Self {
        let dx = self.p3.0 - self.p0.0;
        // (how far one handle has to reach for that, the other reaching `other`: the least over the curve)
        let need = |by: f32, other: f32| {
            let at = (1..32).map(|i| i as f32 / 32.0).map(|t| {
                let u = 1.0 - t;
                (by - 3.0 * u * t * t * (dx - other) - t * t * t * dx) / (3.0 * u * u * t)
            });
            at.fold(f32::MAX, f32::min)
        };
        // (each pulls the other's bulge in a little)
        for _ in 0..4 {
            let (r, l) = (self.p1.0 - self.p0.0, self.p3.0 - self.p2.0);
            let r = if out > 0.0 { r.max(need(out, l)) } else { r };
            let l = if into > 0.0 { l.max(need(into, r)) } else { l };
            (self.p1.0, self.p2.0) = (self.p0.0 + r, self.p3.0 - l);
        }
        self
    }

    /// Straight from `a` to `b`.
    pub fn line(a: P, b: P) -> Self {
        Self { p0: a, p1: a, p2: b, p3: b }
    }

    pub fn is_line(&self) -> bool {
        self.p0 == self.p1 && self.p2 == self.p3
    }

    pub fn at(&self, t: f32) -> P {
        let u = 1.0 - t;
        if self.is_line() {
            return (u * self.p0.0 + t * self.p3.0, u * self.p0.1 + t * self.p3.1);
        }
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        (
            a * self.p0.0 + b * self.p1.0 + c * self.p2.0 + d * self.p3.0,
            a * self.p0.1 + b * self.p1.1 + c * self.p2.1 + d * self.p3.1,
        )
    }

    /// `n` + 1 points along the curve, ends included.
    fn points(&self, n: usize) -> Vec<P> {
        (0..=n).map(|i| self.at(i as f32 / n as f32)).collect()
    }

    /// The box around the control points (the curve lies inside it).
    fn bounds(&self) -> Rect {
        let xs = [self.p0.0, self.p1.0, self.p2.0, self.p3.0];
        let ys = [self.p0.1, self.p1.1, self.p2.1, self.p3.1];
        let (x0, x1) = (xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max));
        let (y0, y1) = (ys.iter().copied().fold(f32::MAX, f32::min), ys.iter().copied().fold(f32::MIN, f32::max));
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// The point of the curve nearest to `p` (over 32 segments).
    fn nearest(&self, p: P) -> P {
        let pts = self.points(if self.is_line() { 1 } else { 32 });
        let on = pts.windows(2).map(|s| seg_nearest(p, s[0], s[1]));
        on.min_by(|a, b| apart(*a, p).total_cmp(&apart(*b, p))).unwrap_or(self.p0)
    }

    fn slope(&self, t: f32) -> P {
        if self.is_line() {
            return (self.p3.0 - self.p0.0, self.p3.1 - self.p0.1);
        }
        let u = 1.0 - t;
        let (a, b, c) = (3.0 * u * u, 6.0 * u * t, 3.0 * t * t);
        let d = |p0: f32, p1: f32, p2: f32, p3: f32| a * (p1 - p0) + b * (p2 - p1) + c * (p3 - p2);
        (d(self.p0.0, self.p1.0, self.p2.0, self.p3.0), d(self.p0.1, self.p1.1, self.p2.1, self.p3.1))
    }

    /// Where it crosses the sides of `r` (or their lengthenings), in order.
    fn crossings(&self, r: &Rect) -> Vec<f32> {
        let n = if self.is_line() { 1 } else { 32 };
        let mut out = vec![];
        for (side, across) in [(r.x, true), (r.x + r.w, true), (r.y, false), (r.y + r.h, false)] {
            let before = |t: f32| {
                let p = self.at(t);
                (if across { p.0 } else { p.1 }) < side
            };
            for i in 0..n {
                let (mut a, mut b) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
                let from = before(a);
                if from == before(b) {
                    continue;
                }
                for _ in 0..16 {
                    let mid = (a + b) / 2.0;
                    if before(mid) == from { a = mid } else { b = mid }
                }
                out.push(b);
            }
        }
        out.sort_by(f32::total_cmp);
        out
    }

    /// The part of it from `t0` to `t1`.
    fn part(&self, t0: f32, t1: f32) -> Self {
        let (a, b) = (self.at(t0), self.at(t1));
        if self.is_line() {
            return Self::line(a, b);
        }
        let (u, v, k) = (self.slope(t0), self.slope(t1), (t1 - t0) / 3.0);
        Self { p0: a, p1: (a.0 + u.0 * k, a.1 + u.1 * k), p2: (b.0 - v.0 * k, b.1 - v.1 * k), p3: b }
    }
}

/// A link's whole line, from its output to its input.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pieces: Vec<Bezier>,
    /// which stretch each piece is on: 0 up to the first point it bends at, 1 on to the second, …
    legs: Vec<usize>,
}

impl Route {
    /// The line from an output at `a` to an input at `b` through `points`. `scale`: how many of their units one
    /// world unit is. `aside`: how far off the middle (world) a link at right angles without points turns.
    pub fn link(shape: Shape, a: P, points: &[P], b: P, scale: f32, aside: f32) -> Self {
        Self::reaching(shape, a, points, b, scale, aside, [STUB; 2])
    }

    /// `link`, going on from its output and coming to its input at least so far (world units, no less than `STUB`)
    /// before it turns back. Not a straight one, nor a curve with points: those go where the points lead them.
    pub fn reaching(shape: Shape, a: P, points: &[P], b: P, scale: f32, aside: f32, reach: [f32; 2]) -> Self {
        match shape {
            Shape::Curve if points.is_empty() => {
                let line = Bezier::link(a, b, scale);
                let [out, into] = reach.map(|r| if r > STUB { r * scale } else { 0.0 });
                // (one that goes on to the right gets there anyhow)
                let back = b.0 - a.0 < 2.0 * STUB * scale && !line.is_line();
                Self { pieces: vec![if back { line.bulging(out, into) } else { line }], legs: vec![0] }
            }
            Shape::Curve => {
                let all: Vec<P> = [a].iter().chain(points).chain([&b]).copied().collect();
                // (as far out of the pins as a link without points)
                let line = through(&all, (1.5, 0.0));
                let pieces = all.iter().zip(line).map(|(&p0, Cubic(p1, p2, p3))| Bezier { p0, p1, p2, p3 }).collect();
                Self { pieces, legs: (0..=points.len()).collect() }
            }
            Shape::Straight => {
                Self::cornered(a, points.iter().chain([&b]).copied().enumerate().map(|(i, p)| (p, i)), scale)
            }
            Shape::Square => Self::cornered(a, square(a, points, b, scale, aside, reach).into_iter(), scale),
        }
    }

    /// Straight from `a` to each of `to` (with its leg) in turn, the corners rounded.
    fn cornered(a: P, to: impl Iterator<Item = (P, usize)>, scale: f32) -> Self {
        let mut way = vec![(a, 0)];
        for (p, leg) in to {
            // (not a step on the spot)
            if apart(p, way[way.len() - 1].0) > 1e-3 {
                way.push((p, leg));
            }
        }
        let mut out = Self { pieces: vec![], legs: vec![] };
        let mut from = a;
        for i in 1..way.len() {
            let (p, leg) = way[i];
            let before = way[i - 1].0;
            let corner = way.get(i + 1).and_then(|(next, _)| {
                let (l, r) = (apart(before, p), apart(p, *next));
                let (u, v) = (((p.0 - before.0) / l, (p.1 - before.1) / l), ((next.0 - p.0) / r, (next.1 - p.1) / r));
                let k = (ROUND * scale).min(l / 2.0).min(r / 2.0);
                // (none where it goes straight on, or back)
                ((u.0 * v.1 - u.1 * v.0).abs() > 0.02)
                    .then_some(((p.0 - u.0 * k, p.1 - u.1 * k), (p.0 + v.0 * k, p.1 + v.1 * k)))
            });
            let to = corner.map_or(p, |c| c.0);
            if apart(from, to) > 1e-3 {
                out.pieces.push(Bezier::line(from, to));
                out.legs.push(leg);
            }
            from = to;
            // (both handles on the corner: it bends out of the one line and into the other from nothing)
            if let Some((c0, c1)) = corner {
                out.pieces.push(Bezier { p0: c0, p1: p, p2: p, p3: c1 });
                out.legs.push(leg);
                from = c1;
            }
        }
        if out.pieces.is_empty() {
            out.pieces.push(Bezier::line(a, a));
            out.legs.push(0);
        }
        out
    }

    pub fn pieces(&self) -> &[Bezier] {
        &self.pieces
    }

    /// A box the line is in.
    pub fn bounds(&self) -> Rect {
        self.pieces.iter().map(Bezier::bounds).reduce(|a, b| a.union(&b)).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
    }

    /// The point of the line nearest to `p`, how far that is, and the stretch it is on: where among the points a new
    /// one there goes.
    pub fn nearest(&self, p: P) -> (P, f32, usize) {
        let all = self.pieces.iter().zip(&self.legs).map(|(b, leg)| {
            let at = b.nearest(p);
            (at, apart(at, p), *leg)
        });
        all.min_by(|a, b| a.1.total_cmp(&b.1)).expect("a line has a piece")
    }

    /// How far along its pieces the line ends.
    pub fn end(&self) -> f32 {
        self.pieces.len() as f32
    }

    /// The stretches of the line that lie in `r`, in order.
    pub fn inside(&self, r: &Rect) -> Vec<Stretch> {
        let mut out: Vec<(f32, f32)> = vec![];
        for (i, b) in self.pieces.iter().enumerate() {
            let cuts: Vec<f32> = [0.0].into_iter().chain(b.crossings(r)).chain([1.0]).collect();
            for w in cuts.windows(2) {
                let (t0, t1) = (i as f32 + w[0], i as f32 + w[1]);
                if t1 - t0 < 1e-4 || !r.contains(b.at((w[0] + w[1]) / 2.0)) {
                    continue;
                }
                match out.last_mut().filter(|s| t0 - s.1 < 1e-3) {
                    Some(s) => s.1 = t1,
                    None => out.push((t0, t1)),
                }
            }
        }
        out.into_iter().map(|(a, b)| a..=b).collect()
    }

    /// That stretch of the line alone (None: there is nothing of it).
    pub fn part(&self, of: &Stretch) -> Option<Route> {
        let mut out = Self { pieces: vec![], legs: vec![] };
        for (i, (b, leg)) in self.pieces.iter().zip(&self.legs).enumerate() {
            let (t0, t1) = ((of.start() - i as f32).max(0.0), (of.end() - i as f32).min(1.0));
            if t1 - t0 > 1e-4 {
                out.pieces.push(if t0 == 0.0 && t1 == 1.0 { *b } else { b.part(t0, t1) });
                out.legs.push(*leg);
            }
        }
        (!out.pieces.is_empty()).then_some(out)
    }

    /// The line shorter by those lengths at its ends (None: there is nothing left).
    pub fn shorter(&self, (start, end): (f32, f32)) -> Option<Route> {
        let track = self.track();
        self.part(&(track.along(start)..=track.along(track.len() - end)))
    }

    /// The line without the stretch `gone`: what is before it and what is after it.
    pub fn without(&self, gone: &Stretch) -> impl Iterator<Item = Route> {
        [0.0..=*gone.start(), *gone.end()..=self.end()].into_iter().filter_map(|s| self.part(&s))
    }

    /// How far along its pieces the line comes by point `i` of those it bends at, `p`.
    pub fn along(&self, i: usize, p: P) -> f32 {
        // (that is where its stretch ends, or the middle of the corner there)
        let Some(k) = self.legs.iter().rposition(|leg| *leg <= i) else { return 0.0 };
        let far = |t: f32| apart(self.pieces[k].at(t), p);
        k as f32 + if far(0.5) < far(1.0) { 0.5 } else { 1.0 }
    }

    pub fn track(&self) -> Track {
        // (a curve is measured in more steps when it is all there is)
        let steps = if self.pieces.len() == 1 { 48 } else { 16 };
        let mut lens = vec![0.0];
        for b in &self.pieces {
            for s in b.points(steps).windows(2) {
                lens.push(lens[lens.len() - 1] + apart(s[0], s[1]));
            }
        }
        Track { pieces: self.pieces.clone(), steps, lens }
    }

    /// The point `t` (0 … 1) of the way through the pieces.
    #[cfg(test)]
    pub fn at(&self, t: f32) -> P {
        let t = t * self.pieces.len() as f32;
        let i = (t as usize).min(self.pieces.len() - 1);
        self.pieces[i].at(t - i as f32)
    }
}

/// Where a link at right angles turns or bends, with the stretch each piece up to there is on. It leaves its output to
/// the right and comes to its input from the left. At one of `points` it turns, if it has to anywhere.
fn square(a: P, points: &[P], b: P, scale: f32, aside: f32, reach: [f32; 2]) -> Vec<(P, usize)> {
    let stub = STUB * scale;
    let near = |a: f32, b: f32| (a - b).abs() < LEVEL * scale;
    let (least, most) = (a.0 + stub, b.0 - stub);
    // (as far as asked, but not past what it goes to when that is ahead)
    let (next, last) = (points.first().map_or(most, |p| p.0), points.last().map_or(least, |p| p.0));
    let far = (a.0 + reach[0] * scale).max(least);
    let mut out = if next >= least { far.min(next) } else { far };
    let far = (b.0 - reach[1] * scale).min(most);
    let mut into = if last <= most { far.max(last) } else { far };
    if points.is_empty() && least <= most && out > into {
        out = (out + into) / 2.0;
        into = out;
    }
    let Some((&first, rest)) = points.split_first() else {
        let turns = if near(a.1, b.1) && b.0 >= a.0 {
            vec![]
        } else if out <= into {
            let x = ((a.0 + b.0) / 2.0 + aside * scale).clamp(out, into);
            vec![(x, a.1), (x, b.1)]
        } else {
            // (back to the left: round between the two heights)
            let y = (a.1 + b.1) / 2.0;
            vec![(out, a.1), (out, y), (into, y), (into, b.1)]
        };
        return turns.into_iter().chain([b]).map(|p| (p, 0)).collect();
    };
    // (whether it came to the point it is at sideways: it leaves the other way)
    let (turns, sideways) = if near(first.1, a.1) && first.0 >= a.0 {
        (vec![], true)
    } else if first.0 >= out {
        (vec![(first.0, a.1)], false)
    } else {
        (vec![(out, a.1), (out, first.1)], true)
    };
    let mut way: Vec<(P, usize)> = turns.into_iter().chain([first]).map(|p| (p, 0)).collect();
    let (mut at, mut sideways) = (first, sideways);
    for (i, &p) in rest.iter().enumerate() {
        if near(p.1, at.1) || near(p.0, at.0) {
            sideways = near(p.1, at.1);
        } else {
            way.push((if sideways { (at.0, p.1) } else { (p.0, at.1) }, i + 1));
        }
        way.push((p, i + 1));
        at = p;
    }
    // (never straight back over the way it came to its last point)
    let from = way.iter().rev().map(|w| w.0).chain([a]).find(|p| !near(p.0, at.0) || !near(p.1, at.1)).unwrap_or(a);
    let back = |to: f32, at: f32, from: f32| !near(to, at) && !near(from, at) && (to > at) == (from > at);
    let turns = if near(at.1, b.1) && at.0 <= b.0 {
        vec![(at.0, b.1)]
    } else if at.0 <= into {
        if !sideways && back(b.1, at.1, from.1) {
            let x = ((at.0 + b.0) / 2.0).min(into);
            vec![(x, at.1), (x, b.1)]
        } else {
            vec![(at.0, b.1)]
        }
    } else if sideways && back(into, at.0, from.0) {
        let y = (at.1 + b.1) / 2.0;
        vec![(at.0, y), (into, y), (into, b.1)]
    } else {
        vec![(into, at.1), (into, b.1)]
    };
    way.extend(turns.into_iter().chain([b]).map(|p| (p, points.len())));
    way
}

/// A line to move along by length.
pub struct Track {
    pieces: Vec<Bezier>,
    /// how many steps each piece is measured in
    steps: usize,
    /// the length up to the end of each step
    lens: Vec<f32>,
}

impl Track {
    pub fn len(&self) -> f32 {
        self.lens[self.lens.len() - 1]
    }

    /// the piece `d` along the line, and how far through it that is
    fn piece(&self, d: f32) -> (usize, f32) {
        let k = self.lens.partition_point(|l| *l < d).clamp(1, self.lens.len() - 1);
        let step = (self.lens[k] - self.lens[k - 1]).max(1e-6);
        let t = (((k - 1) % self.steps) as f32 + ((d - self.lens[k - 1]) / step).clamp(0.0, 1.0)) / self.steps as f32;
        ((k - 1) / self.steps, t)
    }

    /// `d` along the line as a `Stretch` counts it.
    pub fn along(&self, d: f32) -> f32 {
        let (i, t) = self.piece(d);
        i as f32 + t
    }

    /// The point `d` along the line and the way it goes there (a unit vector).
    pub fn at(&self, d: f32) -> (P, P) {
        let (i, t) = self.piece(d);
        let b = &self.pieces[i];
        let (x, y) = b.slope(t);
        let l = x.hypot(y).max(1e-6);
        (b.at(t), (x / l, y / l))
    }
}

pub fn apart(a: P, b: P) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// the point of the straight piece from `a` to `b` nearest to `p`
fn seg_nearest(p: P, a: P, b: P) -> P {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    (a.0 + dx * t, a.1 + dy * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: P, b: P) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    #[test]
    fn screen_and_world_round_trip() {
        let v = View { pan: (30.0, -12.0), zoom: 1.75 };
        assert!(close(v.to_world(v.to_screen((120.0, 48.0))), (120.0, 48.0)));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut v = View { pan: (10.0, 20.0), zoom: 1.0 };
        let at = (400.0, 300.0);
        let before = v.to_world(at);
        v.zoom_at(1.5, at);
        assert!(close(v.to_world(at), before));
        v.zoom_at(100.0, at);
        assert_eq!(v.zoom, MAX_ZOOM);
        assert!(close(v.to_world(at), before));
    }

    #[test]
    fn fitting_centres_and_never_magnifies() {
        let v = View::fit(&Rect::new(0.0, 0.0, 100.0, 50.0), (800.0, 600.0), 40.0);
        assert_eq!(v.zoom, 1.0);
        assert!(close(v.to_screen((50.0, 25.0)), (400.0, 300.0)));
        let big = View::fit(&Rect::new(-1000.0, 0.0, 4000.0, 1000.0), (800.0, 600.0), 40.0);
        assert!((big.zoom - 720.0 / 4000.0).abs() < 1e-6);
    }

    #[test]
    fn a_link_leaves_sideways_and_hits_where_it_is_drawn() {
        let b = Bezier::link((0.0, 0.0), (300.0, 100.0), 1.0);
        assert_eq!(b.p1.1, 0.0);
        assert_eq!(b.p2.1, 100.0);
        assert!(b.p1.0 > 0.0 && b.p2.0 < 300.0);
        let r = bent(Shape::Curve, (0.0, 0.0), &[], (300.0, 100.0));
        assert_eq!(r.pieces(), [b]);
        assert!(r.nearest(b.at(0.37)).1 < 0.5);
        assert!(r.nearest((150.0, -80.0)).1 > 40.0);
        // very short: straight
        let s = Bezier::link((0.0, 0.0), (5.0, 5.0), 1.0);
        assert_eq!((s.p1, s.p2), (s.p0, s.p3));
    }

    fn bent(shape: Shape, a: P, points: &[P], b: P) -> Route {
        Route::link(shape, a, points, b, 1.0, 0.0)
    }

    /// the way through the pieces of a link at right angles: "h" / "v" for each straight one
    fn turns(r: &Route) -> String {
        let lines = r.pieces().iter().filter(|b| b.is_line());
        lines
            .map(|b| match ((b.p3.0 - b.p0.0).abs() < 0.01, (b.p3.1 - b.p0.1).abs() < 0.01) {
                (true, false) => 'v',
                (false, true) => 'h',
                _ => '?',
            })
            .collect()
    }

    #[test]
    fn right_angles_turn_halfway_or_at_the_points() {
        let (a, b) = ((0.0, 0.0), (400.0, 200.0));
        let r = bent(Shape::Square, a, &[], b);
        assert_eq!(turns(&r), "hvh");
        assert!(r.nearest((200.0, 100.0)).1 < 0.01, "in the middle");
        // (several from one block's outputs turn beside each other, not on one line)
        assert!(Route::link(Shape::Square, a, &[], b, 1.0, 12.0).nearest((212.0, 100.0)).1 < 0.01);
        // the picture: over to the point, down to the next, on to the input
        let r = bent(Shape::Square, a, &[(100.0, 0.0), (100.0, 200.0)], b);
        assert_eq!(turns(&r), "hvh");
        assert_eq!([(50.0, 0.0), (100.0, 90.0), (300.0, 200.0)].map(|p| r.nearest(p).2), [0, 1, 2]);
        // a point anywhere: the line goes through or turns there
        for p in [(100.0, 80.0), (-60.0, 80.0), (390.0, -50.0), (500.0, 100.0), (10.0, 0.0), (60.0, 200.3)] {
            for q in [None, Some((250.0, 120.0)), Some((-90.0, 300.0)), Some((p.0, 170.0))] {
                let points: Vec<P> = [p].into_iter().chain(q).collect();
                let r = bent(Shape::Square, a, &points, b);
                assert!(!turns(&r).contains('?'), "{points:?}: {}", turns(&r));
                // (a rounded corner is that near its corner)
                assert!(points.iter().all(|p| r.nearest(*p).1 < 3.0), "{points:?}");
                let (first, last) = (r.pieces()[0], r.pieces()[r.pieces().len() - 1]);
                assert!(first.slope(0.0).0 > 0.0 && last.slope(1.0).0 > 0.0, "{points:?}");
            }
        }
        // the last point past the input's height, or past the input: round, not back over itself
        assert_eq!(turns(&bent(Shape::Square, a, &[(100.0, 300.0)], b)), "hvhvh");
        assert_eq!(turns(&bent(Shape::Square, a, &[(500.0, 0.0)], b)), "hvhvh");
        // back to the left without points
        assert_eq!(turns(&bent(Shape::Square, b, &[], a)), "hvhvh");
        assert_eq!(turns(&bent(Shape::Square, a, &[], (400.0, 0.0))), "h");
    }

    #[test]
    fn lines_with_points_go_through_them_without_a_kink() {
        let (a, b, points) = ((0.0, 0.0), (500.0, 100.0), [(120.0, 200.0), (300.0, -80.0)]);
        for shape in Shape::ALL {
            let r = bent(shape, a, &points, b);
            assert_eq!((r.pieces()[0].p0, r.pieces()[r.pieces().len() - 1].p3), (a, b));
            assert!(points.iter().all(|p| r.nearest(*p).1 < 4.0), "{shape:?}");
            let line: Vec<Cubic> =
                r.pieces().iter().map(|b| if b.is_line() { thirds(b) } else { Cubic(b.p1, b.p2, b.p3) }).collect();
            let (turn, bend) = crate::curve::tests::jumps(a, &line, false);
            assert!(turn < 1e-2 && bend < 1e-3, "{shape:?}: {turn} {bend}");
            // the same line at another scale
            let big = Route::link(shape, a, &points.map(|p| (p.0 * 2.0, p.1 * 2.0)), (1000.0, 200.0), 2.0, 0.0);
            assert!((big.track().len() - 2.0 * r.track().len()).abs() < 0.5, "{shape:?}");
        }
        // straight without points: nothing but the line; points on one spot and none left over are no trouble
        assert_eq!(bent(Shape::Straight, a, &[], b).pieces(), [Bezier::line(a, b)]);
        assert_eq!(bent(Shape::Straight, a, &[a, b, b], b).pieces(), [Bezier::line(a, b)]);
        assert_eq!(bent(Shape::Straight, a, &[], a).track().len(), 0.0);
    }

    #[test]
    fn a_line_reaches_as_far_as_asked_before_it_turns_back() {
        let (a, far) = ((0.0, 0.0), [80.0, 60.0]);
        let ends = |r: &Route| {
            let t = r.track();
            let xs: Vec<f32> = (0..=200).map(|i| t.at(t.len() * i as f32 / 200.0).0.0).collect();
            (xs.iter().copied().fold(f32::MIN, f32::max), xs.iter().copied().fold(f32::MAX, f32::min))
        };
        for scale in [1.0, 0.5] {
            let b = (-500.0 * scale, 200.0 * scale);
            for shape in [Shape::Curve, Shape::Square] {
                let r = Route::reaching(shape, a, &[], b, scale, 0.0, far);
                let (right, left) = ends(&r);
                assert!(right / scale > 78.0 && right / scale < 110.0, "{shape:?}: {right}");
                assert!((b.0 - left) / scale > 58.0 && (b.0 - left) / scale < 100.0, "{shape:?}: {left}");
                assert_eq!(
                    Route::reaching(shape, a, &[], b, scale, 0.0, [STUB; 2]),
                    Route::link(shape, a, &[], b, scale, 0.0)
                );
            }
        }
        // by a point behind it: out first, too
        let r = Route::reaching(Shape::Square, a, &[(-300.0, 100.0)], (-200.0, 300.0), 1.0, 0.0, [80.0, STUB]);
        assert!((ends(&r).0 - 80.0).abs() < 0.01);
        // what it goes to is ahead, and nearer than that: never past it and back
        for x in [60.0, 90.0, 120.0, 400.0] {
            let r = Route::reaching(Shape::Square, a, &[], (x, 200.0), 1.0, 0.0, far);
            assert_eq!(turns(&r), "hvh");
            assert!(close(ends(&r), (x, 0.0)), "{x}: {:?}", ends(&r));
            let r = Route::reaching(Shape::Square, a, &[(x, 100.0)], (900.0, 200.0), 1.0, 0.0, far);
            assert!(close(ends(&r), (900.0, 0.0)), "{x}: {:?}", ends(&r));
        }
    }

    /// a straight piece with its handles at its thirds
    fn thirds(b: &Bezier) -> Cubic {
        let at = |t| b.at(t);
        Cubic(at(1.0 / 3.0), at(2.0 / 3.0), b.p3)
    }

    #[test]
    fn a_track_goes_along_the_line_by_length() {
        // round two corners, each a little shorter than its two sides
        let r = bent(Shape::Square, (0.0, 0.0), &[], (200.0, 200.0));
        let t = r.track();
        assert!(t.len() < 400.0 && t.len() > 380.0);
        assert!(close(t.at(40.0).0, (40.0, 0.0)) && close(t.at(40.0).1, (1.0, 0.0)));
        assert!(close(t.at(t.len() / 2.0).1, (0.0, 1.0)) && close(t.at(t.len()).0, (200.0, 200.0)));

        let link = |b| bent(Shape::Curve, (0.0, 0.0), &[], b);
        let t = link((200.0, 0.0)).track();
        assert!((t.len() - 200.0).abs() < 1e-2);
        for d in [0.0, 50.0, 100.0, 200.0] {
            let (p, dir) = t.at(d);
            assert!((p.0 - d).abs() < 0.2 && close(dir, (1.0, 0.0)), "{d}: {p:?} {dir:?}");
        }
        // a bent one: level at its ends, down in between; a short one: straight
        let t = link((300.0, 300.0)).track();
        assert!(t.at(0.0).1.1 < 0.01 && t.at(t.len()).1.1 < 0.01 && t.at(t.len() / 2.0).1.1 > 0.7);
        assert!(close(link((0.0, 10.0)).track().at(0.0).1, (0.0, 1.0)));
    }

    #[test]
    fn a_line_is_cut_where_it_leaves_a_box_and_comes_back() {
        let r = Rect::new(-50.0, -50.0, 200.0, 400.0);
        // out of it to the right, back through all of it, out to the left
        let points = [(300.0, 0.0), (300.0, 200.0), (-200.0, 200.0)];
        for shape in Shape::ALL {
            let line = bent(shape, (0.0, 0.0), &points, (-150.0, 320.0));
            let inside = line.inside(&r);
            assert_eq!(inside.len(), 2, "{shape:?}: {inside:?}");
            assert_eq!(*inside[0].start(), 0.0);
            for s in &inside {
                let part = line.part(s).unwrap();
                let track = part.track();
                for k in 0..=20 {
                    let p = track.at(track.len() * k as f32 / 20.0).0;
                    assert!(r.inflate(0.1).contains(p) && line.nearest(p).1 < 0.5, "{shape:?}: {p:?}");
                }
            }
            // what is left without a stretch, and the stretch: all of the line
            let len = |r: &Route| r.track().len();
            let rest: f32 = line.without(&inside[1]).map(|r| len(&r)).sum();
            let all = rest + len(&line.part(&inside[1]).unwrap());
            assert!((all - len(&line)).abs() < 1.0, "{shape:?}: {all} {}", len(&line));
            assert!((len(&line.shorter((30.0, 50.0)).unwrap()) - len(&line) + 80.0).abs() < 1.0, "{shape:?}");
            assert_eq!(line.shorter((len(&line), 50.0)), None);
            // the points are on the line in their order
            let at: Vec<f32> = points.iter().enumerate().map(|(i, p)| line.along(i, *p)).collect();
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{shape:?}: {at:?}");
            for (t, p) in at.iter().zip(points) {
                let end = line.part(&(0.0..=*t)).unwrap().pieces().last().unwrap().p3;
                assert!(apart(end, p) < 4.0, "{shape:?}: {end:?} {p:?}");
            }
            assert_eq!(line.without(&(0.0..=line.end())).count(), 0);
        }
        // nowhere in it, and all of it
        let line = bent(Shape::Curve, (0.0, 0.0), &[], (100.0, 80.0));
        assert!(line.inside(&Rect::new(500.0, 0.0, 10.0, 10.0)).is_empty());
        assert_eq!(line.inside(&r), [0.0..=1.0]);
    }

    #[test]
    fn boxes() {
        let r = Rect::span((10.0, 40.0), (0.0, 0.0));
        assert_eq!(r, Rect::new(0.0, 0.0, 10.0, 40.0));
        assert!(r.contains((5.0, 39.0)) && !r.contains((11.0, 0.0)));
        assert!(r.intersects(&Rect::new(9.0, 39.0, 5.0, 5.0)));
        assert_eq!(r.union(&Rect::new(20.0, -5.0, 1.0, 1.0)), Rect::new(0.0, -5.0, 21.0, 45.0));
    }
}
