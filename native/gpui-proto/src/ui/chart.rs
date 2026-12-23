//! Lines over time, smooth, as the statistics and the home page draw them: only the drawing, no figures or pointer.

use std::{cell::Cell, rc::Rc};

use gpui::{Bounds, Canvas, Context, Hsla, PathBuilder, Pixels, canvas, fill, point, px, size};

use super::curve;
use crate::{
    curve::chart_points,
    theme::{Theme, color},
};

/// What came down and what went up, as lines on the page's surface.
pub fn down_up<T>(cx: &Context<T>) -> [Hsla; 2] {
    let t = Theme::get(cx);
    // (the theme's tertiary is too like its primary for two lines that cross)
    [Theme::colors(cx).primary, color::custom(0xe3008c, t.seed, t.dark, t.settings.contrast).accent]
}

/// `lines` (the oldest value first) between 0 and `top`, over a grid of `parts`. `filled`: the area under the first
/// is tinted. `slot` is told where it is drawn.
pub fn chart(
    lines: impl IntoIterator<Item = (Vec<f64>, Hsla)>,
    top: f64,
    parts: usize,
    grid: Hsla,
    filled: bool,
    slot: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> Canvas<()> {
    let height = |v: &f64| 1. - (v / top).clamp(0., 1.) as f32;
    let lines: Vec<(Vec<f32>, Hsla)> =
        lines.into_iter().map(|(values, color)| (values.iter().map(height).collect(), color)).collect();
    canvas(
        move |b, _, _| slot.set(Some(b)),
        move |b, _, window, _| {
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            for i in 0..=parts {
                let y = b.origin.y + b.size.height * (i as f32 / parts as f32);
                window.paint_quad(fill(Bounds::new(point(b.origin.x, y), size(b.size.width, px(1.))), grid));
            }
            for (i, (ys, color)) in lines.iter().enumerate().filter(|(_, l)| l.0.len() > 1) {
                let pts = chart_points(ys, w, h);
                if filled && i == 0 {
                    let mut area = PathBuilder::fill();
                    curve::area(&mut area, b.origin, &pts, h);
                    if let Ok(p) = area.build() {
                        window.paint_path(p, color.opacity(0.12));
                    }
                }
                let mut line = PathBuilder::stroke(px(2.));
                curve::line(&mut line, b.origin, &pts, false);
                if let Ok(p) = line.build() {
                    window.paint_path(p, *color);
                }
            }
        },
    )
}
