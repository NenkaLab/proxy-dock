//! Moving the keyboard focus: a dialog keeps Tab inside it (`trap`), and a group of choices is one Tab stop whose
//! items the arrow keys go through (`Roving`; M3's keyboard rules for button groups, lists and the rail).

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, FocusHandle, InteractiveElement, KeyDownEvent, Pixels, ScrollHandle, SharedString, Window, point, px,
};

/// Focuses the next (or the previous) tab stop inside `within`, going round at its ends.
fn step(within: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    let mut first = None;
    // (GPUI goes through the whole window: on until it is inside again)
    loop {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let now = window.focused(cx);
        if within.contains_focused(window, cx) && now.as_ref() != Some(within) {
            return;
        }
        if now.is_none() || first == now {
            // (nothing in it takes the focus)
            return window.focus(within, cx);
        }
        first = first.or(now);
    }
}

/// Keeps Tab and Shift+Tab inside `el`, whose own focus is `focus`.
pub fn trap<E: InteractiveElement>(el: E, focus: &FocusHandle) -> E {
    let (next, prev) = (focus.clone(), focus.clone());
    el.track_focus(focus)
        .on_action(move |_: &crate::FocusNext, window, cx| step(&next, true, window, cx))
        .on_action(move |_: &crate::FocusPrev, window, cx| step(&prev, false, window, cx))
}

/// Focuses the first control in `within`, which is drawn.
pub fn first(within: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus(within, cx);
    step(within, true, window, cx);
}

/// Focuses the first control in `within` once it is drawn, unless something in it has the focus by then.
pub fn enter(within: &FocusHandle, window: &Window) {
    let within = within.clone();
    window.on_next_frame(move |window, cx| {
        if within.is_rendered(window) && !within.contains_focused(window, cx) {
            first(&within, window, cx);
        }
    });
}

/// Another page is shown in `within`: its first control takes the focus from wherever in there it was.
pub fn enter_page(within: &FocusHandle, window: &Window) {
    let within = within.clone();
    window.on_next_frame(move |window, cx| {
        if within.is_rendered(window) {
            first(&within, window, cx);
        }
    });
}

/// The focus of the control `id`, kept between frames.
pub fn handle(id: &str, window: &mut Window, cx: &mut App) -> FocusHandle {
    window.use_keyed_state(SharedString::from(format!("{id}-focus")), cx, |_, cx| cx.focus_handle()).read(cx).clone()
}

/// The focus is on `focus` and shows: the keyboard was used last.
pub fn shown(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// The scroll place of the element `id`, kept between frames.
pub fn scroll(id: &str, window: &mut Window, cx: &mut App) -> ScrollHandle {
    window.use_keyed_state(SharedString::from(format!("{id}-scroll")), cx, |_, _| ScrollHandle::new()).read(cx).clone()
}

/// Where an item was last drawn (it writes this as it is).
pub type Place = Rc<Cell<Bounds<Pixels>>>;

/// How far to move a scrolled list down for `item` to be whole in `view` (0: it is).
fn into_view(view: Bounds<Pixels>, item: Bounds<Pixels>) -> Pixels {
    let (above, below) = (view.top() - item.top(), item.bottom() - view.bottom());
    if above > px(0.) {
        above
    } else if below > px(0.) {
        -below
    } else {
        px(0.)
    }
}

/// Which arrows go through a group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    Row,
    Column,
}

/// The item `key` goes to from item `at` of `n`, round at the ends if `round`.
fn target(key: &str, axis: Axis, round: bool, at: usize, n: usize) -> Option<usize> {
    let (back, on) = match axis {
        Axis::Row => ("left", "right"),
        Axis::Column => ("up", "down"),
    };
    match key {
        _ if n == 0 => None,
        k if k == on => Some(if at + 1 < n {
            at + 1
        } else if round {
            0
        } else {
            at
        }),
        k if k == back => Some(if at > 0 {
            at - 1
        } else if round {
            n - 1
        } else {
            0
        }),
        "home" => Some(0),
        "end" => Some(n - 1),
        _ => None,
    }
}

/// A group's items: `handle(i)` for item `i` to track, `keys` on what holds them.
pub struct Roving {
    axis: Axis,
    round: bool,
    items: Vec<(FocusHandle, Place)>,
    /// what the items scroll in: the one the keys come to is brought into view
    scroll: Option<ScrollHandle>,
}

impl Roving {
    /// One Tab stop for the items `ids`: the one with the focus, else the `selected` one, else the first.
    pub fn new(ids: &[SharedString], selected: Option<usize>, axis: Axis, window: &mut Window, cx: &mut App) -> Self {
        let handles: Vec<_> = ids.iter().map(|id| handle(id, window, cx)).collect();
        let stop = handles.iter().position(|h| h.is_focused(window)).or(selected).unwrap_or(0);
        let items = handles.into_iter().enumerate().map(|(i, h)| (h.tab_stop(i == stop), Place::default())).collect();
        Self { axis, round: true, items, scroll: None }
    }

    /// Every item a Tab stop as well (navigation).
    pub fn every(ids: &[SharedString], axis: Axis, window: &mut Window, cx: &mut App) -> Self {
        let items = ids.iter().map(|id| (handle(id, window, cx).tab_stop(true), Place::default())).collect();
        Self { axis, round: true, items, scroll: None }
    }

    /// The arrows stop at the ends (tabs).
    pub fn ends(mut self) -> Self {
        self.round = false;
        self
    }

    pub fn scroll(mut self, scroll: Option<ScrollHandle>) -> Self {
        self.scroll = scroll;
        self
    }

    /// item `i`'s focus
    pub fn handle(&self, i: usize) -> FocusHandle {
        self.items[i].0.clone()
    }

    /// where item `i` is to say it was drawn (needed in what scrolls)
    pub fn place(&self, i: usize) -> Place {
        self.items[i].1.clone()
    }

    pub fn keys<E: InteractiveElement>(self, el: E) -> E {
        el.on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let Some(at) = self.items.iter().position(|(h, _)| h.is_focused(window)) else { return };
            if let Some(to) = target(&e.keystroke.key, self.axis, self.round, at, self.items.len()) {
                cx.stop_propagation();
                let (focus, place) = &self.items[to];
                window.focus(focus, cx);
                if let Some(s) = &self.scroll {
                    s.set_offset(s.offset() + point(px(0.), into_view(s.bounds(), place.get())));
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_scrolls_no_more_than_it_has_to() {
        let at = |y: f32, h: f32| Bounds::new(point(px(0.), px(y)), gpui::size(px(10.), px(h)));
        let view = at(100., 200.);
        assert_eq!(into_view(view, at(150., 56.)), px(0.));
        assert_eq!(into_view(view, at(60., 56.)), px(40.));
        assert_eq!(into_view(view, at(290., 56.)), px(-46.));
    }

    #[test]
    fn the_arrows_go_round_a_group() {
        assert_eq!(target("right", Axis::Row, true, 2, 3), Some(0));
        assert_eq!(target("left", Axis::Row, true, 0, 3), Some(2));
        assert_eq!(target("down", Axis::Column, true, 0, 3), Some(1));
        assert_eq!(
            (target("end", Axis::Column, true, 0, 3), target("home", Axis::Column, true, 2, 3)),
            (Some(2), Some(0))
        );
        assert_eq!(target("right", Axis::Row, false, 2, 3), Some(2));
        // (the other axis is not the group's)
        assert_eq!((target("down", Axis::Row, true, 0, 3), target("right", Axis::Row, true, 0, 0)), (None, None));
    }
}
