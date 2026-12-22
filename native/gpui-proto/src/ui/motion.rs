//! M3 Expressive motion for things that come and go, and for text that changes: a fade with a short move, on
//! the motion scheme's springs (spatial for the move, which may overshoot a little; the fade is clamped). GPUI
//! skips springs when the system asks for less motion.
//!
//! Leaving needs the owner: it keeps drawing the element with `shown == false` for `EXIT`, then drops it.

use std::time::Duration;

use gpui::{
    AnimationExt as _, AnimationPhase, ElementId, IntoElement, SharedString, SpringAnimation, SpringConfig, Styled, px,
};

use crate::theme::motion;

/// how long an element is kept after it is told to go (its spring has settled by then)
pub const EXIT: Duration = Duration::from_millis(220);

/// Where an element comes in from (and goes back to).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum From {
    /// in place
    Fade,
    /// from a little below (dialogs, snackbars, content)
    Below(f32),
    /// from a little above (menus: they unfold downwards)
    Above(f32),
    /// from the right, by this much (a side sheet: its width)
    Right(f32),
}

impl From {
    /// the offset (x, y) at phase `p` (0 = away, 1 = in place)
    pub fn offset(self, p: f32) -> (f32, f32) {
        let away = 1.0 - p;
        match self {
            From::Fade => (0.0, 0.0),
            From::Below(d) => (0.0, d * away),
            From::Above(d) => (0.0, -d * away),
            From::Right(d) => (d * away, 0.0),
        }
    }
}

/// The springs for coming in and for going: going is quicker (M3: exits are shorter than entrances).
fn spring(shown: bool, how: From) -> SpringConfig {
    match (shown, how) {
        (true, From::Right(_)) => motion::SPATIAL_DEFAULT,
        (true, _) => motion::SPATIAL_FAST,
        // (about 125 ms: shorter than coming in, long enough to be seen going)
        (false, _) => motion::EFFECTS_DEFAULT,
    }
}

/// `el` coming in (first drawn: from away) or going (`shown == false`), keyed by `id`. `el` is moved relative to
/// where it is laid out (so do not give it a position of its own).
pub fn appear<E: Styled + IntoElement + 'static>(
    el: E,
    id: impl Into<ElementId>,
    shown: bool,
    how: From,
) -> impl IntoElement {
    el.relative().with_spring(
        id,
        SpringAnimation::new(spring(shown, how))
            .to(AnimationPhase(if shown { 1.0 } else { 0.0 }))
            .from(AnimationPhase(0.0)),
        move |d, p| {
            let (x, y) = how.offset(p.0);
            d.left(px(x)).top(px(y)).opacity(p.0.clamp(0.0, 1.0))
        },
    )
}

/// A scrim fading in and out with what it is behind.
pub fn scrim<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>, shown: bool) -> impl IntoElement {
    el.with_spring(
        id,
        SpringAnimation::new(motion::EFFECTS_DEFAULT)
            .to(AnimationPhase(if shown { 1.0 } else { 0.0 }))
            .from(AnimationPhase(0.0)),
        |d, p| d.opacity(p.0.clamp(0.0, 1.0)),
    )
}

/// Text (or any small content) that rises in again each time `key` changes: a new value reads as new.
pub fn changed<E: Styled + IntoElement + 'static>(el: E, id: &str, key: &str) -> impl IntoElement {
    let k = key_of(key);
    el.relative().with_spring(
        SharedString::from(format!("{id}-{k:x}")),
        SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
        |d, p| d.top(px(6.0 * (1.0 - p.0))).opacity(p.0.clamp(0.0, 1.0)),
    )
}

/// a short stable number for `s` (FNV-1a)
fn key_of(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_go_from_away_to_in_place() {
        assert_eq!(From::Below(24.0).offset(0.0), (0.0, 24.0));
        assert_eq!(From::Above(8.0).offset(0.0), (0.0, -8.0));
        assert_eq!(From::Right(440.0).offset(0.5), (220.0, 0.0));
        for f in [From::Fade, From::Below(24.0), From::Above(8.0), From::Right(440.0)] {
            assert_eq!(f.offset(1.0), (0.0, 0.0));
        }
    }

    #[test]
    fn going_is_quicker_than_coming() {
        assert!(spring(false, From::Below(1.0)).stiffness > spring(true, From::Below(1.0)).stiffness);
        assert_ne!(key_of("84 ms"), key_of("620 ms"));
    }
}
