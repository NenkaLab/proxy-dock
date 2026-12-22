//! The M3 outlined field's frame, shared by the text field and the drop-down choice: the outline as a layer of its
//! own, under the field's content, and the label resting on the outline and cutting it.
//!
//! (GPUI paints an element's own border after its children, so a label child could not cut its parent's border:
//! the outline has to be a separate layer painted before the label.)

use gpui::{Div, Hsla, Pixels, SharedString, Styled, div, prelude::*, px};

use super::StyledExt;
use crate::theme::{shape, typescale};

/// The outline: put it as the field's first child (the field `relative`). `group`: a hover group whose hover
/// takes `hover` (the field's name for it), if any.
pub fn border(color: Hsla, width: Pixels, hover: Option<(SharedString, Hsla)>) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(shape::EXTRA_SMALL)
        .border(width)
        .border_color(color)
        .when_some(hover, |d, (group, c)| d.group_hover(group, move |s| s.border_color(c)))
}

/// The label resting on the outline (its line's middle on the outline), on `behind` to cut it.
pub fn label(text: impl Into<SharedString>, color: Hsla, behind: Hsla) -> Div {
    div()
        .absolute()
        .top(px(-8.))
        .left(px(12.))
        .px(px(4.))
        .bg(behind)
        .type_style(typescale::BODY_SMALL)
        .line_height(px(16.))
        .text_color(color)
        .child(text.into())
}
