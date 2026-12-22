//! The M3 outlined field's frame, shared by the text field and the drop-down choice: the outline as a layer of its
//! own, under the field's content, with a gap (the notch) cut out of its top line where the label rests.
//!
//! The notch is clipped, not covered: the outline is painted in three pieces, each under a rectangular content mask
//! (left of the gap, right of it, and below the top line between), so nothing is drawn where the label is and the
//! field sits on any background without knowing its colour.
//!
//! (GPUI paints an element's own border after its children, so a label child could not cut its parent's border:
//! the outline has to be a separate layer.)

use gpui::{
    BorderStyle, Bounds, ContentMask, Hsla, IntoElement, MouseMoveEvent, Pixels, SharedString, Styled, TextRun, Window,
    canvas, div, point, prelude::*, px, quad, size,
};

use super::StyledExt;
use crate::theme::{shape, typescale};

/// the label's room on each side of its text, in the notch
pub const LABEL_PAD: f32 = 4.0;
/// where a resting label starts, from the field's left edge
pub const LABEL_LEFT: f32 = 12.0;
/// the floating label's text size
const LABEL_SIZE: f32 = 12.0;

/// The gap in the top line for a label: from the field's left edge, where the label starts, and its text; open by
/// `progress` (0: no gap, 1: the label's full width; the text field opens it as its label floats up).
#[derive(Clone, Debug)]
pub struct Notch {
    pub text: SharedString,
    pub left: Pixels,
    pub progress: f32,
}

impl Notch {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), left: px(LABEL_LEFT), progress: 1.0 }
    }

    pub fn left(mut self, left: Pixels) -> Self {
        self.left = left;
        self
    }

    pub fn progress(mut self, progress: f32) -> Self {
        self.progress = progress;
        self
    }
}

/// The gap's ends from the field's left edge (`left` + the label's padded text, `text_w` wide, opened by `p`).
pub fn gap(left: f32, text_w: f32, p: f32) -> (f32, f32) {
    (left, left + (text_w + 2.0 * LABEL_PAD) * p.clamp(0.0, 1.0))
}

/// The pieces the outline is painted in, around a gap from `x0` to `x1` in the top line (`line` thick): left of
/// it, right of it, and below the line between. They don't overlap, so a translucent outline stays even.
pub fn pieces(b: Bounds<Pixels>, x0: Pixels, x1: Pixels, line: Pixels) -> [Bounds<Pixels>; 3] {
    let (left, top, right, bottom) = (b.origin.x, b.origin.y, b.origin.x + b.size.width, b.origin.y + b.size.height);
    let (x0, x1) = ((left + x0).clamp(left, right), (left + x1).clamp(left, right));
    [
        Bounds::new(point(left, top), size(x0 - left, b.size.height)),
        Bounds::new(point(x1, top), size(right - x1, b.size.height)),
        Bounds::new(point(x0, top + line), size(x1 - x0, (bottom - top - line).max(px(0.)))),
    ]
}

/// The outline: put it as the field's first child (the field `relative`). `hover`: its colour while the pointer is
/// on the field, if it changes; `notch`: the label's gap, if there is a label on the line.
pub fn border(color: Hsla, width: Pixels, hover: Option<Hsla>, notch: Option<Notch>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let hovered = hover.is_some() && b.contains(&window.mouse_position());
            let color = if hovered { hover.unwrap_or(color) } else { color };
            let frame = quad(b, shape::EXTRA_SMALL, gpui::transparent_black(), width, color, BorderStyle::Solid);
            let cut = notch.as_ref().filter(|n| n.progress > 0.0 && !n.text.is_empty());
            match cut {
                None => window.paint_quad(frame),
                Some(n) => {
                    let w = text_width(&n.text, window);
                    let (x0, x1) = gap(f32::from(n.left), f32::from(w), n.progress);
                    for piece in pieces(b, px(x0), px(x1), width) {
                        window.with_content_mask(Some(ContentMask { bounds: piece }), |window| {
                            window.paint_quad(frame.clone())
                        });
                    }
                }
            }
            // (the hover colour follows the pointer in and out)
            if hover.is_some() {
                window.on_mouse_event(move |e: &MouseMoveEvent, _, window, _| {
                    if b.contains(&e.position) != hovered {
                        window.refresh();
                    }
                });
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The floating label's text width, in the field's font.
fn text_width(text: &SharedString, window: &mut Window) -> Pixels {
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text.clone(), px(LABEL_SIZE), &[run], None).width
}

/// The label resting on the outline (its line's middle on the outline), in the notch `border` cuts for it.
pub fn label(text: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .top(px(-8.))
        .left(px(LABEL_LEFT))
        .px(px(LABEL_PAD))
        .type_style(typescale::BODY_SMALL)
        .line_height(px(16.))
        .text_color(color)
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gap_opens_from_the_label_start_to_its_padded_width() {
        assert_eq!(gap(12.0, 40.0, 1.0), (12.0, 60.0));
        assert_eq!(gap(12.0, 40.0, 0.5), (12.0, 36.0));
        // (closed: no room; past open: as open)
        assert_eq!(gap(8.0, 40.0, 0.0), (8.0, 8.0));
        assert_eq!(gap(8.0, 40.0, 2.0), (8.0, 56.0));
    }

    #[test]
    fn the_pieces_leave_only_the_gap_in_the_top_line() {
        let b = Bounds::new(point(px(100.), px(50.)), size(px(300.), px(56.)));
        let [l, r, m] = pieces(b, px(12.), px(60.), px(1.));
        assert_eq!((l.origin.x, l.size.width, l.size.height), (px(100.), px(12.), px(56.)));
        assert_eq!((r.origin.x, r.size.width), (px(160.), px(240.)));
        assert_eq!((m.origin.x, m.origin.y, m.size.width, m.size.height), (px(112.), px(51.), px(48.), px(55.)));
        // a gap past the right edge stops there
        let [_, r, m] = pieces(b, px(280.), px(500.), px(2.));
        assert_eq!((r.size.width, m.size.width), (px(0.), px(20.)));
    }
}
