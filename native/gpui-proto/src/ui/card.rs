//! M3 cards: filled, elevated, outlined. A card is a styled container: give it children and sizes like a div. One
//! that is pressed as a whole (`on_click`) is a button: it has no other control in it.

use gpui::{
    AnyElement, App, ClickEvent, Div, IntoElement, ParentElement, RenderOnce, Role, SharedString, StyleRefinement,
    Styled, Window, div, prelude::*,
};

use super::{
    ClickHandler, elevation, focus_shown,
    ripple::{self, Ripple, RippleExt},
};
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
    /// pressed as a whole: its id, what a reader says of it, what a press does
    press: Option<(SharedString, SharedString, ClickHandler)>,
}

impl Card {
    pub fn new(style: CardStyle) -> Self {
        Self { style, base: div(), press: None }
    }

    /// The whole card is a button named `label`.
    pub fn on_click(
        mut self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.press = Some((id.into(), label.into(), Box::new(f)));
        self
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let (bg, level) = match self.style {
            CardStyle::Filled => (c.surface_container_highest, 0),
            CardStyle::Elevated => (c.surface_container_low, 1),
            CardStyle::Outlined => (c.surface, 0),
        };
        let el = self
            .base
            .rounded(shape::MEDIUM)
            .overflow_hidden()
            .bg(bg)
            .when(self.style == CardStyle::Outlined, |d| d.border_1().border_color(c.outline_variant));
        let Some((id, label, f)) = self.press else {
            return el.shadow(elevation(&c, level)).into_any_element();
        };
        let pressed = ripple::state(&id, window, cx);
        // (hovering lifts it a level)
        let lifted = pressed.read(cx).hovered && !pressed.read(cx).held;
        let ripple = Ripple::new(&id, &pressed, c.on_surface, cx).radius(shape::MEDIUM);
        let el = el
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .shadow(elevation(&c, level + lifted as u8))
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .focus_visible(move |s| focus_shown(s, &c, c.surface, bg, c.on_surface))
            .on_click(f)
            .ripple(ripple);
        ripple::track(el, pressed).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{Context, Modifiers, Render, TestAppContext, point, px};

    use super::*;

    struct Page(Rc<Cell<u32>>);
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let n = self.0.clone();
            let press = move |_: &ClickEvent, _: &mut Window, _: &mut App| n.set(n.get() + 1);
            div().child(Card::new(CardStyle::Outlined).w(px(100.)).h(px(50.)).on_click("card", "Card", press))
        }
    }

    #[gpui::test]
    fn a_card_is_pressed_with_the_pointer_and_the_keys(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let n = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Page(n.clone()));
        cx.run_until_parked();
        cx.simulate_click(point(px(50.), px(25.)), Modifiers::default());
        assert_eq!(n.get(), 1);
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        assert_eq!(n.get(), 2);
    }
}
