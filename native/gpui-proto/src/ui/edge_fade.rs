//! Edge protection: what scrolls fades into the colour behind it at an edge it goes on past. (GPUI clips to
//! rectangles only, so the colour is laid over the content instead of masking it.)

use gpui::{Div, Hsla, Styled, div, linear_color_stop, linear_gradient, px, relative};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Over the `side` edge of its (relative) parent: `solid` of the colour `behind`, then `fade` to nothing. It takes
/// no clicks; what is put in it does.
pub fn edge(side: Side, behind: Hsla, solid: f32, fade: f32) -> Div {
    let all = solid + fade;
    let angle = if side == Side::Left { 90. } else { 270. };
    let paint =
        linear_gradient(angle, linear_color_stop(behind, solid / all), linear_color_stop(behind.opacity(0.), 1.));
    let el = div().absolute().top_0().h(relative(1.)).w(px(all)).bg(paint);
    if side == Side::Left { el.left_0() } else { el.right_0() }
}
