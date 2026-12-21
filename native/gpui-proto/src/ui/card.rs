//! M3 cards: filled, elevated, outlined. A card is a styled container: give it children and sizes like a div.

use gpui::{AnyElement, App, Div, IntoElement, ParentElement, RenderOnce, StyleRefinement, Styled, Window, div};

use super::elevation;
use crate::theme::{Theme, shape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardStyle {
    Filled,
    Elevated,
    Outlined,
}

#[derive(IntoElement)]
pub struct Card {
    style: CardStyle,
    base: Div,
}

impl Card {
    pub fn new(style: CardStyle) -> Self {
        Self { style, base: div() }
    }
}

impl Styled for Card {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements)
    }
}

impl RenderOnce for Card {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = Theme::colors(cx);
        let el = self.base.rounded(shape::MEDIUM).overflow_hidden();
        match self.style {
            CardStyle::Filled => el.bg(c.surface_container_highest),
            CardStyle::Elevated => el.bg(c.surface_container_low).shadow(elevation(c, 1)),
            CardStyle::Outlined => el.bg(c.surface).border_1().border_color(c.outline_variant),
        }
    }
}
