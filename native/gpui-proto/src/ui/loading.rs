//! M3 Expressive loading indicator: one shape turning into the next, for a short wait (up to about 5 seconds) of
//! unknown length. A longer one shows a `LinearProgress`. Nothing is seen of a wait under 200 ms.

use std::time::{Duration, Instant};

use gpui::{
    App, IntoElement, PathBuilder, Pixels, RenderOnce, Role, SharedString, Styled, Window, canvas, div, point,
    prelude::*, px,
};

use crate::{progress_geom as geom, theme::Theme};

#[derive(IntoElement)]
pub struct LoadingIndicator {
    id: SharedString,
    label: SharedString,
    size: Pixels,
}

impl LoadingIndicator {
    /// `label`: what is waited for (for screen readers)
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), size: px(48.) }
    }

    /// 24 to 240 (its shape takes 38 of 48)
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size.clamp(px(24.), px(240.));
        self
    }
}

impl RenderOnce for LoadingIndicator {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = Theme::colors(cx).primary;
        let still = cx.reduce_motion();
        let key = SharedString::from(format!("{}-loading", self.id));
        let began = window.use_keyed_state(key, cx, |_, cx| {
            // (looked at again when it is time to be seen)
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(geom::LOADING_AFTER_MS as u64 + 5)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
            Instant::now()
        });
        let ms = began.read(cx).elapsed().as_secs_f32() * 1000.0 - geom::LOADING_AFTER_MS;
        let shape = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if ms < 0.0 {
                    return;
                }
                let r = f32::from(bounds.size.width) / 2.0 * 38.0 / 48.0;
                let middle = bounds.center();
                let points: Vec<_> = geom::loading(if still { 0.0 } else { ms })
                    .into_iter()
                    .map(|(x, y)| point(middle.x + px(x * r), middle.y + px(y * r)))
                    .collect();
                let mut path = PathBuilder::fill();
                path.add_polygon(&points, true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
                if !still {
                    window.request_animation_frame();
                }
            },
        )
        .size_full();
        div().id(self.id).role(Role::ProgressIndicator).aria_label(self.label).flex_none().size(self.size).child(shape)
    }
}
