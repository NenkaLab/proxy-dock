//! M3 primary tabs, fixed (up to four, sharing the width) or scrolled (more): the indicator under the chosen one slides to the next,
//! as wide as its text. The state layer and the waves are a pill around the text (M3's guidelines, "Tap a tab").
//! While tabs are hidden past an end, an arrow button there brings them in. One Tab stop; left and right go through them, stopping at the ends.

use gpui::{
    AnimationExt as _, AnimationPhase, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, TextRun, Window, div, point, prelude::*, px,
    relative,
};

use super::{
    IconButton, StyledExt, cut,
    edge_fade::{self, Side},
    focus::{self, Axis, Roving},
    focus_ring_inside, motion as motion_fx,
    ripple::{self, Ripple, RippleExt},
};
use proxydock_core::i18n::tr;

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

/// the pill around a tab's text: its height, how far past the text at each side, and from the tab's edges
const PILL: f32 = 32.0;
const PILL_PAD: f32 = 32.0;
const PILL_GAP: f32 = 4.0;
/// what an arrow button covers at its end (4 + 40 + 4), then the fade over the tab beside it
const ARROW: f32 = 48.0;
const FADE: f32 = 24.0;

/// Where an arrow goes from `at`: on (or back) by what shows between the two arrows, so the tab cut at the edge is
/// whole next.
fn step(view: f32, all: f32, at: f32, on: bool) -> f32 {
    let by = (view - 2. * (ARROW + FADE)).max(view / 2.);
    (if on { at + by } else { at - by }).min(all - view).max(0.)
}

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
    /// an arrow asked for this move: where it began is still to be noted
    asked: bool,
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
        let mut arrows: Vec<gpui::AnyElement> = Vec::new();
        if scrolls && view > 0. {
            // the tab chosen, or the one the arrows came to, slides to the middle
            let at = (0..n).find(|i| roving.handle(*i).is_focused(window)).unwrap_or(self.selected);
            let slide = window.use_keyed_state(SharedString::from(format!("{}-slide", self.id)), cx, |_, _| Slide {
                at: usize::MAX,
                from: 0.,
                to: 0.,
                turn: 0.,
                began: 0.,
                asked: false,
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
                if new || std::mem::take(&mut s.asked) {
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
            // an arrow at each end tabs are hidden past (the keyboard's arrows go through the tabs themselves)
            let (all, at) = (inset + start(n), -f32::from(scroll.offset().x));
            for (side, more) in [(Side::Left, at > 1.), (Side::Right, at < all - view - 1.)] {
                let on = side == Side::Right;
                let (which, icon, label) = match on {
                    true => ("next", "chevron_right", "Next tabs"),
                    false => ("previous", "chevron_left", "Previous tabs"),
                };
                let id = format!("{}-{which}", self.id);
                let seen = motion_fx::length(&format!("{id}-seen"), px(if more { 100. } else { 0. }), window, cx);
                let seen = f32::from(seen) / 100.;
                if !more && seen < 0.01 {
                    continue;
                }
                let (slide, scroll) = (slide.clone(), scroll.clone());
                let button = IconButton::new(id.clone(), icon, tr(label)).mouse_only().on_click(move |_, _, cx| {
                    slide.update(cx, |s, cx| {
                        let at = -f32::from(scroll.offset().x);
                        // (pressed again on the way: on from where it was going)
                        let to = step(view, all, if s.moving { s.to } else { at }, on);
                        (s.from, s.to, s.turn, s.asked, s.moving) = (at, to, 1. - s.turn, true, true);
                        cx.notify();
                    });
                });
                let button = div().debug_selector(|| id.clone()).block_mouse_except_scroll().child(button);
                let edge = edge_fade::edge(side, c.surface, ARROW, FADE).flex().items_center().px(px(4.));
                let edge = if on { edge.justify_end() } else { edge };
                arrows.push(edge.opacity(seen.clamp(0., 1.)).child(button).into_any_element());
            }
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
                let focused = focus::shown(&roving.handle(i), window);
                let high = tall(PILL, cx);
                // (the whole tab is pressed; the pill shows it)
                let pill = div()
                    .debug_selector(|| format!("{id}-pill"))
                    .relative()
                    .w(px((texts[i] + 2. * PILL_PAD).ceil()))
                    .max_w_full()
                    .h(high)
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(focused, |d| d.bg(fg.opacity(state::FOCUS)).shadow(focus_ring_inside(&c)))
                    .child(cut(format!("{id}-text"), label.clone()).focused(focused))
                    .ripple(ripple.radius(high / 2.));
                let mut el = div()
                    .id(id.clone())
                    .debug_selector(|| id.to_string())
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(sel)
                    .aria_position_in_set(i)
                    .map(|d| if scrolls { d.flex_none().w(px(widths[i])) } else { d.flex_1().min_w(px(0.)) })
                    .h_full()
                    .px(px(PILL_GAP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .type_style(typescale::TITLE_SMALL)
                    .text_color(fg)
                    .track_focus(&roving.handle(i))
                    .cursor_pointer()
                    .child(pill);
                el = ripple::track(el, pressed);
                if let Some(f) = self.on_select.clone() {
                    el = el.on_click(move |_, w, cx| f(&i, w, cx));
                }
                el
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
                )
                // (above the line under the tabs, which goes on)
                .child(div().absolute().top_0().bottom(px(1.)).left_0().right_0().children(arrows)),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px};

    use super::{Tabs, step, to_middle};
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

    #[gpui::test]
    fn arrows_show_only_where_more_tabs_are(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (view, cx) = cx.add_window_view(|_, _| Many(0));
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..4 {
                view.update(cx, |_, cx| cx.notify());
                cx.run_until_parked();
            }
        };
        settle(cx);
        assert!(cx.debug_bounds("t-previous").is_none());
        let first = cx.debug_bounds("t-0").unwrap();
        let next = cx.debug_bounds("t-next").unwrap();
        cx.simulate_click(next.center(), Default::default());
        settle(cx);
        // the tabs moved, the chosen one did not change, and there is a way back
        assert!(cx.debug_bounds("t-0").unwrap().left() < first.left());
        assert_eq!(view.read_with(cx, |v, _| v.0), 0);
        assert!(cx.debug_bounds("t-previous").is_some());
        for _ in 0..8 {
            let Some(next) = cx.debug_bounds("t-next") else { break };
            cx.simulate_click(next.center(), Default::default());
            settle(cx);
        }
        assert!(cx.debug_bounds("t-next").is_none());
        assert!((f32::from(cx.debug_bounds("t-7").unwrap().right()) - 300.).abs() < 1.);
        // the pill stays in its tab
        let (tab, pill) = (cx.debug_bounds("t-7").unwrap(), cx.debug_bounds("t-7-pill").unwrap());
        assert!(pill.left() >= tab.left() + px(4.) && pill.right() <= tab.right() - px(4.), "{pill:?} in {tab:?}");
    }

    #[test]
    fn an_arrow_goes_on_by_what_shows() {
        assert_eq!(step(400., 1000., 0., true), 256.);
        assert_eq!(step(400., 1000., 500., true), 600.);
        assert_eq!(step(400., 1000., 100., false), 0.);
        // (a narrow row still gets on)
        assert_eq!(step(200., 1000., 0., true), 100.);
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
