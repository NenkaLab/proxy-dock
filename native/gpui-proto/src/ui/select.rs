//! M3 outlined select (exposed drop-down menu's field): 56 high, the label in the outline's notch, the chosen
//! value and the arrow. It only shows the choice; a click hands its position to the owner, who opens the menu
//! there (`ui::menu::ContextMenu` needs the owner's entity and window).

use gpui::{
    App, ClickEvent, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{Icon, StyledExt, focus_ring, outline};
use crate::theme::{Theme, shape, typescale};

type OnOpen = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    label: SharedString,
    value: SharedString,
    disabled: bool,
    on_open: Option<OnOpen>,
}

impl Select {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), value: value.into(), disabled: false, on_open: None }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Asked to open (a click or the keyboard): `ClickEvent::position` is where the menu goes.
    pub fn on_open(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Select {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let (line, text) = if self.disabled {
            (c.on_surface.opacity(0.12), c.on_surface.opacity(0.38))
        } else {
            (c.outline, c.on_surface)
        };
        let labelled = !self.label.is_empty();
        div()
            .id(self.id)
            .role(Role::ComboBox)
            .aria_label(self.label.clone())
            .aria_value(self.value.clone())
            .tab_stop(!self.disabled)
            .when(!self.disabled, |d| d.cursor_pointer())
            .relative()
            .flex()
            .items_center()
            .h(px(56.))
            .px(px(16.))
            .rounded(shape::EXTRA_SMALL)
            .focus_visible(move |s| s.shadow(focus_ring(&c, c.surface)))
            // the outline under the label, its top line clipped open for it (`ui::outline`)
            .child(outline::border(
                line,
                px(1.),
                (!self.disabled).then_some(c.on_surface),
                labelled.then(|| outline::Notch::new(self.label.clone())),
            ))
            .type_style(typescale::BODY_LARGE)
            .text_color(text)
            .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(self.value))
            .child(Icon::new("arrow_drop_down").size(px(24.)).color(if self.disabled {
                text
            } else {
                c.on_surface_variant
            }))
            .when(labelled, |d| {
                d.child(outline::label(self.label, if self.disabled { text } else { c.on_surface_variant }))
            })
            .when_some(self.on_open.filter(|_| !self.disabled), |d, f| d.on_click(f))
    }
}
