//! M3 snackbar: a short message at the bottom of the window (inverse surface, extra-small corners, level 3),
//! rising in, with a close button. It does not take the focus; screen readers hear it as a status (an error as
//! an alert). How long it stays is its owner's to decide.

use gpui::{
    App, ClickEvent, IntoElement, ParentElement, RenderOnce, Role, SharedString, Styled, Window, div, prelude::*, px,
};

use super::{Icon, StyledExt, elevation};
use crate::theme::{Theme, shape, state, typescale};

type CloseHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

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

    /// Something went wrong: a warning icon before the text, read out at once.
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
        self.on_close = Some(Box::new(f));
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
            .when(self.error, |d| d.child(Icon::new("warning").size(px(20.)).color(c.inverse_primary)))
            .child(div().flex_1().py(px(8.)).child(self.text))
            .when_some(self.on_close, |d, f| {
                d.child(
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
                        .on_click(f)
                        .child(Icon::new("close").size(px(20.)).color(fg)),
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
