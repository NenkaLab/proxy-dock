//! The progress and loading indicators' geometry and timing, pure (M3 Expressive): which parts of a bar are drawn,
//! its wave, how both move, and the shapes the loading indicator turns through. `ui/progress.rs` and
//! `ui/loading.rs` draw them.

use std::{
    f32::consts::{PI, TAU},
    sync::LazyLock,
};

/// between the active part and the track
pub const GAP: f32 = 4.0;
/// how far the wave's middle goes from the bar's
pub const AMPLITUDE: f32 = 3.0;
/// peak to peak: of a known part, and while it is not known
pub const WAVELENGTH: f32 = 40.0;
pub const WAVELENGTH_UNKNOWN: f32 = 20.0;
/// a new value (at one speed) and the wave rising or flattening take this long
const CHANGE_MS: f32 = 500.0;
/// one round of a bar whose value is not known
const CYCLE_MS: f32 = 1750.0;
/// it hurries to the round's end once the value is known
const HURRY: f32 = 2.5;
/// where in the round it stands still when the system asks for less motion (one line, about the middle)
const STILL_MS: f32 = 900.0;

/// a piece of a bar: from, to
pub type Span = (f32, f32);

/// A CSS cubic-bezier easing at `x` (0..1).
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let at = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if at(x1, x2, mid) < x { lo = mid } else { hi = mid }
    }
    at(y1, y2, (lo + hi) / 2.0)
}

fn standard(x: f32) -> f32 {
    bezier(0.2, 0.0, 0.0, 1.0, x)
}

fn emphasized_accelerate(x: f32) -> f32 {
    bezier(0.3, 0.0, 0.8, 0.15, x)
}

/// The two lines (tail, head: parts of the width) of a bar whose value is not known, `ms` into its round.
pub fn unknown_lines(ms: f32) -> [(f32, f32); 2] {
    let at = |from: f32, to: f32| emphasized_accelerate((ms - from) / (to - from));
    // (the later one is the one further left)
    [(at(900.0, 1750.0), at(650.0, 1500.0)), (at(250.0, 1250.0), at(0.0, 1000.0))]
}

/// The wave is flat near both ends of the bar.
fn waves(value: f32) -> bool {
    value > 0.1 && value < 0.95
}

/// Something going from one number to another.
#[derive(Clone, Copy, Debug)]
struct Going {
    from: f32,
    to: f32,
    ms: f32,
}

impl Going {
    fn at(v: f32) -> Self {
        Self { from: v, to: v, ms: CHANGE_MS }
    }
    fn part(&self) -> f32 {
        (self.ms / CHANGE_MS).clamp(0.0, 1.0)
    }
    fn now(&self, ease: impl Fn(f32) -> f32) -> f32 {
        self.from + (self.to - self.from) * ease(self.part())
    }
    fn send(&mut self, to: f32, now: f32) {
        if self.to != to {
            *self = Going { from: now, to, ms: 0.0 };
        }
    }
    fn moving(&self) -> bool {
        self.from != self.to && self.ms < CHANGE_MS
    }
}

/// What a bar shows, moved on frame by frame (`step`).
#[derive(Debug)]
pub struct Bar {
    /// how far into a round of the lines (None: the value is known and shown)
    round: Option<f32>,
    value: Going,
    height: Going,
    /// how many wavelengths the wave has flowed
    pub phase: f32,
    moving: bool,
}

/// What to draw of it now.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// active parts (from, to), left to right, as parts of the width
    pub active: Vec<(f32, f32)>,
    /// the wave's height as a part of the full one
    pub height: f32,
    pub unknown: bool,
    /// it is to be drawn again next frame
    pub moving: bool,
}

impl Bar {
    pub fn new(value: Option<f32>) -> Self {
        let v = value.unwrap_or(0.0);
        Self {
            round: value.is_none().then_some(0.0),
            value: Going::at(v),
            height: Going::at(if value.is_none_or(waves) { 1.0 } else { 0.0 }),
            phase: 0.0,
            moving: false,
        }
    }

    /// `ms` later, with `value` to show (None: not known). `still`: the system asks for less motion.
    pub fn step(&mut self, value: Option<f32>, ms: f32, wavy: bool, still: bool) -> Shown {
        // (it stood still until now: whatever changed starts at this frame)
        let ms = if self.moving { ms.max(0.0) } else { 0.0 };
        match (value, self.round) {
            (None, None) => self.round = Some(0.0),
            (None, Some(at)) => self.round = Some((at + ms) % CYCLE_MS),
            (Some(_), Some(at)) => {
                // the lines run out first, then the value grows from nothing
                let at = at + ms * HURRY;
                self.round = (at < CYCLE_MS && !still).then_some(at);
                if self.round.is_none() {
                    self.value = Going::at(0.0);
                    self.height = Going::at(0.0);
                }
            }
            (Some(_), None) => {
                self.value.ms += ms;
                self.height.ms += ms;
            }
        }
        if let (Some(v), None) = (value, self.round) {
            self.value.send(v, self.value.now(|x| x));
            if still {
                self.value = Going::at(v);
            }
            let up = if waves(self.value.now(|x| x)) { 1.0 } else { 0.0 };
            self.height.send(up, self.height());
            if still {
                self.height = Going::at(up);
            }
        }
        let unknown = self.round.is_some();
        let height = if !wavy {
            0.0
        } else if unknown {
            1.0
        } else {
            self.height()
        };
        if height > 0.0 && !still {
            // one wavelength a second
            self.phase = (self.phase + ms / 1000.0).fract();
        }
        let active = match self.round {
            Some(at) => unknown_lines(if still { STILL_MS } else { at }).into_iter().filter(|(a, b)| b > a).collect(),
            None => Some((0.0, self.value.now(|x| x))).into_iter().filter(|(_, v)| *v > 0.0).collect(),
        };
        self.moving = !still && (unknown || self.value.moving() || (wavy && self.height.moving()) || height > 0.0);
        Shown { active, height, unknown, moving: self.moving }
    }

    fn height(&self) -> f32 {
        let up = self.height.to > self.height.from;
        self.height.now(if up { standard } else { emphasized_accelerate })
    }
}

/// The active parts and the pieces of track between and beside them, in pixels (from, to), on a bar `width` wide
/// and `thick` high whose ends are round: nothing is shorter than its own ends.
pub fn pieces(width: f32, thick: f32, active: &[Span]) -> (Vec<Span>, Vec<Span>) {
    let (mut on, mut track) = (Vec::new(), Vec::new());
    // where the next piece of track may begin
    let mut free = 0.0;
    for &(a, b) in active {
        let (a, b) = (a.clamp(0.0, 1.0) * width, b.clamp(0.0, 1.0) * width);
        let a = a.min(width - thick).max(0.0);
        let b = b.max(a + thick).min(width);
        if a - GAP - free >= thick {
            track.push((free, a - GAP));
        }
        on.push((a, b));
        free = b + GAP;
    }
    if width - free >= thick {
        track.push((free, width));
    }
    (on, track)
}

/// Points of the middle line (drawn as a spline: twelve a wavelength are plenty) of a wavy part from `from` to `to`: (x, how far below the bar's middle). The round ends are
/// inside it. The peaks go left as `phase` (in wavelengths) grows.
pub fn wave(from: f32, to: f32, thick: f32, height: f32, wavelength: f32, phase: f32) -> Vec<(f32, f32)> {
    let (a, b) = (from + thick / 2.0, (to - thick / 2.0).max(from + thick / 2.0 + 0.01));
    let n = ((b - a) / (wavelength / 12.0)).ceil().max(1.0) as usize;
    (0..=n)
        .map(|i| {
            let x = a + (b - a) * i as f32 / n as f32;
            (x, AMPLITUDE * height * (TAU * (x / wavelength + phase)).sin())
        })
        .collect()
}

// ---- the loading indicator ----

/// how long each shape has, and how long the whole takes to turn once besides
const SHAPE_MS: f32 = 650.0;
const TURN_MS: f32 = 4666.0;
/// nothing is shown of a shorter wait
pub const LOADING_AFTER_MS: f32 = 200.0;
const POINTS: usize = 180;
/// times each corner is evened out where a shape is made of arcs and straight lines
const EVEN: usize = 12;
const SHAPES: usize = 7;

/// Shape `i`'s edge at angle `a`: its distance from the middle, at most 1. Drawn after the guide's seven: a soft
/// burst, a nine-sided cookie, a pentagon, a pill, a sun, a four-sided cookie and an oval.
fn edge(i: usize, a: f32) -> f32 {
    // `n` rounded bumps, `depth` deep
    let bumps = |n: f32, depth: f32| 1.0 - depth * (1.0 - (n * a).cos()) / 2.0;
    // `n` points, `depth` deep, their tips rounded by `soft`
    let points = |n: f32, depth: f32, soft: f32| {
        let s = (n * a / 2.0).sin();
        let r = |s: f32| (s * s + soft * soft).sqrt();
        1.0 - depth * (r(s) - soft) / (r(1.0) - soft)
    };
    match i % SHAPES {
        0 => points(10.0, 0.26, 0.35),
        1 => bumps(9.0, 0.12),
        2 => {
            // a pentagon whose corners are circles: along each side straight, round near its ends
            let (corner, side) = (0.36, TAU / 5.0);
            let a = (a + PI / 2.0).rem_euclid(side) - side / 2.0;
            let out = 1.0 - corner;
            let flat = (out * (side / 2.0).cos() + corner) / a.cos();
            // (the corner's circle, whose middle is `out` away at half a side's angle)
            let d = side / 2.0 - a.abs();
            let round = out * d.cos() + (corner * corner - (out * d.sin()).powi(2)).max(0.0).sqrt();
            if flat * a.sin().abs() <= out * (side / 2.0).sin() { flat } else { round }
        }
        3 => {
            // a pill lying on its diagonal: two half circles and what is between them
            let (half, long) = (0.68, 0.32);
            let (x, y) = ((a - PI / 4.0).cos().abs(), (a - PI / 4.0).sin().abs());
            if x * half <= y * long { half / y } else { long * x + (half * half - (long * y).powi(2)).max(0.0).sqrt() }
        }
        4 => points(8.0, 0.18, 0.5),
        5 => bumps(4.0, 0.2),
        _ => {
            let (x, y) = ((a + PI / 4.0).cos(), (a + PI / 4.0).sin() / 0.7);
            1.0 / (x * x + y * y).sqrt()
        }
    }
}

/// Every shape at `POINTS` angles. The pentagon and the pill are arcs meeting straight lines: there the bend would
/// jump, so it is spread over a few degrees. Drawn as splines, all of them bend without a jump.
static EDGES: LazyLock<[[f32; POINTS]; SHAPES]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let mut r: [f32; POINTS] = std::array::from_fn(|n| edge(i, TAU * n as f32 / POINTS as f32));
        if matches!(i, 2 | 3) {
            for _ in 0..EVEN {
                r = std::array::from_fn(|n| (r[(n + POINTS - 1) % POINTS] + 2.0 * r[n] + r[(n + 1) % POINTS]) / 4.0);
            }
            let most = r.iter().copied().fold(0.0, f32::max);
            r = r.map(|r| r / most);
        }
        r
    })
});

/// How far a spring (damping 0.6, stiffness 200) has got after `ms`; it goes a little past 1 and back.
fn spring(ms: f32) -> f32 {
    let (t, z, w) = (ms / 1000.0, 0.6_f32, 200.0_f32.sqrt());
    let k = (1.0 - z * z).sqrt();
    1.0 - (-z * w * t).exp() * ((w * k * t).cos() + z / k * (w * k * t).sin())
}

/// The loading indicator's outline `ms` after it began: points around the middle, at most about 1 away.
pub fn loading(ms: f32) -> Vec<(f32, f32)> {
    let step = (ms.max(0.0) / SHAPE_MS).floor();
    let (i, p) = (step as usize, spring(ms.max(0.0) - step * SHAPE_MS));
    let turn = (step + p) * PI / 2.0 + TAU * ms / TURN_MS;
    (0..POINTS)
        .map(|n| {
            let a = TAU * n as f32 / POINTS as f32;
            let (from, to) = (EDGES[i % SHAPES][n], EDGES[(i + 1) % SHAPES][n]);
            let r = from + (to - from) * p;
            (r * (a + turn).cos(), r * (a + turn).sin())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(b: &mut Bar, v: Option<f32>, ms: f32) -> Shown {
        let mut s = b.step(v, 0.0, true, false);
        let mut left = ms;
        while left > 0.0 {
            s = b.step(v, 10.0, true, false);
            left -= 10.0;
        }
        s
    }

    #[test]
    fn a_bar_keeps_a_gap_and_its_round_ends() {
        assert_eq!(pieces(240.0, 4.0, &[]), (vec![], vec![(0.0, 240.0)]));
        assert_eq!(pieces(240.0, 4.0, &[(0.0, 0.5)]), (vec![(0.0, 120.0)], vec![(124.0, 240.0)]));
        // (almost nothing is a dot)
        assert_eq!(pieces(240.0, 4.0, &[(0.0, 0.001)]).0, [(0.0, 4.0)]);
        assert_eq!(pieces(240.0, 4.0, &[(0.0, 1.0)]), (vec![(0.0, 240.0)], vec![]));
        let (on, track) = pieces(240.0, 4.0, &[(0.1, 0.2), (0.5, 0.75)]);
        assert_eq!(on, [(24.0, 48.0), (120.0, 180.0)]);
        assert_eq!(track, [(0.0, 20.0), (52.0, 116.0), (184.0, 240.0)]);
    }

    #[test]
    fn a_value_is_reached_at_one_speed_and_never_passed() {
        let mut b = Bar::new(Some(0.2));
        assert_eq!(b.step(Some(0.2), 16.0, true, false).active, [(0.0, 0.2)]);
        let mut last = 0.2;
        for i in 0..100 {
            let v = b.step(Some(0.6), 10.0, true, false).active[0].1;
            assert!(v >= last && v <= 0.6, "{v} after {last}");
            if i == 25 {
                assert!((v - 0.4).abs() < 0.02, "{v}");
            }
            last = v;
        }
        assert_eq!(last, 0.6);
    }

    #[test]
    fn the_wave_is_flat_at_both_ends_and_then_rests() {
        for v in [0.05, 1.0] {
            let s = run(&mut Bar::new(Some(0.5)), Some(v), 1500.0);
            assert_eq!((s.height, s.moving), (0.0, false), "{v}");
        }
        let s = run(&mut Bar::new(Some(0.0)), Some(0.5), 1500.0);
        assert_eq!((s.height, s.moving), (1.0, true));
        // (a straight one rests wherever it is)
        let mut b = Bar::new(Some(0.5));
        assert!(!b.step(Some(0.5), 10.0, false, false).moving);
    }

    #[test]
    fn the_first_value_waits_for_the_lines_to_run_out() {
        let mut b = Bar::new(None);
        let s = run(&mut b, None, 1000.0);
        assert!(s.unknown && s.moving && !s.active.is_empty());
        let s = run(&mut b, Some(0.5), 200.0);
        assert!(s.unknown);
        let s = run(&mut b, Some(0.5), 200.0);
        assert!(!s.unknown && s.active.first().is_none_or(|a| a.1 < 0.25), "{s:?}");
        assert_eq!(run(&mut b, Some(0.5), 600.0).active, [(0.0, 0.5)]);
    }

    #[test]
    fn less_motion_stands_still() {
        let mut b = Bar::new(None);
        let s = b.step(None, 16.0, true, true);
        assert!(!s.moving && !s.active.is_empty());
        assert_eq!(b.step(None, 16.0, true, true), s);
        let s = b.step(Some(0.5), 16.0, true, true);
        assert_eq!((s.active, s.height, s.moving), (vec![(0.0, 0.5)], 1.0, false));
    }

    #[test]
    fn the_lines_run_left_to_right_without_meeting() {
        for ms in 0..175 {
            let [second, first] = unknown_lines(ms as f32 * 10.0);
            for (tail, head) in [first, second] {
                assert!(head >= tail);
            }
            assert!(second.1 <= first.0 || first.0 >= 1.0 || second.1 == 0.0, "{ms}: {second:?} {first:?}");
        }
        assert_eq!(unknown_lines(CYCLE_MS), [(1.0, 1.0); 2]);
    }

    #[test]
    fn a_wave_stays_in_its_bar() {
        let w = wave(0.0, 120.0, 4.0, 1.0, WAVELENGTH, 0.3);
        assert_eq!((w[0].0, w.last().unwrap().0), (2.0, 118.0));
        assert!(w.iter().all(|p| p.1.abs() <= AMPLITUDE) && w.iter().any(|p| p.1.abs() > AMPLITUDE * 0.95));
        // the peaks go left
        let peak = |phase| {
            let w = wave(0.0, 42.0, 4.0, 1.0, WAVELENGTH, phase);
            w.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0
        };
        assert!(peak(0.1) < peak(0.0));
    }

    #[test]
    fn the_shapes_are_whole_and_one_size() {
        for i in 0..SHAPES {
            let r: Vec<f32> = (0..720).map(|n| edge(i, TAU * n as f32 / 720.0)).collect();
            let most = r.iter().copied().fold(0.0, f32::max);
            assert!((most - 1.0).abs() < 0.01, "shape {i}: {most}");
            assert!(r.iter().all(|r| *r > 0.6), "shape {i}");
            for n in 0..720 {
                assert!((r[n] - r[(n + 1) % 720]).abs() < 0.02, "shape {i} jumps at {n}");
            }
        }
    }

    #[test]
    fn waves_and_shapes_bend_without_a_jump() {
        use crate::curve::{spline, tests::jumps};
        for ms in [0.0, 200.0, 1300.0, 1400.0, 1950.0, 2100.0, 2600.0] {
            let p = loading(ms);
            let (turn, bend) = jumps(p[0], &spline(&p, true), true);
            assert!(turn < 0.01 && bend < 0.05, "{ms}: {turn} {bend}");
        }
        let w = wave(0.0, 200.0, 4.0, 1.0, WAVELENGTH_UNKNOWN, 0.2);
        let (turn, bend) = jumps(w[0], &spline(&w, false), false);
        assert!(turn < 0.001 && bend < 0.001, "{turn} {bend}");
        // and between two points of a shape it changes little: no corner is left (0.4 where an arc met a side)
        for i in [2, 3] {
            let r = &EDGES[i];
            let second = |n: usize| r[(n + 1) % POINTS] - 2.0 * r[n % POINTS] + r[(n + POINTS - 1) % POINTS];
            let step = (TAU / POINTS as f32).powi(2);
            let most = (0..POINTS).map(|n| (second(n + 1) - second(n)).abs() / step).fold(0.0, f32::max);
            assert!(most < 0.6, "shape {i}: {most}");
        }
    }

    #[test]
    fn a_shape_ends_where_the_next_begins() {
        let far = |a: &[(f32, f32)], b: &[(f32, f32)]| {
            a.iter().zip(b).map(|(a, b)| (a.0 - b.0).hypot(a.1 - b.1)).fold(0.0, f32::max)
        };
        for i in 1..9 {
            let t = SHAPE_MS * i as f32;
            assert!(far(&loading(t - 0.1), &loading(t + 0.1)) < 0.03, "{i}");
        }
        assert!(loading(300.0).iter().all(|p| p.0.hypot(p.1) < 1.1));
    }
}
