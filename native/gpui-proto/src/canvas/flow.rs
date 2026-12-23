//! The traffic on the canvas's links, pure: how much goes up (toward the exit) and comes down (back to the card),
//! and what moves for it. Beside a busy link run fins, those going up on one side and those coming down on the
//! other; the line gets wider; a dot runs along it for every new connection.

use std::collections::HashMap;

use super::{
    board::{Board, Link},
    geom::P,
};
use crate::curve::{Cubic, spline};

/// between two fins going the same way (world units, as all lengths here)
pub const SPACING: f32 = 44.0;
/// a new connection's dot runs at this speed (per second)
const PULSE_SPEED: f32 = 320.0;
/// at most this many dots on a link for one message (one a second), spread over that second
const PULSES: usize = 4;
/// how fast a width or a fin's height comes to where it goes (per second)
const EASE: f32 = 9.0;
/// a link's width with no traffic, and the least and the most with some
pub const IDLE: f32 = 2.0;
const BUSY: (f32, f32) = (3.0, 8.0);

/// the height of a fin with next to no traffic (all of it from about 3 MB/s on)
const LEAST_OUT: f32 = 0.55;

/// 1 KB/s … 100 MB/s as 0 … 1, on a log scale
fn scale(rate: f32) -> f32 {
    ((rate.max(1024.0).log10() - 3.0) / 5.0).clamp(0.0, 1.0)
}

/// How far fins are out for their traffic: a trickle (the answers to a download, say) must not look like a flood.
fn height(rate: f32) -> f32 {
    if rate > 0.0 { LEAST_OUT + (1.0 - LEAST_OUT) * (scale(rate) / 0.7).min(1.0) } else { 0.0 }
}

/// One way along a link.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Way {
    /// bytes per second
    pub rate: f32,
    /// how far its fins have come, within one spacing
    pub shift: f32,
    /// how far its fins are out (0 = none, 1 = all)
    pub out: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkFlow {
    pub up: Way,
    pub down: Way,
    pub width: f32,
    /// how far each new connection's dot has run (below 0: it has not started)
    pub pulses: Vec<f32>,
}

impl Default for LinkFlow {
    fn default() -> Self {
        Self { up: Way::default(), down: Way::default(), width: IDLE, pulses: vec![] }
    }
}

impl LinkFlow {
    fn width_to(&self) -> f32 {
        let rate = self.up.rate + self.down.rate;
        if rate > 0.0 { BUSY.0 + (BUSY.1 - BUSY.0) * scale(rate) } else { IDLE }
    }
}

/// What moves on the links, by link id.
#[derive(Clone, Debug, Default)]
pub struct Flow {
    links: HashMap<u32, LinkFlow>,
}

impl Flow {
    /// A board with rates of its own (the samples): a part of each goes up, the rest comes down.
    pub fn of(b: &Board) -> Self {
        let mut f = Self::default();
        for l in b.links.iter().filter(|l| l.rate > 0.0) {
            let link = f.links.entry(l.id).or_default();
            (link.up.rate, link.down.rate) = (l.rate * 0.25, l.rate * 0.75);
        }
        f
    }

    /// The core's "flow": bytes per second up and down and connections opened, by the link's number in its canvas.
    pub fn take(&mut self, b: &Board, up: &[f32], down: &[f32], conns: &[f32]) {
        let at = |v: &[f32], l: &Link| l.wire.and_then(|i| v.get(i)).copied().unwrap_or(0.0).max(0.0);
        for l in &b.links {
            let (up, down, conns) = (at(up, l), at(down, l), at(conns, l));
            if up + down + conns == 0.0 && !self.links.contains_key(&l.id) {
                continue;
            }
            let link = self.links.entry(l.id).or_default();
            (link.up.rate, link.down.rate) = (up, down);
            let n = (conns.ceil() as usize).min(PULSES);
            link.pulses.extend((0..n).map(|k| -(k as f32 / n as f32) * PULSE_SPEED));
        }
    }

    /// Carries what moves over to a board that takes the place of `old`: a link is the same one when it joins the
    /// same blocks' same lanes.
    pub fn moved(mut self, old: &Board, new: &Board) -> Self {
        let ends = |b: &Board, l: &Link| -> Option<(String, usize, String, usize)> {
            Some((b.node(l.from.0)?.key.clone(), l.from.1, b.node(l.to.0)?.key.clone(), l.to.1))
        };
        let mut was: HashMap<_, _> =
            old.links.iter().filter_map(|l| Some((ends(old, l)?, self.links.remove(&l.id)?))).collect();
        let links = new.links.iter().filter_map(|l| Some((l.id, was.remove(&ends(new, l)?)?))).collect();
        Self { links }
    }

    /// Bytes per second passing each block, both ways together: what its inputs carry or, where nothing comes in (a
    /// card), its outputs. Those with none are left out.
    pub fn passing(&self, b: &Board) -> HashMap<u32, f32> {
        let mut sides: HashMap<u32, (f32, f32)> = HashMap::new();
        for l in &b.links {
            let rate = self.links.get(&l.id).map_or(0.0, |f| f.up.rate + f.down.rate);
            if rate > 0.0 {
                sides.entry(l.from.0).or_default().1 += rate;
                sides.entry(l.to.0).or_default().0 += rate;
            }
        }
        sides.into_iter().map(|(id, (come, go))| (id, if come > 0.0 { come } else { go })).collect()
    }

    pub fn get(&self, link: u32) -> Option<&LinkFlow> {
        self.links.get(&link)
    }

    /// `dt` seconds on. With `still` (the system asks for less motion) nothing runs: the fins stand and the widths
    /// are there at once. False when nothing is left to move.
    pub fn step(&mut self, dt: f32, fins: bool, still: bool) -> bool {
        let ease = if still { 1.0 } else { 1.0 - (-EASE * dt).exp() };
        let near = |v: &mut f32, to: f32| {
            *v += (to - *v) * ease;
            if (to - *v).abs() < 0.01 {
                *v = to;
            }
            *v != to
        };
        let mut moving = false;
        self.links.retain(|_, l| {
            let to = l.width_to();
            let mut more = near(&mut l.width, to);
            for way in [&mut l.up, &mut l.down] {
                more |= near(&mut way.out, if fins { height(way.rate) } else { 0.0 });
                if way.out > 0.0 && !still {
                    way.shift = (way.shift + (40.0 + 160.0 * scale(way.rate)) * dt) % SPACING;
                    more = true;
                }
            }
            if still {
                l.pulses.clear();
            }
            l.pulses.iter_mut().for_each(|d| *d += PULSE_SPEED * dt);
            more |= !l.pulses.is_empty();
            moving |= more;
            more || l.up.rate + l.down.rate > 0.0
        });
        moving
    }

    /// Drops the dots that have run past their link's end; `len` = a link's length (None: not drawn now, none kept).
    pub fn arrived(&mut self, len: impl Fn(u32) -> Option<f32>) {
        for (id, l) in self.links.iter_mut().filter(|(_, l)| !l.pulses.is_empty()) {
            let len = len(*id).unwrap_or(0.0);
            l.pulses.retain(|d| *d < len);
        }
    }
}

/// A fin's outline beside a line `width` wide, `out` (0 … 1) of its height: (along the way it goes, away from the
/// line), from its front foot over the tip to its back foot. Its feet are at the line's middle, under the line. One
/// smooth curve, the tip rounded and leaning back.
pub fn fin(width: f32, out: f32) -> (P, Vec<Cubic>) {
    let e = width / 2.0;
    let side =
        [(8.0, 0.0), (5.6, e + 3.2), (1.4, e + 6.6), (-3.6, e + 8.6), (-5.0, e + 6.6), (-4.4, e + 3.0), (-6.0, 0.0)];
    let side = side.map(|(x, y)| (x, y * out));
    (side[0], spline(&side, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::board::Kind;

    fn board() -> Board {
        let mut b = Board::default();
        let card = b.add(Kind::Inbound, "card", "", (0.0, 0.0), &[], &["o"]);
        let rule = b.add(Kind::Router, "if", "", (400.0, 0.0), &["i"], &["a", "b"]);
        let out = b.add(Kind::Outbound, "out", "", (800.0, 0.0), &["i"], &[]);
        for (n, k) in b.nodes.iter_mut().zip(["card", "if", "out"]) {
            n.key = k.into();
        }
        b.connect((card, 0), (rule, 0));
        b.connect((rule, 1), (out, 0));
        for (i, l) in b.links.iter_mut().enumerate() {
            l.wire = Some(i);
        }
        b
    }

    #[test]
    fn traffic_runs_both_ways_and_settles_when_it_ends() {
        let b = board();
        let (busy, idle) = (b.links[1].id, b.links[0].id);
        let mut f = Flow::default();
        f.take(&b, &[0.0, 2048.0], &[0.0, 5e6], &[0.0, 9.0]);
        assert!(f.get(idle).is_none());
        assert_eq!(f.get(busy).unwrap().pulses.len(), PULSES);
        for _ in 0..60 {
            assert!(f.step(1.0 / 60.0, true, false));
        }
        let l = f.get(busy).unwrap().clone();
        assert!(l.up.out > LEAST_OUT && l.up.out < 0.7 && l.down.out > 0.99 && l.width > 5.0 && l.width < BUSY.1);
        // the first dot is a second ahead, the last has a quarter of one to go to be there
        assert!((l.pulses[0] - PULSE_SPEED).abs() < 1.0 && l.pulses[3] > 0.0);
        f.arrived(|_| Some(200.0));
        assert_eq!(f.get(busy).unwrap().pulses.len(), 2);
        // switched off in the settings: the fins go in, the width stays
        for _ in 0..90 {
            f.step(1.0 / 60.0, false, false);
        }
        assert_eq!((f.get(busy).unwrap().up.out, f.get(busy).unwrap().width), (0.0, l.width_to()));
        f.arrived(|_| None);
        assert!(!f.step(0.1, false, false), "nothing to move: no more frames");
        // no more traffic: back to an idle line, then nothing is kept
        f.take(&b, &[], &[], &[]);
        assert!(f.step(0.05, true, false));
        for _ in 0..90 {
            f.step(1.0 / 60.0, true, false);
        }
        assert!(f.get(busy).is_none());
    }

    #[test]
    fn a_block_shows_what_comes_in_and_a_card_what_goes_out() {
        let mut b = board();
        let ids: Vec<u32> = b.nodes.iter().map(|n| n.id).collect();
        let mut f = Flow::default();
        f.take(&b, &[100.0, 30.0], &[900.0, 70.0], &[0.0, 5.0]);
        let p = f.passing(&b);
        assert_eq!(ids.iter().map(|id| p[id]).collect::<Vec<_>>(), [1000.0, 1000.0, 100.0]);
        f.take(&b, &[], &[], &[]);
        assert!(f.passing(&b).is_empty());
        // the line is there also with no traffic, but not on what none passes by itself
        assert!(b.nodes[0].shows_rate() && b.nodes[0].head() > crate::canvas::board::HEAD);
        b.nodes[0].kind = Kind::Pc;
        assert!(!b.nodes[0].shows_rate());
    }

    #[test]
    fn with_less_motion_the_fins_stand_still() {
        let b = board();
        let mut f = Flow::default();
        f.take(&b, &[0.0, 2048.0], &[], &[0.0, 1.0]);
        assert!(!f.step(0.05, true, true));
        let l = f.get(b.links[1].id).unwrap();
        assert_eq!((l.up.out, l.up.shift, l.down.out, l.pulses.len()), (height(2048.0), 0.0, 0.0, 0));
    }

    #[test]
    fn a_new_board_keeps_what_moves_on_the_links_it_still_has() {
        let old = board();
        let mut f = Flow::default();
        f.take(&old, &[100.0, 2048.0], &[], &[]);
        let mut new = Board::default();
        new.add(Kind::Pc, "new", "", (0.0, 0.0), &[], &[]);
        let rule = new.add(Kind::Router, "if", "", (0.0, 0.0), &["i"], &["a", "b"]);
        let out = new.add(Kind::Outbound, "out", "", (0.0, 0.0), &["i"], &[]);
        new.nodes[1].key = "if".into();
        new.nodes[2].key = "out".into();
        new.connect((rule, 1), (out, 0));
        let f = f.moved(&old, &new);
        assert_eq!((f.links.len(), f.get(new.links[0].id).unwrap().up.rate), (1, 2048.0));
    }

    #[test]
    fn a_fin_is_one_smooth_curve_beside_its_line() {
        let (from, line) = fin(4.0, 1.0);
        let (turn, bend) = crate::curve::tests::jumps(from, &line, false);
        assert!(turn < 1e-3 && bend < 1e-2, "{turn} {bend}");
        assert_eq!((from.1, line.last().unwrap().2.1), (0.0, 0.0));
        assert!(fin(4.0, 0.5).1[2].2.1 < line[2].2.1);
    }
}
