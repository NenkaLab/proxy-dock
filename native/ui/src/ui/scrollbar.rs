//! What goes over something that scrolls, taking no room from it: its scrollbar and its edge protection.
//!
//! `scrollbar::over(id, &handle)` is put beside the scrolling element, after it in the same (positioned) parent, and
//! finds its place from the handle. The bar is a thin line until the pointer comes to it; then it widens and can be
//! dragged, and a press beside its thumb goes there. The wheel goes on to what is under it. At an edge the content
//! goes on past, it fades into the colour `behind` it. `.sideways()` is the same for what scrolls to the side.
//! `.rounded(r).cut(color)` also cuts what scrolls to round corners, which GPUI does not (it clips to rectangles).

use gpui::{
    App, BorderStyle, Bounds, ContentMask, DispatchPhase, Hitbox, HitboxBehavior, Hsla, IntoElement, ListState,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, RenderOnce,
    ScrollHandle, SharedString, Styled, Window, canvas, fill, linear_color_stop, linear_gradient, point, px, quad,
    size,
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

/// What of `b` is outside its round corners, once painted within `b` only: a frame around it whose inner edge is
/// the rounded one.
fn outside_corners(b: Bounds<Pixels>, radius: Pixels, color: Hsla) -> PaintQuad {
    quad(b.dilate(radius), radius * 2., gpui::transparent_black(), radius, color, BorderStyle::Solid)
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
    fn place(&self, sideways: bool) -> (f32, f32) {
        let (max, at) = match self {
            Self::Handle(h) if sideways => (h.max_offset().x, h.offset().x),
            Self::Handle(h) => (h.max_offset().y, h.offset().y),
            Self::List(_) if sideways => return (0., 0.),
            Self::List(l) => (l.max_offset_for_scrollbar().y, l.scroll_px_offset_for_scrollbar().y),
        };
        (f32::from(max), -f32::from(at))
    }

    fn go(&self, at: f32, sideways: bool) {
        match self {
            Self::Handle(h) if sideways => h.set_offset(point(px(-at), h.offset().y)),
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
    cut: Option<Hsla>,
    inset: Pixels,
    bar: bool,
    sideways: bool,
}

/// The scrollbar and the edge protection of `what`, on the window's own surface unless `behind` says otherwise.
pub fn over(id: impl Into<SharedString>, what: impl Into<Scrolls>) -> Over {
    let (behind, radius, cut, inset) = (None, px(0.), None, px(0.));
    Over { id: id.into(), what: what.into(), behind, radius, cut, inset, bar: true, sideways: false }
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

    /// For what scrolls to the side: the bar is at its foot, short of the other one's corner.
    pub fn sideways(mut self) -> Self {
        self.sideways = true;
        self
    }

    /// The corners of what scrolls.
    pub fn rounded(mut self, radius: impl Into<Pixels>) -> Self {
        self.radius = radius.into();
        self
    }

    /// Cuts what scrolls to its round corners, by painting `color` (what is around it) over what is outside them.
    pub fn cut(mut self, color: Hsla) -> Self {
        self.cut = Some(color);
        self
    }

    /// What scrolls keeps this far from its sides (the bar does not): its corners and edges are there.
    pub fn inset(mut self, sides: impl Into<Pixels>) -> Self {
        self.inset = sides.into();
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
        let (radius, what, bar, sideways) = (self.radius, self.what, self.bar, self.sideways);
        let (cut, sides) = (self.cut, self.inset);
        // the bar keeps off the corners
        let inset = f32::from(radius).max(GAP);
        let laid = what.clone();
        let place = move |what: &Scrolls| {
            let b = what.bounds();
            let (view, corner) = if sideways { (b.size.width, REACH) } else { (b.size.height, 0.) };
            let (view, (hidden, at)) = (f32::from(view), what.place(sideways));
            let track = view - 2. * inset - corner;
            (b, track, hidden, thumb(track, view, hidden, at))
        };
        canvas(
            move |_, window, _| -> Option<Hitbox> {
                let (b, _, _, thumb) = place(&laid);
                thumb?;
                let strip = if sideways {
                    Bounds::new(point(b.left(), b.bottom() - px(REACH)), size(b.size.width - px(REACH), px(REACH)))
                } else {
                    Bounds::new(point(b.right() - px(REACH), b.top()), size(px(REACH), b.size.height))
                };
                bar.then(|| window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll))
            },
            move |_, hitbox, window, _| {
                let (b, track, hidden, thumb) = place(&what);
                let Some((start, len)) = thumb else { return };
                let (_, at) = what.place(sideways);
                // (where the content is: the bar's own place is `outer`)
                let outer = b;
                let mut b = b;
                if sideways {
                    b = Bounds::new(point(b.left(), b.top() + sides), size(b.size.width, b.size.height - sides * 2.));
                } else {
                    b = Bounds::new(point(b.left() + sides, b.top()), size(b.size.width - sides * 2., b.size.height));
                }
                // the edges: more of the colour the further there is to go
                let fade = FADE.min(f32::from(if sideways { b.size.width } else { b.size.height }) / 4.);
                let edges = if sideways {
                    let far = point(b.right() - px(fade), b.top());
                    [(90., at, b.origin), (270., hidden - at, far)]
                } else {
                    let far = point(b.left(), b.bottom() - px(fade));
                    [(180., at, b.origin), (0., hidden - at, far)]
                };
                let part_size = if sideways { size(px(fade), b.size.height) } else { size(b.size.width, px(fade)) };
                for (angle, left, from) in edges {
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
                    let [one, other] = match angle as i32 {
                        0 => [&mut corners.bottom_left, &mut corners.bottom_right],
                        90 => [&mut corners.top_left, &mut corners.bottom_left],
                        270 => [&mut corners.top_right, &mut corners.bottom_right],
                        _ => [&mut corners.top_left, &mut corners.top_right],
                    };
                    // (what is cut round afterwards is not rounded twice: the content would show along the curve)
                    let round = if cut.is_some() { px(0.) } else { radius };
                    (*one, *other) = (round, round);
                    window.paint_quad(fill(Bounds::new(from, part_size), paint).corner_radii(corners));
                }
                if let Some(color) = cut {
                    window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                        window.paint_quad(outside_corners(b, radius, color));
                    });
                }
                let b = outer;
                let Some(hitbox) = hitbox else { return };
                let thumb = if sideways {
                    let at = point(b.left() + px(inset + start), b.bottom() - px(GAP) - wide);
                    Bounds::new(at, size(px(len), wide))
                } else {
                    let at = point(b.right() - px(GAP) - wide, b.top() + px(inset + start));
                    Bounds::new(at, size(wide, px(len)))
                };
                window.paint_quad(fill(thumb, color).corner_radii(wide / 2.));

                let along = move |p: gpui::Point<Pixels>| {
                    f32::from(if sideways { p.x - b.left() } else { p.y - b.top() }) - inset
                };
                let (bar, go, over) = (state.clone(), what.clone(), hitbox.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !over.is_hovered(window) {
                        return;
                    }
                    // (beside the thumb: its middle comes to the pointer)
                    let y = along(e.position);
                    let grab = if (start..start + len).contains(&y) { y - start } else { len / 2. };
                    go.held(true);
                    go.go(scrolled(track, hidden, y - grab, len), sideways);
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
                        go.go(scrolled(track, hidden, along(e.position) - grab, len), sideways);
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
