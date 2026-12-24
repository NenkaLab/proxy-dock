//! Curves with no kinks, pure: everything bent that we draw ourselves goes through here, so its bend changes
//! without a jump (G2 or better: direction and curvature both carry on over every joint). `ui/curve.rs` puts them
//! into a path. Plain arcs meeting straight lines (G1) are left to where M3 asks for them: corner radii, round ends.

/// (x, y), y down
pub type Pt = (f32, f32);

/// A cubic Bézier from where the last one ended: its two handles, then its end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cubic(pub Pt, pub Pt, pub Pt);

/// how often the slopes are gone over: each time at least halves what they are off by
const ROUNDS: usize = 20;

/// The cubic spline through `pts` (about evenly spaced), from the first to the last, and back if `closed`. Its
/// second derivative carries on over every point, and is 0 at the ends of an open one.
pub fn spline(pts: &[Pt], closed: bool) -> Vec<Cubic> {
    let n = pts.len();
    if n < 2 || (closed && n < 3) {
        return Vec::new();
    }
    let last = n - 1;
    let diff = |a: Pt, b: Pt| (3.0 * (b.0 - a.0), 3.0 * (b.1 - a.1));
    // the slopes `m`: m[i-1] + 4 m[i] + m[i+1] = 3 (p[i+1] - p[i-1])
    let mut m = vec![(0.0_f32, 0.0_f32); n];
    for _ in 0..ROUNDS {
        for i in 0..n {
            let (d, near, own) = if !closed && i == 0 {
                (diff(pts[0], pts[1]), m[1], 2.0)
            } else if !closed && i == last {
                (diff(pts[last - 1], pts[last]), m[last - 1], 2.0)
            } else {
                let (a, b) = ((i + last) % n, (i + 1) % n);
                (diff(pts[a], pts[b]), (m[a].0 + m[b].0, m[a].1 + m[b].1), 4.0)
            };
            m[i] = ((d.0 - near.0) / own, (d.1 - near.1) / own);
        }
    }
    (0..if closed { n } else { last })
        .map(|i| {
            let (j, p) = ((i + 1) % n, pts[i]);
            let (q, a, b) = (pts[j], m[i], m[j]);
            Cubic((p.0 + a.0 / 3.0, p.1 + a.1 / 3.0), (q.0 - b.0 / 3.0, q.1 - b.1 / 3.0), q)
        })
        .collect()
}

/// The cubic spline through `pts`, however unevenly spaced, with the slope `ends` at both its first and its last
/// point (length 1 = as fast as the points are apart). Its first and second derivatives carry on over every point.
pub fn through(pts: &[Pt], ends: Pt) -> Vec<Cubic> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let wide: Vec<f32> = pts.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1).max(1e-3)).collect();
    let steep = |i: usize| ((pts[i + 1].0 - pts[i].0) / wide[i], (pts[i + 1].1 - pts[i].1) / wide[i]);
    // the slopes `m`, from the rows  r m[i-1] + 2 (l + r) m[i] + l m[i+1] = 3 (r steep[i-1] + l steep[i]),
    // l and r being the widths before and after: each row taken out of the next, then solved from the end
    let mut m = vec![ends; n];
    let mut up = vec![0.0_f32; n];
    for i in 1..n - 1 {
        let ((l, r), (a, b)) = ((wide[i - 1], wide[i]), (steep(i - 1), steep(i)));
        let own = 2.0 * (l + r) - r * up[i - 1];
        up[i] = l / own;
        let row = |a: f32, b: f32, before: f32| (3.0 * (r * a + l * b) - r * before) / own;
        m[i] = (row(a.0, b.0, m[i - 1].0), row(a.1, b.1, m[i - 1].1));
    }
    for i in (1..n - 1).rev() {
        m[i] = (m[i].0 - up[i] * m[i + 1].0, m[i].1 - up[i] * m[i + 1].1);
    }
    (0..n - 1)
        .map(|i| {
            let (p, q, t) = (pts[i], pts[i + 1], wide[i] / 3.0);
            Cubic((p.0 + m[i].0 * t, p.1 + m[i].1 * t), (q.0 - m[i + 1].0 * t, q.1 - m[i + 1].1 * t), q)
        })
        .collect()
}

/// A chart's line through `line` (x rising, however unevenly) as its heights at `k` even places from the first x to
/// the last. It goes through every value and never past one (no peak that was not measured), its first and second
/// derivatives carrying on: fifth-degree pieces, level where the values turn.
pub fn heights(line: &[Pt], k: usize) -> Vec<f32> {
    let n = line.len();
    if n < 2 || k < 2 {
        return line.iter().take(1).flat_map(|p| std::iter::repeat_n(p.1, k)).collect();
    }
    let wide = |i: usize| (line[i + 1].0 - line[i].0).max(0.0);
    let steep = |i: usize| if wide(i) > 0.0 { (line[i + 1].1 - line[i].1) / wide(i) } else { 0.0 };
    // the slope at each value: the harmonic mean of those beside it, the nearer value counting more, and at most
    // twice the smaller (a steeper one would make the line turn back between two values)
    let slope = |i: usize| {
        if i == 0 || i == n - 1 {
            return steep(i.max(1) - 1);
        }
        let ((a, b), (l, r)) = ((steep(i - 1), steep(i)), (wide(i - 1), wide(i)));
        if a * b <= 0.0 {
            return 0.0;
        }
        let (near, far) = (2.0 * r + l, r + 2.0 * l);
        let m = (near + far) / (near / a + far / b);
        m.signum() * m.abs().min(2.0 * a.abs().min(b.abs()))
    };
    let (from, to) = (line[0].0, line[n - 1].0);
    let mut i = 0;
    (0..k)
        .map(|at| {
            let x = from + (to - from) * at as f32 / (k - 1) as f32;
            while i < n - 2 && line[i + 1].0 <= x {
                i += 1;
            }
            let (y, w) = (line[i].1, wide(i));
            let t = if w > 0.0 { ((x - line[i].0) / w).clamp(0.0, 1.0) } else { 1.0 };
            let (d, a, b) = (line[i + 1].1 - y, slope(i) * w, slope(i + 1) * w);
            let (t3, t4, t5) = (t.powi(3), t.powi(4), t.powi(5));
            y + d * (10.0 * t3 - 15.0 * t4 + 6.0 * t5)
                + a * (t - 6.0 * t3 + 8.0 * t4 - 3.0 * t5)
                + b * (-4.0 * t3 + 7.0 * t4 - 3.0 * t5)
        })
        .collect()
}

/// `heights` of evenly spaced values, `per` steps from each to the next, both ends among them.
pub fn chart(ys: &[f32], per: usize) -> Vec<f32> {
    let line: Vec<Pt> = ys.iter().enumerate().map(|(i, y)| (i as f32, *y)).collect();
    heights(&line, ys.len().saturating_sub(1) * per.max(1) + 1)
}

/// Heights at even places (parts of `h` from the top) as points over a `w` × `h` box.
pub fn across(ys: &[f32], w: f32, h: f32) -> Vec<Pt> {
    let step = w / (ys.len().max(2) - 1) as f32;
    ys.iter().enumerate().map(|(i, y)| (i as f32 * step, y * h)).collect()
}

/// `chart` as points over a `w` × `h` box, `ys` being parts of its height from the top; a step is about 3 px.
pub fn chart_points(ys: &[f32], w: f32, h: f32) -> Vec<Pt> {
    let per = (w / ys.len().max(2) as f32 / 3.0).ceil().clamp(1.0, 24.0) as usize;
    across(&chart(ys, per), w, h)
}

/// How many straight sides a circle of radius `r` needs to look round: none is further than 0.05 px off.
pub fn sides(r: f32) -> usize {
    (std::f32::consts::PI / (1.0 - 0.05 / r.max(0.1)).clamp(0.0, 1.0).acos()).ceil().clamp(12.0, 240.0) as usize
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn bend(d1: Pt, d2: Pt) -> f32 {
        (d1.0 * d2.1 - d1.1 * d2.0) / d1.0.hypot(d1.1).powi(3)
    }

    /// The most the direction (radians) and the curvature jump at a joint of the line from `from`.
    pub fn jumps(from: Pt, line: &[Cubic], closed: bool) -> (f32, f32) {
        let at = |p: Pt, q: Pt, k: f32| ((q.0 - p.0) * k, (q.1 - p.1) * k);
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut p = from;
        for Cubic(a, b, q) in line {
            let second = |x: Pt, y: Pt, z: Pt| (6.0 * (x.0 - 2.0 * y.0 + z.0), 6.0 * (x.1 - 2.0 * y.1 + z.1));
            starts.push((at(p, *a, 3.0), second(p, *a, *b)));
            ends.push((at(*b, *q, 3.0), second(*a, *b, *q)));
            p = *q;
        }
        let n = line.len();
        (0..if closed { n } else { n - 1 }).fold((0.0, 0.0), |most, i| {
            let ((e1, e2), (s1, s2)) = (ends[i], starts[(i + 1) % n]);
            let turn = (e1.0 * s1.1 - e1.1 * s1.0).atan2(e1.0 * s1.0 + e1.1 * s1.1).abs();
            (most.0.max(turn), most.1.max((bend(e1, e2) - bend(s1, s2)).abs()))
        })
    }

    #[test]
    fn a_spline_goes_through_its_points_without_a_kink() {
        let open = [(0.0, 0.0), (10.0, 8.0), (20.0, -3.0), (30.0, 5.0), (40.0, 5.0)];
        let line = spline(&open, false);
        assert_eq!(line.iter().map(|c| c.2).collect::<Vec<_>>(), open[1..]);
        let (turn, bend) = jumps(open[0], &line, false);
        assert!(turn < 1e-3 && bend < 1e-3, "{turn} {bend}");
        let round: Vec<Pt> = (0..12).map(|i| (TAU * i as f32 / 12.0).sin_cos()).collect();
        let line = spline(&round, true);
        let (turn, bend) = jumps(round[0], &line, true);
        assert!(line.len() == 12 && turn < 1e-3 && bend < 1e-2, "{turn} {bend}");
        // through points unevenly apart, leaving and arriving level
        let far = [(0.0, 0.0), (10.0, 80.0), (200.0, 90.0), (210.0, 20.0), (150.0, 0.0)];
        let line = through(&far, (1.5, 0.0));
        assert_eq!(line.iter().map(|c| c.2).collect::<Vec<_>>(), far[1..]);
        let (turn, bend) = jumps(far[0], &line, false);
        assert!(turn < 1e-3 && bend < 1e-3, "{turn} {bend}");
        assert!(line[0].0.0 > 0.0 && line[0].0.1 == 0.0 && line[3].1.0 < 150.0 && line[3].1.1 == 0.0);
        // (nothing to draw)
        assert!(through(&open[..1], (1.0, 0.0)).is_empty());
        assert!(spline(&open[..1], false).is_empty() && spline(&open[..2], true).is_empty());
    }

    #[test]
    fn a_chart_shows_what_was_measured_and_nothing_past_it() {
        let ys = [0.0, 0.0, 0.9, 1.0, 0.2, 0.25, 0.9, 0.1, 0.1];
        let line = chart(&ys, 40);
        assert_eq!(line.len(), 8 * 40 + 1);
        for (i, pair) in ys.windows(2).enumerate() {
            let part = &line[i * 40..=(i + 1) * 40];
            assert!((part[0] - pair[0]).abs() < 1e-6 && (part[40] - pair[1]).abs() < 1e-6);
            let up = (pair[1] - pair[0]).signum();
            assert!(part.windows(2).all(|p| (p[1] - p[0]) * up >= -1e-5), "{i} turns back");
        }
        // the second derivative does not jump at a value (it does by about 1 where straight lines meet)
        let second = |k: usize| (line[k - 1] - 2.0 * line[k] + line[k + 1]) * 1600.0;
        for i in 1..8 {
            assert!((second(i * 40 + 1) - second(i * 40 - 1)).abs() < 3.0, "{i}");
        }
        assert_eq!(chart(&[0.5], 4), [0.5]);
        let p = chart_points(&ys, 240.0, 50.0);
        assert_eq!((p[0], *p.last().unwrap()), ((0.0, 0.0), (240.0, 5.0)));
    }

    #[test]
    fn values_at_uneven_times_make_a_chart_as_smooth() {
        let line = [(0.0, 0.1), (0.05, 0.6), (0.4, 0.7), (0.5, 0.7), (0.6, 0.2), (1.0, 0.9)];
        let k = 2001;
        let ys = heights(&line, k);
        let at = |x: f32| (x * (k - 1) as f32).round() as usize;
        for p in line.windows(2) {
            let part = &ys[at(p[0].0)..=at(p[1].0)];
            assert!((part[0] - p[0].1).abs() < 1e-3 && (part.last().unwrap() - p[1].1).abs() < 1e-3, "{p:?}");
            let up = (p[1].1 - p[0].1).signum();
            assert!(part.windows(2).all(|q| (q[1] - q[0]) * up >= -1e-5), "{p:?} turns back");
        }
        // the direction does not jump at a value: straight lines would turn it by 9.7 at 0.05
        let turn = |i: usize| (ys[i - 1] - 2.0 * ys[i] + ys[i + 1]) * (k - 1) as f32;
        assert!(line[1..5].iter().all(|p| turn(at(p.0)).abs() < 0.1));
        // (two values at one time, one value, none)
        assert!(heights(&[(0.0, 0.0), (0.5, 0.2), (0.5, 0.8), (1.0, 1.0)], 9).iter().all(|y| (0.0..=1.0).contains(y)));
        assert_eq!(heights(&[(0.3, 0.5)], 3), [0.5; 3]);
        assert!(heights(&[], 3).is_empty());
    }

    #[test]
    fn a_bigger_circle_has_more_sides() {
        assert!(sides(4.0) < sides(40.0) && sides(40.0) < sides(400.0) && sides(1e6) == 240);
        let r = 40.0;
        assert!(r * (1.0 - (TAU / 2.0 / sides(r) as f32).cos()) <= 0.0501);
    }
}
