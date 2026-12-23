//! A control that follows the pointer while it is held on it (a switch's handle, a slider's thumb): `.press_drag()`
//! on the control keeps where the press began and how far the pointer has moved since, over the whole window, and
//! tells the control where it was let go. A press that barely moves stays a click (`PressDrag::take_dragged` lets
//! the control's `on_click` skip the click that ends a drag).

use gpui::{
    App, ClickEvent, Entity, InteractiveElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, SharedString, Styled, Window, canvas, point, px,
};

/// A press that moves less than this (in px, either way) is a click, not a drag.
pub const SLOP: f32 = 3.0;

#[derive(Default)]
pub struct PressDrag {
    down: Option<Point<Pixels>>,
    delta: Point<Pixels>,
    dragged: bool,
}

impl PressDrag {
    /// held and moved past the slop
    pub fn dragging(&self) -> bool {
        self.down.is_some() && self.dragged
    }

    /// how far the pointer has moved since the press
    pub fn delta(&self) -> Point<Pixels> {
        self.delta
    }

    /// The press that just ended was a drag (and forget it): a control's `on_click` returns early on it, except for
    /// a keyboard click.
    pub fn take_dragged(state: &Entity<Self>, e: &ClickEvent, cx: &mut App) -> bool {
        let dragged = state.update(cx, |d, _| std::mem::take(&mut d.dragged));
        dragged && !matches!(e, ClickEvent::Keyboard(_))
    }
}

/// The drag state of control `id`, kept between frames.
pub fn state(id: &SharedString, window: &mut Window, cx: &mut App) -> Entity<PressDrag> {
    window.use_keyed_state(SharedString::from(format!("{id}-drag")), cx, |_, _| PressDrag::default())
}

/// whether a move of `delta` is past the slop
pub fn past_slop(delta: Point<Pixels>) -> bool {
    f32::from(delta.x).abs() > SLOP || f32::from(delta.y).abs() > SLOP
}

pub trait PressDragExt: InteractiveElement + ParentElement + Styled + Sized {
    /// Follow the pointer held on this control (`state` from `press_drag::state`); `on_end` gets where a drag was
    /// let go (the pointer's move since the press). The control redraws as the pointer moves.
    fn press_drag(
        self,
        state: &Entity<PressDrag>,
        on_end: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        let d = state.clone();
        let on_end = std::rc::Rc::new(on_end);
        let watch = {
            let d = state.clone();
            // (window listeners, as a scrollbar's: the pointer is followed off the control too)
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = d.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if !phase.bubble() {
                            return;
                        }
                        moved.update(cx, |d, cx| {
                            let Some(at) = d.down else { return };
                            d.delta = point(e.position.x - at.x, e.position.y - at.y);
                            d.dragged |= past_slop(d.delta);
                            if d.dragged {
                                cx.notify();
                            }
                        });
                    });
                    let (up, on_end) = (d.clone(), on_end.clone());
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        if !phase.bubble() || e.button != MouseButton::Left {
                            return;
                        }
                        let ended = up.update(cx, |d, cx| {
                            d.down.take()?;
                            cx.notify();
                            d.dragged.then_some(d.delta)
                        });
                        if let Some(delta) = ended {
                            on_end(delta, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        self.relative()
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                d.update(cx, |d, _| {
                    *d = PressDrag { down: Some(e.position), delta: point(px(0.), px(0.)), dragged: false }
                });
            })
            .child(watch)
    }
}

impl<E: InteractiveElement + ParentElement + Styled> PressDragExt for E {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_move_stays_a_click() {
        assert!(!past_slop(point(px(2.), px(-3.))));
        assert!(past_slop(point(px(-4.), px(0.))));
    }
}
