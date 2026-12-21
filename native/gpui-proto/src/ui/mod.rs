//! Our M3 Expressive components. Shared helpers live here: type styles, state layers, the focus ring and
//! elevation. Each component is a `RenderOnce` value built per frame; the little state some keep between frames
//! (pressed, a spring's position) is keyed by the element id.

pub mod button;
pub mod card;
pub mod chip;
pub mod group;
pub mod icon;
pub mod icon_button;
pub mod list_item;
pub mod nav;
pub mod progress;
pub mod switch;
pub mod text_field;
pub mod tooltip;

use gpui::{
    App, BoxShadow, Entity, Hsla, InteractiveElement, MouseButton, Pixels, SharedString, Styled, Window, point, px,
};

use crate::theme::{ColorRoles, state, tokens::TypeStyle};

pub use button::{Button, ButtonSize, ButtonStyle};
pub use card::{Card, CardStyle};
pub use chip::FilterChip;
pub use group::ButtonGroup;
pub use icon::Icon;
pub use icon_button::IconButton;
pub use list_item::ListItem;
pub use progress::LinearProgress;
pub use switch::Switch;
pub use text_field::TextField;

/// Click handler type the components take.
pub type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static>;

pub trait StyledExt: Styled + Sized {
    /// Applies a step of the type scale.
    fn type_style(self, t: TypeStyle) -> Self {
        self.text_size(t.size).line_height(t.line_height).font_weight(t.weight)
    }
}

impl<T: Styled> StyledExt for T {}

/// `base` with a state layer of `content` at `opacity` over it (hover 8%, pressed 10%).
pub fn layered(base: Hsla, content: Hsla, opacity: f32) -> Hsla {
    base.blend(content.opacity(opacity))
}

/// Hover and pressed colours of a container whose content is `content`.
pub fn state_colors(base: Hsla, content: Hsla) -> (Hsla, Hsla) {
    (layered(base, content, state::HOVER), layered(base, content, state::PRESSED))
}

/// The M3 focus indicator: 3px secondary ring, 2px outside the control. Drawn as shadows so it neither takes
/// layout space nor gets clipped by the control's own rounding.
pub fn focus_ring(c: &ColorRoles, behind: Hsla) -> Vec<BoxShadow> {
    let ring = |color, spread: f32| BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: false,
    };
    vec![ring(c.secondary, 5.0), ring(behind, 2.0)]
}

/// M3 elevation levels 0–3 as key + ambient shadows.
pub fn elevation(c: &ColorRoles, level: u8) -> Vec<BoxShadow> {
    let (y, blur, a) = match level {
        0 => return Vec::new(),
        1 => (1.0, 3.0, 0.15),
        2 => (2.0, 6.0, 0.15),
        _ => (4.0, 8.0, 0.15),
    };
    let s = |y: f32, blur: f32, alpha: f32, spread: f32| BoxShadow {
        color: c.shadow.opacity(alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    };
    vec![s(y / 2.0, blur / 2.0, 0.3, 0.0), s(y, blur, a, 1.0)]
}

/// Linear interpolation of pixel values (springs drive a 0…1 phase).
pub fn lerp_px(a: Pixels, b: Pixels, t: f32) -> Pixels {
    a + (b - a) * t
}

/// Whether the control `id` is held down, kept between frames (for press morphs).
pub fn press_state(id: &SharedString, window: &mut Window, cx: &mut App) -> Entity<bool> {
    window.use_keyed_state(SharedString::from(format!("{id}-press")), cx, |_, _| false)
}

/// Sets `state` while the left button is held on `el`.
pub fn track_press<E: InteractiveElement>(el: E, state: Entity<bool>) -> E {
    fn set(state: &Entity<bool>, v: bool, cx: &mut App) {
        state.update(cx, |p, cx| {
            if *p != v {
                *p = v;
                cx.notify();
            }
        });
    }
    let (a, b, c) = (state.clone(), state.clone(), state);
    el.on_mouse_down(MouseButton::Left, move |_, _, cx| set(&a, true, cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| set(&b, false, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| set(&c, false, cx))
}
