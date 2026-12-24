//! M3 Expressive motion for things that come and go, and for text that changes: a fade with a short move, on
//! the motion scheme's springs (spatial for the move, which may overshoot a little; the fade is clamped). GPUI
//! skips springs when the system asks for less motion.
//!
//! Leaving needs the owner: it keeps drawing the element with `shown == false` for `EXIT`, then drops it.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnimationPhase, App, ElementId, Hsla, IntoElement, ParentElement, Pixels,
    SharedString, SpringAnimation, SpringConfig, Styled, Window, canvas, div, px,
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
    /// from the left, by this much (a modal rail: its width)
    Left(f32),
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
            // (its spring overshoots: a sheet does not come off the edge it is on)
            From::Right(d) => (d * away.max(0.0), 0.0),
            From::Left(d) => (-d * away.max(0.0), 0.0),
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

/// `el` at `opacity`, fading there when it changes (at once when first drawn).
pub fn dim<E: Styled + IntoElement + 'static>(el: E, id: impl Into<ElementId>, opacity: f32) -> impl IntoElement {
    el.with_spring(
        id,
        SpringAnimation::new(motion::EFFECTS_FAST).to(AnimationPhase(opacity)).from(AnimationPhase(opacity)),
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

/// `text` without its numbers, as the key for `changed`: one that counts (seconds left) does not rise in again with
/// each of them.
pub fn words(text: &str) -> String {
    text.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// How far to the side something refused is at `t` (0..1) of its shake: three swings that die down.
pub fn shake_offset(t: f32) -> f32 {
    SHAKE * (t * 3.0 * std::f32::consts::TAU).sin() * (1.0 - t).powi(2)
}

const SHAKE: f32 = 10.0;

/// `el` shaking sideways each time `times` grows (a refusal: a wrong password); still while it is 0. No shake when
/// the system asks for less motion.
pub fn shake<E: Styled + IntoElement + 'static>(el: E, id: &str, times: usize) -> gpui::AnyElement {
    let el = el.relative();
    if times == 0 {
        return el.into_any_element();
    }
    el.with_animation(
        SharedString::from(format!("{id}-shake-{times}")),
        Animation::new(Duration::from_millis(400)),
        |d, t| d.left(px(shake_offset(t))),
    )
    .into_any_element()
}

/// The colour to draw this frame for something whose colour changes with its state (a selected button's
/// container, a switch's track, its text): it fades from the old colour to `target` on the effects spring
/// (critically damped, stiffness 1600: about 150 ms), keyed by `id`, and redraws until it is there. A colour, so
/// it goes anywhere (`bg`, `text_color`, an icon's colour); no container is `opacity(0.0)` of the colour it
/// would have.
pub fn color(id: &str, target: Hsla, window: &mut Window, cx: &mut App) -> Hsla {
    follow(format!("{id}-color"), target, blend, window, cx)
}

/// A length to draw this frame for something whose shape changes with its state (a corner), as `color`.
pub fn length(id: &str, target: gpui::Pixels, window: &mut Window, cx: &mut App) -> gpui::Pixels {
    follow(format!("{id}-length"), target, |a, b, p| a + (b - a) * p, window, cx)
}

fn follow<T: Copy + PartialEq + 'static>(
    id: String,
    target: T,
    mix: fn(T, T, f32) -> T,
    window: &mut Window,
    cx: &mut App,
) -> T {
    let state =
        window.use_keyed_state(SharedString::from(id), cx, |_, _| Following { from: target, to: target, since: None });
    let reduce = cx.reduce_motion();
    let now = std::time::Instant::now();
    let (from, to, since) = state.update(cx, |s, _| {
        if s.to != target {
            // (from where it is now, if it was still going)
            let at = s.since.map_or(1.0, |t| settle(now.duration_since(t).as_secs_f32()));
            *s = Following { from: mix(s.from, s.to, at), to: target, since: Some(now) };
        }
        (s.from, s.to, s.since)
    });
    let Some(since) = since.filter(|_| !reduce) else { return to };
    let p = settle(now.duration_since(since).as_secs_f32());
    if p < 1.0 {
        window.request_animation_frame();
        mix(from, to, p)
    } else {
        state.update(cx, |s, _| s.since = None);
        to
    }
}

struct Following<T> {
    from: T,
    to: T,
    /// when it began changing (None: it is there)
    since: Option<std::time::Instant>,
}

/// How far a critically damped spring (ω = √1600 = 40/s, the effects springs' default) has got after `t` s:
/// 1 − (1 + ωt)·e^(−ωt), called there once it is within a thousandth.
pub fn settle(t: f32) -> f32 {
    let wt = 40.0 * t.max(0.0);
    let p = 1.0 - (1.0 + wt) * (-wt).exp();
    if p > 0.999 { 1.0 } else { p }
}

/// `from` → `to` at `p` (clamped), mixed as light (RGB): by hue and saturation, a dark grey on its way to a pale pink
/// would pass a vivid red. A see-through end takes the other's colour, so a fade from nothing only fades.
pub fn blend(from: Hsla, to: Hsla, p: f32) -> Hsla {
    let p = p.clamp(0.0, 1.0);
    if p == 0.0 || p == 1.0 {
        return if p == 0.0 { from } else { to };
    }
    let a = from.a + (to.a - from.a) * p;
    match (from.a == 0.0, to.a == 0.0) {
        (true, _) => return Hsla { a, ..to },
        (_, true) => return Hsla { a, ..from },
        _ => {}
    }
    let (f, t) = (gpui::Rgba::from(from), gpui::Rgba::from(to));
    let mix = |f: f32, t: f32| f + (t - f) * p;
    gpui::Rgba { r: mix(f.r, t.r), g: mix(f.g, t.g), b: mix(f.b, t.b), a }.into()
}

/// The width of a slot that grows in (`p` 1) or shrinks away (`p` 0), and the margin after it that cancels the
/// parent's `gap` as it goes (so a gone slot takes no room at all); the spring may overshoot, not below nothing.
pub fn reveal_size(width: f32, gap: Option<f32>, p: f32) -> (f32, f32) {
    let p = p.max(0.0);
    (width * p, gap.map_or(0.0, |g| -g * (1.0 - p.min(1.0))))
}

/// Something that comes and goes inside a control (a chip's check, a button's icon): its slot grows to `width`
/// and its content fades in, or the slot shrinks away, so what is beside it moves over smoothly. Keep it drawn
/// either way (`present` says which): a gone slot takes no room. `gap`: the parent's flex gap, cancelled as the
/// slot goes (leave it `None` when the gap should stay, as when the control's padding makes up for it).
pub fn reveal(
    content: impl IntoElement,
    id: impl Into<ElementId>,
    present: bool,
    width: Pixels,
    gap: Option<Pixels>,
) -> impl IntoElement {
    let (w, g) = (f32::from(width), gap.map(f32::from));
    div().flex_none().flex().items_center().justify_center().overflow_hidden().child(content).with_spring(
        id,
        SpringAnimation::new(motion::SPATIAL_FAST).to(AnimationPhase(if present { 1.0 } else { 0.0 })),
        move |d, p| {
            let (width, margin) = reveal_size(w, g, p.0);
            d.w(px(width)).mr(px(margin)).opacity(p.0.clamp(0.0, 1.0))
        },
    )
}

/// a short stable number for `s` (FNV-1a)
fn key_of(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// Room kept around an unfolding surface so its shadow is not cut off while it opens.
const SHADOW_ROOM: f32 = 12.0;

/// How much of a surface `height` high an unfold shows at phase `p` (0 shut, 1 open; a spring's overshoot
/// opens no further), with the shadow's room above and below; None while it has not been measured yet.
pub fn unfold_height(height: Option<f32>, p: f32) -> Option<f32> {
    height.map(|h| h * p.clamp(0.0, 1.0) + 2.0 * SHADOW_ROOM)
}

/// A surface that opens downwards from its top edge and fades in (M3 Expressive's menu: it unfolds from where it
/// was opened), or folds back up and fades as it goes (`shown == false`). Its height is measured as it is drawn,
/// so it opens at the same pace whatever its size. Keyed by `id` (one per surface: a new key opens anew).
pub fn unfold<E: Styled + ParentElement + IntoElement + 'static>(
    el: E,
    id: impl Into<SharedString>,
    shown: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let id: SharedString = id.into();
    let measured = window.use_keyed_state(SharedString::from(format!("{id}-height")), cx, |_, _| None::<f32>);
    let height = *measured.read(cx);
    let el = el.relative().child(
        canvas(
            move |b, _, cx| {
                let h = f32::from(b.size.height);
                measured.update(cx, |m, cx| {
                    if *m != Some(h) {
                        *m = Some(h);
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    );
    let room = px(SHADOW_ROOM);
    div().m(-room).p(room).overflow_hidden().child(el).with_spring(
        ElementId::Name(id),
        SpringAnimation::new(spring(shown, From::Above(0.0)))
            .to(AnimationPhase(if shown { 1.0 } else { 0.0 }))
            .from(AnimationPhase(0.0)),
        move |d, p| {
            let d = d.opacity(p.0.clamp(0.0, 1.0));
            match unfold_height(height, p.0) {
                Some(h) => d.max_h(px(h)),
                None => d,
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_is_the_same_text() {
        assert_eq!(words("Test again (10s)"), words("Test again (9s)"));
        assert_ne!(words("Test again (1s)"), words("Test again"));
    }

    #[test]
    fn an_unfold_opens_with_its_shadow_room_and_no_further() {
        assert_eq!(unfold_height(None, 0.5), None);
        assert_eq!(unfold_height(Some(200.0), 0.0), Some(2.0 * SHADOW_ROOM));
        assert_eq!(unfold_height(Some(200.0), 0.5), Some(100.0 + 2.0 * SHADOW_ROOM));
        assert_eq!(unfold_height(Some(200.0), 1.08), Some(200.0 + 2.0 * SHADOW_ROOM));
    }

    #[test]
    fn offsets_go_from_away_to_in_place() {
        assert_eq!(From::Below(24.0).offset(0.0), (0.0, 24.0));
        assert_eq!(From::Above(8.0).offset(0.0), (0.0, -8.0));
        assert_eq!(From::Right(440.0).offset(0.5), (220.0, 0.0));
        assert_eq!(From::Right(440.0).offset(1.02), (0.0, 0.0));
        for f in [From::Fade, From::Below(24.0), From::Above(8.0), From::Right(440.0)] {
            assert_eq!(f.offset(1.0), (0.0, 0.0));
        }
    }

    #[test]
    fn going_is_quicker_than_coming() {
        assert!(spring(false, From::Below(1.0)).stiffness > spring(true, From::Below(1.0)).stiffness);
        assert_ne!(key_of("84 ms"), key_of("620 ms"));
    }

    #[test]
    fn a_shake_ends_where_it_began() {
        assert_eq!((shake_offset(0.0), shake_offset(1.0)), (0.0, 0.0));
        let most = |r: std::ops::Range<i32>| r.map(|i| shake_offset(i as f32 / 100.0).abs()).fold(0.0, f32::max);
        assert!(most(0..33) > 5.0 && most(66..100) < 2.0);
    }

    #[test]
    fn a_gone_slot_takes_no_room() {
        assert_eq!(reveal_size(18.0, Some(8.0), 0.0), (0.0, -8.0));
        assert_eq!(reveal_size(18.0, Some(8.0), 1.0), (18.0, 0.0));
        assert_eq!(reveal_size(18.0, None, 0.5), (9.0, 0.0));
        // (an overshoot grows it a little, never past nothing)
        assert_eq!(reveal_size(18.0, Some(8.0), -0.1), (0.0, -8.0));
    }

    #[test]
    fn a_fade_from_nothing_keeps_the_hue() {
        let red = Hsla { h: 0.0, s: 1.0, l: 0.5, a: 1.0 };
        let nothing = Hsla { h: 0.6, s: 0.0, l: 0.0, a: 0.0 };
        let half = blend(nothing, red, 0.5);
        assert_eq!((half.h, half.s, half.a), (0.0, 1.0, 0.5));
        assert_eq!((blend(red, nothing, 0.5).h, blend(red, nothing, 1.0).a), (0.0, 0.0));
    }

    #[test]
    fn a_fade_does_not_pass_a_stronger_colour() {
        // (the button group's: the dark theme's surface-container and primary)
        let (dark, pink) = (Hsla::from(gpui::rgb(0x231919)), Hsla::from(gpui::rgb(0xffb3b4)));
        let half = gpui::Rgba::from(blend(dark, pink, 0.5));
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(near(half.r, 145.0 / 255.0) && near(half.g, 102.0 / 255.0) && near(half.b, 102.5 / 255.0), "{half:?}");
    }

    #[test]
    fn a_colour_settles_in_about_150_ms() {
        assert_eq!(settle(0.0), 0.0);
        assert!((0.5..0.7).contains(&settle(0.05)));
        assert!(settle(0.12) > 0.95 && settle(0.12) < 1.0);
        assert_eq!(settle(0.3), 1.0);
    }
}
