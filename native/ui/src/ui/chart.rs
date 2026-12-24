//! Charts of lines over time, as the statistics, the home page, the speed test and the status panel draw them: the
//! smooth lines over their grid (`chart`), the figures at its lines (`Axes::around`), and the point under the pointer
//! (`cross`).

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Canvas, Context, Div, Hsla, IntoElement, PathBuilder, Pixels, Window, canvas, div, fill, point,
    prelude::*, px, relative, size,
};

use super::{StyledExt, curve};
use crate::{
    curve::{Pt, chart_points},
    theme::{ColorRoles, Theme, color, look::tall, shape, typescale},
};

/// What came down and what went up, as lines on the page's surface.
pub fn down_up<T>(cx: &Context<T>) -> [Hsla; 2] {
    let t = Theme::get(cx);
    // (the theme's tertiary is too like its primary for two lines that cross)
    [Theme::colors(cx).primary, color::custom(0xe3008c, t.seed, t.dark, t.settings.contrast).accent]
}

/// The ping and its jitter, on the speed test's cards (none of `down_up`).
pub fn ping_jitter(cx: &App) -> [Hsla; 2] {
    let t = Theme::get(cx);
    [PING, JITTER].map(|hue| color::custom(hue, t.seed, t.dark, t.settings.contrast).accent)
}
const PING: u32 = 0x00897b;
const JITTER: u32 = 0xef6c00;

/// The lines of a chart's grid and what stands at each: how far up from its floor, how far along from its start
/// (0 to 1). The first line up is its floor.
#[derive(Clone, Default)]
pub struct Axes {
    pub up: Vec<(f32, String)>,
    pub along: Vec<(f32, String)>,
}

impl Axes {
    /// The floor and the top alone, with nothing at them.
    pub fn bare() -> Self {
        Self { up: vec![(0., String::new()), (1., String::new())], along: vec![] }
    }

    /// `parts` even steps up to `top`, each as `say` puts it.
    pub fn even(top: f64, parts: usize, say: impl Fn(f64) -> String) -> Self {
        let at = |i: usize| i as f64 / parts as f64;
        Self { up: (0..=parts).map(|i| (at(i) as f32, say(top * at(i)))).collect(), along: vec![] }
    }

    pub fn along(mut self, along: Vec<(f32, String)>) -> Self {
        self.along = along;
        self
    }

    fn paint(&self, b: Bounds<Pixels>, color: Hsla, window: &mut Window) {
        for (up, _) in &self.up {
            let y = b.bottom() - b.size.height * *up;
            window.paint_quad(fill(Bounds::new(point(b.origin.x, y), size(b.size.width, px(1.))), color));
        }
        for (along, _) in &self.along {
            let x = b.left() + b.size.width * *along;
            window.paint_quad(fill(Bounds::new(point(x, b.top()), size(px(1.), b.size.height)), color));
        }
    }

    /// `plot`, `h` high, with the figures beside and under it. `side`: the room for those beside it (charts under
    /// each other start at the same place), else as much as they need.
    pub fn around(&self, plot: impl IntoElement, h: f32, side: Option<Pixels>, cx: &App) -> Div {
        let c = Theme::colors(cx);
        let line = tall(16., cx);
        let small = || div().type_style(typescale::LABEL_SMALL).figures().text_color(c.on_surface_variant);
        // (the widest figure, unseen, makes the room)
        let widest = self.up.iter().map(|(_, t)| t).max_by_key(|t| t.chars().count()).cloned().unwrap_or_default();
        let beside = small()
            .flex_none()
            .relative()
            .h(px(h) + line)
            .map(|d| match side {
                Some(w) => d.w(w),
                None => d.child(div().opacity(0.).whitespace_nowrap().child(widest)),
            })
            .children(self.up.iter().map(|(up, text)| {
                let from_top = px(h) * (1. - up);
                div()
                    .absolute()
                    .right_0()
                    .top(from_top)
                    .h(line)
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .child(text.clone())
            }));
        let under = small().relative().w_full().h(line + px(4.)).children(self.along.iter().map(|(at, text)| {
            // (in the middle under its line, but none out of the chart)
            div()
                .absolute()
                .bottom_0()
                .left(relative(*at))
                .w(px(0.))
                .flex()
                .map(|d| match *at {
                    a if a < 0.03 => d.justify_start(),
                    a if a > 0.97 => d.justify_end(),
                    _ => d.justify_center(),
                })
                .child(div().flex_none().whitespace_nowrap().child(text.clone()))
        }));
        let plot = div().w_full().h(px(h)).child(plot);
        let under = self.along.iter().any(|(_, t)| !t.is_empty()).then_some(under);
        div()
            .w_full()
            .flex()
            .gap(px(8.))
            .child(beside)
            .child(div().flex_1().min_w_0().pt(line / 2.).child(plot).children(under))
    }
}

/// `lines` (the oldest value first) between 0 and `top`, over the grid of `axes`. `filled`: the area under the first
/// is tinted. `slot` is told where it is drawn.
pub fn chart(
    lines: impl IntoIterator<Item = (Vec<f64>, Hsla)>,
    top: f64,
    axes: &Axes,
    grid: Hsla,
    filled: bool,
    slot: Rc<Cell<Option<Bounds<Pixels>>>>,
) -> Canvas<()> {
    let height = |v: &f64| 1. - (v / top).clamp(0., 1.) as f32;
    let lines: Vec<(Vec<f32>, Hsla)> =
        lines.into_iter().map(|(values, color)| (values.iter().map(height).collect(), color)).collect();
    drawn(axes, grid, filled, slot, move |w, h, _| {
        lines.iter().filter(|l| l.0.len() > 1).map(|(ys, color)| (chart_points(ys, w, h), *color, false)).collect()
    })
}

/// A chart of lines given as points in its `w`x`h` by `lines` while it is painted, each with its colour and whether
/// it is dashed (two whose colours some eyes cannot tell apart).
pub fn drawn(
    axes: &Axes,
    grid: Hsla,
    filled: bool,
    slot: Rc<Cell<Option<Bounds<Pixels>>>>,
    lines: impl FnOnce(f32, f32, &mut Window) -> Vec<(Vec<Pt>, Hsla, bool)> + 'static,
) -> Canvas<()> {
    let axes = axes.clone();
    canvas(
        move |b, _, _| slot.set(Some(b)),
        move |b, _, window, _| {
            axes.paint(b, grid, window);
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            for (i, (pts, color, dashed)) in lines(w, h, window).into_iter().enumerate().filter(|(_, l)| l.0.len() > 1)
            {
                if filled && i == 0 {
                    let mut area = PathBuilder::fill();
                    curve::area(&mut area, b.origin, &pts, h);
                    if let Ok(p) = area.build() {
                        window.paint_path(p, color.opacity(0.12));
                    }
                }
                let mut line = PathBuilder::stroke(px(2.));
                if dashed {
                    line = line.dash_array(&[px(6.), px(4.)]);
                }
                curve::line(&mut line, b.origin, &pts, false);
                if let Ok(p) = line.build() {
                    window.paint_path(p, color);
                }
            }
        },
    )
}

/// The names of a chart's lines, each by its colour, and whether it is dashed.
pub fn legend(names: impl IntoIterator<Item = (String, Hsla, bool)>, c: &ColorRoles) -> Div {
    let quiet = c.on_surface_variant;
    div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(4.)).children(names.into_iter().map(
        move |(name, color, dashed)| {
            let mark = div().flex_none().flex().gap(px(3.));
            let mark = if dashed {
                mark.children([0, 1].map(|_| div().w(px(6.)).h(px(2.)).bg(color)))
            } else {
                mark.child(div().size(px(8.)).rounded_full().bg(color))
            };
            div()
                .max_w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .type_style(typescale::LABEL_MEDIUM)
                .text_color(quiet)
                .child(mark)
                .child(div().min_w_0().truncate().child(name))
        },
    ))
}

/// The point under the pointer, `x` along: a line there and, if there are `rows` (a line's colour, its name, what it
/// was then), what they say under `title`.
pub fn cross(x: f32, title: String, rows: Vec<(Option<Hsla>, String, String)>, c: &ColorRoles) -> Div {
    let line = div().absolute().top_0().bottom_0().left(relative(x)).w(px(1.)).bg(c.outline);
    let all = div().absolute().inset_0().child(line);
    if rows.is_empty() {
        return all;
    }
    let ring = c.inverse_on_surface;
    let rows = rows.into_iter().map(|(color, name, value)| {
        // (a light ring: the graph's colours are for the page's surface, not for this one)
        let dot =
            color.map(|color| div().size(px(10.)).flex_none().rounded_full().bg(color).border_1().border_color(ring));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .children(dot)
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().child(value))
    });
    let tip = div()
        .absolute()
        .top(px(8.))
        .map(|d| if x > 0.5 { d.right(relative(1. - x)).mr(px(12.)) } else { d.left(relative(x)).ml(px(12.)) })
        .max_w(px(260.))
        .p(px(8.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .rounded(shape::EXTRA_SMALL)
        .bg(c.inverse_surface)
        .text_color(c.inverse_on_surface)
        .type_style(typescale::BODY_SMALL)
        .figures()
        .child(div().type_style(typescale::LABEL_LARGE).child(title))
        .children(rows);
    all.child(tip)
}
