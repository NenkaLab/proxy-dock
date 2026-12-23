//! A Material Symbols icon, tinted with a colour role. One that shows a choice (a navigation item, a toggle) fades
//! to its filled version while chosen, where the symbol has one.

use gpui::{
    AnimationExt as _, AnimationPhase, App, Hsla, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    SpringAnimation, Styled, Window, div, px, svg,
};

use crate::{
    assets,
    theme::{Theme, motion},
};

#[derive(IntoElement)]
pub struct Icon {
    name: &'static str,
    size: Pixels,
    color: Option<Hsla>,
    filled: Option<(SharedString, bool)>,
}

impl Icon {
    pub fn new(name: &'static str) -> Self {
        Self { name, size: px(24.), color: None, filled: None }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Filled while `on`, keyed by the control's `id` (an icon with no filled version stays as it is).
    pub fn filled(mut self, id: &str, on: bool) -> Self {
        self.filled = assets::has_filled(self.name).then(|| (SharedString::from(format!("{id}-fill")), on));
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.unwrap_or(Theme::colors(cx).on_surface_variant);
        let draw = |name: String| svg().path(format!("icons/{name}.svg")).size(self.size).flex_none().text_color(color);
        let Some((id, on)) = self.filled else { return draw(self.name.into()).into_any_element() };
        let (line, full) = (draw(self.name.into()), draw(format!("{}_filled", self.name)));
        div()
            .relative()
            .flex_none()
            .size(self.size)
            .with_spring(
                id,
                SpringAnimation::new(motion::EFFECTS_DEFAULT).to(AnimationPhase(if on { 1.0 } else { 0.0 })),
                move |d, p| {
                    let p = p.0.clamp(0.0, 1.0);
                    // (one over the other: what the filled one leaves open must not show the line's)
                    d.child(line.absolute().top_0().left_0().opacity(1.0 - p))
                        .child(full.absolute().top_0().left_0().opacity(p))
                },
            )
            .into_any_element()
    }
}
