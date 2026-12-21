//! M3 list item: 56 high for one line, 72 for two; leading icon, headline, supporting text, trailing element.

use gpui::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{ClickHandler, Icon, StyledExt, focus_ring, state_colors};
use crate::theme::{Theme, typescale};

#[derive(IntoElement)]
pub struct ListItem {
    id: SharedString,
    headline: SharedString,
    supporting: Option<SharedString>,
    leading: Option<&'static str>,
    trailing: Option<AnyElement>,
    on_click: Option<ClickHandler>,
}

impl ListItem {
    pub fn new(id: impl Into<SharedString>, headline: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            headline: headline.into(),
            supporting: None,
            leading: None,
            trailing: None,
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
    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for ListItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let two = self.supporting.is_some();
        let label = match &self.supporting {
            Some(s) => format!("{}, {}", self.headline, s),
            None => self.headline.to_string(),
        };
        let mut el = div()
            .id(self.id)
            .role(if self.on_click.is_some() { Role::Button } else { Role::ListItem })
            .aria_label(label)
            .flex()
            .items_center()
            .gap(px(16.))
            .min_h(px(if two { 72. } else { 56. }))
            .px(px(16.))
            .py(px(8.))
            .when_some(self.leading, |d, i| d.child(Icon::new(i).color(c.on_surface_variant)))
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
            let (hover, press) = state_colors(c.surface.opacity(0.0), c.on_surface);
            let behind = c.surface;
            el = el
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .focus_visible(move |s| s.shadow(focus_ring(&c, behind)))
                .on_click(f);
        }
        el
    }
}
