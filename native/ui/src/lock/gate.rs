//! The layer over the window that asks for a way to unlock: the lock screen (the window under it is not drawn at
//! all while locked, so neither keys nor a screen reader reach it), or the dialog that confirms a change. The core
//! says when to ask and when it was enough; the change that waited is done by the core itself.

use gpui::{
    AppContext, Context, Entity, EventEmitter, FocusHandle, IntoElement, ParentElement, Render, Role, SharedString,
    Styled, Window, div, prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{
    form::{Cancelled, LockForm, Send, Step},
    state::{LockState, Place, error_text},
};
use crate::{
    theme::{ColorRoles, Theme, typescale},
    ui::{Icon, StyledExt, dialog::Dialog, motion},
};

/// A refusal with nothing open to say it in.
pub struct Refused(pub SharedString);

/// What the layer shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asks {
    /// the lock screen
    Unlock,
    /// a change waits; `admin`: only the admin's way will do
    Confirm { admin: bool },
}

pub struct LockGate {
    send: Send,
    form: Entity<LockForm>,
    enabled: bool,
    asks: Option<Asks>,
    /// it is going away (drawn for `motion::EXIT` more)
    leaving: bool,
    /// the keys go to the form (true) or back to where they were (false), when next drawn
    move_focus: Option<bool>,
    /// where the keys were before it asked, and where they go when that is gone
    before: Option<FocusHandle>,
    home: FocusHandle,
}

impl EventEmitter<Refused> for LockGate {}

impl LockGate {
    pub fn new(send: Send, home: FocusHandle, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| LockForm::new(send.clone(), cx));
        cx.subscribe(&form, |this, _, _: &Cancelled, cx| {
            if !this.locked() {
                this.leave(cx);
            } else {
                this.move_focus = Some(true);
            }
            cx.notify();
        })
        .detach();
        Self { send, form, enabled: false, asks: None, leaving: false, move_focus: None, before: None, home }
    }

    pub fn locked(&self) -> bool {
        self.asks == Some(Asks::Unlock) && !self.leaving
    }

    /// It asks for something now.
    pub fn asks(&self) -> bool {
        self.asks.is_some() && !self.leaving
    }

    /// A lock is set and open: it can be locked by hand.
    pub fn can_lock(&self) -> bool {
        self.enabled && !self.locked()
    }

    pub fn lock_now(&self) {
        (self.send)(json!({"cmd": "lock_now"}));
    }

    /// "lock", "lock_confirm", "lock_otp" and "lock_error" from the core.
    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let state = LockState::parse(&v["lock"], Place::Window);
        let (locked, enabled) = (state.locked, state.enabled);
        self.enabled = enabled;
        self.form.update(cx, |f, cx| f.set_state(state, cx));
        if locked && !self.locked() {
            self.open(Asks::Unlock, cx);
        } else if !locked && self.locked() {
            self.leave(cx);
        }
        let open = self.asks.is_some() && !self.leaving;
        match v["ev"].as_str().unwrap_or("") {
            // (the way sent for a change was right: a refusal comes as "lock_error", a code as "lock_otp")
            "lock" if open && !locked && (!enabled || self.form.read(cx).sent) => self.leave(cx),
            "lock_confirm" if !locked => self.open(Asks::Confirm { admin: v["admin"] == Value::Bool(true) }, cx),
            "lock_otp" => {
                if !open {
                    self.open(Asks::Confirm { admin: false }, cx);
                }
                self.form.update(cx, |f, cx| f.answer(v, cx));
                self.move_focus = Some(true);
            }
            "lock_error" => {
                let code = v["code"].as_str().unwrap_or("");
                let (wait, left) = (v["wait"].as_i64().unwrap_or(0), v["left"].as_u64());
                if open {
                    self.form.update(cx, |f, cx| f.answer(v, cx));
                    self.move_focus = Some(true);
                } else {
                    cx.emit(Refused(error_text(code, wait, left).into()));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn open(&mut self, asks: Asks, cx: &mut Context<Self>) {
        self.asks = Some(asks);
        self.leaving = false;
        self.move_focus = Some(true);
        self.form.update(cx, |f, cx| {
            f.confirming = asks != Asks::Unlock;
            f.reset(cx);
        });
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.leaving = true;
        self.move_focus = Some(false);
        // (nothing typed stays behind)
        self.form.update(cx, |f, cx| f.reset(cx));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.leaving {
                    this.leaving = false;
                    this.asks = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn place_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.move_focus.take() {
            Some(true) => {
                // (asked again while it asks: where the keys were is kept)
                if self.before.is_none() {
                    self.before = window.focused(cx);
                }
                self.form.update(cx, |f, cx| f.focus(window, cx));
            }
            Some(false) => {
                let to = self.before.take().unwrap_or_else(|| self.home.clone());
                window.focus(&to, cx);
            }
            None => {}
        }
    }

    fn screen(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let shown = !self.leaving;
        // (a low window: a smaller badge, so the button stays in view)
        let (badge, pad) = if window.viewport_size().height < px(600.) { (56., 16.) } else { (96., 24.) };
        let column = div()
            .w_full()
            .max_w(px(420.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .children(intro(badge, tr("The proxies keep running. Unlock to see and change them"), &c))
            .child(div().w_full().pt(px(8.)).child(self.form.clone()));
        let scroll = crate::ui::focus::scroll("lock-screen", window, cx);
        let page = div()
            .id("lock-screen")
            .role(Role::Main)
            .aria_label(tr("RouteDock is locked"))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .bg(c.surface)
            .child(div().min_h_full().flex().items_center().justify_center().p(px(pad)).child(motion::appear(
                column,
                "lock-column",
                shown,
                motion::From::Below(24.),
            )));
        // (under the title bar: the window can still be moved and closed)
        div()
            .absolute()
            .top(px(48.))
            .bottom_0()
            .left_0()
            .right_0()
            .when(shown, |d| d.occlude())
            .child(motion::scrim(page, "lock-fade", shown))
            .when(shown, |d| d.child(crate::ui::scrollbar::over("lock-screen", &scroll)))
    }

    fn confirm(&self, admin: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let code = self.form.read(cx).step == Step::Code;
        let title = if code { tr("Two-step code") } else { tr("Confirm the change") };
        let why = if admin {
            tr("Only the admin can change settings: confirm with the admin's way")
        } else {
            tr("Settings are changed only after the lock is confirmed")
        };
        let form = self.form.clone();
        let dialog = Dialog::new("lock-confirm", title)
            .shown(!self.leaving)
            .when(!code, |d| d.child(why))
            .child(div().w_full().min_w(px(232.)).pt(px(8.)).child(self.form.clone()));
        div()
            .absolute()
            .inset_0()
            .on_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    form.update(cx, |f, cx| f.cancel(cx));
                }
            })
            .child(dialog)
    }
}

/// What stands over the form where something is locked: the badge (`badge` px), that it is, and `why`.
pub fn intro(badge: f32, why: String, c: &ColorRoles) -> [gpui::AnyElement; 3] {
    [
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(badge))
            .rounded(px(badge * 0.29))
            .bg(c.primary_container)
            .child(Icon::new("lock").size(px(badge / 2.)).color(c.on_primary_container))
            .into_any_element(),
        div()
            .type_style(if badge < 90. { typescale::TITLE_LARGE } else { typescale::HEADLINE_SMALL })
            .text_color(c.on_surface)
            .text_center()
            .child(tr("RouteDock is locked"))
            .into_any_element(),
        div()
            .type_style(typescale::BODY_MEDIUM)
            .text_color(c.on_surface_variant)
            .text_center()
            .child(why)
            .into_any_element(),
    ]
}

impl Render for LockGate {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.place_focus(window, cx);
        let layer = match self.asks {
            None => return div(),
            Some(Asks::Unlock) => self.screen(window, cx).into_any_element(),
            Some(Asks::Confirm { admin }) => self.confirm(admin, cx).into_any_element(),
        };
        div().absolute().inset_0().child(layer)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui::{TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::theme::ThemeSettings;

    type Sent = Rc<RefCell<Vec<Value>>>;

    fn open(cx: &mut TestAppContext) -> (Entity<LockGate>, Sent, FocusHandle, &mut VisualTestContext) {
        // (the language is the whole process's: the same one in every test that sets it)
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        cx.update(|cx| {
            cx.set_global(Theme::build(ThemeSettings::default(), WindowAppearance::Dark));
            crate::ui::text_field::bind_keys(cx);
            crate::ui::menu::bind_keys(cx);
        });
        let sent = Sent::default();
        let (to, home) = (sent.clone(), cx.update(|cx| cx.focus_handle()));
        let h = home.clone();
        let (gate, cx) =
            cx.add_window_view(move |_, cx| LockGate::new(Rc::new(move |v| to.borrow_mut().push(v)), h, cx));
        (gate, sent, home, cx)
    }

    fn lock(locked: bool, wait: i64) -> Value {
        json!({"enabled": true, "locked": locked, "wait": wait, "slots": [
            {"id": "a", "kind": "password", "label": ""}, {"id": "b", "kind": "pin", "label": "Desk"},
            {"id": "r", "kind": "recovery", "label": ""}]})
    }

    fn tell(gate: &Entity<LockGate>, v: Value, cx: &mut VisualTestContext) {
        gate.update(cx, |g, cx| g.core_event(&v, cx));
        cx.run_until_parked();
    }

    fn after(cx: &mut VisualTestContext, t: Duration) {
        cx.executor().advance_clock(t);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_lock_screen_takes_the_keys_and_goes_when_it_opens(cx: &mut TestAppContext) {
        let (gate, sent, home, cx) = open(cx);
        cx.update(|window, cx| window.focus(&home, cx));
        tell(&gate, json!({"ev": "lock", "lock": lock(true, 0)}), cx);
        assert!(gate.read_with(cx, |g, _| g.locked() && !g.can_lock()));
        // (an empty field sends nothing)
        cx.simulate_keystrokes("enter");
        cx.simulate_input("not it");
        cx.simulate_keystrokes("enter enter");
        assert_eq!(*sent.borrow(), [json!({"cmd": "lock_unlock", "kind": "password", "text": "not it"})]);
        sent.borrow_mut().clear();
        // refused: still locked, the keys still in the (empty) field
        let no = json!({"ev": "lock_error", "code": "wrong", "wait": 0, "left": null, "lock": lock(true, 0)});
        tell(&gate, no, cx);
        assert!(gate.read_with(cx, |g, _| g.locked()));
        cx.simulate_input("right");
        cx.simulate_keystrokes("enter");
        assert_eq!(sent.borrow()[0]["text"], "right");
        tell(&gate, json!({"ev": "lock", "lock": lock(false, 0)}), cx);
        assert!(gate.read_with(cx, |g, _| !g.locked() && g.can_lock()));
        assert!(cx.update(|window, _| home.is_focused(window)), "the keys go back");
        after(cx, motion::EXIT);
        assert_eq!(gate.read_with(cx, |g, _| g.asks), None);
    }

    #[gpui::test]
    fn a_change_is_confirmed_with_a_code_or_given_up(cx: &mut TestAppContext) {
        let (gate, sent, _, cx) = open(cx);
        let ask = json!({"ev": "lock_confirm", "admin": false, "lock": lock(false, 0)});
        tell(&gate, ask.clone(), cx);
        assert_eq!(gate.read_with(cx, |g, _| (g.asks, g.locked())), (Some(Asks::Confirm { admin: false }), false));
        // (another window's news does not close it)
        tell(&gate, json!({"ev": "lock", "lock": lock(false, 0)}), cx);
        assert!(gate.read_with(cx, |g, _| !g.leaving));
        cx.simulate_input("pw");
        cx.simulate_keystrokes("enter");
        tell(&gate, json!({"ev": "lock_otp", "lock": lock(false, 0)}), cx);
        cx.simulate_input("123456");
        cx.simulate_keystrokes("enter");
        assert_eq!(sent.borrow()[1], json!({"cmd": "lock_otp", "text": "123456"}));
        tell(&gate, json!({"ev": "lock", "lock": lock(false, 0)}), cx);
        assert!(gate.read_with(cx, |g, _| g.leaving));
        // asked again as it leaves: it stays, from the first step; Escape gives up
        tell(&gate, ask, cx);
        after(cx, motion::EXIT * 2);
        assert!(gate.read_with(cx, |g, cx| g.asks.is_some() && g.form.read(cx).step == Step::Way));
        cx.simulate_keystrokes("escape");
        assert_eq!(sent.borrow().last(), Some(&json!({"cmd": "lock_cancel"})));
        after(cx, motion::EXIT);
        assert_eq!(gate.read_with(cx, |g, _| g.asks), None);
    }

    #[gpui::test]
    fn what_was_shown_is_dots_again(cx: &mut TestAppContext) {
        let (gate, _, _, cx) = open(cx);
        let field = gate.read_with(cx, |g, cx| g.form.read(cx).typed());
        let show = |cx: &mut VisualTestContext| {
            cx.simulate_input("made up");
            field.update(cx, |f, cx| {
                f.reveal();
                cx.notify();
            });
            cx.run_until_parked();
            assert!(field.read_with(cx, |f, _| !f.masked()));
        };
        let gone = |cx: &VisualTestContext| field.read_with(cx, |f, _| f.masked() && f.text().is_empty());
        // the app locks over a change that asks: the same field is on the lock screen
        tell(&gate, json!({"ev": "lock_confirm", "admin": false, "lock": lock(false, 0)}), cx);
        show(cx);
        tell(&gate, json!({"ev": "lock", "lock": lock(true, 0)}), cx);
        assert!(gate.read_with(cx, |g, _| g.locked()) && gone(cx));
        // sent
        show(cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(gone(cx));
        // nothing typed, another way chosen
        field.update(cx, |f, _| f.reveal());
        let form = gate.read_with(cx, |g, _| g.form.clone());
        cx.update(|window, cx| form.update(cx, |f, cx| f.choose("b".into(), window, cx)));
        assert!(gone(cx));
    }

    #[gpui::test]
    fn too_many_tries_wait_for_the_time_told(cx: &mut TestAppContext) {
        let (gate, sent, _, cx) = open(cx);
        tell(&gate, json!({"ev": "lock_error", "code": "wait", "wait": 3, "left": null, "lock": lock(true, 3)}), cx);
        cx.simulate_input("pw");
        cx.simulate_keystrokes("enter");
        assert!(sent.borrow().is_empty());
        for _ in 0..3 {
            after(cx, Duration::from_secs(1));
        }
        cx.simulate_keystrokes("enter");
        assert_eq!(sent.borrow().len(), 1);
    }

    #[gpui::test]
    fn another_way_is_chosen_from_the_list(cx: &mut TestAppContext) {
        let (gate, sent, _, cx) = open(cx);
        tell(&gate, json!({"ev": "lock", "lock": lock(true, 0)}), cx);
        let form = gate.read_with(cx, |g, _| g.form.clone());
        cx.simulate_input("half a password");
        cx.update(|window, cx| form.update(cx, |f, cx| f.choose("b".into(), window, cx)));
        cx.run_until_parked();
        cx.simulate_input("135790");
        cx.simulate_keystrokes("enter");
        assert_eq!(*sent.borrow(), [json!({"cmd": "lock_unlock", "kind": "pin", "text": "135790"})]);
    }

    #[gpui::test]
    fn a_refusal_with_nothing_open_is_told_to_the_window(cx: &mut TestAppContext) {
        let (gate, _, _, cx) = open(cx);
        let told = Rc::new(RefCell::new(0));
        let t = told.clone();
        let _sub = cx.update(|_, cx| cx.subscribe(&gate, move |_, _: &Refused, _| *t.borrow_mut() += 1));
        tell(&gate, json!({"ev": "lock_error", "code": "wiped", "wait": 0, "left": null, "lock": {}}), cx);
        assert_eq!((*told.borrow(), gate.read_with(cx, |g, _| g.asks)), (1, None));
    }
}
