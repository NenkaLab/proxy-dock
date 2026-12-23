//! One line of text, cut with "…" where there is no room for all of it; then it is whole in a tooltip. (A reader has
//! the whole of it from the label of what it is in.)

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window, canvas, div, prelude::*, px,
};

use super::tooltip::tip;

#[derive(IntoElement)]
pub struct Cut {
    id: SharedString,
    text: SharedString,
    focused: bool,
    above: bool,
}

/// `text` on one line, in the style of what it is in.
pub fn cut(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Cut {
    Cut { id: id.into(), text: text.into(), focused: false, above: false }
}

impl Cut {
    /// Whether what it is in has the keyboard focus (`focus::shown`): then it is whole in a tooltip too.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
    /// Its tooltip goes over it (there is another text under it).
    pub fn above(mut self) -> Self {
        self.above = true;
        self
    }
}

/// How wide `text` is on one line in the style there is now.
pub(super) fn width(text: &SharedString, window: &mut Window) -> Pixels {
    let style = window.text_style();
    width_in(text, &style, window)
}

/// How wide `text` is on one line in `style`.
pub(super) fn width_in(text: &SharedString, style: &gpui::TextStyle, window: &mut Window) -> Pixels {
    let text: SharedString = if text.contains('\n') { text.replace('\n', " ").into() } else { text.clone() };
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    window.text_system().shape_line(text, size, &[run], None).width
}

impl RenderOnce for Cut {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_cut: Rc<Cell<bool>> = window
            .use_keyed_state(SharedString::from(format!("{}-cut", self.id)), cx, |_, _| Rc::new(Cell::new(false)))
            .read(cx)
            .clone();
        let (now, text) = (is_cut.get(), self.text.clone());
        // (known once it is laid out: drawn again when it is cut and was not, or the other way round)
        let measure = canvas(
            move |b, window, _| {
                let cut = width(&text, window) > b.size.width + px(0.5);
                if is_cut.replace(cut) != cut {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        );
        let over = window.use_keyed_state(SharedString::from(format!("{}-over", self.id)), cx, |_, _| false);
        let on_it = (now && *over.read(cx), now && self.focused);
        let tip = tip(&self.id, self.text.clone(), on_it, self.above, window, cx);
        div()
            .debug_selector(|| "cut".into())
            .relative()
            .min_w(px(0.))
            .child(div().id(self.id).truncate().child(self.text).on_hover(move |on, _, cx| {
                over.update(cx, |o, cx| {
                    *o = *on;
                    cx.notify();
                })
            }))
            .child(measure.absolute().top_0().left_0().size_full())
            .children(tip)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Context, Render, TestAppContext, point};

    use super::*;
    use crate::theme::Theme;

    struct Page(f32);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(self.0)).child(cut("t", "a name too long for a narrow place"))
        }
    }

    #[gpui::test]
    fn only_a_cut_text_has_a_tooltip(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        for (width, shown) in [(60., true), (900., false)] {
            let (_, cx) = cx.add_window_view(|_, _| Page(width));
            for _ in 0..2 {
                cx.update(|window, cx| window.simulate_next_frame(cx));
                cx.run_until_parked();
            }
            cx.simulate_mouse_move(point(px(10.), px(5.)), None, Default::default());
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("tooltip").is_some(), shown, "{width}");
        }
    }

    /// A text longer than a tooltip is wide goes on in the next line, though it is on one line itself.
    #[gpui::test]
    fn a_long_one_is_whole_in_its_tooltip(cx: &mut TestAppContext) {
        struct Long;
        impl Render for Long {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(100.)).truncate().child(cut("t", "word ".repeat(40)))
            }
        }
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|_, _| Long);
        for _ in 0..2 {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        cx.simulate_mouse_move(point(px(10.), px(5.)), None, Default::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let (text, tip) = (cx.debug_bounds("cut").unwrap(), cx.debug_bounds("tooltip").unwrap());
        assert!(tip.size.width > px(200.) && tip.size.width <= px(320.), "{tip:?}");
        assert!(tip.size.height >= px(4. * 16.), "{tip:?}");
        assert!(tip.left() >= px(8.) && (tip.top() - text.bottom() - px(4.)).abs() < px(1.), "{tip:?} {text:?}");
    }
}
