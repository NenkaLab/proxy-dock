//! The M3 Expressive field's frame, shared by the text field and the drop-down choice: a filled container with
//! large corners and no outline, its label inside at the top (over what is entered), and the focus indicator just
//! inside its edge. (m3.material.io, text-fields/specs; its corner is 16 in the text and 12 in the tokens: 16.)

use gpui::{
    AnimationExt as _, AnimationPhase, ElementId, Hsla, IntoElement, Pixels, Rems, SharedString, SpringAnimation,
    Styled, div, prelude::*, px,
};

use super::{IconButton, StyledExt, focus_ring_inside, layered};
use crate::theme::{ColorRoles, motion, shape, state, typescale};

/// How high it is without high letters, as M3 gives it.
pub const HEIGHT: Rems = Rems(56.0 / 16.0);
/// above the label, and under what is entered
const EDGE: f32 = 8.0;
/// beside what is in it, and beside the text under it
pub const PAD: f32 = 16.0;
const CORNER: Pixels = shape::LARGE;
/// from the field's end to what is entered when a button is there: its icon (24) with `PAD` on both sides
pub const PAST_BUTTON: f32 = PAD + 24.0 + PAD;

// Its measures are in rems: they grow with the text in it, and with how high the language's lines are.
const fn rems(px: f32) -> Rems {
    Rems(px / 16.0)
}
fn label_line() -> f32 {
    typescale::BODY_SMALL.line().into()
}
fn value_line() -> f32 {
    typescale::BODY_LARGE.line().into()
}
/// How high the field is: the label's line over the value's.
pub fn height() -> Rems {
    rems(EDGE + label_line() + value_line() + EDGE)
}
/// from the top to what is entered under the label
pub fn value_top() -> Rems {
    rems(EDGE + label_line())
}
/// (without a label: in the middle)
pub fn middle() -> Rems {
    rems(EDGE + label_line() / 2.0)
}
/// over what is centred in the field, for it to be under the label
pub fn under_label() -> Rems {
    rems(label_line())
}

/// What a field is like now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// it takes the keys (or its menu is open)
    pub active: bool,
    pub error: bool,
    pub disabled: bool,
    /// it is on a list row, which has the container a field has elsewhere
    pub in_row: bool,
}

impl Look {
    pub fn container(self, c: &ColorRoles) -> Hsla {
        match (self.disabled, self.error) {
            (true, _) => c.on_surface.opacity(0.04),
            (_, true) => c.error_container,
            _ if self.in_row => c.surface_container_highest,
            _ => c.surface_container,
        }
    }

    /// what is entered
    pub fn value(self, c: &ColorRoles) -> Hsla {
        match (self.disabled, self.error) {
            (true, _) => c.on_surface.opacity(state::DISABLED_CONTENT),
            (_, true) => c.on_error_container,
            _ => c.on_surface,
        }
    }

    /// the label and the icon in the field (the tokens say `error` for a wrong one, which is too weak on
    /// error-container for small text)
    pub fn label(self, c: &ColorRoles) -> Hsla {
        match (self.disabled, self.error) {
            (true, _) => c.on_surface.opacity(state::DISABLED_CONTENT),
            (_, true) => c.on_error_container,
            _ => c.on_surface_variant,
        }
    }

    /// the text under the field
    pub fn supporting(self, c: &ColorRoles) -> Hsla {
        if self.error && !self.disabled { c.error } else { self.label(c) }
    }
}

/// `.field(..)` on a field's box: its size, container, hover layer and focus indicator.
pub trait FieldExt: Styled + InteractiveElement + FluentBuilder + Sized {
    fn field(self, look: Look, c: &ColorRoles) -> Self {
        let bg = look.container(c);
        let over = layered(bg, c.on_surface, state::HOVER);
        self.relative()
            .w_full()
            .h(height())
            .px(px(PAD))
            .rounded(CORNER)
            .bg(bg)
            .text_color(look.value(c))
            .type_style(typescale::BODY_LARGE)
            .when(!look.disabled && !look.active, |d| d.hover(move |s| s.bg(over)))
            .when(look.active, |d| d.shadow(focus_ring_inside(c)))
    }
}

impl<E: Styled + InteractiveElement + FluentBuilder> FieldExt for E {}

/// An icon button over the field's end (a sibling of the field's box, both in something `relative`). A press on it is
/// not one on the field, and leaves the keyboard focus where it is.
pub fn end_button(button: IconButton, look: Look, c: &ColorRoles) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        // (the button reaches 8 past its icon on each side)
        .right(px(PAD - 8.0))
        .h(height())
        .flex()
        .items_center()
        .block_mouse_except_scroll()
        .capture_any_mouse_down(|_, window, _| window.prevent_default())
        .child(button.on(look.container(c), look.label(c)))
}

/// The label: in the middle while the field is empty and rests (`up` false), else at the top, over what is entered.
pub fn label(id: impl Into<ElementId>, text: impl Into<SharedString>, color: Hsla, up: bool) -> impl IntoElement {
    let spring = SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if up { 1.0 } else { 0.0 }));
    div().absolute().left(px(PAD)).right(px(PAD)).truncate().text_color(color).child(text.into()).with_spring(
        id,
        spring,
        |d, p| {
            let t = p.0;
            let between = |a: f32, b: f32| Rems(a + (b - a) * t);
            d.top(between(middle().0, rems(EDGE).0))
                .text_size(between(1.0, 0.75))
                .line_height(between(rems(value_line()).0, rems(label_line()).0))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::{SchemeVariant, contrast_ratio, roles};

    #[test]
    fn it_is_as_high_as_its_lines_need() {
        for (code, high, top) in [("de", 56., 24.), ("ko", 61., 26.), ("en", 56., 24.)] {
            crate::theme::tokens::lines_for(code);
            assert_eq!((height(), value_top()), (rems(high), rems(top)), "{code}");
            // (at rest the label is where the value would be alone: in the middle)
            assert_eq!(middle().0 * 2. + value_line() / 16., height().0);
        }
    }

    #[test]
    fn what_is_in_a_field_reads_on_it() {
        for seed in [0x6750A4, 0xE81123, 0x0078D4, 0x107C10, 0xFFB900] {
            for dark in [false, true] {
                let c = roles(seed, SchemeVariant::TonalSpot, dark, 0.0);
                for (error, in_row) in [(false, false), (true, false), (false, true)] {
                    let look = Look { error, in_row, ..Look::default() };
                    for fg in [look.label(&c), look.value(&c)] {
                        let r = contrast_ratio(fg, look.container(&c));
                        assert!(r >= 4.5, "{seed:06x} dark={dark} error={error}: {r}");
                    }
                }
            }
        }
    }
}
