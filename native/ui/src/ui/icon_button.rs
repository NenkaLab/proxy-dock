//! M3 Expressive icon button: standard, filled, tonal and outlined, five sizes, optional toggle, press morph.

use gpui::{
    AnimationExt as _, App, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use super::{
    ButtonSize, ClickHandler, Icon, focus, focus_shown,
    ripple::{self, Ripple, RippleExt},
};
use crate::theme::{Theme, motion, state};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconButtonStyle {
    Standard,
    Filled,
    Tonal,
    Outlined,
}

#[derive(IntoElement)]
pub struct IconButton {
    id: SharedString,
    icon: &'static str,
    label: SharedString,
    style: IconButtonStyle,
    size: ButtonSize,
    selected: Option<bool>,
    disabled: bool,
    tab_stop: bool,
    /// what it is on, and the content colour there
    on: Option<(Hsla, Hsla)>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    /// `label` is the accessible name and tooltip text.
    pub fn new(id: impl Into<SharedString>, icon: &'static str, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            style: IconButtonStyle::Standard,
            size: ButtonSize::Small,
            selected: None,
            disabled: false,
            tab_stop: true,
            on: None,
            on_click: None,
        }
    }
    pub fn style(mut self, style: IconButtonStyle) -> Self {
        self.style = style;
        self
    }
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// For the mouse only: Tab passes it by, where the keyboard has another way to the same thing.
    pub fn mouse_only(mut self) -> Self {
        self.tab_stop = false;
        self
    }
    /// It sits on `container` (not the window's surface), whose icons are `content`.
    pub fn on(mut self, container: Hsla, content: Hsla) -> Self {
        self.on = Some((container, content));
        self
    }
    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let (box_size, icon, pressed_r, selected_r, line) = match self.size {
            ButtonSize::ExtraSmall => (32., 20., 8., 12., 1.),
            ButtonSize::Small => (40., 24., 8., 12., 1.),
            ButtonSize::Medium => (56., 24., 12., 16., 1.),
            ButtonSize::Large => (96., 32., 16., 28., 2.),
            ButtonSize::ExtraLarge => (136., 40., 16., 28., 3.),
        };
        let pressed = ripple::state(&self.id, window, cx);
        let is_pressed = pressed.read(cx).held && !self.disabled;
        let on = self.selected != Some(false);
        let sel = self.selected == Some(true);
        let (behind, plain) = self.on.unwrap_or((c.surface, c.on_surface_variant));
        let (bg, mut fg, border) = match self.style {
            IconButtonStyle::Standard => (None, if sel { c.primary } else { plain }, None),
            IconButtonStyle::Filled if on => (Some(c.primary), c.on_primary, None),
            IconButtonStyle::Filled => (Some(c.surface_container), c.on_surface_variant, None),
            IconButtonStyle::Tonal if sel => (Some(c.secondary), c.on_secondary, None),
            IconButtonStyle::Tonal => (Some(c.secondary_container), c.on_secondary_container, None),
            IconButtonStyle::Outlined if sel => (Some(c.inverse_surface), c.inverse_on_surface, None),
            IconButtonStyle::Outlined => (None, c.on_surface_variant, Some(c.outline_variant)),
        };
        if self.disabled {
            fg = c.on_surface.opacity(state::DISABLED_CONTENT);
        }
        // a state change fades its colours (`motion::color`); no container fades to and from nothing
        let bg = super::motion::color(
            &format!("{}-bg", self.id),
            match bg {
                Some(_) if self.disabled => c.on_surface.opacity(state::DISABLED_CONTAINER),
                Some(b) => b,
                None => fg.opacity(0.0),
            },
            window,
            cx,
        );
        let fg = super::motion::color(&format!("{}-fg", self.id), fg, window, cx);
        // round, and square-ish when selected (Expressive toggle) or pressed
        let radius = if is_pressed {
            pressed_r
        } else if sel {
            selected_r
        } else {
            box_size / 2.0
        };
        let first =
            window.use_keyed_state(SharedString::from(format!("{}-first", self.id)), cx, |_, _| Some(self.icon));
        if first.read(cx).is_some_and(|i| i != self.icon) {
            first.update(cx, |f, _| *f = None);
        }
        let new_icon = first.read(cx).is_none();
        let glyph = div().child(Icon::new(self.icon).size(px(icon)).color(fg).filled(&self.id, sel));

        let mut el = div()
            .id(self.id.clone())
            .role(Role::Button)
            .aria_label(self.label.clone())
            .relative()
            .size(px(box_size))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .bg(bg)
            .when_some(border, |d, b| d.border(px(line)).border_color(b))
            .when_some(self.selected, |d, s| d.aria_toggled(if s { Toggled::True } else { Toggled::False }))
            // (a new icon — play → pause — rises in; the first one is there at once, also in a list's new row)
            .child(if new_icon {
                super::motion::changed(glyph, &format!("{}-glyph", self.id), self.icon).into_any_element()
            } else {
                glyph.into_any_element()
            });
        if self.disabled {
            el = el.aria_description(proxydock_core::i18n::tr("unavailable"));
        } else {
            let focus = focus::handle(&self.id, window, cx).tab_stop(self.tab_stop);
            let on_it = (pressed.read(cx).hovered, focus::shown(&focus, window));
            el = ripple::track(el, pressed.clone())
                .track_focus(&focus)
                .cursor_pointer()
                .focus_visible(move |s| focus_shown(s, &c, behind, bg, fg))
                .child(super::tooltip::tip(&self.id, self.label.clone(), on_it, false, window, cx));
            if let Some(f) = self.on_click {
                el = el.on_click(f);
            }
        }
        let ripple = Ripple::new(&self.id, &pressed, fg, cx).disabled(self.disabled);
        el.with_spring(
            SharedString::from(format!("{}-shape", self.id)),
            SpringAnimation::new(motion::SPATIAL_FAST).to(px(radius)),
            move |d, r: Pixels| {
                let r = r.clamp(px(0.), px(box_size / 2.0));
                d.rounded(r).ripple(ripple.radius(r))
            },
        )
    }
}
