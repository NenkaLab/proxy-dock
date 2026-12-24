//! M3 snackbar: a short message at the bottom of the window (inverse surface, extra-small corners, level 3),
//! rising in, with a close button. It does not take the focus; screen readers hear it as a status (an error as
//! an alert). How long it stays is its owner's to decide.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, IntoElement, ParentElement, RenderOnce, Role, SharedString, Styled, Window, div, prelude::*, px,
};

use super::{Icon, StyledExt, elevation, focus_ring_inside};
use crate::theme::{Theme, shape, state, typescale};

/// the least it is wide, with the room at its sides
pub const LEAST: f32 = 240.0 + 2.0 * 16.0;

type CloseHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Snackbar {
    /// a new number for every message, so each rises in again
    seq: u64,
    text: SharedString,
    error: bool,
    close_label: SharedString,
    on_close: Option<CloseHandler>,
    /// false while it leaves
    shown: bool,
}

impl Snackbar {
    pub fn new(seq: u64, text: impl Into<SharedString>) -> Self {
        Self { seq, text: text.into(), error: false, close_label: "Close".into(), on_close: None, shown: true }
    }

    /// `false`: it is leaving (sinks and fades away).
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Something went wrong: read out at once.
    pub fn error(mut self, yes: bool) -> Self {
        self.error = yes;
        self
    }

    pub fn on_close(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.close_label = label.into();
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Snackbar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let fg = c.inverse_on_surface;
        let bar = div()
            .id(SharedString::from(format!("snackbar-{}", self.seq)))
            .role(if self.error { Role::Alert } else { Role::Status })
            .aria_label(self.text.clone())
            .debug_selector(|| "snackbar".into())
            .occlude()
            .flex()
            .items_center()
            .gap(px(12.))
            .min_h(px(48.))
            .max_w(px(560.))
            .min_w(px(240.))
            .pl(px(16.))
            .pr(px(if self.on_close.is_some() { 4. } else { 16. }))
            .py(px(6.))
            .rounded(shape::EXTRA_SMALL)
            .bg(c.inverse_surface)
            .shadow(elevation(&c, 3))
            .text_color(fg)
            .type_style(typescale::BODY_MEDIUM)
            // (a long one goes on in the next line, the close button stays beside it)
            .child(div().flex_1().min_w_0().py(px(8.)).debug_selector(|| "snackbar-text".into()).child(self.text))
            .when_some(self.on_close, |d, f| {
                let close = f.clone();
                // (the focus is in it: Escape closes it)
                d.on_key_down(move |e: &gpui::KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        close(&ClickEvent::default(), window, cx);
                    }
                })
                .child(
                    div()
                        .id(SharedString::from(format!("snackbar-close-{}", self.seq)))
                        .role(Role::Button)
                        .aria_label(self.close_label)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(40.))
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|s| s.bg(fg.opacity(state::HOVER)))
                        .active(|s| s.bg(fg.opacity(state::PRESSED)))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(move |s| {
                            let ring = focus_ring_inside(&c).into_iter().map(|r| gpui::BoxShadow { color: fg, ..r });
                            s.bg(fg.opacity(state::FOCUS)).shadow(ring.collect())
                        })
                        .on_click(move |e, window, cx| f(e, window, cx))
                        .child(Icon::new("close").color(fg)),
                )
            });
        super::motion::appear(
            div().w_full().flex().justify_center().px(px(16.)).child(bar),
            SharedString::from(format!("snackbar-{}", self.seq)),
            self.shown,
            super::motion::From::Below(24.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext};

    use super::*;

    struct Narrow;
    impl Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let text = "Der Weg der Verbindung ist auf der Arbeitsfläche hervorgehoben, und noch etwas mehr Text";
            div().w(px(360.)).child(Snackbar::new(1, text).on_close("Close", |_, _, _| {}))
        }
    }

    #[gpui::test]
    fn a_long_message_wraps_in_a_narrow_window(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (_, cx) = cx.add_window_view(|_, _| Narrow);
        cx.run_until_parked();
        let text = cx.debug_bounds("snackbar-text").unwrap();
        assert!(text.right() <= px(360. - 16. - 40.), "{text:?}");
        assert!(text.size.height > px(50.), "more than one line: {text:?}");
    }
}
