//! M3 primary tabs, fixed (up to four, sharing the width) or scrolled (more): the indicator under the chosen one slides to the next,
//! as wide as its text. One Tab stop; left and right go through them, stopping at the ends.

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, TextRun, Window, div, point, prelude::*, px,
    relative,
};

use super::{
    StyledExt, cut,
    focus::{self, Axis, Roving},
    focus_ring_inside, motion as motion_fx,
    ripple::{self, Ripple, RippleExt},
};
use crate::theme::{
    Theme,
    look::{Look, tall},
    motion, state, typescale,
};

type SelectHandler = std::rc::Rc<dyn Fn(&usize, &mut Window, &mut App) + 'static>;

const HEIGHT: f32 = 48.0;
/// this many share the width; more scroll
const FIXED: usize = 4;
/// the least a scrolled tab is wide
const MIN_WIDTH: f32 = 90.0;

fn text_width(text: &SharedString, font: SharedString, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: gpui::Font { weight: typescale::TITLE_SMALL.weight, ..gpui::font(font) },
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(
        window
            .text_system()
            .shape_line(text.clone(), gpui::rems(14. / 16.).to_pixels(window.rem_size()), &[run], None)
            .width,
    )
}

/// the space before the first tab while they don't all fit: with it one is cut at the edge, so more are expected
const INSET: f32 = 52.0;

/// How far to scroll for the tab from `start`, `width` wide, to be in the middle of `view`, as far as `all` goes.
fn to_middle(view: f32, all: f32, start: f32, width: f32) -> f32 {
    (start + width / 2. - view / 2.).min(all - view).max(0.)
}

/// The tabs on their way to the one chosen.
struct Slide {
    at: usize,
    from: f32,
    to: f32,
    /// flips between 0 and 1 with each move, and where it was when this one began
    turn: f32,
    began: f32,
    moving: bool,
}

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
        // more than four: each as wide as its text, and they scroll
        let scrolls = n > FIXED;
        let texts: Vec<f32> = {
            let font = Look::get(cx).font();
            self.items.iter().map(|t| text_width(t, font.clone(), window)).collect()
        };
        let widths: Vec<f32> = texts.iter().map(|w| (w + 32.).max(MIN_WIDTH)).collect();
        let start = |i: usize| widths[..i.min(widths.len())].iter().sum::<f32>();
        let scroll = focus::scroll(&self.id, window, cx);
        let view = f32::from(scroll.bounds().size.width);
        let inset = if scrolls && view > 0. && start(n) > view { INSET } else { 0. };
        if scrolls && view <= 0. {
            // (how much of them fits is known once they are laid out)
            window.request_animation_frame();
        }
        if scrolls && view > 0. {
            // the tab chosen, or the one the arrows came to, slides to the middle
            let at = (0..n).find(|i| roving.handle(*i).is_focused(window)).unwrap_or(self.selected);
            let slide = window.use_keyed_state(SharedString::from(format!("{}-slide", self.id)), cx, |_, _| Slide {
                at: usize::MAX,
                from: 0.,
                to: 0.,
                turn: 0.,
                began: 0.,
                moving: false,
            });
            let new = slide.read(cx).at != at;
            if new {
                let first = slide.read(cx).at == usize::MAX;
                let to = to_middle(view, inset + start(n), inset + start(at), widths.get(at).copied().unwrap_or(0.));
                let from = if first { to } else { -f32::from(scroll.offset().x) };
                slide.update(cx, |s, _| (s.at, s.from, s.to, s.turn, s.moving) = (at, from, to, 1. - s.turn, true));
            }
            let turn = slide.read(cx).turn;
            let now = f32::from(motion_fx::length(&format!("{}-turn", self.id), px(turn * 100.), window, cx)) / 100.;
            slide.update(cx, |s, _| {
                if new {
                    s.began = now;
                }
                if s.moving {
                    let way = s.turn - s.began;
                    let part = if way.abs() < 0.01 { 1. } else { (now - s.began) / way };
                    s.moving = (now - s.turn).abs() >= 0.002;
                    let x = if s.moving { s.from + (s.to - s.from) * part } else { s.to };
                    scroll.set_offset(point(px(-x), px(0.)));
                }
            });
        }
        // the indicator: as wide as the text, at least 24, at most its tab less 2 at each side
        let text_w = texts.get(self.selected).copied().unwrap_or(0.).max(24.);
        let text_w = motion_fx::length(&format!("{}-indicator", self.id), px(text_w), window, cx);
        let bar = div()
            .absolute()
            .bottom_0()
            .px(px(2.))
            .flex()
            .justify_center()
            .child(div().w(text_w).max_w_full().h(px(3.)).rounded_t(px(3.)).bg(c.primary));
        let indicator = if scrolls {
            let mut place =
                |which: &str, to: f32| motion_fx::length(&format!("{}-{which}", self.id), px(to), window, cx);
            let left = place("left", start(self.selected));
            bar.left(left).w(place("width", widths[self.selected.min(n - 1)])).into_any_element()
        } else {
            bar.w(relative(1. / n as f32))
                .with_spring(
                    SharedString::from(format!("{}-place", self.id)),
                    SpringAnimation::new(motion::SPATIAL_DEFAULT).to(AnimationPhase(self.selected as f32)),
                    move |d, p| d.left(relative(p.0.clamp(0.0, n as f32 - 1.0) / n as f32)),
                )
                .into_any_element()
        };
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
                    .id(id.clone())
                    .debug_selector(|| id.to_string())
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(sel)
                    .aria_position_in_set(i)
                    .map(|d| if scrolls { d.flex_none().w(px(widths[i])) } else { d.flex_1().min_w(px(0.)) })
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
                    .child(cut(format!("{id}-text"), label).focused(focus::shown(&roving.handle(i), window)));
                el = ripple::track(el, pressed);
                if let Some(f) = self.on_select.clone() {
                    el = el.on_click(move |_, w, cx| f(&i, w, cx));
                }
                el.ripple(ripple)
            })
            .collect();
        let row = div()
            .relative()
            .flex()
            .h_full()
            .map(|d| if scrolls { d.flex_none().w(px(start(n))) } else { d.w_full() })
            .children(tabs)
            .child(indicator);
        roving.keys(
            div()
                .id(self.id.clone())
                .role(Role::TabList)
                .aria_label(self.label)
                .aria_size_of_set(n)
                .relative()
                .flex_none()
                .w_full()
                .h(tall(HEIGHT, cx))
                .child(div().absolute().bottom_0().left_0().w_full().h(px(1.)).bg(c.outline_variant))
                .child(
                    div()
                        .id(SharedString::from(format!("{}-row", self.id)))
                        .size_full()
                        .flex()
                        .when(scrolls, |d| d.overflow_x_scroll().track_scroll(&scroll))
                        // (the space before is part of what scrolls; a margin would not be)
                        .map(|d| match scrolls {
                            true => d.child(
                                div().flex_none().flex().h_full().w(px(inset + start(n))).pl(px(inset)).child(row),
                            ),
                            false => d.child(row),
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px};

    use super::{Tabs, to_middle};
    use crate::theme::Theme;

    struct Many(usize);
    impl Render for Many {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let tabs = (0..8).fold(Tabs::new("t", "Tabs", self.0), |t, i| t.item(format!("Tab {i}")));
            div().w(px(300.)).child(tabs)
        }
    }

    #[gpui::test]
    fn the_last_of_many_is_whole(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (view, cx) = cx.add_window_view(|_, _| Many(0));
        for _ in 0..3 {
            view.update(cx, |v, cx| {
                v.0 = 7;
                cx.notify();
            });
            cx.run_until_parked();
        }
        let last = cx.debug_bounds("t-7").unwrap();
        assert!((f32::from(last.right()) - 300.).abs() < 1., "{last:?}");
    }

    #[test]
    fn a_chosen_tab_comes_to_the_middle() {
        assert_eq!(to_middle(300., 600., 360., 90.), 255.);
        // not past either end
        assert_eq!(to_middle(300., 600., 52., 90.), 0.);
        assert_eq!(to_middle(300., 600., 510., 90.), 300.);
        // all of them fit: nothing moves
        assert_eq!(to_middle(700., 600., 510., 90.), 0.);
    }
}
