//! M3 Expressive search bar: 56 high and round, a magnifier before the text and, once there is some, a button that
//! clears it. The text is a `TextField` of its owner's (`TextField::search`).

use gpui::{
    App, Entity, Focusable, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::*, px,
};
use proxydock_core::i18n::tr;

use super::{ClickHandler, Icon, IconButton, TextField, field, focus_ring, layered, motion};
use crate::theme::{Theme, state};

#[derive(IntoElement)]
pub struct SearchBar {
    id: SharedString,
    field: Entity<TextField>,
    /// how much further it reaches on each side while it is used
    grow: f32,
    on_clear: Option<ClickHandler>,
}

impl SearchBar {
    pub fn new(id: impl Into<SharedString>, field: Entity<TextField>) -> Self {
        Self { id: id.into(), field, grow: 0.0, on_clear: None }
    }

    pub fn grow(mut self, grow: f32) -> Self {
        self.grow = grow;
        self
    }

    pub fn on_clear(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_clear = Some(Box::new(f));
        self
    }
}

impl RenderOnce for SearchBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let (used, empty) = (self.field.read(cx).is_focused(window), self.field.read(cx).text().is_empty());
        let grow = motion::length(&self.id, px(if used { self.grow } else { 0. }), window, cx);
        let focus = self.field.focus_handle(cx);
        let bg = c.surface_container_high;
        let over = layered(bg, c.on_surface, state::HOVER);
        let slot = || div().flex_none().size(px(48.)).flex().items_center().justify_center();
        let clear = self
            .on_clear
            .filter(|_| !empty)
            .map(|f| slot().child(IconButton::new(format!("{}-clear", self.id), "close", tr("Clear")).on_click(f)));
        div()
            .id(self.id.clone())
            .debug_selector(|| self.id.to_string())
            .mx(-grow)
            .h(field::HEIGHT)
            .px(px(4.))
            .flex()
            .items_center()
            .rounded_full()
            .bg(bg)
            .cursor_text()
            .when(!used, |d| d.hover(move |s| s.bg(over)))
            .when(used, |d| d.shadow(focus_ring(&c, c.surface)))
            // (anywhere on it is the text's)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.prevent_default();
                window.focus(&focus, cx);
            })
            .child(slot().child(Icon::new("search").size(px(24.)).color(c.on_surface)))
            .child(div().flex_1().min_w(px(0.)).pr(px(if clear.is_some() { 0. } else { 12. })).child(self.field))
            .children(clear)
    }
}
