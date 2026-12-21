//! M3 Expressive navigation: the bar (compact windows), the collapsed rail (icon over label) and the expanded
//! rail (icon beside label). The active indicator springs open from its centre.

use gpui::{
    AnimationExt as _, AnimationPhase, AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    Role, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{Icon, StyledExt, focus_ring, lerp_px, ripple};
use crate::{
    layout::NavKind,
    theme::{Theme, motion, typescale},
};

#[derive(Clone)]
pub struct NavItem {
    pub label: SharedString,
    pub icon: &'static str,
}

type SelectHandler = std::rc::Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Navigation {
    kind: NavKind,
    items: Vec<NavItem>,
    selected: usize,
    header: Option<AnyElement>,
    on_select: Option<SelectHandler>,
}

impl Navigation {
    pub fn new(kind: NavKind, items: Vec<NavItem>, selected: usize) -> Self {
        Self { kind, items, selected, header: None, on_select: None }
    }
    /// Something above the items of a rail (a FAB).
    pub fn header(mut self, el: impl IntoElement) -> Self {
        self.header = Some(el.into_any_element());
        self
    }
    pub fn on_select(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for Navigation {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let kind = self.kind;
        let n = self.items.len();
        let items = self.items.into_iter().enumerate().map(|(i, item)| {
            let sel = i == self.selected;
            let fg = if sel { c.on_secondary_container } else { c.on_surface_variant };
            let label_color = if sel { c.secondary } else { c.on_surface_variant };
            let behind = match kind {
                NavKind::Bar => c.surface_container,
                _ => c.surface,
            };
            let hover = c.on_surface.opacity(0.08);
            let indicator_id = SharedString::from(format!("nav-ind-{i}"));
            let phase = SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if sel { 1.0 } else { 0.0 }));
            let ind_bg = c.secondary_container;
            let item_id = SharedString::from(format!("nav-{i}"));
            let pressed = ripple::state(&item_id, window, cx);

            let mut el = div()
                .id(item_id)
                .role(Role::Tab)
                .aria_label(item.label.clone())
                .aria_selected(sel)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(n)
                .group(SharedString::from(format!("nav-g-{i}")))
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus_visible(move |s| s.shadow(focus_ring(&c, behind)));
            el = ripple::track(el, pressed.clone());
            if let Some(f) = self.on_select.clone() {
                el = el.on_click(move |_, w, cx| f(&i, w, cx));
            }
            match kind {
                NavKind::Bar | NavKind::Rail => {
                    let indicator = div()
                        .relative()
                        .w(px(56.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().absolute().top(px(0.)).h(px(32.)).rounded_full().bg(ind_bg).with_spring(
                            indicator_id,
                            phase,
                            |d, p| {
                                let w = lerp_px(px(0.), px(56.), p.0.max(0.0));
                                d.w(w).left(px(28.) - w / 2.0)
                            },
                        ))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded_full()
                                .group_hover(SharedString::from(format!("nav-g-{i}")), move |s| s.bg(hover)),
                        )
                        .child(Icon::new(item.icon).color(fg))
                        .child(ripple::layer(pressed, c.on_surface, px(16.)));
                    el.flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.))
                        .when(kind == NavKind::Bar, |d| d.flex_1().pt(px(12.)).pb(px(16.)))
                        .when(kind == NavKind::Rail, |d| d.w(px(96.)).py(px(6.)))
                        .child(indicator)
                        .child(
                            div()
                                .type_style(if sel {
                                    typescale::LABEL_MEDIUM.emphasized()
                                } else {
                                    typescale::LABEL_MEDIUM
                                })
                                .text_color(label_color)
                                .child(item.label),
                        )
                }
                NavKind::ExpandedRail => el
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(56.))
                    .px(px(16.))
                    .rounded_full()
                    .hover(move |s| s.bg(hover))
                    .child(div().absolute().top(px(0.)).h_full().rounded_full().bg(ind_bg).with_spring(
                        indicator_id,
                        phase,
                        |d, p| d.left(px(0.)).w(gpui::relative(p.0.clamp(0.0, 1.0))),
                    ))
                    .child(ripple::layer(pressed, c.on_surface, px(28.)))
                    .child(Icon::new(item.icon).color(fg))
                    .child(
                        div()
                            .type_style(if sel { typescale::LABEL_LARGE.emphasized() } else { typescale::LABEL_LARGE })
                            .text_color(if sel { c.on_secondary_container } else { c.on_surface_variant })
                            .child(item.label),
                    ),
            }
        });

        let root = div().id("navigation").role(Role::TabList).aria_label("Navigation");
        match kind {
            NavKind::Bar => root.flex().w_full().h(px(80.)).bg(c.surface_container).children(items).into_any_element(),
            NavKind::Rail => root
                .flex()
                .flex_col()
                .items_center()
                .w(px(96.))
                .h_full()
                .pt(px(8.))
                .gap(px(4.))
                .when_some(self.header, |d, h| d.child(div().pb(px(32.)).child(h)))
                .children(items)
                .into_any_element(),
            NavKind::ExpandedRail => root
                .flex()
                .flex_col()
                .w(px(240.))
                .h_full()
                .pt(px(8.))
                .px(px(12.))
                .gap(px(4.))
                .when_some(self.header, |d, h| d.child(div().pl(px(8.)).pb(px(24.)).child(h)))
                .children(items)
                .into_any_element(),
        }
    }
}
