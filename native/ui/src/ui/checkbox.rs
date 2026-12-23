//! M3 checkbox with its label: an 18 box with 2px corners in a 40 state layer. The label turns it as well. Selected,
//! the box fills and the check is drawn along its length.

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, PathBuilder, RenderOnce,
    Role, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, point,
    prelude::*, px,
};

use super::{StyledExt, focus, focus_ring, ripple};
use crate::theme::{Theme, motion, state, typescale};

type ToggleHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

/// the check's corners, in the box
const CHECK: [(f32, f32); 3] = [(4.0, 9.4), (7.4, 12.8), (14.0, 5.6)];

/// The check drawn as far as `p` (0..1) of its length.
fn drawn(p: f32) -> Vec<(f32, f32)> {
    let long = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
    let mut left = p.clamp(0.0, 1.0) * CHECK.windows(2).map(|w| long(w[0], w[1])).sum::<f32>();
    let mut out = vec![CHECK[0]];
    for w in CHECK.windows(2) {
        let len = long(w[0], w[1]);
        let t = (left / len).min(1.0);
        if t <= 0.0 {
            break;
        }
        out.push((w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t));
        left -= len;
    }
    out
}

#[derive(IntoElement)]
pub struct Checkbox {
    id: SharedString,
    label: SharedString,
    on: bool,
    on_toggle: Option<ToggleHandler>,
}

impl Checkbox {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> Self {
        Self { id: id.into(), label: label.into(), on, on_toggle: None }
    }

    pub fn on_toggle(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let (id, on) = (self.id, self.on);
        let pressed = ripple::state(&id, window, cx);
        let (held, hovered) = (pressed.read(cx).held, pressed.read(cx).hovered);
        let focus = focus::handle(&id, window, cx).tab_stop(true);
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        // (pressed, the layer has the colour of what it turns into)
        let layer = if on != held { c.primary } else { c.on_surface };
        let layer = layer.opacity(match (held, focused, hovered) {
            (true, ..) => state::PRESSED,
            (_, true, _) => state::FOCUS,
            (.., true) => state::HOVER,
            _ => 0.0,
        });
        let layer = super::motion::color(&format!("{id}-layer"), layer, window, cx);
        let fill = if on { c.primary } else { c.primary.opacity(0.0) };
        let fill = super::motion::color(&format!("{id}-fill"), fill, window, cx);
        let border = match on {
            true => c.primary,
            false if held || hovered || focused => c.on_surface,
            false => c.on_surface_variant,
        };
        let border = super::motion::color(&format!("{id}-border"), border, window, cx);
        let mark = c.on_primary;
        let check = div().absolute().top(px(-2.)).left(px(-2.)).size(px(18.)).with_spring(
            SharedString::from(format!("{id}-check")),
            SpringAnimation::new(if on { motion::SPATIAL_DEFAULT } else { motion::EFFECTS_FAST })
                .to(AnimationPhase(if on { 1.0 } else { 0.0 })),
            move |d, p| {
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            let line = drawn(p.0);
                            let at = |(x, y): (f32, f32)| point(b.origin.x + px(x), b.origin.y + px(y));
                            let mut path = PathBuilder::stroke(px(2.));
                            path.move_to(at(line[0]));
                            line[1..].iter().for_each(|p| path.line_to(at(*p)));
                            if let (true, Ok(path)) = (line.len() > 1, path.build()) {
                                window.paint_path(path, mark);
                            }
                        },
                    )
                    .size_full(),
                )
            },
        );
        let square =
            div().relative().size(px(18.)).rounded(px(2.)).border_2().border_color(border).bg(fill).child(check);
        let around = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(40.))
            .rounded_full()
            .bg(layer)
            .when(focused, |d| d.shadow(focus_ring(&c, c.surface)))
            .child(square);
        let el = div()
            .id(id)
            .role(Role::CheckBox)
            .aria_label(self.label.clone())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .flex()
            .items_center()
            .gap(px(4.))
            // (the box, not its state layer, near where the text around it starts)
            .ml(px(-8.))
            .min_h(px(48.))
            .cursor_pointer()
            .track_focus(&focus)
            .child(around)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .type_style(typescale::BODY_MEDIUM)
                    .text_color(c.on_surface)
                    .child(self.label),
            );
        let el = ripple::track(el, pressed);
        match self.on_toggle {
            Some(f) => el.on_click(move |_, window, cx| f(&!on, window, cx)),
            None => el,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_is_drawn_along_its_length() {
        assert_eq!(drawn(0.0), [CHECK[0]]);
        assert_eq!(drawn(0.1).len(), 2);
        assert_eq!(drawn(0.8).len(), 3);
        let end = drawn(1.2)[2];
        assert!((end.0 - CHECK[2].0).abs() < 1e-3 && (end.1 - CHECK[2].1).abs() < 1e-3);
    }
}
