//! The M3 ripple's geometry and timing, pure: a press spreads a circle from the pointer that fills the control and
//! fades after release. GPUI clips only to rectangles and has no radial fill, so the ripple is drawn as the
//! polygon "circle ∩ the control's rounded rectangle" (both convex: Sutherland–Hodgman clipping).

use std::f32::consts::TAU;

use crate::curve::sides;

/// (x, y) in the control's own coordinates
pub type Pt = (f32, f32);

/// How long the circle takes to cover the control.
pub const EXPAND_MS: f32 = 300.0;
/// How long it fades out after release.
pub const FADE_MS: f32 = 150.0;
/// The shortest time it stays at full strength, so a quick tap is still seen.
pub const MIN_HOLD_MS: f32 = 90.0;
/// Where the circle starts, as a part of its final radius.
const START: f32 = 0.2;

/// The distance from (x, y) to the farthest corner of a w×h box: the radius that covers it.
pub fn cover_radius(w: f32, h: f32, x: f32, y: f32) -> f32 {
    let dx = x.max(w - x);
    let dy = y.max(h - y);
    (dx * dx + dy * dy).sqrt()
}

/// The wave at `since_press` ms, released `since_release` ms ago (None = still held):
/// (radius as a part of the cover radius, opacity as a part of the pressed state layer). None = it is gone.
pub fn frame(since_press: f32, since_release: Option<f32>) -> Option<(f32, f32)> {
    let t = (since_press / EXPAND_MS).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3); // decelerate
    let radius = START + (1.0 - START) * ease;
    let opacity = match since_release {
        None => 1.0,
        Some(r) => {
            // the fade starts once the wave was seen for MIN_HOLD_MS
            let released_at = since_press - r;
            let fade_from = released_at.max(MIN_HOLD_MS);
            let f = ((since_press - fade_from) / FADE_MS).clamp(0.0, 1.0);
            if f >= 1.0 {
                return None;
            }
            1.0 - f
        }
    };
    Some((radius, opacity))
}

/// A circle as a polygon (counter-clockwise in y-down coordinates does not matter for convex clipping).
pub fn circle(c: Pt, r: f32, segments: usize) -> Vec<Pt> {
    (0..segments)
        .map(|i| {
            let a = TAU * i as f32 / segments as f32;
            (c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

/// A control's corner radii: top-left, top-right, bottom-right, bottom-left (a connected button group's first
/// button: round outside, small inside).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners(pub f32, pub f32, pub f32, pub f32);

impl Corners {
    pub const fn all(r: f32) -> Self {
        Self(r, r, r, r)
    }
}

/// The outline of a `w` × `h` box with corners `radii` (each at most half the shorter side), `per_corner`
/// points on each round corner, clockwise from the top-left corner's left end.
pub fn rounded_rect(w: f32, h: f32, radii: Corners, per_corner: usize) -> Vec<Pt> {
    let max = w.min(h) / 2.0;
    let rs = [radii.0, radii.1, radii.2, radii.3].map(|r| r.clamp(0.0, max));
    let n = per_corner.max(2);
    // corner centres and their start angles (y down: angle π is left, 3π/2 is up)
    let centres =
        [(rs[0], rs[0], 0.5), (w - rs[1], rs[1], 0.75), (w - rs[2], h - rs[2], 0.0), (rs[3], h - rs[3], 0.25)];
    let mut pts: Vec<Pt> = Vec::with_capacity(n * 4);
    let mut push = |p: Pt| {
        // (a pill's corners meet: a repeated point would make a zero-length edge pointing anywhere)
        if pts.last().is_none_or(|q: &Pt| (q.0 - p.0).abs() + (q.1 - p.1).abs() > 1e-3) {
            pts.push(p);
        }
    };
    for (k, (cx, cy, start)) in centres.into_iter().enumerate() {
        let r = rs[k];
        if r <= 0.01 {
            push((cx, cy));
            continue;
        }
        for i in 0..n {
            let a = TAU * (start + 0.25 * i as f32 / (n - 1) as f32);
            push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    if pts.len() > 1 && (pts[0].0 - pts[pts.len() - 1].0).abs() + (pts[0].1 - pts[pts.len() - 1].1).abs() <= 1e-3 {
        pts.pop();
    }
    pts
}

/// `subject` clipped to the convex polygon `clip` (either winding).
pub fn clip_convex(subject: &[Pt], clip: &[Pt]) -> Vec<Pt> {
    if subject.len() < 3 || clip.len() < 3 {
        return Vec::new();
    }
    let orient = signed_area(clip).signum();
    let mut out = subject.to_vec();
    for i in 0..clip.len() {
        if out.is_empty() {
            break;
        }
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        let inside = |p: Pt| orient * cross(a, b, p) >= 0.0;
        let input = std::mem::take(&mut out);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            match (inside(p), inside(q)) {
                (true, true) => out.push(q),
                (true, false) => out.push(intersect(p, q, a, b)),
                (false, true) => {
                    out.push(intersect(p, q, a, b));
                    out.push(q);
                }
                (false, false) => {}
            }
        }
    }
    out
}

fn cross(a: Pt, b: Pt, p: Pt) -> f32 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

fn signed_area(poly: &[Pt]) -> f32 {
    let mut s = 0.0;
    for i in 0..poly.len() {
        let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
        s += p.0 * q.1 - q.0 * p.1;
    }
    s / 2.0
}

/// Where segment p→q crosses the line through a→b.
fn intersect(p: Pt, q: Pt, a: Pt, b: Pt) -> Pt {
    let (d1, d2) = (cross(a, b, p), cross(a, b, q));
    let t = d1 / (d1 - d2);
    (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t)
}

/// The polygon to fill for one wave.
pub fn wave_polygon(w: f32, h: f32, corners: Corners, origin: Pt, radius: f32) -> Vec<Pt> {
    let circle = circle(origin, radius, sides(radius));
    let most = corners.0.max(corners.1).max(corners.2).max(corners.3).min(w.min(h) / 2.0);
    clip_convex(&circle, &rounded_rect(w, h, corners, sides(most) / 4 + 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(p: &[Pt]) -> f32 {
        signed_area(p).abs()
    }

    #[test]
    fn a_covering_circle_becomes_the_rounded_rect() {
        let (w, h, r) = (120.0, 40.0, 20.0);
        let poly = wave_polygon(w, h, Corners::all(r), (10.0, 10.0), cover_radius(w, h, 10.0, 10.0) + 1.0);
        let pill = w * h - (4.0 - std::f32::consts::PI) * r * r;
        assert!((area(&poly) - pill).abs() / pill < 0.01, "{} vs {pill}", area(&poly));
    }

    #[test]
    fn a_small_circle_inside_stays_a_circle() {
        let poly = wave_polygon(200.0, 100.0, Corners::all(12.0), (100.0, 50.0), 20.0);
        let disc = std::f32::consts::PI * 400.0;
        assert!((area(&poly) - disc).abs() / disc < 0.01);
    }

    #[test]
    fn nothing_spills_past_a_round_corner() {
        let (w, h, r) = (40.0, 40.0, 20.0);
        for (x, y) in wave_polygon(w, h, Corners::all(r), (0.0, 0.0), 30.0) {
            let d = ((x - 20.0).powi(2) + (y - 20.0).powi(2)).sqrt();
            assert!(d <= 20.0 + 0.05, "({x}, {y}) is {d} from the centre");
        }
    }

    #[test]
    fn cover_radius_reaches_the_far_corner() {
        assert!((cover_radius(30.0, 40.0, 0.0, 0.0) - 50.0).abs() < 1e-4);
        assert!((cover_radius(30.0, 40.0, 30.0, 40.0) - 50.0).abs() < 1e-4);
    }

    #[test]
    fn timing_expands_holds_and_fades() {
        assert_eq!(frame(0.0, None).unwrap().0, START);
        assert!((frame(EXPAND_MS, None).unwrap().0 - 1.0).abs() < 1e-5);
        assert_eq!(frame(5000.0, None).unwrap().1, 1.0);
        // a quick tap: released at 10 ms, still fully seen until MIN_HOLD_MS
        assert_eq!(frame(50.0, Some(40.0)).unwrap().1, 1.0);
        let mid = frame(MIN_HOLD_MS + FADE_MS / 2.0, Some(MIN_HOLD_MS + FADE_MS / 2.0 - 10.0)).unwrap().1;
        assert!((mid - 0.5).abs() < 1e-3, "{mid}");
        assert!(frame(MIN_HOLD_MS + FADE_MS + 1.0, Some(MIN_HOLD_MS + FADE_MS - 9.0)).is_none());
        // a long press fades from its release
        assert!(frame(1000.0, Some(0.0)).unwrap().1 > 0.99);
        assert!(frame(1000.0 + FADE_MS, Some(FADE_MS)).is_none());
    }

    #[test]
    fn each_corner_keeps_its_own_round() {
        // a group's first button: round on the left (20), small on the right (8)
        let (w, h) = (100.0, 40.0);
        let poly = wave_polygon(w, h, Corners(20.0, 8.0, 8.0, 20.0), (50.0, 20.0), 200.0);
        let area_expected = w * h - (4.0 - std::f32::consts::PI) * (2.0 * 400.0 + 2.0 * 64.0) / 4.0;
        assert!((area(&poly) - area_expected).abs() / area_expected < 0.01, "{} vs {area_expected}", area(&poly));
        // nothing past the round left side
        for (x, y) in &poly {
            let (dx, dy) = (20.0 - x.min(20.0), 20.0 - y);
            if *x < 20.0 {
                assert!(dx * dx + dy * dy <= 20.0 * 20.0 + 0.5, "({x}, {y})");
            }
        }
        // square corners stay square
        assert_eq!(rounded_rect(10.0, 10.0, Corners::all(0.0), 4).len(), 4);
    }
}
