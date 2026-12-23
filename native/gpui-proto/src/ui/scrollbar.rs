//! What goes over something that scrolls, taking no room from it: its scrollbar and its edge protection.
//!
//! `scrollbar::over(id, &handle)` is put beside the scrolling element, after it in the same (positioned) parent, and
//! finds its place from the handle. The bar is a thin line until the pointer comes to it; then it widens and can be
//! dragged, and a press beside its thumb goes there. The wheel goes on to what is under it. At an edge the content
//! goes on past, it fades into the colour `behind` it.

use gpui::{
    App, Bounds, DispatchPhase, Hitbox, HitboxBehavior, Hsla, IntoElement, ListState, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderOnce, ScrollHandle, SharedString, Styled, Window,
    canvas, fill, linear_color_stop, linear_gradient, point, px, size,
};

use super::motion;
use crate::theme::Theme;

/// the bar as a line, and with the pointer on it
const THIN: f32 = 3.0;
const WIDE: f32 = 8.0;
/// from the content's edge
const GAP: f32 = 2.0;
/// where the pointer widens it
const REACH: f32 = 12.0;
const SHORTEST: f32 = 32.0;
/// how far in the edges fade
const FADE: f32 = 28.0;

/// Where the thumb is on a track `track` long: (its start, its length), for `view` showing of `view + hidden`,
/// `at` scrolled past. None: it all fits.
pub fn thumb(track: f32, view: f32, hidden: f32, at: f32) -> Option<(f32, f32)> {
    if hidden < 1.0 || view <= 0.0 || track <= SHORTEST {
        return None;
    }
    let len = (track * view / (view + hidden)).max(SHORTEST);
    Some(((track - len) * (at / hidden).clamp(0.0, 1.0), len))
}

/// How far to scroll for the thumb, `len` long, to start at `start`.
fn scrolled(track: f32, hidden: f32, start: f32, len: f32) -> f32 {
    hidden * (start / (track - len).max(1.0)).clamp(0.0, 1.0)
}

/// What scrolls: an element with a handle (`uniform_list`: its base handle), or a `list`.
#[derive(Clone)]
pub enum Scrolls {
    Handle(ScrollHandle),
    List(ListState),
}

impl From<&ScrollHandle> for Scrolls {
    fn from(h: &ScrollHandle) -> Self {
        Self::Handle(h.clone())
    }
}

impl From<&ListState> for Scrolls {
    fn from(l: &ListState) -> Self {
        Self::List(l.clone())
    }
}

impl Scrolls {
    fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::Handle(h) => h.bounds(),
            Self::List(l) => l.viewport_bounds(),
        }
    }

    /// (how much does not show, how far it is scrolled)
    fn place(&self) -> (f32, f32) {
        let (max, at) = match self {
            Self::Handle(h) => (h.max_offset().y, h.offset().y),
            Self::List(l) => (l.max_offset_for_scrollbar().y, l.scroll_px_offset_for_scrollbar().y),
        };
        (f32::from(max), -f32::from(at))
    }

    fn go(&self, at: f32) {
        match self {
            Self::Handle(h) => h.set_offset(point(h.offset().x, px(-at))),
            Self::List(l) => l.set_offset_from_scrollbar(point(px(0.), px(-at))),
        }
    }

    /// (a list keeps its height as it was while it is dragged, else the thumb runs from the pointer)
    fn held(&self, on: bool) {
        if let Self::List(l) = self {
            if on { l.scrollbar_drag_started() } else { l.scrollbar_drag_ended() }
        }
    }
}

#[derive(Default)]
struct Bar {
    over: bool,
    /// held, this far down its thumb
    held: Option<f32>,
}

#[derive(IntoElement)]
pub struct Over {
    id: SharedString,
    what: Scrolls,
    behind: Option<Hsla>,
    radius: Pixels,
    bar: bool,
}

/// The scrollbar and the edge protection of `what`, on the window's own surface unless `behind` says otherwise.
pub fn over(id: impl Into<SharedString>, what: impl Into<Scrolls>) -> Over {
    Over { id: id.into(), what: what.into(), behind: None, radius: px(0.), bar: true }
}

impl Over {
    /// The colour the content lies on (the edges fade into it).
    pub fn behind(mut self, color: Hsla) -> Self {
        self.behind = Some(color);
        self
    }

    /// The edge protection alone (what is so short that a bar beside it reads as a line of the layout: a rail).
    pub fn edges_only(mut self) -> Self {
        self.bar = false;
        self
    }

    /// The corners of what scrolls.
    pub fn rounded(mut self, radius: impl Into<Pixels>) -> Self {
        self.radius = radius.into();
        self
    }
}

impl RenderOnce for Over {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let behind = self.behind.unwrap_or(c.surface);
        let state = window.use_keyed_state(SharedString::from(format!("{}-bar", self.id)), cx, |_, _| Bar::default());
        let used = state.read(cx).over || state.read(cx).held.is_some();
        let wide = motion::length(&format!("{}-bar", self.id), px(if used { WIDE } else { THIN }), window, cx);
        let color = if used { c.on_surface_variant } else { c.outline };
        let color = motion::color(&format!("{}-bar", self.id), color, window, cx);
        let (radius, what, bar) = (self.radius, self.what, self.bar);
        // the bar keeps off the corners
        let inset = f32::from(radius).max(GAP);
        let laid = what.clone();
        let place = move |what: &Scrolls| {
            let b = what.bounds();
            let (view, (hidden, at)) = (f32::from(b.size.height), what.place());
            let track = view - 2. * inset;
            (b, track, hidden, thumb(track, view, hidden, at))
        };
        canvas(
            move |_, window, _| -> Option<Hitbox> {
                let (b, _, _, thumb) = place(&laid);
                thumb?;
                let strip = Bounds::new(point(b.right() - px(REACH), b.top()), size(px(REACH), b.size.height));
                bar.then(|| window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll))
            },
            move |_, hitbox, window, _| {
                let (b, track, hidden, thumb) = place(&what);
                let Some((start, len)) = thumb else { return };
                let (_, at) = what.place();
                // the edges: more of the colour the further there is to go
                let fade = FADE.min(f32::from(b.size.height) / 4.);
                for (angle, left, top) in [(180., at, b.top()), (0., hidden - at, b.bottom() - px(fade))] {
                    let part = (left / FADE).clamp(0., 1.);
                    if part <= 0. {
                        continue;
                    }
                    let paint = linear_gradient(
                        angle,
                        linear_color_stop(behind.opacity(part), 0.),
                        linear_color_stop(behind.opacity(0.), 1.),
                    );
                    let mut corners = gpui::Corners::default();
                    if angle == 0. {
                        (corners.bottom_left, corners.bottom_right) = (radius, radius);
                    } else {
                        (corners.top_left, corners.top_right) = (radius, radius);
                    }
                    let at = Bounds::new(point(b.left(), top), size(b.size.width, px(fade)));
                    window.paint_quad(fill(at, paint).corner_radii(corners));
                }
                let Some(hitbox) = hitbox else { return };
                let at = point(b.right() - px(GAP) - wide, b.top() + px(inset + start));
                window.paint_quad(fill(Bounds::new(at, size(wide, px(len))), color).corner_radii(wide / 2.));

                let top = f32::from(b.top()) + inset;
                let (bar, go, over) = (state.clone(), what.clone(), hitbox.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !over.is_hovered(window) {
                        return;
                    }
                    // (beside the thumb: its middle comes to the pointer)
                    let y = f32::from(e.position.y) - top;
                    let grab = if (start..start + len).contains(&y) { y - start } else { len / 2. };
                    go.held(true);
                    go.go(scrolled(track, hidden, y - grab, len));
                    bar.update(cx, |b, cx| {
                        b.held = Some(grab);
                        cx.notify();
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                });
                let (bar, go, over) = (state.clone(), what.clone(), hitbox);
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let on = over.is_hovered(window);
                    if let Some(grab) = bar.read(cx).held {
                        go.go(scrolled(track, hidden, f32::from(e.position.y) - top - grab, len));
                        bar.update(cx, |_, cx| cx.notify());
                        // (nothing else is under the pointer while the thumb is held)
                        cx.stop_propagation();
                    }
                    if bar.read(cx).over != on {
                        bar.update(cx, |b, cx| {
                            b.over = on;
                            cx.notify();
                        });
                    }
                });
                let (bar, go) = (state.clone(), what.clone());
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left && bar.read(cx).held.is_some() {
                        go.held(false);
                        bar.update(cx, |b, cx| {
                            b.held = None;
                            cx.notify();
                        });
                    }
                });
                let bar = state.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
                    if bar.read(cx).over {
                        bar.update(cx, |b, cx| {
                            b.over = false;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement, Render, ScrollHandle,
        StatefulInteractiveElement, Styled, TestAppContext, Window, div, point, px,
    };

    use super::{over, scrolled, thumb};
    use crate::theme::Theme;

    #[test]
    fn the_thumb_shows_how_much_and_where() {
        assert_eq!(thumb(100.0, 100.0, 0.0, 0.0), None);
        assert_eq!(thumb(100.0, 100.0, 100.0, 0.0), Some((0.0, 50.0)));
        assert_eq!(thumb(100.0, 100.0, 100.0, 100.0), Some((50.0, 50.0)));
        // (never too short to see, nor off the track)
        assert_eq!(thumb(100.0, 100.0, 9900.0, 20000.0), Some((68.0, 32.0)));
    }

    #[test]
    fn the_thumb_goes_where_it_is_put() {
        assert_eq!(scrolled(100.0, 100.0, 25.0, 50.0), 50.0);
        assert_eq!(scrolled(100.0, 100.0, -9.0, 50.0), 0.0);
        assert_eq!(scrolled(100.0, 100.0, 90.0, 50.0), 100.0);
    }

    struct Long(ScrollHandle, usize);
    impl Render for Long {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let tall = div().h(px(1000.)).w_full();
            div()
                .relative()
                .size(px(200.))
                .child(
                    div()
                        .id("long")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.0)
                        .on_mouse_down(MouseButton::Left, cx.listener(|t, _, _, _| t.1 += 1))
                        .child(tall),
                )
                .child(over("long", &self.0))
        }
    }

    #[gpui::test]
    fn it_is_dragged_and_leaves_the_rest_alone(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(|_, _| Long(ScrollHandle::new(), 0));
        let at = |cx: &mut gpui::VisualTestContext| -f32::from(view.read_with(cx, |v, _| v.0.offset().y));
        let none = Modifiers::default();
        // by its thumb (196 long track, 39.2 of it the thumb), to the end and past it
        cx.simulate_mouse_down(point(px(195.), px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(100.), px(88.4)), MouseButton::Left, none);
        assert!((at(cx) - 400.).abs() < 1., "{}", at(cx));
        cx.simulate_mouse_move(point(px(100.), px(500.)), MouseButton::Left, none);
        assert_eq!(at(cx), 800.);
        cx.simulate_mouse_up(point(px(100.), px(500.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(100.), px(20.)), None, none);
        assert_eq!(at(cx), 800.);
        // a press beside the thumb goes there; none of these reached the content
        cx.simulate_mouse_down(point(px(195.), px(100.)), MouseButton::Left, none);
        cx.simulate_mouse_up(point(px(195.), px(100.)), MouseButton::Left, none);
        assert!((at(cx) - 400.).abs() < 1., "{}", at(cx));
        assert_eq!(view.read_with(cx, |v, _| v.1), 0);
        // and beside the bar it is the content's
        cx.simulate_mouse_down(point(px(180.), px(100.)), MouseButton::Left, none);
        assert_eq!(view.read_with(cx, |v, _| v.1), 1);
    }
}
