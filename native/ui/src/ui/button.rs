//! M3 Expressive common button: five sizes, round or square, toggle (selected) buttons, and the shape morph on
//! press (the corners spring tighter while pressed and back on release).

use gpui::{
    AnimationExt as _, App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, SpringAnimation, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px,
};

use super::{
    ClickHandler, Icon, IconButton, StyledExt, elevation, focus_shown,
    icon_button::IconButtonStyle,
    ripple::{self, Ripple, RippleExt},
};
use crate::theme::{ColorRoles, Theme, motion, state, tokens::TypeStyle, typescale};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
    Filled,
    Tonal,
    Elevated,
    Outlined,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonSize {
    ExtraSmall,
    Small,
    Medium,
    Large,
    ExtraLarge,
}

struct Metrics {
    height: f32,
    pad: f32,
    icon: f32,
    gap: f32,
    text: TypeStyle,
    square: f32,
    pressed: f32,
    /// an outlined one's outline
    line: f32,
}

impl ButtonSize {
    fn metrics(self) -> Metrics {
        use typescale::*;
        match self {
            Self::ExtraSmall => Metrics {
                height: 32.,
                pad: 12.,
                icon: 20.,
                gap: 4.,
                text: LABEL_LARGE,
                square: 12.,
                pressed: 8.,
                line: 1.,
            },
            Self::Small => Metrics {
                height: 40.,
                pad: 16.,
                icon: 20.,
                gap: 8.,
                text: LABEL_LARGE,
                square: 12.,
                pressed: 8.,
                line: 1.,
            },
            Self::Medium => Metrics {
                height: 56.,
                pad: 24.,
                icon: 24.,
                gap: 8.,
                text: TITLE_MEDIUM,
                square: 16.,
                pressed: 12.,
                line: 1.,
            },
            Self::Large => Metrics {
                height: 96.,
                pad: 48.,
                icon: 32.,
                gap: 12.,
                text: HEADLINE_SMALL,
                square: 28.,
                pressed: 16.,
                line: 2.,
            },
            Self::ExtraLarge => Metrics {
                height: 136.,
                pad: 64.,
                icon: 40.,
                gap: 16.,
                text: HEADLINE_LARGE,
                square: 28.,
                pressed: 16.,
                line: 3.,
            },
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: SharedString,
    label: SharedString,
    icon: Option<&'static str>,
    style: ButtonStyle,
    size: ButtonSize,
    square: bool,
    selected: Option<bool>,
    disabled: bool,
    icon_only: bool,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            style: ButtonStyle::Filled,
            size: ButtonSize::Small,
            square: false,
            selected: None,
            disabled: false,
            icon_only: false,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }
    pub fn square(mut self, square: bool) -> Self {
        self.square = square;
        self
    }
    /// Makes it a toggle button: selected ones turn square (round ones) or round (square ones) and filled.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Shows only the icon (the label stays as the accessible name), for narrow layouts.
    pub fn icon_only(mut self, icon_only: bool) -> Self {
        self.icon_only = icon_only;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Its label, and how much it is wide around that (in the label's own type style).
    pub(super) fn label_room(&self) -> (SharedString, Pixels) {
        let m = self.size.metrics();
        (self.label.clone(), px(2. * m.pad + if self.icon.is_some() { m.icon + m.gap } else { 0. }))
    }
    pub(super) fn has_icon(&self) -> bool {
        self.icon.is_some()
    }
    /// Without a container or an outline.
    pub(super) fn is_text(&self) -> bool {
        self.style == ButtonStyle::Text
    }
    /// The same as an icon button, with the label as its tooltip and accessible name. (It has an icon.)
    pub(super) fn into_icon_button(self) -> IconButton {
        let style = match self.style {
            ButtonStyle::Filled => IconButtonStyle::Filled,
            ButtonStyle::Tonal | ButtonStyle::Elevated => IconButtonStyle::Tonal,
            ButtonStyle::Outlined => IconButtonStyle::Outlined,
            ButtonStyle::Text => IconButtonStyle::Standard,
        };
        let mut b = IconButton::new(self.id, self.icon.unwrap_or("more_vert"), self.label)
            .style(style)
            .size(self.size)
            .disabled(self.disabled);
        if let Some(s) = self.selected {
            b = b.selected(s);
        }
        match self.on_click {
            Some(f) => b.on_click(f),
            None => b,
        }
    }
}

/// (container, content, border) of a style, given the toggle state.
fn colors(c: &ColorRoles, style: ButtonStyle, selected: Option<bool>) -> (Option<Hsla>, Hsla, Option<Hsla>) {
    let off = selected == Some(false);
    match style {
        ButtonStyle::Filled if off => (Some(c.surface_container), c.on_surface_variant, None),
        ButtonStyle::Filled => (Some(c.primary), c.on_primary, None),
        ButtonStyle::Tonal if selected == Some(true) => (Some(c.secondary), c.on_secondary, None),
        ButtonStyle::Tonal => (Some(c.secondary_container), c.on_secondary_container, None),
        ButtonStyle::Elevated if selected == Some(true) => (Some(c.primary), c.on_primary, None),
        ButtonStyle::Elevated => (Some(c.surface_container_low), c.primary, None),
        ButtonStyle::Outlined if selected == Some(true) => (Some(c.inverse_surface), c.inverse_on_surface, None),
        ButtonStyle::Outlined => (None, c.on_surface_variant, Some(c.outline_variant)),
        ButtonStyle::Text => (None, c.primary, None),
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let m = self.size.metrics();
        let pressed = ripple::state(&self.id, window, cx);
        let is_pressed = pressed.read(cx).held && !self.disabled;

        let (mut bg, mut fg, border) = colors(&c, self.style, self.selected);
        if self.disabled {
            bg = bg.map(|_| c.on_surface.opacity(state::DISABLED_CONTAINER));
            fg = c.on_surface.opacity(state::DISABLED_CONTENT);
        }

        // (hovering lifts it a level)
        let lifted = pressed.read(cx).hovered && !is_pressed;
        let level = match self.style {
            _ if self.disabled => 0,
            ButtonStyle::Elevated => 1 + lifted as u8,
            ButtonStyle::Filled | ButtonStyle::Tonal => lifted as u8,
            _ => 0,
        };

        // shape: round = half the height; a toggle swaps round ↔ square when selected
        let round = m.height / 2.0;
        let square = if self.selected == Some(true) { !self.square } else { self.square };
        let radius = if is_pressed {
            m.pressed
        } else if square {
            m.square
        } else {
            round
        };

        // (a state change fades its colours; see `motion::color`)
        // (no container fades to and from nothing of the colour it gets)
        let bg = super::motion::color(&format!("{}-bg", self.id), bg.unwrap_or(fg.opacity(0.0)), window, cx);
        let fg = super::motion::color(&format!("{}-fg", self.id), fg, window, cx);
        let id: ElementId = self.id.clone().into();
        let icon_only = self.icon_only && self.icon.is_some();
        let behind = c.surface;
        let chosen = self.selected == Some(true);
        let icon = |i| Icon::new(i).size(px(m.icon)).color(fg).filled(&self.id, chosen);
        let mut el = div()
            .id(id)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .relative()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(m.gap))
            .min_h(px(m.height))
            .when(icon_only, |d| d.w(px(m.height)))
            .when(!icon_only, |d| d.px(px(m.pad)))
            .text_color(fg)
            .type_style(m.text)
            .bg(bg)
            .when_some(border, |d, b| d.border(px(m.line)).border_color(b))
            .when(level > 0, |d| d.shadow(elevation(&c, level)))
            .when_some(self.selected, |d, s| d.aria_toggled(if s { Toggled::True } else { Toggled::False }))
            // an icon alone; or one that grows in beside the label (and the label rises in when it changes)
            .when(icon_only, |d| d.children(self.icon.map(&icon)))
            .when(!icon_only, |d| {
                d.child(super::motion::reveal(
                    div().children(self.icon.map(&icon)),
                    SharedString::from(format!("{}-icon", self.id)),
                    self.icon.is_some(),
                    px(m.icon),
                    Some(px(m.gap)),
                ))
                .child(super::motion::changed(
                    div().whitespace_nowrap().figures().child(self.label.clone()),
                    &format!("{}-label", self.id),
                    &super::motion::words(&self.label),
                ))
            });

        if self.disabled {
            el = el.aria_description(routedock_core::i18n::tr("unavailable"));
        } else {
            el = ripple::track(el, pressed.clone())
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus_visible(move |s| focus_shown(s, &c, behind, bg, fg));
            if let Some(f) = self.on_click {
                el = el.on_click(f);
            }
        }

        let ripple = Ripple::new(&self.id, &pressed, fg, cx).disabled(self.disabled);
        el.with_spring(
            SharedString::from(format!("{}-shape", self.id)),
            SpringAnimation::new(motion::SPATIAL_FAST).to(px(radius)),
            move |d, r: Pixels| {
                let r = r.clamp(px(0.), px(round));
                d.rounded(r).ripple(ripple.radius(r))
            },
        )
    }
}
