//! The canvas's geometry, pure: the view (pan and zoom) between world and screen coordinates, zooming at a
//! point, fitting a box, and the links' curves (sideways cubic béziers, as slint-node-editor's `path.rs` draws
//! them) with their hit test and the points the traffic dots ride on.

pub type P = (f32, f32);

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

/// A link's curve: the control points share their end's height and reach sideways, so a link leaves an output
/// to the right and enters an input from the left.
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
            return Self { p0: a, p1: a, p2: b, p3: b };
        }
        let reach = (dx.abs() * 0.5).max(MIN_REACH * scale) * ((dist - t) / (3.0 * t)).clamp(0.0, 1.0);
        Self { p0: a, p1: (a.0 + reach, a.1), p2: (b.0 - reach, b.1), p3: b }
    }

    pub fn at(&self, t: f32) -> P {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        (
            a * self.p0.0 + b * self.p1.0 + c * self.p2.0 + d * self.p3.0,
            a * self.p0.1 + b * self.p1.1 + c * self.p2.1 + d * self.p3.1,
        )
    }

    /// `n` + 1 points along the curve, ends included.
    pub fn points(&self, n: usize) -> Vec<P> {
        (0..=n).map(|i| self.at(i as f32 / n as f32)).collect()
    }

    /// The box around the control points (the curve lies inside it).
    pub fn bounds(&self) -> Rect {
        let xs = [self.p0.0, self.p1.0, self.p2.0, self.p3.0];
        let ys = [self.p0.1, self.p1.1, self.p2.1, self.p3.1];
        let (x0, x1) = (xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max));
        let (y0, y1) = (ys.iter().copied().fold(f32::MAX, f32::min), ys.iter().copied().fold(f32::MIN, f32::max));
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// The shortest distance from `p` to the curve (over 32 segments).
    pub fn distance(&self, p: P) -> f32 {
        let pts = self.points(32);
        pts.windows(2).map(|s| seg_distance(p, s[0], s[1])).fold(f32::MAX, f32::min)
    }

    /// Points `spacing` apart along the curve (by length), shifted by `phase` (0…1 of a spacing): where the
    /// traffic dots are this frame.
    pub fn dots(&self, spacing: f32, phase: f32) -> Vec<P> {
        let pts = self.points(48);
        let mut out = Vec::new();
        let mut next = phase.rem_euclid(1.0) * spacing;
        let mut walked = 0.0;
        for s in pts.windows(2) {
            let len = ((s[1].0 - s[0].0).powi(2) + (s[1].1 - s[0].1).powi(2)).sqrt();
            while len > 0.0 && next <= walked + len {
                let t = (next - walked) / len;
                out.push((s[0].0 + (s[1].0 - s[0].0) * t, s[0].1 + (s[1].1 - s[0].1) * t));
                next += spacing;
            }
            walked += len;
        }
        out
    }
}

fn seg_distance(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    let (x, y) = (a.0 + dx * t - p.0, a.1 + dy * t - p.1);
    (x * x + y * y).sqrt()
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
        assert!(b.distance(b.at(0.37)) < 0.5);
        assert!(b.distance((150.0, -80.0)) > 40.0);
        // very short: straight
        let s = Bezier::link((0.0, 0.0), (5.0, 5.0), 1.0);
        assert_eq!((s.p1, s.p2), (s.p0, s.p3));
    }

    #[test]
    fn dots_are_spread_along_the_curve() {
        let b = Bezier::link((0.0, 0.0), (200.0, 0.0), 1.0);
        let d = b.dots(50.0, 0.0);
        assert_eq!(d.len(), 5); // 0, 50, 100, 150, 200
        assert!(close(d[2], (100.0, 0.0)));
        assert!(b.dots(50.0, 0.5)[0].0 > 20.0);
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
