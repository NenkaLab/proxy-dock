//! A field that takes a key combination: a click (or Enter, Space) starts it waiting, the keys pressed then go to its
//! owner before anything else in the app acts on them. Escape stops it; Tab moves on, as everywhere.

use gpui::{
    App, ElementId, IntoElement, Keystroke, ParentElement, RenderOnce, Role, SharedString, Styled, Subscription,
    Window, div, prelude::*, px,
};

use super::{
    StyledExt,
    field::{self, FieldExt, Look},
    focus, focus_ring_inside,
};
use crate::theme::{Theme, typescale};

/// Whether it was one (the field stops waiting).
type OnKeys = std::rc::Rc<dyn Fn(&Keystroke, &mut Window, &mut App) -> bool>;

#[derive(IntoElement)]
pub struct KeyField {
    id: SharedString,
    label: SharedString,
    value: SharedString,
    /// what it says while it waits
    waiting: SharedString,
    supporting: SharedString,
    error: bool,
    disabled: bool,
    on_keys: Option<OnKeys>,
}

impl KeyField {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value: value.into(),
            waiting: SharedString::default(),
            supporting: SharedString::default(),
            error: false,
            disabled: false,
            on_keys: None,
        }
    }

    pub fn waiting(mut self, text: impl Into<SharedString>) -> Self {
        self.waiting = text.into();
        self
    }

    /// The text under it, and whether it says what is wrong.
    pub fn supporting(mut self, text: impl Into<SharedString>, error: bool) -> Self {
        self.supporting = text.into();
        self.error = error;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_keys(mut self, f: impl Fn(&Keystroke, &mut Window, &mut App) -> bool + 'static) -> Self {
        self.on_keys = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for KeyField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let handle = focus::handle(&self.id, window, cx);
        let kept =
            window.use_keyed_state(SharedString::from(format!("{}-keys", self.id)), cx, |_, _| None::<Subscription>);
        // (the keys went elsewhere: it no longer waits)
        if kept.read(cx).is_some() && (self.disabled || !handle.is_focused(window)) {
            kept.update(cx, |k, _| *k = None);
        }
        let waits = kept.read(cx).is_some();
        let look = Look { active: waits, error: self.error, disabled: self.disabled, in_row: false };
        let shown = if waits { self.waiting } else { self.value.clone() };
        let label_id = ElementId::Name(format!("{}-label", self.id).into());
        let (stop, on_keys, own) = (kept.downgrade(), self.on_keys, handle.clone());
        let start = move |window: &mut Window, cx: &mut App| {
            let Some(on_keys) = on_keys.clone() else { return };
            window.focus(&own, cx);
            let (stop2, own) = (stop.clone(), own.clone());
            let sub = cx.intercept_keystrokes(move |e, window, cx| {
                let k = &e.keystroke;
                let m = k.modifiers;
                let plain = !(m.control || m.alt || m.platform);
                if !own.is_focused(window) || (plain && k.key == "tab") {
                    return;
                }
                cx.stop_propagation();
                if (plain && k.key == "escape") || on_keys(k, window, cx) {
                    // (not while it is being called)
                    let stop = stop2.clone();
                    cx.defer(move |cx| {
                        let _ = stop.update(cx, |k, cx| {
                            *k = None;
                            cx.notify();
                        });
                    });
                    window.refresh();
                }
            });
            let _ = stop.update(cx, |k, cx| {
                *k = Some(sub);
                cx.notify();
            });
        };
        let quiet = look.supporting(&c);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id(self.id)
                    .role(Role::Button)
                    .aria_label(self.label.clone())
                    .aria_description(shown.clone())
                    .when(!self.disabled, |d| d.track_focus(&handle.tab_stop(true)).cursor_pointer())
                    .field(look, &c)
                    .focus_visible(move |s| s.shadow(focus_ring_inside(&c)))
                    .child(
                        div()
                            .pt(field::value_top())
                            .truncate()
                            .when(waits, |d| d.text_color(c.on_surface_variant))
                            .child(shown.clone()),
                    )
                    .child(field::label(label_id, self.label, look.label(&c), !shown.is_empty()))
                    .when(!self.disabled, |d| d.on_click(move |_, window, cx| start(window, cx))),
            )
            .when(!self.supporting.is_empty(), |d| {
                d.child(
                    div().px(px(field::PAD)).type_style(typescale::BODY_SMALL).text_color(quiet).child(self.supporting),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{Context, KeyUpEvent, Render, TestAppContext, actions};

    use super::*;

    actions!(key_field_test, [Shut]);

    #[derive(Clone, Default)]
    struct Host {
        got: Rc<RefCell<Vec<String>>>,
        shut: Rc<RefCell<bool>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (got, shut) = (self.got.clone(), self.shut.clone());
            div().size_full().on_action(move |_: &Shut, _, _| *shut.borrow_mut() = true).child(
                KeyField::new("k", "Key", "").waiting("…").on_keys(move |k, _, _| {
                    got.borrow_mut().push(k.key.clone());
                    k.modifiers.control
                }),
            )
        }
    }

    #[gpui::test]
    fn it_takes_the_keys_before_the_app_does(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.bind_keys([gpui::KeyBinding::new("ctrl-q", Shut, None)]);
        });
        let host = Host::default();
        let (_, cx) = cx.add_window_view(|_, _| host.clone());
        cx.update(|window, cx| window.focus_next(cx));
        // (it has the focus and does not wait yet)
        cx.simulate_keystrokes("a");
        assert!(host.got.borrow().is_empty());
        cx.simulate_keystrokes("enter");
        cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse("enter").unwrap() });
        cx.run_until_parked();
        cx.simulate_keystrokes("a ctrl-q");
        cx.run_until_parked();
        assert_eq!((host.got.borrow().join(","), *host.shut.borrow()), ("a,q".into(), false));
        // (it was one: the next goes to the app)
        cx.simulate_keystrokes("ctrl-q");
        assert!(*host.shut.borrow() && host.got.borrow().len() == 2);
    }
}
