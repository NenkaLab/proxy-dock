//! Canvas notes and the minimap, apart from drawing: the notes the core keeps with the board ({id, x, y, text},
//! world px, Rust app only) and how the minimap maps the board onto its little box and back.

use serde_json::Value;

use super::geom::{P, Rect};

/// A note's width, and its height before its text makes it taller (world px, as the Slint canvas has them).
pub const NOTE_W: f32 = 220.0;
pub const NOTE_H: f32 = 76.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub text: String,
}

impl Note {
    /// where it is on the board (at its least height)
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, NOTE_W, NOTE_H)
    }
}

/// The notes in the core's canvas message.
pub fn from_json(canvas: &Value) -> Vec<Note> {
    canvas["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            let id = n["id"].as_str().filter(|s| !s.is_empty())?;
            let f = |k: &str| n[k].as_f64().unwrap_or(0.0) as f32;
            Some(Note { id: id.into(), x: f("x"), y: f("y"), text: n["text"].as_str().unwrap_or("").into() })
        })
        .collect()
}

/// The minimap's size on screen and how much room it leaves around the board (world px).
pub const MAP_W: f32 = 200.0;
pub const MAP_H: f32 = 140.0;
const ROOM: f32 = 200.0;

/// The board as the minimap shows it: the world box it covers and the scale onto its `MAP_W`×`MAP_H` box (the
/// board centred in it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Map {
    world: Rect,
    scale: f32,
    off: P,
}

impl Map {
    /// The map of `items` (blocks, notes) and the part of the board in view; None with nothing on the board.
    pub fn new(items: &[Rect], visible: Rect) -> Option<Map> {
        let first = *items.first()?;
        let world = items.iter().fold(first, |a, r| a.union(r)).inflate(ROOM).union(&visible);
        let scale = (MAP_W / world.w).min(MAP_H / world.h);
        let off = ((MAP_W - world.w * scale) / 2.0, (MAP_H - world.h * scale) / 2.0);
        Some(Map { world, scale, off })
    }

    /// a world box -> the map's box (px from the map's corner)
    pub fn to_map(self, r: &Rect) -> Rect {
        Rect::new(
            (r.x - self.world.x) * self.scale + self.off.0,
            (r.y - self.world.y) * self.scale + self.off.1,
            r.w * self.scale,
            r.h * self.scale,
        )
    }

    /// a point on the map (px from its corner) -> the world point under it
    pub fn to_world(self, p: P) -> P {
        ((p.0 - self.off.0) / self.scale + self.world.x, (p.1 - self.off.1) / self.scale + self.world.y)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn notes_without_an_id_are_left_out() {
        let c = json!({"notes": [{"id": "a", "x": 10, "y": -5.5, "text": "hi\nthere"}, {"x": 1}, {"id": ""}]});
        let n = from_json(&c);
        assert_eq!(n, vec![Note { id: "a".into(), x: 10.0, y: -5.5, text: "hi\nthere".into() }]);
        assert!(from_json(&json!({})).is_empty());
    }

    #[test]
    fn the_map_fits_the_board_and_reads_back() {
        let items = [Rect::new(0.0, 0.0, 400.0, 100.0), Rect::new(600.0, 200.0, 200.0, 100.0)];
        let m = Map::new(&items, Rect::new(0.0, 0.0, 100.0, 100.0)).unwrap();
        // the board with room: -200..1000 × -200..500 (1200 × 700) -> scale 1/6, centred up and down
        let all = m.to_map(&Rect::new(-200.0, -200.0, 1200.0, 700.0));
        assert!((all.w - MAP_W).abs() < 0.01 && all.h <= MAP_H && (all.y * 2.0 + all.h - MAP_H).abs() < 0.01);
        let w = m.to_world((all.x + all.w / 2.0, all.y + all.h / 2.0));
        assert!((w.0 - 400.0).abs() < 0.01 && (w.1 - 150.0).abs() < 0.01);
        // (what is in view stays on the map even far away)
        let far = Map::new(&items, Rect::new(5000.0, 0.0, 100.0, 100.0)).unwrap();
        assert!(far.to_map(&Rect::new(5000.0, 0.0, 100.0, 100.0)).x + 0.01 >= 0.0);
        assert!(Map::new(&[], Rect::new(0.0, 0.0, 1.0, 1.0)).is_none());
    }
}
