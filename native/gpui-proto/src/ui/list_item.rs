//! M3 list item: 56 high for one line, 72 for two; leading icon, headline, supporting text, trailing element.

use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{
    ClickHandler, Icon, StyledExt, focus_ring,
    ripple::{self, Ripple, RippleExt},
};
use crate::theme::{Theme, typescale};

#[derive(IntoElement)]
pub struct ListItem {
    id: SharedString,
    headline: SharedString,
    supporting: Option<SharedString>,
    leading: Option<&'static str>,
    /// a leading element of its own (a program's icon, a letter avatar) in place of an icon
    leading_element: Option<AnyElement>,
    trailing: Option<AnyElement>,
    selected: Option<bool>,
    on_click: Option<ClickHandler>,
}

impl ListItem {
    pub fn new(id: impl Into<SharedString>, headline: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            headline: headline.into(),
            supporting: None,
            leading: None,
            leading_element: None,
            trailing: None,
            selected: None,
            on_click: None,
        }
    }
    pub fn supporting(mut self, text: impl Into<SharedString>) -> Self {
        self.supporting = Some(text.into());
        self
    }
    pub fn leading(mut self, icon: &'static str) -> Self {
        self.leading = Some(icon);
        self
    }
    pub fn leading_element(mut self, el: impl IntoElement) -> Self {
        self.leading_element = Some(el.into_any_element());
        self
    }
    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }
    /// One choice of several (a radio item): read as selected or not.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for ListItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let two = self.supporting.is_some();
        let id = self.id.clone();
        let label = match &self.supporting {
            Some(s) => format!("{}, {}", self.headline, s),
            None => self.headline.to_string(),
        };
        let mut el = div()
            .id(id.clone())
            .relative()
            .role(match (self.selected, self.on_click.is_some()) {
                (Some(_), _) => Role::RadioButton,
                (None, true) => Role::Button,
                (None, false) => Role::ListItem,
            })
            .when_some(self.selected, |d, s| d.aria_selected(s))
            .aria_label(label)
            .flex()
            .items_center()
            .gap(px(16.))
            .min_h(px(if two { 72. } else { 56. }))
            .px(px(16.))
            .py(px(8.))
            .when_some(self.leading, |d, i| d.child(Icon::new(i).color(c.on_surface_variant)))
            .when_some(self.leading_element, |d, e| d.child(e))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .type_style(typescale::BODY_LARGE)
                            .text_color(c.on_surface)
                            .truncate()
                            .child(self.headline),
                    )
                    .when_some(self.supporting, |d, s| {
                        d.child(
                            div()
                                .type_style(typescale::BODY_MEDIUM)
                                .text_color(c.on_surface_variant)
                                .truncate()
                                .child(s),
                        )
                    }),
            )
            .when_some(self.trailing, |d, t| d.child(t));
        if let Some(f) = self.on_click {
            let pressed = ripple::state(&id, window, cx);
            let behind = c.surface;
            el = el
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus_visible(move |s| s.shadow(focus_ring(&c, behind)))
                .on_click(f)
                .ripple(Ripple::new(&id, &pressed, c.on_surface, cx));
            el = ripple::track(el, pressed);
        }
        el
    }
}
