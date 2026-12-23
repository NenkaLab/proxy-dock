//! One line of text, cut with "…" where there is no room for all of it; then it is whole in a tooltip. (A reader has
//! the whole of it from the label of what it is in.)

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window, canvas, div, prelude::*, px,
};

use super::tooltip::Tooltip;

#[derive(IntoElement)]
pub struct Cut {
    id: SharedString,
    text: SharedString,
}

/// `text` on one line, in the style of what it is in.
pub fn cut(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Cut {
    Cut { id: id.into(), text: text.into() }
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
        let whole = self.text.clone();
        div()
            .id(self.id)
            .relative()
            .min_w(px(0.))
            .truncate()
            .child(self.text)
            .child(measure.absolute().top_0().left_0().size_full())
            .when(now, |d| d.tooltip(move |_, cx| Tooltip::view(whole.clone(), cx)))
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
}
