//! Draws the kink-free curves of `curve.rs`.

use gpui::{PathBuilder, Pixels, Point, point, px};

use crate::curve::{Cubic, Pt, spline};

/// Adds the smooth line through `pts` (from `origin`) to `path`, which is at the first of them; back to it if
/// `closed`.
pub fn trace(path: &mut PathBuilder, origin: Point<Pixels>, pts: &[Pt], closed: bool) {
    let at = |p: Pt| point(origin.x + px(p.0), origin.y + px(p.1));
    for Cubic(a, b, to) in spline(pts, closed) {
        path.cubic_bezier_to(at(to), at(a), at(b));
    }
}

/// `trace`, moving to the first point before it.
pub fn line(path: &mut PathBuilder, origin: Point<Pixels>, pts: &[Pt], closed: bool) {
    if let Some(p) = pts.first() {
        path.move_to(point(origin.x + px(p.0), origin.y + px(p.1)));
        trace(path, origin, pts, closed);
        if closed {
            path.close();
        }
    }
}

/// The area between a chart's line and the floor, `h` below `origin`.
pub fn area(path: &mut PathBuilder, origin: Point<Pixels>, pts: &[Pt], h: f32) {
    if let (Some(a), Some(b)) = (pts.first(), pts.last()) {
        let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
        path.move_to(at(a.0, h));
        path.line_to(at(a.0, a.1));
        trace(path, origin, pts, false);
        path.line_to(at(b.0, h));
        path.close();
    }
}
