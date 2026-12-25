//! A way to unlock being given: which one (a drop-down when there are several), its field, a key file's path or a
//! button for what asks for itself, then the second step's code when the core wants one. The same form is on the
//! lock screen and in the confirmation of a change; what is typed is cleared as it is sent.

use std::{rc::Rc, time::Duration};

use gpui::{
    AppContext, Bounds, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Pixels, Render, SharedString, Styled, Subscription, Window, anchored, deferred, div, prelude::*, px,
};
use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{
    device,
    state::{LockState, Way, error_text, with_hello},
};
use crate::{
    theme::{Theme, typescale},
    ui::{
        Button, ButtonSize, ButtonStyle, StyledExt,
        menu::{ContextMenu, MenuEntry},
        motion, select,
        text_field::{TextChanged, TextField},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Way,
    /// the two-step code
    Code,
}

/// The user gave up (the core was told).
pub struct Cancelled;

pub type Send = Rc<dyn Fn(Value)>;

pub struct LockForm {
    send: Send,
    own: FocusHandle,
    state: LockState,
    pub step: Step,
    /// the chosen way's id (kept while the window runs; None or gone: the first)
    pick: Option<String>,
    /// what is typed, a key file's path, the two-step code
    secret: Entity<TextField>,
    path: Entity<TextField>,
    code: Entity<TextField>,
    /// a change is being confirmed: it can be cancelled (the lock screen cannot)
    pub confirming: bool,
    /// what the button says instead of its own words
    pub button: Option<SharedString>,
    error: Option<SharedString>,
    /// refusals so far (each shakes the form)
    refused: usize,
    /// seconds before the next try, counted down here
    wait: i64,
    ticking: bool,
    /// the system or a key is asking the user
    asking: Option<SharedString>,
    choosing_file: bool,
    /// sent, and not answered yet
    pub sent: bool,
    menu: Option<(Entity<ContextMenu>, Bounds<Pixels>, Subscription)>,
    _typed: [Subscription; 3],
}

impl EventEmitter<Cancelled> for LockForm {}

impl LockForm {
    pub fn new(send: Send, cx: &mut Context<Self>) -> Self {
        let secret = cx.new(|cx| TextField::new("", cx));
        let path = cx.new(|cx| TextField::new("", cx));
        let code = cx.new(|cx| TextField::new("", cx));
        // (typing again: the refusal has been read, and the button follows)
        let typed = [&secret, &path, &code].map(|f| {
            cx.subscribe(f, |this, _, _: &TextChanged, cx| {
                if this.wait == 0 {
                    this.say(None, cx);
                }
                cx.notify();
            })
        });
        Self {
            send,
            own: cx.focus_handle(),
            state: LockState::default(),
            step: Step::Way,
            pick: None,
            secret,
            path,
            code,
            confirming: false,
            button: None,
            error: None,
            refused: 0,
            wait: 0,
            ticking: false,
            asking: None,
            choosing_file: false,
            sent: false,
            menu: None,
            _typed: typed,
        }
    }

    pub fn set_send(&mut self, send: Send) {
        self.send = send;
    }

    /// The lock as the core last told it.
    pub fn set_state(&mut self, state: LockState, cx: &mut Context<Self>) {
        self.state = state;
        self.relabel(cx);
        self.set_wait(self.state.wait, cx);
        cx.notify();
    }

    /// From the start: nothing typed, no refusal (the chosen way stays).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.step = Step::Way;
        self.sent = false;
        self.menu = None;
        self.clear(cx);
        if self.wait == 0 {
            self.say(None, cx);
        }
        cx.notify();
    }

    /// A way was right: the code now. (After a wrong code this comes again: its refusal stays.)
    fn ask_code(&mut self, cx: &mut Context<Self>) {
        self.sent = false;
        if self.step != Step::Code {
            self.step = Step::Code;
            self.clear(cx);
            self.say(None, cx);
        }
        cx.notify();
    }

    /// The core's answer to what was sent: "lock_otp" or "lock_error".
    pub fn answer(&mut self, v: &Value, cx: &mut Context<Self>) {
        match v["ev"].as_str().unwrap_or("") {
            "lock_otp" => self.ask_code(cx),
            "lock_error" => {
                let (code, wait) = (v["code"].as_str().unwrap_or(""), v["wait"].as_i64().unwrap_or(0));
                self.refuse(code, wait, v["left"].as_u64(), cx);
            }
            _ => {}
        }
    }

    /// Another window (the system's, a key's, a file dialog) has the user for now.
    pub fn elsewhere(&self) -> bool {
        self.asking.is_some() || self.choosing_file
    }

    fn refuse(&mut self, code: &str, wait: i64, left: Option<u64>, cx: &mut Context<Self>) {
        self.sent = false;
        if code == "otp_missing" {
            self.step = Step::Way;
        }
        self.refused += 1;
        self.say(Some(error_text(code, wait, left).into()), cx);
        cx.notify();
    }

    /// The keys to the field shown, or to the form itself when nothing is typed (Enter then asks the device).
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = if self.asks_itself() { self.own.clone() } else { self.field().read(cx).focus_handle(cx) };
        window.focus(&handle, cx);
    }

    pub fn way(&self) -> Option<&Way> {
        let picked = self.state.ways.iter().find(|w| Some(&w.id) == self.pick.as_ref());
        picked.or(self.state.ways.first())
    }

    fn kind(&self) -> &str {
        self.way().map_or("password", |w| &w.kind)
    }

    /// the field of the step and way shown (a way that asks for itself shows none)
    fn field(&self) -> &Entity<TextField> {
        match (self.step, self.kind()) {
            (Step::Code, _) => &self.code,
            (_, "keyfile") => &self.path,
            _ => &self.secret,
        }
    }

    #[cfg(test)]
    pub fn typed(&self) -> Entity<TextField> {
        self.field().clone()
    }

    fn asks_itself(&self) -> bool {
        self.step == Step::Way && self.way().is_some_and(Way::asks_itself)
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        for f in [&self.secret, &self.code] {
            f.update(cx, |f, cx| {
                f.set_text("", cx);
                f.conceal();
            });
        }
    }

    /// the fields' names, in the language as it is now and for the way chosen
    fn relabel(&mut self, cx: &mut Context<Self>) {
        let title = self.way().map_or_else(|| tr("Password"), |w| w.title.clone());
        // (a phrase is long and written down: better seen while it is typed)
        let hidden = self.kind() != "recovery";
        self.secret.update(cx, |f, _| {
            f.set_label(title);
            f.set_secret(hidden);
        });
        self.path.update(cx, |f, _| f.set_label(tr("Key file")));
        self.code.update(cx, |f, _| f.set_label(tr("Code")));
    }

    /// what is wrong (under the field, which takes the error's colours), or nothing
    fn say(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        for f in [&self.secret, &self.path, &self.code] {
            let error = error.clone();
            f.update(cx, |f, cx| {
                let wrong = error.is_some();
                f.set_supporting(error, wrong);
                cx.notify();
            });
        }
        self.error = error;
    }

    fn set_wait(&mut self, secs: i64, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.wait, secs);
        if secs == 0 {
            if was > 0 {
                self.say(None, cx);
            }
            return;
        }
        self.say(Some(error_text("wait", secs, None).into()), cx);
        if std::mem::replace(&mut self.ticking, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go_on = this.update(cx, |this, cx| {
                    let left = (this.wait - 1).max(0);
                    this.ticking = left > 0;
                    this.set_wait(left, cx);
                    cx.notify();
                    left > 0
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn ready(&self, cx: &Context<Self>) -> bool {
        self.wait == 0
            && !self.sent
            && self.asking.is_none()
            && (self.asks_itself() || !self.field().read(cx).text().is_empty())
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        if self.asks_itself() {
            self.ask_device(window, cx);
            return;
        }
        let text = self.field().read(cx).text().to_string();
        (self.send)(match self.step {
            Step::Way => json!({"cmd": "lock_unlock", "kind": self.kind(), "text": text}),
            Step::Code => json!({"cmd": "lock_otp", "text": text.trim()}),
        });
        self.sent = true;
        self.clear(cx);
        self.say(None, cx);
        cx.notify();
    }

    fn ask_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.kind().to_string();
        let answer = device::ask(&kind, &self.state, window);
        self.say(None, cx);
        self.asking = Some(device::waiting(&kind).into());
        cx.spawn(async move |this, cx| {
            let answer = cx.background_spawn(async move { answer.recv().unwrap_or(Err("key_failed")) }).await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(text) => {
                        (this.send)(json!({"cmd": "lock_unlock", "kind": kind, "text": text.as_str()}));
                        this.sent = true;
                    }
                    Err(code) => this.refuse(code, 0, None, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Offers a way of this kind first, when there is one.
    pub fn prefer(&mut self, kind: &str, cx: &mut Context<Self>) {
        if let Some(w) = self.state.ways.iter().find(|w| w.kind == kind) {
            self.pick = Some(w.id.clone());
            self.relabel(cx);
            cx.notify();
        }
    }

    /// The system's own approval is asked for without a press, when it is the way shown.
    pub fn ask_system(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step == Step::Way && self.kind() == "hello" {
            self.submit(window, cx);
        }
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Key file").into()),
        });
        self.choosing_file = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let chosen = paths.await.ok().and_then(Result::ok).flatten().and_then(|p| p.into_iter().next());
            let _ = this.update(cx, |this, cx| {
                this.choosing_file = false;
                cx.notify();
                let Some(path) = chosen else { return };
                this.path.update(cx, |f, cx| f.set_text(&path.to_string_lossy(), cx));
                this.say(None, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        (self.send)(json!({"cmd": "lock_cancel"}));
        self.reset(cx);
        cx.emit(Cancelled);
    }

    /// Another way is chosen: its field, empty, and the keys in it.
    pub fn choose(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.pick = Some(id);
        self.reset(cx);
        self.relabel(cx);
        self.focus(window, cx);
    }

    fn open_menu(&mut self, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.entity().downgrade();
        let current = self.way().map(|w| w.id.clone());
        let entries = self
            .state
            .ways
            .iter()
            .map(|w| {
                let (form, id) = (form.clone(), w.id.clone());
                MenuEntry::item(w.title.clone(), move |window, cx| {
                    let _ = form.update(cx, |f, cx| f.choose(id.clone(), window, cx));
                })
                .icon(w.icon())
                .checked(Some(&w.id) == current.as_ref())
            })
            .collect();
        let lit = self.state.ways.iter().position(|w| Some(&w.id) == current.as_ref()).unwrap_or(0);
        let menu = cx.new(|cx| ContextMenu::new(entries, window, cx).min_width(at.size.width).highlight(lit));
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.menu = None;
            this.focus(window, cx);
            cx.notify();
        });
        self.menu = Some((menu, at, sub));
        cx.notify();
    }
}

impl Render for LockForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let itself = self.asks_itself();
        let ready = self.ready(cx);
        let several = self.step == Step::Way && self.state.ways.len() > 1;
        let button = match (self.step, self.kind()) {
            (Step::Code, _) => tr("Check"),
            (_, "hello") => with_hello("Use {name}"),
            _ if itself => tr("Use the key"),
            _ if self.button.is_some() => self.button.clone().unwrap_or_default().to_string(),
            _ if self.confirming => tr("Confirm the change"),
            _ => tr("Unlock"),
        };
        let note = |text: SharedString, color| div().type_style(typescale::BODY_MEDIUM).text_color(color).child(text);
        let field = div().flex().items_start().gap(px(8.)).child(self.field().clone()).when(
            self.step == Step::Way && self.kind() == "keyfile",
            |d| {
                d.child(
                    Button::new("lock-file", tr("Choose..."))
                        .icon("folder_open")
                        .size(ButtonSize::Medium)
                        .style(ButtonStyle::Tonal)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
                )
            },
        );
        let form = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .when(several, |d| {
                d.child(
                    select::Select::new(
                        "lock-way",
                        tr("Way to unlock"),
                        self.way().map(|w| w.title.clone()).unwrap_or_default(),
                    )
                    .disabled(self.asking.is_some() || self.sent)
                    .open(self.menu.is_some())
                    .on_open(cx.listener(|this, b: &Bounds<Pixels>, window, cx| this.open_menu(*b, window, cx))),
                )
            })
            .when(self.step == Step::Code, |d| {
                d.child(note(tr("Type the 6-digit code from your authenticator app").into(), c.on_surface_variant))
            })
            .when(!itself, |d| d.child(field))
            .when_some(self.asking.clone(), |d, t| d.child(note(t, c.on_surface_variant)))
            // (a field says it itself)
            .when_some(self.error.clone().filter(|_| itself), |d, t| d.child(note(t, c.error)));
        let cancels = self.confirming || self.step == Step::Code;
        div()
            .track_focus(&self.own)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(24.))
            // (Enter in a field; a focused button takes its own)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter"
                    && (this.own.is_focused(window) || this.field().read(cx).is_focused(window))
                {
                    cx.stop_propagation();
                    this.submit(window, cx);
                }
            }))
            .child(motion::shake(form, "lock-form", self.refused))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(cancels, |d| {
                        d.child(
                            Button::new("lock-cancel", tr("Cancel"))
                                .style(ButtonStyle::Text)
                                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                        )
                    })
                    .child(
                        Button::new("lock-submit", button)
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .when_some(self.menu.as_ref(), |d, (menu, at, _)| {
                d.child(
                    deferred(
                        anchored().position(select::menu_at(at)).snap_to_window_with_margin(px(8.)).child(menu.clone()),
                    )
                    .priority(2),
                )
            })
    }
}
