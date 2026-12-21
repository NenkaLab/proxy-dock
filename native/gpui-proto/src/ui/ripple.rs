//! The press state every pressable control keeps between frames: held or not (for press morphs) and its ripple
//! waves. `track` wires the pointer and keyboard to it; `layer` paints the waves (geometry and timing in
//! `ripple_geom`).

use std::time::Instant;

use gpui::{
    App, Bounds, ClickEvent, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, PathBuilder, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, point, px,
};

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
    let (a, b, c, d) = (state.clone(), state.clone(), state.clone(), state);
    el.on_mouse_down(MouseButton::Left, move |e, _, cx| {
        a.update(cx, |s, cx| {
            s.down(Some(e.position));
            cx.notify();
        })
    })
    .on_mouse_up(MouseButton::Left, move |_, _, cx| b.update(cx, release))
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

/// The waves of `state` over a control of corner radius `corner`, in `color` (the control's content colour).
/// Put it as the last child of a `relative` control.
pub fn layer(state: Entity<Press>, color: Hsla, corner: Pixels) -> impl IntoElement {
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
                    polys.push((geom::wave_polygon(w, h, f32::from(corner), wave.origin, radius), o));
                    alive = true;
                    true
                });
            });
            for (poly, opacity) in polys {
                if poly.len() < 3 {
                    continue;
                }
                let mut path = PathBuilder::fill();
                let pts: Vec<_> =
                    poly.iter().map(|(x, y)| point(bounds.origin.x + px(*x), bounds.origin.y + px(*y))).collect();
                path.add_polygon(&pts, true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color.opacity(state::PRESSED * 1.2 * opacity));
                }
            }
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
