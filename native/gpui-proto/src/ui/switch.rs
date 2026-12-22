//! M3 switch: the handle springs across and grows (16 → 24, 28 while pressed); selected shows a check. Held, the
//! handle follows the pointer along the track, and let go it goes to the nearer end (that end's state).

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use gpui::{BoxShadow, Hsla, point};

use super::{
    Icon, focus_ring, lerp_px,
    press_drag::{self, PressDrag, PressDragExt},
    ripple,
};
use crate::theme::{Theme, motion, state};

type ToggleHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

/// How far the handle's slot travels (the track 52 wide, the slot 32).
const TRAVEL: f32 = 20.0;
/// Where the handle is (0 off … 1 on) for a switch that was `on` when pressed, dragged `dx` px.
fn drag_phase(on: bool, dx: f32) -> f32 {
    ((if on { TRAVEL } else { 0.0 } + dx) / TRAVEL).clamp(0.0, 1.0)
}

/// Let go there: on if past the middle.
fn drop_on(phase: f32) -> bool {
    phase >= 0.5
}

#[derive(IntoElement)]
pub struct Switch {
    id: SharedString,
    label: SharedString,
    on: bool,
    disabled: bool,
    on_toggle: Option<ToggleHandler>,
}

impl Switch {
    /// `label` is the accessible name (the visible text usually sits next to it in a list item).
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> Self {
        Self { id: id.into(), label: label.into(), on, disabled: false, on_toggle: None }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_toggle(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let pressed = ripple::state(&self.id, window, cx);
        let drag = press_drag::state(&self.id, window, cx);
        let (dragging, dx) = {
            let d = drag.read(cx);
            (d.dragging(), f32::from(d.delta().x))
        };
        let is_pressed = pressed.read(cx).held && !self.disabled;
        let on = self.on;
        let dim = |h: gpui::Hsla| if self.disabled { h.opacity(state::DISABLED_CONTENT) } else { h };
        let (track, handle, border) = if on {
            (dim(c.primary), dim(c.on_primary), None)
        } else {
            (dim(c.surface_container_highest), dim(c.outline), Some(dim(c.outline)))
        };
        // (turning it fades the track, the handle and the outline)
        let track = super::motion::color(&format!("{}-track", self.id), track, window, cx);
        let handle = super::motion::color(&format!("{}-handle", self.id), handle, window, cx);
        let border = border.map(|b| super::motion::color(&format!("{}-border", self.id), b, window, cx));
        let handle_size = if is_pressed {
            28.
        } else if on {
            24.
        } else {
            16.
        };
        let behind = c.surface;

        let knob = div()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(handle)
            .when(on, |d| d.child(Icon::new("check").size(px(16.)).color(dim(c.on_primary_container))))
            .with_spring(
                SharedString::from(format!("{}-knob", self.id)),
                SpringAnimation::new(motion::SPATIAL_FAST).to(px(handle_size)),
                |d, s: Pixels| d.size(s),
            );
        let slot =
            div().absolute().top(px(0.)).size(px(32.)).flex().items_center().justify_center().child(knob).with_spring(
                SharedString::from(format!("{}-pos", self.id)),
                SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if dragging {
                    drag_phase(on, dx)
                } else if on {
                    1.0
                } else {
                    0.0
                })),
                |d, p| d.left(lerp_px(px(0.), px(TRAVEL), p.0)),
            );

        let mut el = div()
            .id(self.id.clone())
            .role(Role::Switch)
            .aria_label(self.label.clone())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .relative()
            .flex_none()
            .w(px(52.))
            .h(px(32.))
            .rounded_full()
            .bg(track)
            .shadow(outline(border))
            .child(slot);
        if self.disabled {
            el = el.aria_description("사용 안 함");
        } else {
            el = ripple::track(el, pressed)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus_visible(move |s| s.shadow([focus_ring(&c, behind), outline(border)].concat()));
            let toggle = self.on_toggle.map(std::rc::Rc::new);
            // held, the handle follows the pointer; let go, it goes to the nearer end
            let t = toggle.clone();
            el = el.press_drag(&drag, move |delta, window, cx| {
                let new = drop_on(drag_phase(on, f32::from(delta.x)));
                if let (true, Some(f)) = (new != on, t.as_ref()) {
                    f(&new, window, cx);
                }
            });
            if let Some(f) = toggle {
                let d = drag.clone();
                el = el.on_click(move |e, window, cx| {
                    // (the release of a drag has set it already)
                    if !PressDrag::take_dragged(&d, e, cx) {
                        f(&!on, window, cx)
                    }
                });
            }
        }
        el
    }
}

/// The unselected track's 2px outline, drawn inside so it does not move the handle.
fn outline(color: Option<Hsla>) -> Vec<BoxShadow> {
    color
        .map(|color| BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: true,
        })
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handle_follows_the_pointer_within_the_track() {
        assert_eq!(drag_phase(false, 0.0), 0.0);
        assert_eq!(drag_phase(false, 10.0), 0.5);
        assert_eq!(drag_phase(false, 80.0), 1.0);
        assert_eq!(drag_phase(true, -5.0), 0.75);
        assert_eq!(drag_phase(true, -40.0), 0.0);
    }

    #[test]
    fn let_go_it_goes_to_the_nearer_end() {
        assert!(drop_on(drag_phase(false, 12.0)) && !drop_on(drag_phase(false, 8.0)));
        assert!(!drop_on(drag_phase(true, -12.0)) && drop_on(drag_phase(true, -8.0)));
    }
}
