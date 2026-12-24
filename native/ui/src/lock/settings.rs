//! Settings > App lock: turning it on (with its recovery phrase), the ways to unlock, when it locks, the two-step
//! code, the admin's lock, a pause, turning it off. Each change goes to the core at once, which asks for a
//! confirmation itself (`gate`); what a dialog here waits for is read from the lock's next state. The dialogs are
//! drawn by the window (`dialog`), under the gate's.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, SharedString, Styled,
    Subscription, Window, div, prelude::*, px,
};
use proxydock_core::{i18n::tr, tang};
use serde_json::{Value, json};

use super::{
    device,
    form::{Cancelled, LockForm, Send},
    manage::{self, Manage, PAUSES, Phrase, WORDS, add_kinds},
    state::{LockState, Place, error_text, kind_title, with_hello},
};
use crate::{
    pages::group,
    theme::{Theme, typescale},
    ui::{
        Button, ButtonGroup, ButtonStyle, Dropdown, FilterChip, IconButton, ListItem, StyledExt,
        dialog::Dialog,
        list_item::list,
        mark::{self, Mark},
        motion,
        text_field::{TextChanged, TextField},
    },
    work::settings::{Tab, find::Hit},
};

mod dialogs;

use dialogs::{labels, needed};

// what each setting does, for its row and the settings' search
const ABOUT: &str = "Encrypts the settings and asks for a password or PIN to open ProxyDock and to change its settings. A recovery phrase is made too: keep it somewhere safe";
const ABOUT_NOW: &str = "Locks the window and the tray panel; the proxies keep running";
const ABOUT_PAUSE: &str = "While paused, ProxyDock does not lock by itself: not when idle, when the screen locks or the computer sleeps, or when the window opens. Changing settings still asks. Restarting the computer ends the pause; restarting ProxyDock does not";
const ABOUT_CODE: &str = "After the password, PIN or another way, a 6-digit code from an authenticator app on your phone is asked too. The recovery phrase opens without it";
const ABOUT_ADMIN: &str =
    "Only the admin's ways can change settings; the other ways only open ProxyDock (for shared or company PCs)";
const ABOUT_OFF: &str = "Decrypts the settings again. The admin's way is asked again";

/// What the open dialog is for.
#[derive(Clone, PartialEq)]
enum Open {
    Setup {
        pin: bool,
        words: usize,
    },
    /// the recovery phrase; `checking`: two of its words are asked back
    Phrase {
        phrase: Phrase,
        checking: bool,
    },
    Add {
        kind: &'static str,
        /// the network this computer is on now, as the core sees it
        net: String,
    },
    Rename(String),
    Remove(String, String),
    Renew(usize),
    Otp {
        uri: String,
        secret: String,
        when: usize,
    },
    Admin,
    Pause {
        timed: bool,
        on: [bool; PAUSES.len()],
    },
    Off,
}

/// the fields' places: a name, then what the dialog needs
const NAME: usize = 0;

pub struct LockSettings {
    send: Option<Send>,
    lock: Manage,
    state: LockState,
    open: Option<Open>,
    closing: bool,
    /// where the keys were before the dialog
    before: Option<FocusHandle>,
    /// the keys go to this field when next drawn
    to_field: Option<usize>,
    fields: [Entity<TextField>; 5],
    /// turning off: the way to unlock given again
    off: Entity<LockForm>,
    error: Option<SharedString>,
    refused: usize,
    /// a device, the network or a file dialog is being waited for (what is said meanwhile)
    asking: Option<SharedString>,
    /// each dialog has a number: an answer for one that is gone is dropped
    turn: usize,
    ordering: bool,
    /// what the settings' search led to here
    marked: Option<(String, Mark)>,
    /// Windows Hello and FIDO2 are there (asked once)
    has: (bool, bool),
    _subs: Vec<Subscription>,
}

impl LockSettings {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let fields = [(); 5].map(|_| cx.new(|cx| TextField::new("", cx)));
        let off = cx.new(|cx| {
            let mut f = LockForm::new(std::rc::Rc::new(|_| {}), cx);
            f.confirming = true;
            f
        });
        let mut subs: Vec<_> = fields
            .iter()
            .map(|f| {
                cx.subscribe(f, |this, _, _: &TextChanged, cx| {
                    this.error = None;
                    cx.notify();
                })
            })
            .collect();
        subs.push(cx.subscribe(&off, |this, _, _: &Cancelled, cx| this.close(cx)));
        Self {
            send: None,
            lock: Manage::default(),
            state: LockState::default(),
            open: None,
            closing: false,
            before: None,
            to_field: None,
            fields,
            off,
            error: None,
            refused: 0,
            asking: None,
            turn: 0,
            ordering: false,
            marked: None,
            has: (false, false),
            _subs: subs,
        }
    }

    pub fn attach(&mut self, send: Send, cx: &mut Context<Self>) {
        // (the unlock form's way goes with the command that turns the lock off)
        let to_core = send.clone();
        self.off.update(cx, |f, _| {
            f.set_send(std::rc::Rc::new(move |mut v| {
                if v["cmd"] == "lock_unlock" {
                    v["cmd"] = json!("lock_disable");
                }
                to_core(v)
            }))
        });
        self.send = Some(send);
        // (it takes a moment)
        let has = cx.background_spawn(async {
            (proxydock_core::hello::available(), proxydock_core::seckey::fido::available())
        });
        cx.spawn(async move |this, cx| {
            let has = has.await;
            let _ = this.update(cx, |this, cx| {
                this.has = has;
                cx.notify();
            });
        })
        .detach();
    }

    fn send(&self, v: Value) {
        if let Some(send) = &self.send {
            send(v);
        }
    }

    /// A dialog is open: a refusal is shown in it.
    pub fn asks(&self) -> bool {
        self.open.is_some() && !self.closing
    }

    /// "lock" (and every event with one), "lock_error" when it is for this, "lock_phrase", "lock_otp_new", "lock_net".
    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        if v["lock"].is_object() {
            self.news(&v["lock"], cx);
        }
        match v["ev"].as_str().unwrap_or("") {
            "lock_error" => {
                let (code, wait) = (v["code"].as_str().unwrap_or(""), v["wait"].as_i64().unwrap_or(0));
                if self.open == Some(Open::Off) {
                    self.off.update(cx, |f, cx| f.answer(v, cx));
                } else {
                    self.refuse(code, wait, v["left"].as_u64(), cx);
                }
            }
            "lock_phrase" => {
                let random = proxydock_core::util::random_hex(6);
                let random = usize::from_str_radix(&random, 16).unwrap_or(7);
                if let Some(phrase) = Phrase::new(v["phrase"].as_str().unwrap_or(""), random) {
                    self.show(Open::Phrase { phrase, checking: false }, cx);
                }
            }
            "lock_otp_new" => {
                let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
                self.show(Open::Otp { uri: text("uri"), secret: text("secret"), when: 0 }, cx);
            }
            "lock_net" => self.network(v, cx),
            _ => {}
        }
        cx.notify();
    }

    /// The lock as it is now: what a dialog waited for may have happened.
    fn news(&mut self, v: &Value, cx: &mut Context<Self>) {
        let ways = self.lock.slots.len();
        self.lock.read(v);
        self.state = LockState::parse(v, Place::Window);
        let state = self.state.clone();
        self.off.update(cx, |f, cx| f.set_state(state, cx));
        self.ordering &= self.lock.movable() > 1;
        let (on, locked) = (self.lock.enabled(), self.lock.locked());
        let done = match &self.open {
            // (seen only once: it stays under the lock screen)
            None | Some(Open::Phrase { .. }) => false,
            Some(Open::Setup { .. }) => on,
            _ if !on || locked => true,
            Some(Open::Add { .. }) => self.lock.slots.len() > ways,
            Some(Open::Otp { .. }) => !self.lock.otp().is_empty(),
            Some(Open::Admin) => self.lock.admin_separate(),
            Some(_) => false,
        };
        if done {
            self.close(cx);
        }
    }

    fn network(&mut self, v: &Value, cx: &mut Context<Self>) {
        let Some(Open::Add { kind: "network", net }) = &mut self.open else { return };
        let mut parts: Vec<String> = Vec::new();
        let list = |k: &str| v["facts"][k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from);
        parts.extend(list("ips"));
        for g in v["facts"]["gateways"].as_array().into_iter().flatten() {
            let (ip, mac) = (g[0].as_str().unwrap_or(""), g[1].as_str().unwrap_or(""));
            parts.push(if mac.is_empty() { ip.into() } else { format!("{ip} ({mac})") });
        }
        parts.extend(list("ssids"));
        parts.extend(list("suffixes"));
        let now = if parts.is_empty() { tr("no network") } else { parts.join(" · ") };
        *net = tr("Now: {net}").replace("{net}", &now);
        for (i, k) in ["gateway_mac", "ip_range", "ssid", "dns_suffix"].into_iter().enumerate() {
            let text = v["suggest"][k].as_str().unwrap_or("").to_string();
            self.fields[i + 1].update(cx, |f, cx| f.set_text(&text, cx));
        }
    }

    fn refuse(&mut self, code: &str, wait: i64, left: Option<u64>, cx: &mut Context<Self>) {
        self.error = Some(error_text(code, wait, left).into());
        self.refused += 1;
        cx.notify();
    }

    // ---- the dialogs: open, close, what is typed ----

    fn show(&mut self, open: Open, cx: &mut Context<Self>) {
        self.turn += 1;
        // (what is typed first; a dialog without a field starts at its first control)
        self.to_field = if open == Open::Off { Some(1) } else { labels(&open).first().map(|l| l.0) };
        self.open = Some(open);
        self.closing = false;
        self.asking = None;
        self.start(cx);
    }

    /// The open dialog's fields, empty and named.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let open = self.open.clone();
        for (i, f) in self.fields.iter().enumerate() {
            let shown = open.as_ref().and_then(|o| labels(o).into_iter().find(|l| l.0 == i));
            let text = match &open {
                Some(Open::Rename(id)) if i == NAME => {
                    self.lock.slots.iter().find(|s| s.id == *id).map(|s| s.label.clone()).unwrap_or_default()
                }
                _ => String::new(),
            };
            f.update(cx, |f, cx| {
                f.set_text(&text, cx);
                f.conceal();
                f.set_supporting(None, false);
                if let Some((_, label, secret)) = shown {
                    f.set_label(label);
                    f.set_secret(secret);
                }
            });
        }
        if open == Some(Open::Off) {
            self.off.update(cx, |f, cx| {
                f.button = Some(tr("Turn off").into());
                f.reset(cx);
            });
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() || self.closing {
            return;
        }
        self.turn += 1;
        self.closing = true;
        self.asking = None;
        self.error = None;
        // (nothing typed stays behind)
        for f in &self.fields {
            f.update(cx, |f, cx| f.set_text("", cx));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.closing {
                    this.closing = false;
                    this.open = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn text(&self, i: usize, cx: &Context<Self>) -> String {
        self.fields[i].read(cx).text().to_string()
    }

    fn choose_kind(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let name = self.text(NAME, cx);
        self.show(Open::Add { kind, net: String::new() }, cx);
        self.fields[NAME].update(cx, |f, cx| f.set_text(&name, cx));
        if kind == "network" {
            self.send(json!({"cmd": "lock_net_look"}));
        }
    }

    /// The dialog's main button (or Enter in a field).
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking.is_some() || self.closing {
            return;
        }
        let Some(open) = self.open.clone() else { return };
        self.error = None;
        // (something not typed yet: there first)
        if let Some(i) = needed(&open).into_iter().find(|i| self.text(*i, cx).is_empty()) {
            self.to_field = Some(i);
            cx.notify();
            return;
        }
        let (one, two) = (self.text(1, cx), self.text(2, cx));
        match open {
            Open::Setup { .. } | Open::Admin if one != two => self.refuse("mismatch", 0, None, cx),
            Open::Setup { pin, words } => {
                let kind = if pin { "pin" } else { "password" };
                self.send(json!({"cmd": "lock_setup", "kind": kind, "text": one, "words": WORDS[words]}));
            }
            Open::Admin => self.send(json!({"cmd": "lock_admin", "on": true, "kind": "password", "text": one})),
            Open::Phrase { phrase, checking: false } => {
                self.open = Some(Open::Phrase { phrase, checking: true });
                self.start(cx);
                self.to_field = Some(1);
            }
            Open::Phrase { phrase, .. } if phrase.right(&one, &two) => self.close(cx),
            Open::Phrase { .. } => self.refuse("phrase_wrong", 0, None, cx),
            Open::Add { kind, .. } => self.add(kind, window, cx),
            Open::Rename(id) => {
                self.send(json!({"cmd": "lock_rename", "id": id, "label": self.text(NAME, cx).trim()}));
                self.close(cx);
            }
            Open::Remove(id, _) => {
                self.send(json!({"cmd": "lock_remove", "id": id}));
                self.close(cx);
            }
            Open::Renew(words) => self.send(json!({"cmd": "lock_renew", "words": WORDS[words]})),
            Open::Otp { when, .. } => {
                let when = if when == 1 { "change" } else { "unlock" };
                self.send(json!({"cmd": "lock_otp_on", "code": one.trim(), "when": when}));
            }
            Open::Pause { timed, on } => {
                let minutes = if timed { manage::pause_minutes(&on) } else { 0 };
                // (no length chosen is not "until I turn it back on")
                if !timed || minutes > 0 {
                    self.send(json!({"cmd": "lock_pause", "minutes": minutes}));
                    self.close(cx);
                }
            }
            Open::Off => {}
        }
    }

    fn add(&mut self, kind: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.text(NAME, cx).trim().to_string();
        let (one, two) = (self.text(1, cx), self.text(2, cx));
        match kind {
            "password" | "pin" | "os" => {
                self.send(json!({"cmd": "lock_add", "kind": kind, "text": one, "label": label}));
            }
            "keyfile" => self.key_file(false, cx),
            "network" => {
                let rules = json!({"gateway_mac": one, "ip_range": two, "ssid": self.text(3, cx),
                    "dns_suffix": self.text(4, cx)});
                self.send(json!({"cmd": "lock_add", "kind": kind, "text": rules.to_string(), "label": label}));
            }
            "tang" => {
                let Some(url) = tang::clean_url(&one) else { return self.refuse("tang_url", 0, None, cx) };
                let asked = cx.background_spawn(async move {
                    tang::provision(&url, two.trim()).map(|(b, k)| tang::text(&b, &k)).map_err(|e| e.code())
                });
                self.wait_for(tr("Asking the key server..."), asked, cx, move |this, text, _| {
                    this.send(json!({"cmd": "lock_add", "kind": "tang", "text": text.as_str(), "label": label}));
                });
            }
            _ => {
                let answer = device::register(kind, &self.state, window);
                let asked = cx.background_spawn(async move { answer.recv().unwrap_or(Err("key_failed")) });
                self.wait_for(device::adding(kind), asked, cx, move |this, text, _| {
                    this.send(json!({"cmd": "lock_add", "kind": kind, "text": text.as_str(), "label": label}));
                });
            }
        }
    }

    /// The key server's signing keys, to compare with what the administrator gave.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        let Some(url) = tang::clean_url(&self.text(1, cx)) else { return self.refuse("tang_url", 0, None, cx) };
        let asked = cx.background_spawn(async move { tang::advertise(&url).map_err(|e| e.code()) });
        self.wait_for(tr("Asking the key server..."), asked, cx, |this, found, cx| {
            this.fields[2].update(cx, |f, cx| f.set_text(&found.signers.join(" "), cx));
        });
    }

    /// Says `what` in the dialog until `asked` answers, then `f` with the answer; a refusal's code is shown.
    fn wait_for<T: 'static>(
        &mut self,
        what: String,
        asked: gpui::Task<Result<T, &'static str>>,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let turn = self.turn;
        self.asking = Some(what.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                // (the dialog was closed meanwhile, or is another)
                if this.turn != turn {
                    return;
                }
                this.asking = None;
                match answer {
                    Ok(t) => f(this, t, cx),
                    Err(code) => this.refuse(code, 0, None, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A key file as a way: a new one saved where the user says, or a file there is.
    fn key_file(&mut self, make: bool, cx: &mut Context<Self>) {
        let label = self.text(NAME, cx).trim().to_string();
        let turn = self.turn;
        let asked: gpui::Task<Option<PathBuf>> = if make {
            let home = std::env::home_dir().unwrap_or_default();
            let path = cx.prompt_for_new_path(Path::new(&home), Some("ProxyDock.key"));
            cx.background_spawn(async move { path.await.ok().and_then(Result::ok).flatten() })
        } else {
            let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(tr("Key file").into()),
            });
            cx.background_spawn(async move {
                paths.await.ok().and_then(Result::ok).flatten().and_then(|p| p.into_iter().next())
            })
        };
        cx.spawn(async move |this, cx| {
            let Some(path) = asked.await else { return };
            let _ = this.update(cx, |this, _| {
                if this.turn == turn {
                    let path = path.to_string_lossy();
                    this.send(
                        json!({"cmd": "lock_add", "kind": "keyfile", "text": path, "make": make, "label": label}),
                    );
                }
            });
        })
        .detach();
    }

    // ---- the page ----

    /// What the settings' search finds here (its rows' names in `mark`).
    pub fn finds(&self) -> Vec<Hit> {
        let hit =
            |key: &str, label: String, desc: String, section: &str| Hit::new(key, label, desc, Tab::Lock, tr(section));
        if !self.lock.enabled() {
            return vec![hit("lock-on", tr("Turn on the lock"), tr(ABOUT), "App lock")];
        }
        let mut out = vec![
            hit("ways", tr("Ways to unlock"), String::new(), "Ways to unlock"),
            hit("lock-now-row", tr("Lock now"), tr(ABOUT_NOW), "Lock"),
            hit("lock-pause", tr("Pause the lock"), tr(ABOUT_PAUSE), "Lock"),
        ];
        out.extend(self.lock.switches().into_iter().map(|(key, label, desc, _)| hit(key, label, desc, "When to lock")));
        out.extend(self.lock.choices().into_iter().map(|c| hit(c.key, c.label, c.desc, "When to lock")));
        out.push(hit("two-step", tr("Two-step code"), tr(ABOUT_CODE), "Two-step code"));
        out.push(hit("lock-admin", tr("Admin lock"), tr(ABOUT_ADMIN), "Admin lock"));
        out.push(hit("lock-off", tr("Turn off the lock"), tr(ABOUT_OFF), "Turn off the lock"));
        out
    }

    pub fn mark(&mut self, marked: Option<(String, Mark)>, cx: &mut Context<Self>) {
        self.marked = marked;
        cx.notify();
    }

    fn found(&self, key: &str) -> Option<Mark> {
        self.marked.as_ref().filter(|(k, _)| k == key).map(|(_, m)| m.clone())
    }

    /// A dialog of these is open.
    pub fn open(&self) -> bool {
        self.open.is_some()
    }

    /// The tab's groups, each with how much it holds.
    pub fn groups(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<(usize, AnyElement)> {
        if !self.lock.enabled() {
            return vec![(1, self.turned_off(cx).into_any_element())];
        }
        let code_on = !self.lock.otp().is_empty();
        vec![
            (self.lock.slots.len() + 1, mark::around(self.ways(cx), self.found("ways"), window, cx)),
            (3, self.now(cx).into_any_element()),
            (10, self.when(window, cx).into_any_element()),
            (if code_on { 3 } else { 2 }, mark::around(self.two_step(cx), self.found("two-step"), window, cx)),
            (2, self.admin(cx).into_any_element()),
            (2, self.turn_off(cx).into_any_element()),
        ]
    }

    /// A row that says what something is, with its button.
    fn row(
        &self,
        id: &'static str,
        title: String,
        desc: String,
        button: (&'static str, String, ButtonStyle),
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> ListItem {
        let (icon, label, style) = button;
        let open = cx.listener(move |this, _: &gpui::ClickEvent, window: &mut Window, cx| {
            this.before = window.focused(cx);
            f(this, cx);
        });
        let b = Button::new(id, label).style(style).on_click(open);
        let key = if id == "lock-resume" { "lock-pause" } else { id };
        ListItem::new(format!("{id}-row"), title)
            .mark(self.found(key))
            .supporting(desc)
            .wrap()
            .trailing(if icon.is_empty() { b } else { b.icon(icon) })
    }

    fn turned_off(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let desc = tr(ABOUT);
        let row = self.row(
            "lock-on",
            tr("Turn on the lock"),
            desc,
            ("lock", tr("Turn on"), ButtonStyle::Filled),
            cx,
            |this, cx| this.show(Open::Setup { pin: false, words: 0 }, cx),
        );
        group(tr("App lock"), None, cx).child(list(Theme::colors(cx).surface_container, [row]))
    }

    fn ways(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let n = self.lock.movable();
        let rows: Vec<_> = self
            .lock
            .slots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut desc = s.desc.clone();
                if self.lock.admin_separate() && s.admin {
                    desc = format!("{} · {desc}", tr("Admin"));
                }
                let button = |what: &str, icon, label: String| {
                    // (the reader hears which way it is for)
                    IconButton::new(format!("way-{what}-{}", s.id), icon, format!("{label}: {}", s.title))
                };
                let end = div().flex().flex_none();
                let end = if self.ordering {
                    let mv = |to: Option<usize>| {
                        let ids = to.and_then(|to| self.lock.moved(i, to));
                        let (off, page) = (ids.is_none(), cx.entity().downgrade());
                        (off, move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                            if let Some(ids) = &ids {
                                let _ = page.update(cx, |p, _| p.send(json!({"cmd": "lock_order", "ids": ids})));
                            }
                        })
                    };
                    if s.fixed() {
                        end
                    } else {
                        let ((no_up, up), (no_down, down)) = (mv(i.checked_sub(1)), mv(Some(i + 1)));
                        end.child(button("up", "arrow_upward", tr("Move up")).disabled(no_up).on_click(up))
                            .child(button("down", "arrow_downward", tr("Move down")).disabled(no_down).on_click(down))
                    }
                } else {
                    let open = |to: Open| {
                        cx.listener(move |this, _: &gpui::ClickEvent, window: &mut Window, cx| {
                            this.before = window.focused(cx);
                            this.show(to.clone(), cx);
                        })
                    };
                    let rename = open(Open::Rename(s.id.clone()));
                    let other = if s.fixed() {
                        button("renew", "sync", tr("Make a new phrase")).on_click(open(Open::Renew(0)))
                    } else {
                        button("remove", "delete", tr("Remove"))
                            .on_click(open(Open::Remove(s.id.clone(), s.title.clone())))
                    };
                    end.child(button("rename", "edit", tr("Rename")).on_click(rename)).child(other)
                };
                ListItem::new(format!("way-{}", s.id), s.title.clone())
                    .supporting(desc)
                    .leading(s.icon)
                    .wrap()
                    .trailing(end)
            })
            .collect();
        let (icon, label) = if self.ordering { ("check", tr("Done")) } else { ("swap_vert", tr("Change order")) };
        let order = (n > 1).then(|| {
            Button::new("ways-order", label)
                .style(ButtonStyle::Text)
                .icon(icon)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ordering = !this.ordering;
                    cx.notify();
                }))
                .into_any_element()
        });
        let add = Button::new("ways-add", tr("Add a way")).style(ButtonStyle::Tonal).icon("add").on_click(cx.listener(
            |this, _, window, cx| {
                this.before = window.focused(cx);
                this.choose_kind("password", cx);
            },
        ));
        group(tr("Ways to unlock"), order, cx)
            .child(note(tr("The first way is the one the lock screen shows first"), &c))
            .child(list(c.surface_container, rows))
            .child(div().flex().child(add))
    }

    fn now(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lock = self.row(
            "lock-now-row",
            tr("Lock now"),
            tr(ABOUT_NOW),
            ("lock", tr("Lock now"), ButtonStyle::Tonal),
            cx,
            |this, _| this.send(json!({"cmd": "lock_now"})),
        );
        let pause = match self.lock.paused() {
            Some(until) => self.row(
                "lock-resume",
                tr("Pause the lock"),
                until,
                ("", tr("Turn on"), ButtonStyle::Filled),
                cx,
                |this, _| this.send(json!({"cmd": "lock_resume"})),
            ),
            None => self.row(
                "lock-pause",
                tr("Pause the lock"),
                tr(ABOUT_PAUSE),
                ("pause", tr("Pause"), ButtonStyle::Tonal),
                cx,
                |this, cx| {
                    let mut on = [false; PAUSES.len()];
                    on[3] = true;
                    this.show(Open::Pause { timed: true, on }, cx)
                },
            ),
        };
        group(tr("Lock"), None, cx).child(list(Theme::colors(cx).surface_container, [lock, pause]))
    }

    fn when(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity().downgrade();
        let switches: Vec<_> = self
            .lock
            .switches()
            .into_iter()
            .map(|(key, label, desc, on)| {
                let page = page.clone();
                ListItem::new(format!("policy-{key}"), label).mark(self.found(key)).supporting(desc).wrap().switch(
                    on,
                    true,
                    move |on, _, cx| {
                        let _ = page.update(cx, |p, _| p.send(p.lock.policy(key, json!(on))));
                    },
                )
            })
            .collect();
        group(tr("When to lock"), None, cx).child(list(Theme::colors(cx).surface_container, switches)).children(
            self.lock.choices().into_iter().map(|choice| {
                let mark = self.found(choice.key);
                mark::around(self.choice(choice, cx), mark, window, cx)
            }),
        )
    }

    fn choice(&self, choice: manage::Choice, cx: &mut Context<Self>) -> Dropdown {
        let page = cx.entity().downgrade();
        Dropdown::new(format!("policy-{}", choice.key), choice.label.clone(), &choice.items, choice.now)
            .supporting(choice.desc.clone())
            .on_pick(move |i, _, cx| {
                let _ = page.update(cx, |p, _| p.send(p.lock.choose(&choice, *i)));
            })
    }

    fn two_step(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = !self.lock.otp().is_empty();
        let desc = tr(ABOUT_CODE);
        let row = if on {
            self.row(
                "otp-off",
                tr("Two-step code"),
                desc,
                ("", tr("Turn off"), ButtonStyle::Outlined),
                cx,
                |this, _| this.send(json!({"cmd": "lock_otp_off"})),
            )
        } else {
            self.row("otp-on", tr("Two-step code"), desc, ("add", tr("Set up"), ButtonStyle::Tonal), cx, |this, _| {
                this.send(json!({"cmd": "lock_otp_new"}))
            })
        };
        let choice = on.then(|| self.choice(self.lock.otp_choice(), cx));
        group(tr("Two-step code"), None, cx).child(list(Theme::colors(cx).surface_container, [row])).children(choice)
    }

    fn admin(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity().downgrade();
        let row = ListItem::new("lock-admin", tr("Admin lock"))
            .mark(self.found("lock-admin"))
            .supporting(tr(ABOUT_ADMIN))
            .wrap()
            .switch(self.lock.admin_separate(), true, move |on, window, cx| {
                let on = *on;
                let _ = page.update(cx, |p, cx| {
                    if on {
                        p.before = window.focused(cx);
                        p.show(Open::Admin, cx);
                    } else {
                        p.send(json!({"cmd": "lock_admin", "on": false}));
                    }
                });
            });
        group(tr("Admin lock"), None, cx).child(list(Theme::colors(cx).surface_container, [row]))
    }

    fn turn_off(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = self.row(
            "lock-off",
            tr("Turn off the lock"),
            tr(ABOUT_OFF),
            ("", tr("Turn off"), ButtonStyle::Outlined),
            cx,
            |this, cx| this.show(Open::Off, cx),
        );
        group(tr("Turn off the lock"), None, cx).child(list(Theme::colors(cx).surface_container, [row]))
    }
}

fn note(text: impl Into<SharedString>, c: &crate::theme::ColorRoles) -> gpui::Div {
    div().type_style(typescale::BODY_MEDIUM).text_color(c.on_surface_variant).child(text.into())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{Render, TestAppContext, VisualTestContext};

    use super::*;

    type Sent = Rc<RefCell<Vec<Value>>>;

    struct Host(Entity<LockSettings>);

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (groups, dialog) = self.0.update(cx, |l, cx| (l.groups(window, cx), l.dialog(window, cx)));
            div().size_full().children(groups.into_iter().map(|g| g.1)).children(dialog)
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<LockSettings>, Sent, &mut VisualTestContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::ui::text_field::bind_keys(cx);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            let lock = cx.new(LockSettings::new);
            cx.observe(&lock, |_, _, cx| cx.notify()).detach();
            Host(lock)
        });
        let lock = host.read_with(cx, |h, _| h.0.clone());
        let sent = Sent::default();
        let to = sent.clone();
        lock.update(cx, |l, _| l.send = Some(Rc::new(move |v| to.borrow_mut().push(v))));
        (lock, sent, cx)
    }

    fn tell(lock: &Entity<LockSettings>, v: Value, cx: &mut VisualTestContext) {
        lock.update(cx, |l, cx| l.core_event(&v, cx));
        cx.run_until_parked();
    }

    fn on() -> Value {
        json!({"enabled": true, "policy": {"idle_minutes": 10}, "slots": [{"id": "a", "kind": "password"},
            {"id": "b", "kind": "pin"}, {"id": "r", "kind": "recovery"}]})
    }

    fn put(lock: &Entity<LockSettings>, texts: &[(usize, &str)], cx: &mut VisualTestContext) {
        lock.update_in(cx, |l, window, cx| {
            for (i, t) in texts {
                l.fields[*i].update(cx, |f, cx| f.set_text(t, cx));
            }
            l.submit(window, cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn turning_it_on_shows_the_phrase_until_it_is_checked(cx: &mut TestAppContext) {
        let (lock, sent, cx) = open(cx);
        tell(&lock, json!({"ev": "lock", "lock": {"enabled": false}}), cx);
        lock.update(cx, |l, cx| l.show(Open::Setup { pin: false, words: 1 }, cx));
        put(&lock, &[(1, "made up 1"), (2, "made up 2")], cx);
        assert!(sent.borrow().is_empty() && lock.read_with(cx, |l, _| l.error.is_some()));
        put(&lock, &[(2, "made up 1")], cx);
        assert_eq!(
            sent.borrow()[0],
            json!({"cmd": "lock_setup", "kind": "password", "text": "made up 1", "words": 18})
        );
        // (the core: the phrase first, then the lock)
        tell(&lock, json!({"ev": "lock_phrase", "phrase": "one two three four"}), cx);
        tell(&lock, json!({"ev": "lock", "lock": on()}), cx);
        let Some(Open::Phrase { phrase, checking: false }) = lock.read_with(cx, |l, _| l.open.clone()) else {
            panic!("no phrase")
        };
        // (Escape does not lose it, nor does a lock meanwhile)
        cx.simulate_keystrokes("escape");
        tell(&lock, json!({"ev": "lock", "lock": {"enabled": true, "locked": true}}), cx);
        assert!(lock.read_with(cx, |l, cx| l.asks() && l.fields.iter().all(|f| f.read(cx).text().is_empty())));
        put(&lock, &[], cx);
        put(&lock, &[(1, "no"), (2, "no")], cx);
        assert!(lock.read_with(cx, |l, _| l.asks() && l.error.is_some()));
        put(&lock, &[(1, &phrase.words[phrase.ask.0]), (2, &phrase.words[phrase.ask.1])], cx);
        assert!(!lock.read_with(cx, |l, _| l.asks()));
    }

    #[gpui::test]
    fn a_way_is_added_once_the_core_has_it(cx: &mut TestAppContext) {
        let (lock, sent, cx) = open(cx);
        tell(&lock, json!({"ev": "lock", "lock": on()}), cx);
        lock.update(cx, |l, cx| l.choose_kind("pin", cx));
        put(&lock, &[(0, " Desk "), (1, "12")], cx);
        assert_eq!(sent.borrow()[0], json!({"cmd": "lock_add", "kind": "pin", "text": "12", "label": "Desk"}));
        // refused: the dialog says so and stays, with what was typed
        tell(&lock, json!({"ev": "lock_error", "code": "pin_digits", "lock": on()}), cx);
        assert!(lock.read_with(cx, |l, cx| l.asks() && l.error.is_some() && l.fields[1].read(cx).text() == "12"));
        let mut more = on();
        more["slots"].as_array_mut().unwrap().push(json!({"id": "c", "kind": "pin", "label": "Desk"}));
        tell(&lock, json!({"ev": "lock", "lock": more}), cx);
        // (gone, and nothing typed is left in it)
        assert!(lock.read_with(cx, |l, cx| !l.asks() && l.fields[1].read(cx).text().is_empty()));
    }

    #[gpui::test]
    fn turning_it_off_asks_for_a_way(cx: &mut TestAppContext) {
        let (lock, _, cx) = open(cx);
        let sent = Sent::default();
        let to = sent.clone();
        lock.update(cx, |l, cx| l.attach(Rc::new(move |v| to.borrow_mut().push(v)), cx));
        tell(&lock, json!({"ev": "lock", "lock": on()}), cx);
        lock.update(cx, |l, cx| l.show(Open::Off, cx));
        cx.run_until_parked();
        // (its field has the keys at once)
        cx.simulate_input("made up 1");
        cx.simulate_keystrokes("enter");
        assert_eq!(sent.borrow().last().unwrap()["cmd"], "lock_disable");
        tell(&lock, json!({"ev": "lock", "lock": {"enabled": false}}), cx);
        assert!(!lock.read_with(cx, |l, _| l.asks()));
    }

    #[gpui::test]
    fn every_dialog_draws_and_goes_when_locked(cx: &mut TestAppContext) {
        let (lock, _, cx) = open(cx);
        let mut all = vec![
            Open::Setup { pin: true, words: 0 },
            Open::Rename("b".into()),
            Open::Remove("b".into(), "PIN".into()),
            Open::Renew(2),
            Open::Otp { uri: "otpauth://totp/a?secret=AAAABBBB".into(), secret: "AAAABBBB".into(), when: 1 },
            Open::Admin,
            Open::Pause { timed: true, on: [true; PAUSES.len()] },
            Open::Pause { timed: false, on: [false; PAUSES.len()] },
            Open::Off,
        ];
        all.extend(add_kinds(true, true).into_iter().map(|kind| Open::Add { kind, net: "now".into() }));
        for o in all {
            tell(&lock, json!({"ev": "lock", "lock": on()}), cx);
            lock.update(cx, |l, cx| l.show(o, cx));
            cx.run_until_parked();
            assert!(lock.read_with(cx, |l, _| l.asks()));
            tell(&lock, json!({"ev": "lock", "lock": {"enabled": true, "locked": true}}), cx);
            // (setting it up goes once it is on)
            assert!(!lock.read_with(cx, |l, _| l.asks()));
        }
    }

    #[gpui::test]
    fn a_dialog_starts_in_its_field(cx: &mut TestAppContext) {
        let (lock, _, cx) = open(cx);
        tell(&lock, json!({"ev": "lock", "lock": on()}), cx);
        lock.update(cx, |l, cx| l.choose_kind("password", cx));
        cx.run_until_parked();
        cx.simulate_input("made up 1");
        let field = lock.read_with(cx, |l, _| l.fields[1].clone());
        assert_eq!(field.read_with(cx, |f, _| f.text().to_string()), "made up 1");
        // shown, then another kind in the same dialog: dots
        field.update(cx, |f, _| f.reveal());
        cx.run_until_parked();
        assert!(field.read_with(cx, |f, _| !f.masked()));
        lock.update(cx, |l, cx| l.choose_kind("pin", cx));
        assert!(field.read_with(cx, |f, _| f.masked()));
    }
}
