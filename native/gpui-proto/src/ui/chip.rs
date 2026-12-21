//! M3 filter chip: 32 high, small corners; selected = secondary container with a leading check.

use gpui::{
    App, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use super::{ClickHandler, Icon, StyledExt, focus_ring, ripple, state_colors};
use crate::theme::{Theme, shape, typescale};

#[derive(IntoElement)]
pub struct FilterChip {
    id: SharedString,
    label: SharedString,
    selected: bool,
    swatch: Option<Hsla>,
    on_click: Option<ClickHandler>,
}

impl FilterChip {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, selected: bool) -> Self {
        Self { id: id.into(), label: label.into(), selected, swatch: None, on_click: None }
    }
    /// A colour dot before the label (seed choices).
    pub fn swatch(mut self, color: Hsla) -> Self {
        self.swatch = Some(color);
        self
    }
    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for FilterChip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let (bg, fg) = if self.selected {
            (c.secondary_container, c.on_secondary_container)
        } else {
            (c.surface.opacity(0.0), c.on_surface_variant)
        };
        let (hover, _) = state_colors(bg, fg);
        let pressed = ripple::state(&self.id, window, cx);
        let behind = c.surface;
        let mut el = div()
            .id(self.id)
            .relative()
            .role(Role::CheckBox)
            .aria_label(self.label.clone())
            .aria_toggled(if self.selected { Toggled::True } else { Toggled::False })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(32.))
            .pl(px(if self.selected || self.swatch.is_some() { 8. } else { 16. }))
            .pr(px(16.))
            .rounded(shape::SMALL)
            .bg(bg)
            .when(!self.selected, |d| d.border_1().border_color(c.outline_variant))
            .text_color(fg)
            .type_style(typescale::LABEL_LARGE)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(focus_ring(&c, behind)))
            .when(self.selected, |d| d.child(Icon::new("check").size(px(18.)).color(fg)))
            .when_some(self.swatch, |d, s| d.child(div().size(px(18.)).rounded_full().bg(s)))
            .child(self.label)
            .child(ripple::layer(pressed.clone(), fg, shape::SMALL));
        el = ripple::track(el, pressed);
        if let Some(f) = self.on_click {
            el = el.on_click(f);
        }
        el
    }
}
