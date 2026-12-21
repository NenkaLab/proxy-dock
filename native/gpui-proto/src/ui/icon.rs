//! A Material Symbols icon, tinted with a colour role.

use gpui::{App, Hsla, IntoElement, Pixels, RenderOnce, Styled, Window, px, svg};

#[derive(IntoElement)]
pub struct Icon {
    name: &'static str,
    size: Pixels,
    color: Option<Hsla>,
}

impl Icon {
    pub fn new(name: &'static str) -> Self {
        Self { name, size: px(24.), color: None }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.unwrap_or(crate::theme::Theme::colors(cx).on_surface_variant);
        svg().path(format!("icons/{}.svg", self.name)).size(self.size).flex_none().text_color(color)
    }
}
