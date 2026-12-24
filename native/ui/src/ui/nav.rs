//! M3 Expressive navigation: the collapsed rail (icon over label) and the expanded rail (icon beside label),
//! which a narrow window has over its content. The active indicator springs open from its centre.

use gpui::{
    AnimationExt as _, AnimationPhase, AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    Role, SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Window, canvas, div, prelude::*, px,
};

use super::{
    Icon, StyledExt,
    focus::{self, Axis, Roving},
    focus_ring, focus_ring_inside, lerp_px,
    ripple::{self, Ripple, RippleExt},
};
use crate::{
    layout::NavKind,
    theme::{Theme, look::tall, motion, shape, state, typescale},
};

/// an expanded rail's width, and a collapsed one's
pub const EXPANDED: f32 = 240.0;
const RAIL: f32 = 96.0;

/// How much of the window's left the navigation takes from the content.
pub fn width(kind: NavKind) -> f32 {
    match kind {
        NavKind::Modal => 0.0,
        NavKind::Rail => RAIL,
        NavKind::ExpandedRail => EXPANDED,
    }
}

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
    /// Something above the items of a rail (a FAB, the menu button).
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
        // (Tab goes through them too: M3 allows both here)
        let ids: Vec<_> = (0..n).map(|i| SharedString::from(format!("nav-{i}"))).collect();
        // (a rail higher than a low window is scrolled)
        let scroll = focus::scroll("navigation", window, cx);
        let roving = Roving::every(&ids, Axis::Column, window, cx).scroll(Some(scroll.clone()));
        let behind = if kind == NavKind::Modal { c.surface_container } else { c.surface };
        let start = super::title::start(window);
        let places: Vec<_> = (0..n).map(|i| roving.place(i)).collect();
        let stops: Vec<_> = (0..n).map(|i| roving.handle(i)).collect();
        let items = self.items.into_iter().enumerate().map(|(i, item)| {
            let sel = i == self.selected;
            let fg = if sel { c.on_secondary_container } else { c.on_surface_variant };
            let label_color = if sel { c.secondary } else { c.on_surface_variant };
            let indicator_id = SharedString::from(format!("nav-ind-{i}"));
            let phase = SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if sel { 1.0 } else { 0.0 }));
            let ind_bg = c.secondary_container;
            let item_id = ids[i].clone();
            let pressed = ripple::state(&item_id, window, cx);
            let ripple = Ripple::new(&item_id, &pressed, c.on_surface, cx);

            let mut el = div()
                .id(item_id.clone())
                .role(Role::Tab)
                .aria_label(item.label.clone())
                .aria_selected(sel)
                .aria_position_in_set(i)
                .track_focus(&stops[i])
                .cursor_pointer()
                // (as wide as the rail: a ring around it would be cut off. An expanded rail's is around its indicator)
                .when(kind == NavKind::Rail, |d| {
                    d.focus_visible(move |s| {
                        s.rounded(shape::LARGE).bg(fg.opacity(state::FOCUS)).shadow(focus_ring_inside(&c))
                    })
                });
            let focused = focus::shown(&stops[i], window);
            el = ripple::track(el, pressed);
            let place = places[i].clone();
            el = el
                .relative()
                .flex_none()
                .child(canvas(move |b, _, _| place.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
            if let Some(f) = self.on_select.clone() {
                el = el.on_click(move |_, w, cx| f(&i, w, cx));
            }
            match kind {
                NavKind::Rail => {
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
                        .child(Icon::new(item.icon).color(fg).filled(&item_id, sel))
                        // (hovering anywhere on the item lights its indicator pill, and the waves stay in it)
                        .ripple(ripple.radius(px(16.)));
                    el.flex().flex_col().items_center().gap(px(4.)).w(px(96.)).py(px(6.)).child(indicator).child(
                        // (a label too long for the line goes on under its middle)
                        div()
                            .max_w_full()
                            .px(px(4.))
                            .text_center()
                            .type_style(if sel {
                                typescale::LABEL_MEDIUM.emphasized()
                            } else {
                                typescale::LABEL_MEDIUM
                            })
                            .text_color(label_color)
                            .child(item.label),
                    )
                }
                // (pressed anywhere on its line, while the indicator is as wide as its text)
                NavKind::ExpandedRail | NavKind::Modal => el.w_full().flex().child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(tall(56., cx))
                        .px(px(16.))
                        .rounded_full()
                        .when(focused, |d| d.bg(fg.opacity(state::FOCUS)).shadow(focus_ring(&c, behind)))
                        .child(div().absolute().top(px(0.)).h_full().rounded_full().bg(ind_bg).with_spring(
                            indicator_id,
                            phase,
                            |d, p| d.left(px(0.)).w(gpui::relative(p.0.clamp(0.0, 1.0))),
                        ))
                        .child(Icon::new(item.icon).color(fg).filled(&item_id, sel))
                        .child(
                            div()
                                .type_style(if sel {
                                    typescale::LABEL_LARGE.emphasized()
                                } else {
                                    typescale::LABEL_LARGE
                                })
                                .text_color(if sel { c.on_secondary_container } else { c.on_surface_variant })
                                .child(item.label),
                        )
                        .ripple(ripple.radius(px(28.))),
                ),
            }
        });

        let root = div()
            .id("navigation")
            .role(Role::TabList)
            .aria_label(routedock_core::i18n::tr("Navigation"))
            .aria_size_of_set(n);
        let root = roving.keys(root);
        let corner = if kind == NavKind::Modal { shape::LARGE } else { px(0.) };
        let over = super::scrollbar::over("navigation", &scroll).behind(behind).rounded(corner).edges_only();
        let rail = move |rail: gpui::Stateful<gpui::Div>| {
            div().relative().flex_none().h_full().child(rail).child(over).into_any_element()
        };
        match kind {
            NavKind::Rail => rail(
                root.flex()
                    .flex_col()
                    .items_center()
                    .w(px(RAIL))
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .pt(px(8.))
                    .gap(px(4.))
                    .when_some(self.header, |d, h| d.child(div().pb(px(32.)).child(h)))
                    .children(items),
            ),
            NavKind::ExpandedRail | NavKind::Modal => rail(
                root.flex()
                    .flex_col()
                    .w(px(EXPANDED))
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .pt(px(8.))
                    .px(px(20.))
                    .when(kind == NavKind::Modal, |d| {
                        d.pt(px(4.)).pb(px(8.)).bg(behind).rounded_r(corner).shadow(super::elevation(&c, 2))
                    })
                    // (the menu button is where the title bar has it)
                    .when_some(self.header, |d, h| d.child(div().flex_none().ml(start - px(28.)).pb(px(36.)).child(h)))
                    .children(items),
            ),
        }
    }
}
