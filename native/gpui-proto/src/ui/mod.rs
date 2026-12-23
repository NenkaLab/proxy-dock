//! Our M3 Expressive components. Shared helpers live here: type styles, state layers, the focus ring and
//! elevation. Each component is a `RenderOnce` value built per frame; the little state some keep between frames
//! (pressed, a spring's position) is keyed by the element id.

pub mod button;
pub mod card;
pub mod checkbox;
pub mod chip;
pub mod curve;
pub mod dialog;
pub mod field;
pub mod focus;
pub mod group;
pub mod icon;
pub mod icon_button;
pub mod key_field;
pub mod list_item;
pub mod loading;
pub mod mark;
pub mod menu;
pub mod motion;
pub mod nav;
pub mod press_drag;
pub mod progress;
pub mod ripple;
pub mod scrollbar;
pub mod search_bar;
pub mod select;
pub mod slider;
pub mod snackbar;
pub mod switch;
pub mod tabs;
pub mod text_area;
pub mod text_field;
pub mod tooltip;

use gpui::{BoxShadow, Hsla, Pixels, StyleRefinement, Styled, point, px};

use crate::theme::{ColorRoles, state, tokens::TypeStyle};

pub use button::{Button, ButtonSize, ButtonStyle};
pub use card::{Card, CardStyle};
pub use checkbox::Checkbox;
pub use chip::FilterChip;
pub use group::ButtonGroup;
pub use icon::Icon;
pub use icon_button::IconButton;
pub use key_field::KeyField;
pub use list_item::{ListItem, list};
pub use loading::LoadingIndicator;
pub use progress::LinearProgress;
pub use search_bar::SearchBar;
pub use select::{Dropdown, Select};
pub use slider::Slider;
pub use switch::Switch;
pub use tabs::Tabs;
pub use text_area::TextArea;
pub use text_field::TextField;

/// Click handler type the components take.
pub type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static>;

pub trait StyledExt: Styled + Sized {
    /// Applies a step of the type scale.
    fn type_style(self, t: TypeStyle) -> Self {
        // (in rems: a window's rem follows the chosen text size, `theme::look::frame`)
        let em = |p: gpui::Pixels| gpui::rems(f32::from(p) / 16.);
        self.text_size(em(t.size)).line_height(em(t.line_height)).font_weight(t.weight)
    }

    /// A step of the type scale at `zoom`, whatever the chosen text size: on the canvas, whose blocks have the
    /// sizes the core gives them.
    fn zoomed_type(self, t: TypeStyle, zoom: f32) -> Self {
        self.text_size(t.size * zoom).line_height(t.line_height * zoom).font_weight(t.weight)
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

/// What the keyboard's focus adds to a control: the ring, and the 10% state layer of its `content` colour on its
/// container `base` (see-through: the layer alone).
pub fn focus_shown(s: StyleRefinement, c: &ColorRoles, behind: Hsla, base: Hsla, content: Hsla) -> StyleRefinement {
    let bg = if base.a == 0.0 { content.opacity(state::FOCUS) } else { layered(base, content, state::FOCUS) };
    s.bg(bg).shadow(focus_ring(c, behind))
}

/// The focus ring drawn inside the edge, for an element whose neighbours or parent leave no room around it.
pub fn focus_ring_inside(c: &ColorRoles) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: c.secondary,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(3.),
        inset: true,
    }]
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
