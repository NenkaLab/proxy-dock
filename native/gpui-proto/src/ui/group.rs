//! M3 Expressive connected button group, single choice (replaces segmented buttons): outer corners round, inner
//! corners small; the selected button springs to fully round and fills with primary.

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use super::{
    Icon, StyledExt, focus_ring, lerp_px, motion as motion_fx,
    ripple::{self, Corners, Ripple, RippleExt},
};
use crate::theme::{Theme, motion, typescale};

type SelectHandler = Box<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct ButtonGroup {
    id: SharedString,
    label: SharedString,
    items: Vec<(SharedString, Option<&'static str>)>,
    selected: usize,
    icon_only: bool,
    on_select: Option<SelectHandler>,
}

impl ButtonGroup {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, selected: usize) -> Self {
        Self { id: id.into(), label: label.into(), items: Vec::new(), selected, icon_only: false, on_select: None }
    }
    pub fn item(mut self, label: impl Into<SharedString>, icon: Option<&'static str>) -> Self {
        self.items.push((label.into(), icon));
        self
    }
    pub fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }
    pub fn on_select(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Box::new(f));
        self
    }
}

impl RenderOnce for ButtonGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let n = self.items.len();
        let on_select = self.on_select.map(std::rc::Rc::new);
        let (h, inner, full) = (px(40.), px(8.), px(20.));
        div()
            .id(self.id.clone())
            .role(Role::RadioGroup)
            .aria_label(self.label)
            .aria_size_of_set(n)
            .flex()
            .gap(px(2.))
            .children(self.items.into_iter().enumerate().map(|(i, (label, icon))| {
                let sel = i == self.selected;
                let (bg, fg) =
                    if sel { (c.primary, c.on_primary) } else { (c.surface_container_highest, c.on_surface_variant) };
                let item_id = SharedString::from(format!("{}-{i}", self.id));
                // (choosing another fades both's colours)
                let bg = motion_fx::color(&format!("{item_id}-bg"), bg, window, cx);
                let fg = motion_fx::color(&format!("{item_id}-fg"), fg, window, cx);
                let pressed = ripple::state(&item_id, window, cx);
                let behind = c.surface;
                let (first, last) = (i == 0, i + 1 == n);
                let icon_only = self.icon_only && icon.is_some();
                let mut el = div()
                    .id(item_id.clone())
                    .relative()
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(if sel { Toggled::True } else { Toggled::False })
                    .aria_position_in_set(i)
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .h(h)
                    .px(px(if icon_only { 12. } else { 16. }))
                    .bg(bg)
                    .text_color(fg)
                    .type_style(typescale::LABEL_LARGE)
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .focus_visible(move |s| s.shadow(focus_ring(&c, behind)))
                    // the check grows in on the chosen one (in the icon's place: the icon shrinks away)
                    .when(!icon_only, |d| {
                        d.child(motion_fx::reveal(
                            Icon::new("check").size(px(18.)).color(fg),
                            SharedString::from(format!("{item_id}-check")),
                            sel,
                            px(18.),
                            Some(px(8.)),
                        ))
                    })
                    .when_some(icon, |d, ic| {
                        d.child(motion_fx::reveal(
                            Icon::new(ic).size(px(18.)).color(fg),
                            SharedString::from(format!("{item_id}-icon")),
                            !sel || icon_only,
                            px(18.),
                            Some(px(8.)),
                        ))
                    })
                    .when(!icon_only, |d| d.child(div().whitespace_nowrap().child(label)));
                let ripple = Ripple::new(&item_id, &pressed, fg, cx);
                el = ripple::track(el, pressed);
                if let Some(f) = on_select.clone() {
                    el = el.on_click(move |_, w, cx| f(&i, w, cx));
                }
                // the inner corners of the selected button (and the outer ones always) are fully round
                el.with_spring(
                    SharedString::from(format!("{}-{i}-shape", self.id)),
                    SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if sel { 1.0 } else { 0.0 })),
                    move |d, p| {
                        let r = lerp_px(inner, full, p.0);
                        let (l, rr) = (if first { full } else { r }, if last { full } else { r });
                        // (the hover layer and the ripple keep each corner's own round)
                        let (lf, rf) = (f32::from(l), f32::from(rr));
                        d.rounded_tl(l)
                            .rounded_bl(l)
                            .rounded_tr(rr)
                            .rounded_br(rr)
                            .ripple(ripple.corners(Corners(lf, rf, rf, lf)))
                    },
                )
            }))
    }
}
