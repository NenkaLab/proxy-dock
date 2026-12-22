//! M3 primary tabs, fixed (up to four, sharing the width): the indicator under the chosen one slides to the next,
//! as wide as its text. One Tab stop; left and right go through them, stopping at the ends.

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, TextRun, Window, div, px, relative,
};

use super::{
    StyledExt,
    focus::{Axis, Roving},
    focus_ring_inside, motion as motion_fx,
    ripple::{self, Ripple, RippleExt},
};
use crate::theme::{Theme, motion, state, typescale};

type SelectHandler = std::rc::Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

const HEIGHT: f32 = 48.0;

#[derive(IntoElement)]
pub struct Tabs {
    id: SharedString,
    label: SharedString,
    items: Vec<SharedString>,
    selected: usize,
    on_select: Option<SelectHandler>,
}

impl Tabs {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, selected: usize) -> Self {
        Self { id: id.into(), label: label.into(), items: Vec::new(), selected, on_select: None }
    }

    pub fn item(mut self, label: impl Into<SharedString>) -> Self {
        self.items.push(label.into());
        self
    }

    pub fn on_select(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let n = self.items.len().max(1);
        let ids: Vec<_> = (0..self.items.len()).map(|i| SharedString::from(format!("{}-{i}", self.id))).collect();
        let roving = Roving::new(&ids, Some(self.selected), Axis::Row, window, cx).ends();
        // the indicator: at least 24, at most its tab less 2 at each side
        let text_w = self.items.get(self.selected).map_or(px(24.), |t| {
            let run = TextRun {
                len: t.len(),
                font: window.text_style().font(),
                color: c.primary,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window.text_system().shape_line(t.clone(), px(14.), &[run], None).width.max(px(24.))
        });
        let text_w = motion_fx::length(&format!("{}-indicator", self.id), text_w, window, cx);
        let indicator = div()
            .absolute()
            .bottom_0()
            .w(relative(1. / n as f32))
            .px(px(2.))
            .flex()
            .justify_center()
            .child(div().w(text_w).max_w_full().h(px(3.)).rounded_t(px(3.)).bg(c.primary))
            .with_spring(
                SharedString::from(format!("{}-place", self.id)),
                SpringAnimation::new(motion::SPATIAL_DEFAULT).to(AnimationPhase(self.selected as f32)),
                move |d, p| d.left(relative(p.0.clamp(0.0, n as f32 - 1.0) / n as f32)),
            );
        let tabs: Vec<_> = self
            .items
            .into_iter()
            .enumerate()
            .map(|(i, label)| {
                let sel = i == self.selected;
                let id = ids[i].clone();
                let pressed = ripple::state(&id, window, cx);
                let over = pressed.read(cx).hovered || pressed.read(cx).held;
                let fg = match (sel, over) {
                    (true, _) => c.primary,
                    (_, true) => c.on_surface,
                    _ => c.on_surface_variant,
                };
                let fg = motion_fx::color(&format!("{id}-fg"), fg, window, cx);
                let ripple = Ripple::new(&id, &pressed, if sel { c.primary } else { c.on_surface }, cx);
                let mut el = div()
                    .id(id)
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(sel)
                    .aria_position_in_set(i)
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .type_style(typescale::TITLE_SMALL)
                    .text_color(fg)
                    .track_focus(&roving.handle(i))
                    .cursor_pointer()
                    .focus_visible(move |s| s.bg(fg.opacity(state::FOCUS)).shadow(focus_ring_inside(&c)))
                    .child(div().truncate().child(label));
                el = ripple::track(el, pressed);
                if let Some(f) = self.on_select.clone() {
                    el = el.on_click(move |_, w, cx| f(&i, w, cx));
                }
                el.ripple(ripple)
            })
            .collect();
        roving.keys(
            div()
                .id(self.id.clone())
                .role(Role::TabList)
                .aria_label(self.label)
                .aria_size_of_set(n)
                .relative()
                .flex()
                .flex_none()
                .w_full()
                .h(px(HEIGHT))
                .child(div().absolute().bottom_0().left_0().w_full().h(px(1.)).bg(c.outline_variant))
                .children(tabs)
                .child(indicator),
        )
    }
}
