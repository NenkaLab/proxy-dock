//! A mark on something a search led to: what it is on is scrolled to the middle of the view and takes the keyboard,
//! and a tint lights it up and fades. A list item has one with `ListItem::mark`, anything else with `around`.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Pixels, ScrollHandle, SharedString, Styled, Window, canvas, div, point, px,
};

use super::focus;
use crate::theme::{Theme, shape};

/// how long it is lit; its owner drops it after
pub const LIT: Duration = Duration::from_millis(2000);
const TINT: f32 = 0.16;

#[derive(Clone)]
pub struct Mark {
    /// a new one lights up anew
    id: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// it was scrolled to / given the keyboard
    placed: Rc<Cell<bool>>,
    focused: Rc<Cell<bool>>,
}

/// How bright it is, from 0 to 1, `t` of its time gone: up quickly, held, and slowly gone.
fn light(t: f32) -> f32 {
    ((t / 0.08).min(1.0)).min(((1.0 - t) / 0.45).clamp(0.0, 1.0))
}

/// How far to scroll for `item` to be in the middle of `view` (its top at the top, if it is higher).
fn to_middle(view: Bounds<Pixels>, item: Bounds<Pixels>) -> Pixels {
    view.top() - item.top() + ((view.size.height - item.size.height) / 2.).max(px(0.))
}

impl Mark {
    /// `scroll`: what it is found in scrolls with this.
    pub fn new(id: usize, scroll: &ScrollHandle, cx: &mut App) -> Self {
        let focus = cx.focus_handle();
        Self { id, focus, scroll: scroll.clone(), placed: Rc::default(), focused: Rc::default() }
    }

    /// It was drawn on something.
    #[cfg(test)]
    pub fn seen(&self) -> bool {
        self.focused.get()
    }

    /// Gives the keyboard to `own`, or to the first control in what `track` was given.
    pub(super) fn take_keys(&self, own: Option<&FocusHandle>, window: &Window) {
        if self.focused.replace(true) {
            return;
        }
        match own.cloned() {
            Some(own) => window.on_next_frame(move |window, cx| window.focus(&own, cx)),
            None => focus::enter(&self.focus, window),
        }
    }

    pub(super) fn track<E: InteractiveElement>(&self, el: E) -> E {
        el.track_focus(&self.focus)
    }

    /// The tint, over all of what it is in (`shape`: its corners); it also tells where that is.
    pub(super) fn tint(&self, shape: impl Fn(gpui::Div) -> gpui::Div, cx: &App) -> AnyElement {
        let color = Theme::colors(cx).primary;
        let (placed, scroll) = (self.placed.clone(), self.scroll.clone());
        let place = canvas(
            move |b, window, _| {
                if !placed.replace(true) {
                    window.on_next_frame(move |window, _| {
                        scroll.set_offset(scroll.offset() + point(px(0.), to_middle(scroll.bounds(), b)));
                        window.refresh();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let tint = shape(div().absolute().inset_0()).child(place.absolute().size_full());
        if cx.reduce_motion() {
            return tint.bg(color.opacity(TINT)).into_any_element();
        }
        let id = SharedString::from(format!("mark-{}", self.id));
        tint.with_animation(id, Animation::new(LIT), move |d, t| d.bg(color.opacity(TINT * light(t))))
            .into_any_element()
    }
}

/// `el` with `mark` on it, if there is one.
pub fn around(el: impl IntoElement, mark: Option<Mark>, window: &Window, cx: &App) -> AnyElement {
    let Some(mark) = mark else { return el.into_any_element() };
    mark.take_keys(None, window);
    mark.track(div().relative()).child(el).child(mark.tint(|d| d.rounded(shape::LARGE), cx)).into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn it_lights_up_and_goes() {
        assert_eq!((light(0.0), light(0.3), light(1.0)), (0.0, 1.0, 0.0));
        assert!(light(0.8) < light(0.6));
    }

    #[test]
    fn what_was_found_comes_to_the_middle() {
        let at = |y: f32, h: f32| Bounds::new(point(px(0.), px(y)), size(px(10.), px(h)));
        assert_eq!(to_middle(at(100., 400.), at(900., 100.)), px(-650.));
        assert_eq!(to_middle(at(100., 400.), at(900., 600.)), px(-800.));
    }
}
