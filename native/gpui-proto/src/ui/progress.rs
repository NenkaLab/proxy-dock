//! M3 Expressive linear progress indicator: the active part, a 4px gap, the track, and a stop dot on its end; or,
//! while how much is done is not known, two lines running along it. Straight, or wavy for something that takes
//! long. Its movement and geometry are in `progress_geom`.

use std::time::Instant;

use gpui::{
    App, Bounds, Hsla, IntoElement, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, RenderOnce, Role, SharedString,
    StrokeOptions, Styled, Window, canvas, div, fill, point, prelude::*, px, size,
};

use crate::{progress_geom as geom, theme::Theme};

const THICK: f32 = 4.0;

#[derive(IntoElement)]
pub struct LinearProgress {
    id: SharedString,
    label: SharedString,
    /// None: not known
    value: Option<f32>,
    wavy: bool,
}

struct Moving {
    bar: geom::Bar,
    at: Instant,
}

impl LinearProgress {
    /// `value`: how much is done (0..1); None while that is not known (the same bar goes on to the value once it is).
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, value: impl Into<Option<f32>>) -> Self {
        let value = value.into().map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
        Self { id: id.into(), label: label.into(), value, wavy: false }
    }

    /// The active part is a wave: for something that takes long, so that it does not look stuck.
    pub fn wavy(mut self) -> Self {
        self.wavy = true;
        self
    }
}

/// a straight piece from `a` to `b`, with round ends
fn piece(bounds: Bounds<Pixels>, (a, b): (f32, f32), color: Hsla, window: &mut Window) {
    let top = bounds.center().y - px(THICK / 2.0);
    let at = Bounds::new(point(bounds.left() + px(a), top), size(px(b - a), px(THICK)));
    window.paint_quad(fill(at, color).corner_radii(px(THICK / 2.0)));
}

impl RenderOnce for LinearProgress {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = Theme::colors(cx);
        let (active, track) = (c.primary, c.secondary_container);
        let (value, wavy, still) = (self.value, self.wavy, cx.reduce_motion());
        let state = window.use_keyed_state(SharedString::from(format!("{}-bar", self.id)), cx, |_, _| Moving {
            bar: geom::Bar::new(value),
            at: Instant::now(),
        });
        let line = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let (shown, phase) = state.update(cx, |s, _| {
                    let now = Instant::now();
                    let ms = now.duration_since(s.at).as_secs_f32() * 1000.0;
                    s.at = now;
                    (s.bar.step(value, ms, wavy, still), s.bar.phase)
                });
                let width = f32::from(bounds.size.width);
                let (on, rest) = geom::pieces(width, THICK, &shown.active);
                for p in rest {
                    piece(bounds, p, track, window);
                }
                if !shown.unknown {
                    piece(bounds, (width - THICK, width), active, window);
                }
                let wavelength = if shown.unknown { geom::WAVELENGTH_UNKNOWN } else { geom::WAVELENGTH };
                for p in on {
                    if shown.height == 0.0 {
                        piece(bounds, p, active, window);
                        continue;
                    }
                    let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
                        line_width: THICK,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    }));
                    let middle = bounds.center().y;
                    for (i, (x, y)) in
                        geom::wave(p.0, p.1, THICK, shown.height, wavelength, phase).into_iter().enumerate()
                    {
                        let at = point(bounds.left() + px(x), middle + px(y));
                        if i == 0 { path.move_to(at) } else { path.line_to(at) }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, active);
                    }
                }
                if shown.moving {
                    window.request_animation_frame();
                }
            },
        )
        .size_full();
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label(self.label)
            .when_some(value, |d, v| {
                d.aria_numeric_value((v * 100.0) as f64).aria_min_numeric_value(0.0).aria_max_numeric_value(100.0)
            })
            .w_full()
            .min_w(px(40.))
            .h(px(THICK + if wavy { 2.0 * geom::AMPLITUDE } else { 0.0 }))
            .child(line)
    }
}
