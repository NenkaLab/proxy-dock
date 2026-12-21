//! M3 linear progress indicator (determinate): active track, a 4px gap, the rest of the track, a stop dot.

use gpui::{
    AnimationExt as _, App, IntoElement, ParentElement, RenderOnce, Role, SharedString, SpringAnimation, Styled,
    Window, div, prelude::*, px, relative,
};

use crate::theme::{Theme, motion};

#[derive(IntoElement)]
pub struct LinearProgress {
    id: SharedString,
    label: SharedString,
    value: f32,
}

impl LinearProgress {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, value: f32) -> Self {
        Self { id: id.into(), label: label.into(), value: value.clamp(0.0, 1.0) }
    }
}

impl RenderOnce for LinearProgress {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = Theme::colors(cx);
        let (active, track) = (c.primary, c.secondary_container);
        div()
            .id(self.id.clone())
            .role(Role::ProgressIndicator)
            .aria_label(self.label)
            .aria_numeric_value((self.value * 100.0) as f64)
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(100.0)
            .relative()
            .w_full()
            .h(px(4.))
            .child(div().absolute().right(px(0.)).top(px(0.)).size(px(4.)).rounded_full().bg(active))
            .child(
                div()
                    .flex()
                    .size_full()
                    .gap(px(4.))
                    .child(div().h_full().rounded_full().bg(active).with_spring(
                        SharedString::from(format!("{}-v", self.id)),
                        SpringAnimation::new(motion::SPATIAL_DEFAULT).to(self.value),
                        |d, v: f32| d.w(relative(v.clamp(0.0, 1.0))),
                    ))
                    .child(div().flex_1().h_full().mr(px(8.)).rounded_full().bg(track)),
            )
    }
}
