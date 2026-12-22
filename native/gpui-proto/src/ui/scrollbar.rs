//! The mark beside something that scrolls: how much of it shows and where (drawn only while there is more than
//! fits). It only shows: the wheel and the keys scroll.

use gpui::{Bounds, IntoElement, ScrollHandle, Styled, canvas, fill, point, px, size};

use crate::theme::ColorRoles;

const WIDTH: f32 = 3.0;
const SHORTEST: f32 = 24.0;

/// Where the thumb is on a track `track` long: (its start, its length), for `view` showing of `view + hidden`,
/// `at` scrolled past. None: it all fits.
pub fn thumb(track: f32, view: f32, hidden: f32, at: f32) -> Option<(f32, f32)> {
    if hidden < 1.0 || view <= 0.0 || track <= SHORTEST {
        return None;
    }
    let len = (track * view / (view + hidden)).max(SHORTEST);
    Some(((track - len) * (at / hidden).clamp(0.0, 1.0), len))
}

/// Along the right edge of the (relative) parent of the element `handle` tracks, `inset` short of its ends (its
/// corners).
pub fn scrollbar(c: &ColorRoles, handle: &ScrollHandle, inset: f32) -> impl IntoElement {
    let (color, handle) = (c.outline, handle.clone());
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let view = f32::from(handle.bounds().size.height);
            let (hidden, at) = (f32::from(handle.max_offset().y), -f32::from(handle.offset().y));
            if let Some((start, len)) = thumb(f32::from(b.size.height), view, hidden, at) {
                let at = Bounds::new(b.origin + point(px(0.), px(start)), size(b.size.width, px(len)));
                window.paint_quad(fill(at, color).corner_radii(px(WIDTH / 2.)));
            }
        },
    )
    .absolute()
    .right(px(0.5))
    .top(px(inset))
    .bottom(px(inset))
    .w(px(WIDTH))
}

#[cfg(test)]
mod tests {
    use super::thumb;

    #[test]
    fn the_thumb_shows_how_much_and_where() {
        assert_eq!(thumb(100.0, 100.0, 0.0, 0.0), None);
        assert_eq!(thumb(100.0, 100.0, 100.0, 0.0), Some((0.0, 50.0)));
        assert_eq!(thumb(100.0, 100.0, 100.0, 100.0), Some((50.0, 50.0)));
        // (never too short to see, nor off the track)
        assert_eq!(thumb(100.0, 100.0, 9900.0, 20000.0), Some((76.0, 24.0)));
    }
}
