//! M3 Expressive filter chip: 32 high; its corners go from 12 to round when it is selected, and tighten to 8 while
//! it is pressed; selected = secondary container with a leading check.

use gpui::{
    AnimationExt as _, App, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    Role, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use super::{
    ClickHandler, Icon, StyledExt,
    focus::{Axis, Roving},
    focus_shown,
    ripple::{self, Ripple, RippleExt},
};
use crate::theme::{Theme, motion, typescale};

/// Chips that belong together, 8 apart over as many lines as they take: one Tab stop, and the arrow keys go through
/// them.
pub fn chips(items: impl IntoIterator<Item = FilterChip>) -> Chips {
    Chips { items: items.into_iter().collect() }
}

#[derive(IntoElement)]
pub struct Chips {
    items: Vec<FilterChip>,
}

impl RenderOnce for Chips {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ids: Vec<_> = self.items.iter().map(|c| c.id.clone()).collect();
        let chosen = self.items.iter().position(|c| c.selected);
        let roving = Roving::new(&ids, chosen, Axis::Row, window, cx);
        for (i, chip) in self.items.iter_mut().enumerate() {
            chip.stop = Some(roving.handle(i));
        }
        roving.keys(div().flex().flex_wrap().gap(px(8.)).children(self.items))
    }
}

#[derive(IntoElement)]
pub struct FilterChip {
    id: SharedString,
    label: SharedString,
    selected: bool,
    swatch: Option<Hsla>,
    on_click: Option<ClickHandler>,
    /// among `chips`: its focus
    stop: Option<FocusHandle>,
}

impl FilterChip {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, selected: bool) -> Self {
        Self { id: id.into(), label: label.into(), selected, swatch: None, on_click: None, stop: None }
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
        let radius = match (pressed.read(cx).held, self.selected) {
            (true, _) => 8.0,
            (_, true) => 16.0,
            _ => 12.0,
        };
        // (16 before the label, 8 before what leads it)
        let leads = self.selected || self.swatch.is_some();
        let pad = super::motion::length(&format!("{}-pad", self.id), px(if leads { 8. } else { 16. }), window, cx);
        let ripple = Ripple::new(&self.id, &pressed, fg, cx);
        let shape_id = SharedString::from(format!("{}-shape", self.id));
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
            .gap(px(4.))
            .min_h(px(32.))
            .pl(pad)
            .pr(px(16.))
            .bg(bg)
            .when(!self.selected, |d| d.border_1().border_color(c.outline_variant))
            .text_color(fg)
            .type_style(typescale::LABEL_LARGE)
            .map(|d| match &self.stop {
                Some(stop) => d.track_focus(stop),
                None => d.focusable().tab_stop(true),
            })
            .cursor_pointer()
            .focus_visible(move |s| focus_shown(s, &c, behind, bg, fg))
            // the check grows in when it is selected, and the label moves over
            .child(super::motion::reveal(
                Icon::new("check").size(px(18.)).color(fg),
                SharedString::from(format!("{}-check", self.id)),
                self.selected,
                px(18.),
                Some(px(4.)),
            ))
            .when_some(self.swatch, |d, s| d.child(div().size(px(18.)).rounded_full().bg(s)))
            .child(self.label);
        el = ripple::track(el, pressed);
        if let Some(f) = self.on_click {
            el = el.on_click(f);
        }
        el.with_spring(shape_id, SpringAnimation::new(motion::SPATIAL_FAST).to(px(radius)), move |d, r: Pixels| {
            let r = r.clamp(px(0.), px(16.));
            d.rounded(r).ripple(ripple.radius(r))
        })
    }
}
