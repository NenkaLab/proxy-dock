//! M3 filter chip: 32 high, small corners; selected = secondary container with a leading check.

use gpui::{
    App, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use super::{
    ClickHandler, Icon, StyledExt, focus_ring,
    ripple::{self, Ripple, RippleExt},
};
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
        // (selecting it fades its colours)
        let bg = super::motion::color(&format!("{}-bg", self.id), bg, window, cx);
        let fg = super::motion::color(&format!("{}-fg", self.id), fg, window, cx);
        let pressed = ripple::state(&self.id, window, cx);
        let behind = c.surface;
        let mut el = div()
            .id(self.id.clone())
            .relative()
            .role(Role::CheckBox)
            .aria_label(self.label.clone())
            .aria_toggled(if self.selected { Toggled::True } else { Toggled::False })
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(32.))
            // (8 + the check's slot + the gap: 16 before the label with no check, as M3's chip)
            .pl(px(8.))
            .pr(px(16.))
            .rounded(shape::SMALL)
            .bg(bg)
            .when(!self.selected, |d| d.border_1().border_color(c.outline_variant))
            .text_color(fg)
            .type_style(typescale::LABEL_LARGE)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .focus_visible(move |s| s.shadow(focus_ring(&c, behind)))
            // the check grows in when it is selected, and the label moves over
            .child(super::motion::reveal(
                Icon::new("check").size(px(18.)).color(fg),
                SharedString::from(format!("{}-check", self.id)),
                self.selected,
                px(18.),
                // (a swatch keeps its place: the check's gap goes with it)
                self.swatch.map(|_| px(8.)),
            ))
            .when_some(self.swatch, |d, s| d.child(div().size(px(18.)).rounded_full().bg(s)))
            .child(self.label)
            .ripple(Ripple::new(&self.id, &pressed, fg, cx).radius(shape::SMALL));
        el = ripple::track(el, pressed);
        if let Some(f) = self.on_click {
            el = el.on_click(f);
        }
        el
    }
}
