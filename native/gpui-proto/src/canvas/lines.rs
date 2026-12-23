//! The colours links leave in: a block's own, and one of its outputs' (a router's, a pass-through's lane, a group's
//! port), shown as a dot by the output: a ring while it only follows, filled with a colour of its own.

use super::{
    board::{Board, Edit, HEAD, Node, Side},
    geom::P,
};

/// what a pointer hits around the dot's middle (world)
pub const HIT: f32 = 12.0;
/// the dot's middle, from the block's right edge
pub const FROM_EDGE: f32 = 26.0;

/// An output's colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Out {
    /// the core's name of it: a rule's id or "default", a lane's id
    pub key: String,
    /// its own (None: it follows)
    pub own: Option<u32>,
    /// what is drawn, 0xRRGGBB (None = the theme's)
    pub now: Option<u32>,
}

/// What a colour is chosen for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Colored {
    /// these blocks' fill
    Fill(Vec<String>),
    /// a block's links, or its output `out`'s
    Line { key: String, out: Option<String> },
    /// a group, by the core's id
    Group(String),
}

/// A card's options that need no restart.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: String,
    pub autostart: bool,
    pub auto_restart: bool,
}

impl Node {
    /// The middle of output `lane`'s dot (an open pass-through's is the one its inside wires end at).
    pub fn out_dot(&self, lane: usize) -> Option<P> {
        self.out_colors.get(lane).filter(|_| lane < self.outs.len())?;
        let (x, y) = self.pin(Side::Out, lane);
        Some(if self.inner { self.dot(Side::Out, lane) } else { (x - FROM_EDGE, y) })
    }

    /// The output whose dot is at `w`.
    pub fn out_dot_at(&self, w: P) -> Option<usize> {
        // (under the header only: most of a block is not looked through)
        if w.1 < self.y || (self.port.is_none() && w.1 < self.y + HEAD) {
            return None;
        }
        (0..self.out_colors.len())
            .find(|&i| self.out_dot(i).is_some_and(|p| (p.0 - w.0).powi(2) + (p.1 - w.1).powi(2) <= HIT * HIT))
    }
}

impl Board {
    /// The colour `of` has of its own, as the core keeps it (beyond sRGB: more than the board's 0xRRGGBB says).
    pub fn stored(&self, of: &Colored) -> Option<String> {
        if let Some(wide) = self.wide.get(of) {
            return Some(wide.clone());
        }
        let node = |key: &str| self.nodes.iter().find(|n| n.key == key);
        let now = match of {
            // (several: the first's)
            Colored::Fill(keys) => {
                let one = Colored::Fill(vec![keys.first()?.clone()]);
                if keys.len() > 1 {
                    return self.stored(&one);
                }
                node(&keys[0])?.fill
            }
            Colored::Line { key, out: None } => node(key)?.own_color,
            Colored::Line { key, out: Some(out) } => node(key)?.out_colors.iter().find(|o| o.key == *out)?.own,
            Colored::Group(id) => self.groups.iter().find(|g| g.key == *id)?.color,
        };
        now.map(|c| format!("#{c:06x}"))
    }

    /// The colour `of` is drawn in while it has none of its own (a fill has none then).
    pub fn followed(&self, of: &Colored) -> Option<String> {
        let Colored::Line { key, out } = of else { return None };
        let n = self.nodes.iter().find(|n| n.key == *key)?;
        let now = match out {
            Some(out) => n.out_colors.iter().find(|o| o.key == *out)?.now,
            None => n.color,
        };
        now.map(|c| format!("#{c:06x}"))
    }

    /// Gives `of` any colour, as the core keeps it. (The core sends the board back with it.)
    pub fn paint(&mut self, of: Colored, color: String) {
        if self.stored(&of).as_ref() != Some(&color) {
            self.edits.push(Edit::Paint { of, color });
        }
    }

    /// The links of block `id` leave in `color` (None: automatic), or only those of its output `lane`. The core
    /// works out every link's colour and sends the board back.
    pub fn line_color(&mut self, id: u32, lane: Option<usize>, color: Option<u32>) -> bool {
        let Some(n) = self.node(id).filter(|n| !n.key.is_empty()) else { return false };
        let out = match lane {
            Some(i) => match n.out_colors.get(i) {
                Some(o) if o.own != color => Some(o.key.clone()),
                _ => return false,
            },
            None if n.own_color == color => return false,
            None => None,
        };
        let key = n.key.clone();
        self.edits.push(Edit::LineColor { key, out, color });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::board::{Hit, Kind};

    #[test]
    fn an_outputs_dot_is_found_and_takes_a_colour() {
        let mut b = Board::default();
        let r = b.add(Kind::Router, "R", "", (10.0, 20.0), &["in"], &["a", "b"]);
        let n = &mut b.nodes[0];
        n.key = "r".into();
        // (nothing known of them: no dots)
        assert_eq!(n.out_dot(0), None);
        n.out_colors = ["x", "default"].map(|k| Out { key: k.into(), own: None, now: Some(0x112233) }).into();
        let at = b.nodes[0].out_dot(1).unwrap();
        assert!(matches!(b.hit(at, 1.0), Hit::OutDot(p) if p.node == r && p.lane == 1));
        // (far away it is too small to see)
        assert!(!matches!(b.hit(at, 0.4), Hit::OutDot(_)));
        assert!(!b.line_color(r, Some(1), None), "it follows already");
        assert!(b.line_color(r, Some(1), Some(0xe5534b)) && b.line_color(r, None, Some(0x57ab5a)));
        let line = |out: Option<&str>, c| Edit::LineColor { key: "r".into(), out: out.map(Into::into), color: Some(c) };
        // (any colour, beyond sRGB too)
        let of = Colored::Line { key: "r".into(), out: Some("x".into()) };
        assert_eq!(b.stored(&of), None);
        b.nodes[0].out_colors[0].own = Some(0xffffff);
        assert_eq!(b.stored(&of).as_deref(), Some("#ffffff"));
        b.wide.insert(of.clone(), "oklch(0.9 0.3 140)".into());
        assert_eq!(b.stored(&of).as_deref(), Some("oklch(0.9 0.3 140)"));
        assert_eq!(b.take_edits(), [line(Some("default"), 0xe5534b), line(None, 0x57ab5a)]);
    }
}
