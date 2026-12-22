//! The M3 Expressive field's frame, shared by the text field and the drop-down choice: a filled container with
//! large corners and no outline, its label inside at the top (over what is entered), and the focus indicator just
//! inside its edge. (m3.material.io, text-fields/specs; its corner is 16 in the text and 12 in the tokens: 16.)

use gpui::{
    AnimationExt as _, AnimationPhase, ElementId, Hsla, IntoElement, Pixels, Rems, SharedString, SpringAnimation,
    Styled, div, prelude::*, px,
};

use super::{StyledExt, focus_ring_inside, layered};
use crate::theme::{ColorRoles, motion, shape, state, typescale};

/// Its measures are in rems: they grow with the text in it.
pub const HEIGHT: Rems = Rems(56.0 / 16.0);
/// beside what is in it, and beside the text under it
pub const PAD: f32 = 16.0;
const CORNER: Pixels = shape::LARGE;
/// from the top to the label, and to what is entered under it
pub const LABEL_TOP: Rems = Rems(8.0 / 16.0);
pub const VALUE_TOP: Rems = Rems(24.0 / 16.0);
/// (without a label: in the middle)
pub const MIDDLE: Rems = Rems((HEIGHT.0 - 1.5) / 2.0);

/// What a field is like now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// it takes the keys (or its menu is open)
    pub active: bool,
    pub error: bool,
    pub disabled: bool,
}

impl Look {
    fn container(self, c: &ColorRoles) -> Hsla {
        match (self.disabled, self.error) {
            (true, _) => c.on_surface.opacity(0.04),
            (_, true) => c.error_container,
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
            .h(HEIGHT)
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

/// The label: in the middle while the field is empty and rests (`up` false), else at the top, over what is entered.
pub fn label(id: impl Into<ElementId>, text: impl Into<SharedString>, color: Hsla, up: bool) -> impl IntoElement {
    let spring = SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if up { 1.0 } else { 0.0 }));
    div().absolute().left(px(PAD)).right(px(PAD)).truncate().text_color(color).child(text.into()).with_spring(
        id,
        spring,
        |d, p| {
            let t = p.0;
            let between = |a: f32, b: f32| Rems(a + (b - a) * t);
            d.top(between(MIDDLE.0, LABEL_TOP.0)).text_size(between(1.0, 0.75)).line_height(between(1.5, 1.0))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::color::{SchemeVariant, contrast_ratio, roles};

    #[test]
    fn what_is_in_a_field_reads_on_it() {
        for seed in [0x6750A4, 0xE81123, 0x0078D4, 0x107C10, 0xFFB900] {
            for dark in [false, true] {
                let c = roles(seed, SchemeVariant::TonalSpot, dark, 0.0);
                for error in [false, true] {
                    let look = Look { error, ..Look::default() };
                    for fg in [look.label(&c), look.value(&c)] {
                        let r = contrast_ratio(fg, look.container(&c));
                        assert!(r >= 4.5, "{seed:06x} dark={dark} error={error}: {r}");
                    }
                }
            }
        }
    }
}
