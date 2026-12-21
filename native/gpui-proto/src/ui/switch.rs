//! M3 switch: the handle springs across and grows (16 → 24, 28 while pressed); selected shows a check.

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use gpui::{BoxShadow, Hsla, point};

use super::{Icon, focus_ring, lerp_px, press_state, track_press};
use crate::theme::{Theme, motion, state};

type ToggleHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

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
        let pressed = press_state(&self.id, window, cx);
        let is_pressed = *pressed.read(cx) && !self.disabled;
        let on = self.on;
        let dim = |h: gpui::Hsla| if self.disabled { h.opacity(state::DISABLED_CONTENT) } else { h };
        let (track, handle, border) = if on {
            (dim(c.primary), dim(c.on_primary), None)
        } else {
            (dim(c.surface_container_highest), dim(c.outline), Some(dim(c.outline)))
        };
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
                SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if on { 1.0 } else { 0.0 })),
                |d, p| d.left(lerp_px(px(0.), px(20.), p.0)),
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
            el = track_press(el, pressed)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus_visible(move |s| s.shadow([focus_ring(&c, behind), outline(border)].concat()));
            if let Some(f) = self.on_toggle {
                el = el.on_click(move |_, window, cx| f(&!on, window, cx));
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
