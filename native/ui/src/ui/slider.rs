//! M3 Expressive slider (XS, the standard one): a value between two ends, set by pressing or dragging along the
//! track, or with the arrows, Home and End. The handle narrows while held and its value shows above it.

use std::{rc::Rc, sync::Arc};

use gpui::{
    App, Bounds, Hsla, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, RenderImage, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window,
    accesskit::{Action, ActionData},
    canvas, div,
    prelude::*,
    px, relative,
};

use super::{StyledExt, focus, focus_ring, motion};
use crate::theme::{Theme, look::tall, typescale};

const TRACK: f32 = 16.0;
const HANDLE: f32 = 44.0;
const HANDLE_WIDTH: f32 = 4.0;
/// between the handle and the track at each side
const GAP: f32 = 6.0;
/// the track's corners: at its ends, and by the handle
const OUTER: f32 = 8.0;
const INNER: f32 = 2.0;
/// the dot at the far end
const STOP: f32 = 4.0;

type ChangeHandler = Rc<dyn Fn(&f32, &mut Window, &mut App) + 'static>;

#[derive(Default)]
struct Held {
    track: Option<Bounds<Pixels>>,
    held: bool,
}

/// What a slider goes through: from, to, by.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    min: f32,
    max: f32,
    step: f32,
}

impl Range {
    /// the step nearest to `v`
    fn snap(&self, v: f32) -> f32 {
        (self.min + ((v - self.min) / self.step).round() * self.step).clamp(self.min, self.max)
    }
    /// how far along the track `v` is, 0 to 1
    fn part(&self, v: f32) -> f32 {
        ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }
    /// the value `x` px into a track `width` wide (the handle's middle goes from half its width to as much before
    /// the end)
    fn at(&self, x: f32, width: f32) -> f32 {
        let part = (x - HANDLE_WIDTH / 2.0) / (width - HANDLE_WIDTH).max(1.0);
        self.snap(self.min + part.clamp(0.0, 1.0) * (self.max - self.min))
    }
    /// where `key` takes it from `v`
    fn key(&self, v: f32, key: &str) -> Option<f32> {
        Some(self.snap(match key {
            "left" | "down" => v - self.step,
            "right" | "up" => v + self.step,
            "pagedown" => v - (self.max - self.min) / 5.0,
            "pageup" => v + (self.max - self.min) / 5.0,
            "home" => self.min,
            "end" => self.max,
            _ => return None,
        }))
    }
}

#[derive(IntoElement)]
pub struct Slider {
    id: SharedString,
    label: SharedString,
    value: f32,
    text: SharedString,
    range: Range,
    focus: Option<gpui::FocusHandle>,
    on_change: Option<ChangeHandler>,
    picture: Option<Arc<RenderImage>>,
    behind: Option<Hsla>,
}

impl Slider {
    /// `label` is the accessible name; `text` is the value as it is read ("80%").
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        value: f32,
        text: impl Into<SharedString>,
    ) -> Self {
        let range = Range { min: 0.0, max: 1.0, step: 0.01 };
        Self {
            id: id.into(),
            label: label.into(),
            value,
            text: text.into(),
            range,
            focus: None,
            on_change: None,
            picture: None,
            behind: None,
        }
    }
    pub fn range(mut self, min: f32, max: f32, step: f32) -> Self {
        self.range = Range { min, max, step };
        self
    }
    /// Told each new value while it is dragged, too.
    pub fn on_change(mut self, f: impl Fn(&f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
    /// Its focus is `focus` (for what opens it to give it the keyboard).
    pub fn focus(mut self, focus: &gpui::FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// A picture as its track, for what each place on it gives (a colour).
    pub fn track(mut self, picture: Arc<RenderImage>) -> Self {
        self.picture = Some(picture);
        self
    }

    /// What it sits on, when that is not the window's surface.
    pub fn on(mut self, behind: Hsla) -> Self {
        self.behind = Some(behind);
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let state = window.use_keyed_state(SharedString::from(format!("{}-held", self.id)), cx, |_, _| Held::default());
        let held = state.read(cx).held;
        let focus = self.focus.unwrap_or_else(|| focus::handle(&self.id, window, cx)).tab_stop(true);
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let (range, value) = (self.range, self.value);
        // (held it is under the pointer; the keys move it there)
        let part = range.part(value);
        let slid = motion::length(&format!("{}-at", self.id), px(part * 1000.), window, cx);
        let part = if held { part } else { f32::from(slid) / 1000. };
        let narrow = if held || focused { HANDLE_WIDTH / 2.0 } else { HANDLE_WIDTH };
        let narrow = motion::length(&format!("{}-width", self.id), px(narrow), window, cx);
        let change: ChangeHandler = {
            let f = self.on_change;
            Rc::new(move |v, window, cx| {
                if let (true, Some(f)) = ((*v - value).abs() > range.step / 100.0, &f) {
                    f(v, window, cx);
                }
            })
        };

        // its place, and the pointer followed over the whole window while it is held
        let watch = {
            let (state, change) = (state.clone(), change.clone());
            canvas(
                {
                    let state = state.clone();
                    move |b, _, cx| state.update(cx, |s, _| s.track = Some(b))
                },
                move |b, _, window, _| {
                    let held = state.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase.bubble() && held.read(cx).held {
                            let x = f32::from(e.position.x - b.left());
                            change(&range.at(x, f32::from(b.size.width)), window, cx);
                        }
                    });
                    let held = state.clone();
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble() && e.button == MouseButton::Left && held.read(cx).held {
                            held.update(cx, |s, cx| {
                                s.held = false;
                                cx.notify();
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let behind = self.behind.unwrap_or(c.surface);
        // (each side: from its end to the gap by the handle, whose middle is `part` of the way in `inner`)
        let off = px(GAP + HANDLE_WIDTH / 2.0);
        let end = px(-HANDLE_WIDTH / 2.0);
        let side = || div().absolute().top(px((HANDLE - TRACK) / 2.0)).h(px(TRACK)).overflow_hidden();
        let active = side()
            .left(end)
            .right(relative(1.0 - part))
            .mr(off)
            .rounded_l(px(OUTER))
            .rounded_r(px(INNER))
            .bg(c.primary);
        let rest = side()
            .left(relative(part))
            .ml(off)
            .right(end)
            .rounded_l(px(INNER))
            .rounded_r(px(OUTER))
            .bg(c.secondary_container)
            .child(
                div()
                    .absolute()
                    .top(px((TRACK - STOP) / 2.0))
                    .right(px((TRACK - STOP) / 2.0))
                    .size(px(STOP))
                    .rounded_full()
                    .bg(c.on_secondary_container),
            );
        // (a picture along the whole track: what each place on it gives; the gaps by the handle cut out of it)
        let (active, rest) = match self.picture {
            Some(p) => (
                side().left(end).right(end).child(
                    // (painted by hand: an image keeps its own shape)
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            let _ = window.paint_image(b, b, gpui::Corners::all(px(OUTER)), p, 0, false);
                        },
                    )
                    .size_full(),
                ),
                div()
                    .absolute()
                    .top(px((HANDLE - TRACK) / 2.0))
                    .h(px(TRACK))
                    .left(relative(part))
                    .ml(-off)
                    .w(off * 2.0)
                    .bg(behind),
            ),
            None => (active, rest),
        };
        let handle = div()
            .absolute()
            .top_0()
            .left(relative(part))
            .ml(-narrow / 2.0)
            .w(narrow)
            .h(px(HANDLE))
            .rounded_full()
            .bg(c.primary)
            .when(focused, |d| d.shadow(focus_ring(&c, behind)));
        // the value over the handle (a box of no width holds it in the middle)
        let bubble = held.then(|| {
            div().absolute().left(relative(part)).bottom(px(HANDLE + 4.0)).w(px(0.)).flex().justify_center().child(
                div()
                    .flex_none()
                    .h(tall(44.0, cx))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(c.inverse_surface)
                    .text_color(c.inverse_on_surface)
                    .type_style(typescale::LABEL_LARGE)
                    .figures()
                    .whitespace_nowrap()
                    .child(self.text.clone()),
            )
        });
        let (press, press_change, key_change) = (state, change.clone(), change);
        let step = |key: &'static str| {
            let change = key_change.clone();
            move |_: Option<&ActionData>, window: &mut Window, cx: &mut App| {
                if let Some(v) = range.key(value, key) {
                    change(&v, window, cx);
                }
            }
        };
        div()
            .id(self.id)
            .role(Role::Slider)
            .aria_label(self.label)
            .aria_numeric_value(value as f64)
            .aria_numeric_value_step(range.step as f64)
            .aria_min_numeric_value(range.min as f64)
            .aria_max_numeric_value(range.max as f64)
            .aria_value(self.text)
            // (a screen reader sets it, or takes a step)
            .on_a11y_action(Action::SetValue, {
                let change = key_change.clone();
                move |data, window, cx| {
                    if let Some(ActionData::NumericValue(v)) = data {
                        change(&range.snap(*v as f32), window, cx);
                    }
                }
            })
            .on_a11y_action(Action::Increment, step("right"))
            .on_a11y_action(Action::Decrement, step("left"))
            .relative()
            .w_full()
            .min_w(px(80.))
            .h(px(HANDLE))
            .cursor_pointer()
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                let track = press.update(cx, |s, cx| {
                    s.held = true;
                    cx.notify();
                    s.track
                });
                if let Some(b) = track {
                    press_change(&range.at(f32::from(e.position.x - b.left()), f32::from(b.size.width)), window, cx);
                }
            })
            .on_key_down(move |e, window, cx| {
                if let Some(v) = range.key(value, &e.keystroke.key).filter(|_| !e.keystroke.modifiers.modified()) {
                    cx.stop_propagation();
                    key_change(&v, window, cx);
                }
            })
            .child(watch)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(HANDLE_WIDTH / 2.0))
                    .right(px(HANDLE_WIDTH / 2.0))
                    .h(px(HANDLE))
                    .child(active)
                    .child(rest)
                    .child(handle)
                    .children(bubble),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Modifiers, Render, TestAppContext, point};

    const R: Range = Range { min: 30.0, max: 100.0, step: 5.0 };

    #[test]
    fn it_stops_at_steps_and_both_ends() {
        assert_eq!((R.at(-50.0, 204.0), R.at(2.0, 204.0), R.at(500.0, 204.0)), (30.0, 30.0, 100.0));
        assert_eq!((R.at(102.0, 204.0), R.at(110.0, 204.0)), (65.0, 70.0));
        assert_eq!((R.part(30.0), R.part(65.0), R.part(200.0)), (0.0, 0.5, 1.0));
        assert_eq!(
            (R.key(95.0, "right"), R.key(100.0, "up"), R.key(30.0, "left")),
            (Some(100.0), Some(100.0), Some(30.0))
        );
        assert_eq!((R.key(60.0, "home"), R.key(60.0, "end"), R.key(60.0, "a")), (Some(30.0), Some(100.0), None));
    }

    struct Page(f32);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity().downgrade();
            div().w(px(204.)).child(Slider::new("s", "S", self.0, "").range(30., 100., 5.).on_change(
                move |v, _, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.0 = *v;
                        cx.notify();
                    });
                },
            ))
        }
    }

    #[gpui::test]
    fn it_follows_the_pointer_until_let_go_and_then_the_keys(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (page, cx) = cx.add_window_view(|_, _| Page(100.0));
        cx.run_until_parked();
        let at = |x: f32| point(px(x), px(20.));
        let value = |cx: &mut gpui::VisualTestContext| page.read_with(cx, |p, _| p.0);
        cx.simulate_mouse_down(at(102.), MouseButton::Left, Modifiers::default());
        assert_eq!(value(cx), 65.0);
        // (off the control too)
        cx.simulate_mouse_move(point(px(-30.), px(400.)), MouseButton::Left, Modifiers::default());
        assert_eq!(value(cx), 30.0);
        cx.simulate_mouse_up(at(-30.), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(at(150.), None, Modifiers::default());
        assert_eq!(value(cx), 30.0);
        cx.simulate_keystrokes("right right");
        assert_eq!(value(cx), 40.0);
        cx.simulate_keystrokes("end");
        assert_eq!(value(cx), 100.0);
    }
}
