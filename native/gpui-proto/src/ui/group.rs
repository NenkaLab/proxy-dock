//! M3 Expressive connected button group, single choice (replaces segmented buttons): outer corners round, inner
//! corners small, tighter while pressed; the selected button springs to fully round and fills with primary.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnimationExt as _, App, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role, SharedString,
    SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, prelude::*, px,
};

use super::{
    Icon, StyledExt,
    focus::{self, Axis, Roving},
    focus_shown, motion as motion_fx,
    ripple::{self, Corners, Ripple, RippleExt},
};
use crate::theme::{Theme, look::tall, motion, typescale};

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
        // (one Tab stop, the chosen one; the arrows go through them)
        let ids: Vec<_> = (0..n).map(|i| SharedString::from(format!("{}-{i}", self.id))).collect();
        let roving = Roving::new(&ids, Some(self.selected), Axis::Row, window, cx);
        let h = tall(40., cx);
        let (inner, full) = (px(8.), h / 2.);
        // (known once laid out: with no room for all of it the icons go, and then the texts are cut)
        let tight: Rc<Cell<bool>> = window
            .use_keyed_state(SharedString::from(format!("{}-tight", self.id)), cx, |_, _| Rc::new(Cell::new(false)))
            .read(cx)
            .clone();
        let is_tight = tight.get();
        let icon_only = self.icon_only;
        let needs: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, (label, icon))| match (icon_only && icon.is_some(), icon.is_some() || i == self.selected) {
                (true, _) => (None, 44.),
                (_, true) => (Some(label.clone()), 60.),
                _ => (Some(label.clone()), 32.),
            })
            .collect();
        let measure = canvas(
            move |b, window, _| {
                let gaps = px(2. * needs.len().saturating_sub(1) as f32);
                let need = needs.iter().fold(gaps, |sum, (label, around)| {
                    sum + px(*around) + label.as_ref().map_or(px(0.), |l| super::cut::width(l, window))
                });
                let now = need > b.size.width + px(1.);
                if tight.replace(now) != now {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        );
        let group = div()
            .id(self.id.clone())
            .role(Role::RadioGroup)
            .aria_label(self.label)
            .aria_size_of_set(n)
            .relative()
            .max_w_full()
            .flex()
            .gap(px(2.))
            .children(self.items.into_iter().enumerate().map(|(i, (label, icon))| {
                let sel = i == self.selected;
                let (bg, fg) =
                    if sel { (c.primary, c.on_primary) } else { (c.surface_container, c.on_surface_variant) };
                let item_id = ids[i].clone();
                // (choosing another fades both's colours)
                let bg = motion_fx::color(&format!("{item_id}-bg"), bg, window, cx);
                let fg = motion_fx::color(&format!("{item_id}-fg"), fg, window, cx);
                let pressed = ripple::state(&item_id, window, cx);
                let corner = match (pressed.read(cx).held, sel) {
                    (true, _) => px(4.),
                    (_, true) => full,
                    _ => inner,
                };
                let behind = c.surface;
                let (first, last) = (i == 0, i + 1 == n);
                let icon_only = self.icon_only && icon.is_some();
                let focused = focus::shown(&roving.handle(i), window);
                let name = label.clone();
                let mut el = div()
                    .id(item_id.clone())
                    .debug_selector(|| item_id.to_string())
                    .relative()
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(if sel { Toggled::True } else { Toggled::False })
                    .aria_position_in_set(i)
                    .flex()
                    .map(|d| if is_tight { d.flex_auto().min_w_0() } else { d.flex_1() })
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .h(h)
                    .px(px(if is_tight {
                        8.
                    } else if icon_only {
                        12.
                    } else {
                        16.
                    }))
                    .bg(bg)
                    .text_color(fg)
                    .type_style(typescale::LABEL_LARGE)
                    .track_focus(&roving.handle(i))
                    .cursor_pointer()
                    .focus_visible(move |s| focus_shown(s, &c, behind, bg, fg))
                    // the check grows in on the chosen one (in the icon's place: the icon shrinks away)
                    .when(!icon_only, |d| {
                        d.child(motion_fx::reveal(
                            Icon::new("check").size(px(20.)).color(fg),
                            SharedString::from(format!("{item_id}-check")),
                            sel && !is_tight,
                            px(20.),
                            Some(px(8.)),
                        ))
                    })
                    .when_some(icon, |d, ic| {
                        d.child(motion_fx::reveal(
                            Icon::new(ic).size(px(20.)).color(fg),
                            SharedString::from(format!("{item_id}-icon")),
                            (!sel && !is_tight) || icon_only,
                            px(20.),
                            Some(px(8.)),
                        ))
                    })
                    .when(!icon_only, |d| d.child(super::cut(format!("{item_id}-label"), label).focused(focused)));
                if icon_only {
                    let on_it = (pressed.read(cx).hovered, focused);
                    el = el.children(super::tooltip::tip(&item_id, name, on_it, false, window, cx));
                }
                let ripple = Ripple::new(&item_id, &pressed, fg, cx);
                el = ripple::track(el, pressed);
                if let Some(f) = on_select.clone() {
                    el = el.on_click(move |_, w, cx| f(&i, w, cx));
                }
                // the inner corners of the selected button (and the outer ones always) are fully round
                el.with_spring(
                    SharedString::from(format!("{}-{i}-shape", self.id)),
                    SpringAnimation::new(motion::SPATIAL_FAST).to(corner),
                    move |d, r: Pixels| {
                        let r = r.clamp(px(0.), full);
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
            .child(
                // (in the texts' own style, to measure them in it)
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .type_style(typescale::LABEL_LARGE)
                    .child(measure.size_full()),
            );
        roving.keys(group)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext};

    use super::*;
    use crate::theme::ThemeSettings;

    struct Page(f32);
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(self.0)).child(
                ButtonGroup::new("g", "g", 0)
                    .item("When it is unlocked", Some("lock"))
                    .item("When something changes", Some("edit"))
                    .item("Both", None),
            )
        }
    }

    #[gpui::test]
    fn it_stays_in_its_place(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::build(ThemeSettings::default(), gpui::WindowAppearance::Dark)));
        let (page, cx) = cx.add_window_view(|_, _| Page(232.));
        // (measured in one frame, laid out by it in the next; then the check has gone)
        for (width, wide) in [(232., false), (900., true), (300., false)] {
            page.update(cx, |p, cx| {
                p.0 = width;
                cx.notify();
            });
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update(|window, cx| window.simulate_next_frame(cx));
                page.update(cx, |_, cx| cx.notify());
            }
            cx.run_until_parked();
            let last = cx.debug_bounds("g-2").unwrap();
            assert!(last.right() <= px(width + 1.), "{width}: {last:?}");
            // with room for all of it they are as wide as each other
            let first = cx.debug_bounds("g-0").unwrap();
            assert_eq!((first.size.width - last.size.width).abs() < px(1.), wide, "{width}: {first:?} {last:?}");
        }
    }
}
