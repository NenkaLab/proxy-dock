//! M3 plain tooltip: inverse surface, small corner, body-small text, 4 from what it is of. It comes when the pointer
//! rests on its element or the keyboard focus moves there, stays a while after they leave, and goes at once when
//! another comes, or at a press, a scroll or a key that does something.

use std::time::{Duration, Instant};

use gpui::{
    App, AvailableSpace, Bounds, Context, DispatchPhase, Entity, Global, InteractiveElement, IntoElement,
    MouseDownEvent, ParentElement, Pixels, Point, ScrollEvent, SharedString, Size, Styled, Subscription, Task,
    WeakEntity, Window, canvas, div, point, px,
};

use super::{StyledExt, motion};
use crate::theme::{Theme, shape, typescale};

/// how long the pointer rests on something before its tooltip comes
const REST: Duration = Duration::from_millis(500);
/// how long it stays after the pointer or the focus left
const STAY: Duration = Duration::from_millis(1500);
/// a pointer that comes and presses faster than this may do both between two frames: the press counts for its coming
const PRESS: Duration = Duration::from_millis(100);
/// between it and what it is of
const GAP: Pixels = px(4.);
/// between it and the window's edges
const MARGIN: Pixels = px(8.);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Hidden,
    Shown,
    Leaving,
}

#[derive(Default)]
struct Tip {
    over: bool,
    focused: bool,
    stage: Stage,
    /// when the pointer last pressed there
    pressed: Option<Instant>,
    /// what comes next, after its time (a new one takes its place)
    next: Option<Task<()>>,
}

/// The tooltips that are up.
struct Tips {
    up: Vec<WeakEntity<Tip>>,
    /// The last key moved the focus. (Focus that comes back from a closed menu brings no tooltip.)
    moved: bool,
    _keys: Subscription,
}

impl Global for Tips {}

impl Tips {
    fn start(cx: &mut App) {
        if cx.has_global::<Self>() {
            return;
        }
        let keys = cx.intercept_keystrokes(|e, _, cx| {
            let moves = matches!(
                e.keystroke.key.as_str(),
                "tab" | "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
            );
            cx.global_mut::<Self>().moved = moves;
            if !moves {
                for t in std::mem::take(&mut cx.global_mut::<Self>().up) {
                    let _ = t.update(cx, Tip::hide);
                }
            }
        });
        cx.set_global(Self { up: Vec::new(), moved: false, _keys: keys });
    }
}

impl Tip {
    fn after(
        &mut self,
        time: Duration,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.next = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, f);
        }));
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        self.next = None;
        if self.stage != Stage::Hidden {
            self.stage = Stage::Hidden;
            cx.notify();
        }
    }

    /// Comes up, and the others go. (Two texts of one row, both with the focus, are up together.)
    fn show(&mut self, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let with_focus = self.focused;
        for t in std::mem::take(&mut cx.global_mut::<Tips>().up) {
            if t == me {
                continue;
            }
            let stays = t.update(cx, |t, cx| {
                let stays = with_focus && t.focused && t.stage == Stage::Shown;
                if !stays {
                    t.hide(cx);
                }
                stays
            });
            if matches!(stays, Ok(true)) {
                cx.global_mut::<Tips>().up.push(t);
            }
        }
        cx.global_mut::<Tips>().up.push(me);
        self.next = None;
        self.stage = Stage::Shown;
        cx.notify();
    }

    /// The pointer or the focus came or went.
    fn turn(&mut self, focus_came: bool, cx: &mut Context<Self>) {
        match (self.over || self.focused, self.stage) {
            (true, _) if focus_came => {
                if cx.global::<Tips>().moved {
                    self.show(cx);
                }
            }
            // (back before it was gone)
            (true, Stage::Shown) => self.next = None,
            (true, _) if self.over => {
                let now = cx.background_executor().now();
                if !self.pressed.is_some_and(|at| now.duration_since(at) < PRESS) {
                    self.after(REST, cx, |t, cx| t.show(cx));
                }
            }
            (true, _) => {}
            (false, Stage::Shown) => self.after(STAY, cx, |t, cx| {
                t.stage = Stage::Leaving;
                cx.notify();
                t.after(motion::EXIT, cx, |t, cx| t.hide(cx));
            }),
            (false, Stage::Hidden) => self.next = None,
            (false, Stage::Leaving) => {}
        }
    }
}

/// Where a tooltip of `size` goes: centred under `of` (over it if `above`), on its other side where there is no
/// room, and inside the window.
fn place(of: Bounds<Pixels>, size: Size<Pixels>, view: Size<Pixels>, above: bool) -> Point<Pixels> {
    let x = (of.center().x - size.width / 2.).min(view.width - MARGIN - size.width).max(MARGIN);
    let (over, under) = (of.top() - GAP - size.height, of.bottom() + GAP);
    let (over_fits, under_fits) = (over >= px(0.), under + size.height <= view.height);
    let y = if (above && over_fits) || (!under_fits && over_fits) { over } else { under };
    point(x, y)
}

fn bubble(text: SharedString, stage: Stage, cx: &App) -> impl IntoElement {
    let c = Theme::colors(cx);
    let tip = div()
        .debug_selector(|| "tooltip".into())
        .min_w(px(40.))
        .max_w(px(320.))
        .min_h(px(24.))
        .px(px(8.))
        .py(px(4.))
        .rounded(shape::EXTRA_SMALL)
        .bg(c.inverse_surface)
        .text_color(c.inverse_on_surface)
        .type_style(typescale::BODY_SMALL)
        // (whatever the text it is of does)
        .whitespace_normal()
        // (a "…" it inherits is for one line, unless there is a number of them)
        .line_clamp(12)
        .text_left()
        .child(text);
    motion::appear(tip, "tooltip", stage == Stage::Shown, motion::From::Below(4.0))
}

/// The tooltip of the element `id` that is drawn now: a child for it, which has to be `relative`. `over`: the pointer
/// is on it; `focused`: the keyboard focus is, and shows (`focus::shown`).
pub fn tip(
    id: &str,
    text: SharedString,
    (over, focused): (bool, bool),
    above: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    Tips::start(cx);
    let key = SharedString::from(format!("{id}-tip"));
    let state: Entity<Tip> = window.use_keyed_state(key.clone(), cx, |_, _| Tip::default());
    let (was_over, was_focused) = (state.read(cx).over, state.read(cx).focused);
    if (was_over, was_focused) != (over, focused) {
        state.update(cx, |t, _| (t.over, t.focused) = (over, focused));
        // (after this frame: the others know by then whether they still have the focus)
        let state = state.clone();
        window.defer(cx, move |_, cx| state.update(cx, |t, cx| t.turn(focused && !was_focused, cx)));
    }
    let stage = state.read(cx).stage;
    canvas(
        move |of, window, cx| {
            if stage == Stage::Hidden {
                return;
            }
            let mut el = div().id(key).child(bubble(text, stage, cx)).into_any_element();
            let size = el.layout_as_root(AvailableSpace::min_size(), window, cx);
            let at = place(of, size, window.viewport_size(), above);
            window.defer_draw(el, at, 10, None);
        },
        move |of, _, window, _| {
            let (a, b) = (state.downgrade(), state.downgrade());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = a.update(cx, |t, cx| {
                        if of.contains(&e.position) {
                            t.pressed = Some(cx.background_executor().now());
                        }
                        t.hide(cx)
                    });
                }
            });
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = b.update(cx, Tip::hide);
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use gpui::{Render, TestAppContext, VisualTestContext, size};

    use super::*;
    use crate::ui::IconButton;

    #[test]
    fn it_is_beside_what_it_is_of_and_in_the_window() {
        let view = size(px(400.), px(300.));
        let of = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(40.), px(40.)));
        let tip = size(px(100.), px(24.));
        assert_eq!(place(of(100., 100.), tip, view, false), point(px(70.), px(144.)));
        assert_eq!(place(of(100., 100.), tip, view, true), point(px(70.), px(72.)));
        // at the edges
        assert_eq!(place(of(0., 260.), tip, view, false), point(px(8.), px(232.)));
        assert_eq!(place(of(360., 0.), tip, view, true), point(px(292.), px(44.)));
    }

    struct Page;
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .on_action(|_: &crate::FocusNext, window, cx| window.focus_next(cx))
                .flex()
                .child(IconButton::new("a", "add", "First"))
                .child(IconButton::new("b", "close", "Second"))
        }
    }

    fn frames(cx: &mut VisualTestContext) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
        }
        cx.run_until_parked();
    }

    fn wait(ms: u64, cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_millis(ms));
        frames(cx);
    }

    /// the middle of the tooltip that is up
    fn at(cx: &mut VisualTestContext) -> Option<f32> {
        cx.debug_bounds("tooltip").map(|b| f32::from(b.center().x))
    }

    #[gpui::test]
    fn it_comes_with_the_keyboard_and_with_the_pointer(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            cx.bind_keys([gpui::KeyBinding::new("tab", crate::FocusNext, None)]);
        });
        let (_, cx) = cx.add_window_view(|_, _| Page);
        frames(cx);
        assert_eq!(at(cx), None);
        // the focus moves there: at once; and on to the next, whose own takes its place
        cx.update(|window, cx| window.focus_next(cx));
        frames(cx);
        assert_eq!(at(cx), None, "nobody pressed a key");
        cx.simulate_keystrokes("tab");
        frames(cx);
        let second = at(cx).expect("the second's");
        cx.simulate_keystrokes("tab");
        frames(cx);
        let first = at(cx).expect("the first's");
        assert!(first < second, "{first} {second}");
        // a key that does something
        cx.simulate_keystrokes("enter");
        frames(cx);
        assert_eq!(at(cx), None);

        // the pointer rests on it, and leaves
        cx.simulate_mouse_move(point(px(60.), px(20.)), None, Default::default());
        wait(100, cx);
        assert_eq!(at(cx), None);
        wait(500, cx);
        assert_eq!(at(cx), Some(second));
        cx.simulate_mouse_move(point(px(300.), px(300.)), None, Default::default());
        wait(1000, cx);
        assert_eq!(at(cx), Some(second));
        wait(600, cx);
        wait(300, cx);
        assert_eq!(at(cx), None);

        // a press while it is waited for
        cx.simulate_mouse_move(point(px(60.), px(20.)), None, Default::default());
        wait(100, cx);
        cx.simulate_click(point(px(60.), px(20.)), Default::default());
        wait(1000, cx);
        assert_eq!(at(cx), None);

        // it comes and presses before a frame is drawn
        cx.simulate_mouse_move(point(px(300.), px(300.)), None, Default::default());
        wait(2000, cx);
        cx.update(|window, cx| {
            let position = point(px(60.), px(20.));
            let moved = gpui::MouseMoveEvent { position, ..Default::default() };
            window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx);
            let press = MouseDownEvent { position, click_count: 1, ..Default::default() };
            window.dispatch_event(gpui::PlatformInput::MouseDown(press), cx);
        });
        wait(1000, cx);
        assert_eq!(at(cx), None);
    }
}
