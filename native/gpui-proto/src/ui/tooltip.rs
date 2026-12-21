//! M3 plain tooltip: inverse surface, small corner, body-small text.

use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px,
};

use super::StyledExt;
use crate::theme::{Theme, shape, typescale};

pub struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    pub fn view(text: SharedString, cx: &mut App) -> AnyView {
        cx.new(|_| Self { text }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Theme::colors(cx);
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(shape::EXTRA_SMALL)
            .bg(c.inverse_surface)
            .text_color(c.inverse_on_surface)
            .type_style(typescale::BODY_SMALL)
            .child(self.text.clone())
    }
}
