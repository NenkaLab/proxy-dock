//! How the window itself looks: kept with the window, not by the core, so it is set at once.

use gpui::{AnyElement, App, Context, IntoElement, ParentElement, Styled, Window, div, px};
use routedock_core::i18n::tr;

use super::SettingsPage;
use crate::{
    theme::{Theme, shape, typescale},
    ui::{ListItem, Slider, StyledExt, list_item::list, mark},
    win::WindowLook,
    work::{
        settings::{Tab, find::Hit},
        window_state,
    },
};

/// The opacity's slider, for the settings and the title bar's popup (`id`: each its own).
pub fn opacity_slider(id: &'static str, cx: &App) -> Slider {
    let percent = (WindowLook::get(cx).opacity * 100.0).round();
    Slider::new(id, tr("Opacity"), percent, format!("{percent}%"))
        .range(window_state::LEAST * 100.0, 100.0, 5.0)
        .on_change(|v, _, cx| WindowLook::set_opacity(v / 100.0, cx))
}

/// "Opacity" and how much it is now, over the slider.
pub fn opacity_title(cx: &App) -> impl IntoElement {
    let c = Theme::colors(cx);
    let percent = (WindowLook::get(cx).opacity * 100.0).round();
    div()
        .flex()
        .justify_between()
        .text_color(c.on_surface)
        .child(div().type_style(typescale::BODY_LARGE).child(tr("Opacity")))
        .child(div().type_style(typescale::LABEL_LARGE).figures().child(format!("{percent}%")))
}

impl SettingsPage {
    /// What the search finds here.
    pub(super) fn window_finds(&self) -> Vec<Hit> {
        if !WindowLook::available() {
            return Vec::new();
        }
        [
            ("win-opacity", "Opacity", "How much of what is behind the window shows through it"),
            (
                "win-hover",
                "Opaque under the mouse",
                "A see-through window turns fully opaque while the mouse is over it",
            ),
        ]
        .map(|(key, label, desc)| Hit::new(key, tr(label), tr(desc), Tab::Display, tr("Window")))
        .into()
    }

    /// None where the system does not let us.
    pub(super) fn window_group(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !WindowLook::available() {
            return None;
        }
        let c = *Theme::colors(cx);
        let look = WindowLook::get(cx);
        let opacity = div()
            .p(px(16.))
            .pb(px(8.))
            .rounded(shape::LARGE)
            .bg(c.surface_container)
            .flex()
            .flex_col()
            .child(opacity_title(cx))
            .child(
                div()
                    .type_style(typescale::BODY_MEDIUM)
                    .text_color(c.on_surface_variant)
                    .child(tr("How much of what is behind the window shows through it")),
            )
            .child(div().pt(px(8.)).child(opacity_slider("set-opacity", cx)));
        let opacity = mark::around(opacity, self.find.mark("win-opacity"), window, cx);
        let hover = ListItem::new("set-opaque-hover", tr("Opaque under the mouse"))
            .mark(self.find.mark("win-hover"))
            .wrap()
            .supporting(tr("A see-through window turns fully opaque while the mouse is over it"))
            .switch(look.opaque_hover, true, |on, _, cx| WindowLook::set_opaque_hover(*on, cx));
        let group = crate::pages::group(tr("Window"), None, cx);
        Some(group.child(opacity).child(list(c.surface_container, [hover])).into_any_element())
    }
}
