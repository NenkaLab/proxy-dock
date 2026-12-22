//! M3 basic dialog: a scrim over the window and a container in the middle (surface container high, extra-large
//! corners, level 3) with a headline, its content and text buttons at the end. A click on the scrim closes it;
//! Escape is the owner's to catch (it holds the focus). Plus a QR code element, drawn as quads.

use gpui::{
    AnyElement, App, ClickEvent, IntoElement, ParentElement, RenderOnce, Role, SharedString, Styled, Window, canvas,
    div, prelude::*, px,
};

use super::{Button, ButtonStyle, StyledExt, elevation, motion};
use crate::theme::{Theme, shape, typescale};

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Dialog {
    id: SharedString,
    title: SharedString,
    content: Vec<AnyElement>,
    /// (label, what it does), the last one the main action
    actions: Vec<(SharedString, Handler)>,
    on_dismiss: Option<Handler>,
    /// false while it closes (drawn going away; its owner drops it after `motion::EXIT`)
    shown: bool,
}

impl Dialog {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self { id: id.into(), title: title.into(), content: vec![], actions: vec![], on_dismiss: None, shown: true }
    }

    /// `false`: it is closing (fades and sinks away; buttons and the scrim no longer answer).
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    pub fn child(mut self, e: impl IntoElement) -> Self {
        self.content.push(e.into_any_element());
        self
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push((label.into(), Box::new(f)));
        self
    }

    /// what a click on the scrim does
    pub fn on_dismiss(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Dialog {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let id = self.id.clone();
        let actions = self.actions.into_iter().enumerate().map(|(i, (label, f))| {
            Button::new(SharedString::from(format!("{id}-action-{i}")), label).style(ButtonStyle::Text).on_click(f)
        });
        let body = div()
            .id(SharedString::from(format!("{}-box", self.id)))
            .role(Role::Dialog)
            .aria_label(self.title.clone())
            .occlude()
            // (a click inside stays inside)
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(16.))
            .min_w(px(280.))
            .max_w(px(560.))
            .p(px(24.))
            .rounded(shape::EXTRA_LARGE)
            .bg(c.surface_container_high)
            .shadow(elevation(&c, 3))
            .child(div().type_style(typescale::HEADLINE_SMALL).text_color(c.on_surface).child(self.title))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .type_style(typescale::BODY_MEDIUM)
                    .text_color(c.on_surface_variant)
                    .children(self.content),
            )
            // (none: the content has its own buttons)
            .when(actions.len() > 0, |d| d.child(div().flex().justify_end().gap(px(8.)).children(actions)));
        let shown = self.shown;
        // (the scrim fades; the dialog fades and rises a little: M3 Expressive's dialog entrance, as a move)
        let scrim = div().absolute().inset_0().bg(c.scrim.opacity(0.32));
        div()
            .id(self.id.clone())
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .when(shown, |d| d.when_some(self.on_dismiss, |d, f| d.on_click(f)))
            .child(motion::scrim(scrim, SharedString::from(format!("{}-scrim", self.id)), shown))
            .child(motion::appear(
                body,
                SharedString::from(format!("{}-in", self.id)),
                shown,
                motion::From::Below(16.0),
            ))
    }
}

/// `text` as a QR code `side` px square (dark on white, with its quiet zone), or None when it is too long for one.
pub fn qr_code(text: &str, side: f32) -> Option<impl IntoElement + use<>> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let w = code.width();
    let dark: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    const QUIET: usize = 2;
    Some(
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                window.paint_quad(gpui::fill(b, gpui::white()));
                let cell = f32::from(b.size.width) / (w + QUIET * 2) as f32;
                for (i, _) in dark.iter().enumerate().filter(|(_, d)| **d) {
                    let (x, y) = ((i % w + QUIET) as f32 * cell, (i / w + QUIET) as f32 * cell);
                    let at = gpui::point(b.origin.x + px(x), b.origin.y + px(y));
                    // (a hair wider, so neighbours meet without seams)
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(at, gpui::size(px(cell + 0.5), px(cell + 0.5))),
                        gpui::black(),
                    ));
                }
            },
        )
        .size(px(side))
        .rounded(shape::SMALL),
    )
}
