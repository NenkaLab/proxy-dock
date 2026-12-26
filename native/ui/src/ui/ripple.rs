//! The press state every pressable control keeps between frames: held or not (for press morphs) and its ripple
//! waves. `track` wires the pointer and keyboard to it; `layer` paints the waves (geometry and timing in
//! `ripple_geom`).

use std::time::Instant;

use gpui::{
    App, Bounds, ClickEvent, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, PathBuilder,
    Pixels, SharedString, StatefulInteractiveElement, Styled, Window, canvas, point, px,
};

pub use crate::ripple_geom::Corners;
use crate::{ripple_geom as geom, theme::state};

struct Wave {
    /// in the layer's own coordinates
    origin: (f32, f32),
    pressed: Instant,
    released: Option<Instant>,
}

#[derive(Default)]
pub struct Press {
    pub held: bool,
    /// the pointer is over it (its hover layer fades in)
    pub hovered: bool,
    waves: Vec<Wave>,
    /// the layer's bounds when last painted (to turn the pointer into its coordinates)
    bounds: Option<Bounds<Pixels>>,
}

impl Press {
    fn down(&mut self, at: Option<gpui::Point<Pixels>>) {
        self.held = true;
        let origin = match (at, self.bounds) {
            (Some(p), Some(b)) => (f32::from(p.x - b.origin.x), f32::from(p.y - b.origin.y)),
            (_, Some(b)) => (f32::from(b.size.width) / 2.0, f32::from(b.size.height) / 2.0),
            _ => (0.0, 0.0),
        };
        self.waves.push(Wave { origin, pressed: Instant::now(), released: None });
    }

    fn up(&mut self) {
        self.held = false;
        let now = Instant::now();
        for w in self.waves.iter_mut().filter(|w| w.released.is_none()) {
            w.released = Some(now);
        }
    }

    /// A keyboard activation: a wave from the centre that leaves at once.
    fn flash(&mut self) {
        self.down(None);
        self.up();
    }
}

/// The press state of control `id`, kept between frames.
pub fn state(id: &SharedString, window: &mut Window, cx: &mut App) -> Entity<Press> {
    window.use_keyed_state(SharedString::from(format!("{id}-press")), cx, |_, _| Press::default())
}

/// Feeds `state` from the left button (down / up / up outside) and keyboard clicks (Enter, Space).
pub fn track<E: InteractiveElement + StatefulInteractiveElement>(el: E, state: Entity<Press>) -> E {
    let (a, b, c, d, h) = (state.clone(), state.clone(), state.clone(), state.clone(), state);
    el.on_hover(move |on, _, cx| {
        h.update(cx, |s, cx| {
            if s.hovered != *on {
                s.hovered = *on;
                cx.notify();
            }
        })
    })
    .on_mouse_down(MouseButton::Left, move |e, _, cx| {
        a.update(cx, |s, cx| {
            s.down(Some(e.position));
            cx.notify();
        })
    })
    // (before anything inside can keep the event to itself, as a switch does in its row)
    .capture_any_mouse_up(move |e, _, cx| {
        if e.button == MouseButton::Left {
            b.update(cx, release)
        }
    })
    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| c.update(cx, release))
    .on_click(move |e, _, cx| {
        if matches!(e, ClickEvent::Keyboard(_)) {
            d.update(cx, |s, cx| {
                s.flash();
                cx.notify();
            });
        }
    })
}

fn release(s: &mut Press, cx: &mut gpui::Context<Press>) {
    if s.held || s.waves.iter().any(|w| w.released.is_none()) {
        s.up();
        cx.notify();
    }
}

/// A control's ripple: the hover layer and the press waves, clipped to its shape (`corners`) and bounds unless
/// `unbound` (an icon on its own, whose waves may spread past it). Built before the control's other closures,
/// since it reads the press state (`Press::hovered`) now.
pub struct Ripple {
    id: SharedString,
    state: Entity<Press>,
    hovered: bool,
    color: Hsla,
    corners: Corners,
    unbound: bool,
}

impl Ripple {
    /// for control `id` with press state `state` (`ripple::state`); its content colour, square corners
    pub fn new(id: &SharedString, state: &Entity<Press>, color: Hsla, cx: &App) -> Self {
        Self {
            id: id.clone(),
            state: state.clone(),
            // (one state layer at a time: pressed, the waves are it)
            hovered: state.read(cx).hovered && !state.read(cx).held,
            color,
            corners: Corners::all(0.0),
            unbound: false,
        }
    }

    /// every corner `r` round
    pub fn radius(mut self, r: Pixels) -> Self {
        self.corners = Corners::all(f32::from(r));
        self
    }

    pub fn corners(mut self, corners: Corners) -> Self {
        self.corners = corners;
        self
    }

    /// the waves may spread past the control (no clip)
    pub fn unbound(mut self) -> Self {
        self.unbound = true;
        self
    }

    /// no hover layer (a disabled control)
    pub fn disabled(mut self, disabled: bool) -> Self {
        if disabled {
            self.hovered = false;
        }
        self
    }
}

/// `.ripple(..)` on any control: makes it `relative` and puts the hover layer and the waves over it (last
/// children: give it its other children first).
pub trait RippleExt: ParentElement + Styled + Sized {
    fn ripple(self, r: Ripple) -> Self {
        self.relative()
            .child(hover_layer(&r.id, r.hovered, r.color, r.corners))
            .child(layer(r.state, r.color, r.corners, r.unbound))
    }
}

impl<E: ParentElement + Styled> RippleExt for E {}

/// The hover state layer (`on`: hovered, `Press::hovered`; M3: content colour at 8%), fading in and out on the fast effects spring;
/// rounded like the control (`corner`). Put it before `layer` in a `relative` control.
fn hover_layer(id: &SharedString, on: bool, color: Hsla, k: Corners) -> impl IntoElement {
    use gpui::{AnimationExt as _, AnimationPhase, SpringAnimation};
    gpui::div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded_tl(px(k.0))
        .rounded_tr(px(k.1))
        .rounded_br(px(k.2))
        .rounded_bl(px(k.3))
        .bg(color)
        .with_spring(
            SharedString::from(format!("{id}-hover")),
            SpringAnimation::new(crate::theme::motion::EFFECTS_FAST).to(AnimationPhase(if on { 1.0 } else { 0.0 })),
            |d, p| d.opacity(state::HOVER * p.0.clamp(0.0, 1.0)),
        )
}

/// The waves of `state` over a control with corners `corners`, in `color` (the control's content colour):
/// clipped to its shape and bounds unless `unbound`.
fn layer(state: Entity<Press>, color: Hsla, corners: Corners, unbound: bool) -> impl IntoElement {
    let s2 = state.clone();
    canvas(
        move |bounds, _, cx| {
            state.update(cx, |s, _| s.bounds = Some(bounds));
        },
        move |bounds, _, window, cx| {
            let now = Instant::now();
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let mut alive = false;
            let mut polys = Vec::new();
            s2.update(cx, |s, _| {
                s.waves.retain(|wave| {
                    let ms = |t: Instant| (now - t).as_secs_f32() * 1000.0;
                    let Some((r, o)) = geom::frame(ms(wave.pressed), wave.released.map(ms)) else { return false };
                    let radius = r * geom::cover_radius(w, h, wave.origin.0, wave.origin.1);
                    let poly = if unbound {
                        geom::circle(wave.origin, radius, crate::curve::sides(radius))
                    } else {
                        geom::wave_polygon(w, h, corners, wave.origin, radius)
                    };
                    polys.push((poly, o));
                    alive = true;
                    true
                });
            });
            // (bounded: nothing is painted outside the control, whatever the shape works out to)
            let mask = (!unbound).then_some(gpui::ContentMask { bounds });
            window.with_content_mask(mask, |window| {
                for (poly, opacity) in polys {
                    if poly.len() < 3 {
                        continue;
                    }
                    let mut path = PathBuilder::fill();
                    let pts: Vec<_> =
                        poly.iter().map(|(x, y)| point(bounds.origin.x + px(*x), bounds.origin.y + px(*y))).collect();
                    path.add_polygon(&pts, true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color.opacity(state::PRESSED * opacity));
                    }
                }
            });
            if alive {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Modifiers, Render, div};

    use super::*;

    /// a row with a control in it that keeps its click to itself
    struct Row {
        row: Entity<Press>,
        inner: Entity<Press>,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let inner = div().id("inner").size(px(20.)).on_click(|_, _, cx| cx.stop_propagation());
            track(div().id("row").size(px(100.)).child(track(inner, self.inner.clone())), self.row.clone())
        }
    }

    #[gpui::test]
    fn a_click_kept_by_what_is_inside_lets_go_of_both(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let (view, cx) =
            cx.add_window_view(|_, cx| Row { row: cx.new(|_| Press::default()), inner: cx.new(|_| Press::default()) });
        let held =
            |cx: &mut gpui::VisualTestContext| view.read_with(cx, |v, cx| (v.row.read(cx).held, v.inner.read(cx).held));
        let at = point(px(10.), px(10.));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        assert_eq!(held(cx), (true, true));
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        assert_eq!(held(cx), (false, false));
        // (let go beside them)
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point(px(300.), px(300.)), MouseButton::Left, Modifiers::default());
        assert_eq!(held(cx), (false, false));
    }
}
