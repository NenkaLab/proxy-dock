//! The window that asks for the app lock before a desktop shortcut's action: the display the mouse is on goes dark
//! and a dialog in its middle says what will be done and takes a way to unlock. Only that action is done; RouteDock
//! stays locked. The system's own approval (Windows Hello, Touch ID) is asked for at once when it is set up. Escape
//! or Cancel gives up.

use std::time::Duration;

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, IntoElement, KeyBinding, ParentElement, Render, Role, SharedString,
    Styled, Task, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    actions, div, prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::Value;

use crate::{
    lock::{
        form::{Cancelled, LockForm, Send, Step},
        state::{LockState, Place},
    },
    panel::link::{Link, Role as As},
    theme::{
        Theme,
        look::{self, Look},
        shape, typescale,
    },
    ui::{Icon, StyledExt, dialog::Dialog, motion},
    win,
};

actions!(ask, [GiveUp]);

const ENV: &str = "ROUTEDOCK_ASK";

/// Whether this process was started to ask.
pub fn wanted() -> bool {
    std::env::var_os(ENV).is_some()
}

pub struct AskView {
    link: Option<Link>,
    /// what will be done
    what: SharedString,
    form: Entity<LockForm>,
    focus: FocusHandle,
    /// the core has said hello
    ready: bool,
    /// the system's approval is still to be asked for by itself
    ask_system: bool,
    move_focus: bool,
    leaving: bool,
    _pump: Task<()>,
}

impl AskView {
    fn new(link: Option<Link>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sender = link.as_ref().map(Link::sender);
        Self::with(link, std::rc::Rc::new(move |v| sender.iter().for_each(|s| s.send(&v))), window, cx)
    }

    /// `send`: where the form sends to
    fn with(link: Option<Link>, send: Send, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| LockForm::new(send, cx));
        form.update(cx, |f, _| f.confirming = true);
        cx.subscribe(&form, |this, _, _: &Cancelled, cx| this.leave(cx)).detach();
        // (Windows' and a key's own windows are not always on top: this one steps down while they ask)
        let mut elsewhere = false;
        cx.observe_in(&form, window, move |_, form, window, cx| {
            let now = form.read(cx).elsewhere();
            if std::mem::replace(&mut elsewhere, now) != now {
                win::on_top(window, !now, cx);
                if !now {
                    window.activate_window();
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let pump = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let drained = this.update(cx, |this, cx| {
                    let events: Vec<Value> = this.link.iter().flat_map(|l| l.events.try_iter()).collect();
                    events.iter().for_each(|v| this.apply(v, cx));
                });
                if drained.is_err() {
                    break;
                }
            }
        });
        Self {
            link,
            what: SharedString::default(),
            form,
            focus,
            ready: false,
            ask_system: true,
            move_focus: false,
            leaving: false,
            _pump: pump,
        }
    }

    fn apply(&mut self, v: &Value, cx: &mut Context<Self>) {
        match v["ev"].as_str().unwrap_or("") {
            "hello" => {
                routedock_core::i18n::apply(v);
                Theme::from_core(&v["settings"]["values"], cx);
                Look::from_core(&v["settings"]["values"], cx);
                self.lock_state(v, cx);
                // (settings that were closed are read now, and everybody is told again: that one asks nothing)
                if let Some(what) = v["ask"].as_str() {
                    self.what = what.to_string().into();
                    self.form.update(cx, |f, cx| {
                        f.button = Some(tr("Unlock and run").into());
                        f.prefer("hello", cx);
                    });
                    self.move_focus = true;
                    self.ready = true;
                }
            }
            "ask" => self.what = v["text"].as_str().unwrap_or("").to_string().into(),
            "settings" => {
                Theme::from_core(&v["settings"]["values"], cx);
                Look::from_core(&v["settings"]["values"], cx);
            }
            "language" => routedock_core::i18n::apply(v),
            "lock" | "lock_otp" | "lock_error" => {
                self.lock_state(v, cx);
                self.form.update(cx, |f, cx| f.answer(v, cx));
                self.move_focus = true;
            }
            "ask_done" | "close_window" => self.leave(cx),
            _ => {}
        }
        cx.notify();
    }

    fn lock_state(&mut self, v: &Value, cx: &mut Context<Self>) {
        let state = LockState::parse(&v["lock"], Place::Tray);
        self.form.update(cx, |f, cx| f.set_state(state, cx));
    }

    /// Fades away, then the process ends (the core forgets the action when the connection closes).
    fn leave(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.leaving, true) {
            return;
        }
        cx.notify();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
}

impl Render for AskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = look::frame(window, cx);
        if std::mem::take(&mut self.move_focus) {
            self.form.update(cx, |f, cx| f.focus(window, cx));
        }
        // (once the window is drawn, so what is asked for is seen behind the system's prompt)
        if self.ready && std::mem::take(&mut self.ask_system) {
            let form = self.form.downgrade();
            window.on_next_frame(move |window, cx| {
                let _ = form.update(cx, |f, cx| f.ask_system(window, cx));
            });
        }
        let c = *Theme::colors(cx);
        let code = self.form.read(cx).step == Step::Code;
        let action = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(16.))
            .rounded(shape::LARGE)
            .bg(c.surface_container_highest)
            .child(Icon::new("bolt").size(px(24.)).color(c.primary))
            .child(
                div()
                    .min_w(px(0.))
                    .type_style(typescale::BODY_LARGE)
                    .text_color(c.on_surface)
                    .debug_selector(|| "ask-what".into())
                    .child(self.what.clone()),
            );
        let why = tr("Unlock to do this. Everything else stays locked");
        let dialog = Dialog::new("ask", if code { tr("Two-step code") } else { tr("RouteDock is locked") })
            .badge("lock")
            .shown(!self.leaving)
            .child(why)
            .child(action)
            .child(div().w_full().min_w(px(352.)).pt(px(8.)).child(self.form.clone()));
        div()
            .id("ask-window")
            .role(Role::Window)
            .aria_label(tr("RouteDock is locked"))
            .key_context("Ask")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &GiveUp, _, cx| this.form.update(cx, |f, cx| f.cancel(cx))))
            .on_action(cx.listener(|_, _: &crate::FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &crate::FocusPrev, window, cx| window.focus_prev(cx)))
            .size_full()
            .relative()
            .font_family(font)
            .text_color(c.on_surface)
            .type_style(typescale::BODY_MEDIUM)
            .when(self.ready, |d| d.child(dialog))
    }
}

/// Opens the window over the whole display the mouse is on.
pub fn open(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", GiveUp, Some("Ask"))]);
    let link = match Link::connect_as(As::Ask) {
        Ok(l) => Some(l),
        Err(e) => {
            eprintln!("ask: no core ({e})");
            return cx.quit();
        }
    };
    let Some(display) = cx.primary_display() else { return cx.quit() };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(display.bounds())),
        titlebar: Some(TitlebarOptions {
            title: Some("RouteDock".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(gpui::WindowDecorations::Client),
        app_id: Some("routedock".into()),
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        is_movable: false,
        focus: true,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        win::cover_display(window, cx);
        cx.new(|cx| AskView::new(link, window, cx))
    })
    .detach_and_log_err(cx);
    cx.activate(true);
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{TestAppContext, WindowAppearance};
    use serde_json::json;

    use super::*;
    use crate::theme::ThemeSettings;

    #[gpui::test]
    fn it_says_what_it_asks_for_and_escape_gives_up(cx: &mut TestAppContext) {
        routedock_core::i18n::apply(&json!({"language": "ko"}));
        cx.update(|cx| {
            cx.set_global(Theme::build(ThemeSettings::default(), WindowAppearance::Dark));
            crate::ui::text_field::bind_keys(cx);
            cx.bind_keys([KeyBinding::new("escape", GiveUp, Some("Ask"))]);
        });
        let sent = Rc::new(RefCell::new(Vec::<Value>::new()));
        let to = sent.clone();
        let (ask, cx) =
            cx.add_window_view(|window, cx| AskView::with(None, Rc::new(move |v| to.borrow_mut().push(v)), window, cx));
        let lock = json!({"enabled": true, "locked": true, "tray_locked": true, "slots": [
            {"id": "a", "kind": "password", "label": ""}, {"id": "b", "kind": "pin", "label": ""}]});
        let tell = |v: Value, cx: &mut gpui::VisualTestContext| {
            ask.update(cx, |a, cx| a.apply(&v, cx));
            cx.run_until_parked();
        };
        assert!(cx.debug_bounds("ask-what").is_none());
        tell(json!({"ev": "hello", "language": "ko", "ask": "one", "lock": lock}), cx);
        assert!(cx.debug_bounds("ask-what").is_some());
        // another shortcut meanwhile
        tell(json!({"ev": "ask", "text": "two"}), cx);
        assert_eq!(ask.read_with(cx, |a, _| a.what.clone()), "two");
        cx.simulate_input("pw");
        cx.simulate_keystrokes("enter");
        assert_eq!(*sent.borrow(), [json!({"cmd": "lock_unlock", "kind": "password", "text": "pw"})]);
        // refused: it asks on, the keys in the field
        tell(json!({"ev": "lock_error", "code": "wrong", "wait": 0, "left": null, "lock": lock}), cx);
        assert!(!ask.read_with(cx, |a, _| a.leaving));
        cx.simulate_input("p");
        cx.simulate_keystrokes("escape");
        assert_eq!(sent.borrow().last(), Some(&json!({"cmd": "lock_cancel"})));
        assert!(ask.read_with(cx, |a, _| a.leaving));
    }

    #[gpui::test]
    fn the_systems_approval_comes_first(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::build(ThemeSettings::default(), WindowAppearance::Dark)));
        let form = cx.new(|cx| LockForm::new(Rc::new(|_| {}), cx));
        let state = json!({"enabled": true, "tray_locked": true, "policy": {"tray_slot": "a"}, "slots": [
            {"id": "a", "kind": "pin", "label": ""}, {"id": "h", "kind": "hello", "label": ""}]});
        form.update(cx, |f, cx| {
            f.set_state(LockState::parse(&state, Place::Tray), cx);
            assert_eq!(f.way().unwrap().id, "a");
            f.prefer("yubikey", cx);
            assert_eq!(f.way().unwrap().id, "a");
            f.prefer("hello", cx);
            assert_eq!(f.way().unwrap().id, "h");
        });
    }
}
