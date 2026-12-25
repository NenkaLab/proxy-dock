//! The steps of a new proxy, in a dialog over any page (`work::wizard`): where it is used, where it goes, its name;
//! then how it is doing and what to enter in the app or phone.

use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    ParentElement, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use routedock_core::{i18n::tr, wizard::TYPED};
use serde_json::{Value, json};

use crate::{
    panel::link::Sender,
    theme::{Theme, typescale},
    ui::{
        Dropdown, Icon, IconButton, ListItem, LoadingIndicator, StyledExt, TextField,
        dialog::{Dialog, qr_code},
        list, motion,
        text_field::TextChanged,
    },
    work::wizard::{Exit, Health, Step, Typed, Use, Wizard},
};

/// What the window does for it.
#[derive(Clone, Debug, PartialEq)]
pub enum WizardEvent {
    /// the blocks of the proxy made are to be seen on the canvas (its card's id)
    Show(String),
    /// one was made: the canvas is to have it in view when it is next looked at
    Made,
    Say(String),
}

struct Fields {
    link: Entity<TextField>,
    url: Entity<TextField>,
    host: Entity<TextField>,
    host_port: Entity<TextField>,
    user: Entity<TextField>,
    pass: Entity<TextField>,
    name: Entity<TextField>,
    port: Entity<TextField>,
    lan_user: Entity<TextField>,
    lan_pass: Entity<TextField>,
    _changes: Vec<Subscription>,
}

impl Fields {
    fn new(cx: &mut Context<WizardView>) -> Self {
        let field = |label: &str, cx: &mut Context<WizardView>| cx.new(|cx| TextField::new(tr(label), cx));
        let secret = |f: &Entity<TextField>, cx: &mut Context<WizardView>| f.update(cx, |f, _| f.set_secret(true));
        let f = Self {
            link: field("Share link", cx),
            url: field("Subscription address", cx),
            host: field("Server address", cx),
            host_port: field("Port", cx),
            user: field("Username (if it asks for one)", cx),
            pass: field("Password", cx),
            name: field("Name", cx),
            port: field("Port", cx),
            lan_user: field("Username", cx),
            lan_pass: field("Password", cx),
            _changes: vec![],
        };
        secret(&f.pass, cx);
        secret(&f.lan_pass, cx);
        f.lan_user.update(cx, |f, cx| f.set_text("proxy", cx));
        let changes = f.all().map(|e| cx.subscribe(e, |this, _, _: &TextChanged, cx| this.typed_in(cx)));
        Self { _changes: changes.into(), ..f }
    }

    fn all(&self) -> [&Entity<TextField>; 10] {
        [
            &self.link,
            &self.url,
            &self.host,
            &self.host_port,
            &self.user,
            &self.pass,
            &self.name,
            &self.port,
            &self.lan_user,
            &self.lan_pass,
        ]
    }

    fn typed(&self, cx: &gpui::App) -> Typed {
        let [link, url, host, host_port, user, pass, name, port, lan_user, lan_pass] =
            self.all().map(|f| f.read(cx).text().to_string());
        Typed { link, url, host, host_port, user, pass, name, port, lan_user, lan_pass }
    }
}

pub struct WizardView {
    core: Option<Sender>,
    wizard: Wizard,
    fields: Option<Fields>,
    /// shown, or on its way out
    open: Option<bool>,
    /// where the keyboard was before it
    back: Option<FocusHandle>,
}

impl EventEmitter<WizardEvent> for WizardView {}

impl WizardView {
    pub fn new(core: Option<Sender>) -> Self {
        Self { core, wizard: Wizard::new(), fields: None, open: None, back: None }
    }

    pub fn open(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.open == Some(true) {
            return;
        }
        self.wizard = Wizard::new();
        self.fields = Some(Fields::new(cx));
        self.open = Some(true);
        self.back = window.focused(cx);
        self.send(&json!({"cmd": "wizard_info"}));
        cx.notify();
    }

    fn send(&self, v: &Value) {
        if let Some(c) = &self.core {
            c.send(v);
        }
    }

    /// The core's "wizard_info" and "wizard".
    pub fn core_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        if self.open != Some(true) {
            return;
        }
        if v["ev"] == json!("wizard_info") {
            self.wizard.info(v);
            if let Some(f) = &self.fields {
                let (port, pass) = (v["port"].to_string(), v["password"].as_str().unwrap_or("").to_string());
                // (what was typed in the meantime stays)
                for (field, text) in [(&f.port, port), (&f.lan_pass, pass)] {
                    field.update(cx, |f, cx| {
                        if f.text().is_empty() {
                            f.set_text(&text, cx);
                        }
                    });
                }
            }
        } else if self.wizard.apply(v) && v["stage"] == json!("made") {
            cx.emit(WizardEvent::Made);
        }
        cx.notify();
    }

    fn typed(&self, cx: &gpui::App) -> Typed {
        self.fields.as_ref().map(|f| f.typed(cx)).unwrap_or_default()
    }

    /// The app lock's question was given up: nothing is being made.
    pub fn refused(&mut self, cx: &mut Context<Self>) {
        if self.wizard.step == Step::Making {
            self.back(cx);
        }
    }

    /// Says under the fields what is right or wrong with them.
    fn typed_in(&mut self, cx: &mut Context<Self>) {
        self.wizard.error.clear();
        let t = self.typed(cx);
        let (look, port) = (self.wizard.look(&t), self.wizard.port_error(&t));
        if let Some(f) = &self.fields {
            let at = match self.wizard.exit {
                Exit::Link => Some(&f.link),
                Exit::Subscription => Some(&f.url),
                _ => None,
            };
            if let Some(field) = at {
                let (text, wrong) = match look {
                    Some(Ok(s)) => (Some(s).filter(|s| !s.is_empty()), false),
                    Some(Err(e)) => (Some(e), true),
                    None => (None, false),
                };
                field.update(cx, |f, _| f.set_supporting(text.map(Into::into), wrong));
            }
            let wrong = port.is_some();
            f.port.update(cx, |f, _| f.set_supporting(port.map(Into::into), wrong));
        }
        cx.notify();
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.wizard.step == Step::Done {
            return self.close(window, cx);
        }
        let t = self.typed(cx);
        if let Some(ask) = self.wizard.next(&t) {
            self.send(&ask);
        }
        // (a name to start from; one typed stays)
        if self.wizard.step == Step::Name && Wizard::unnamed(&t.name) {
            let name = self.wizard.usual_name();
            if let Some(f) = &self.fields {
                f.name.update(cx, |f, cx| f.set_text(&name, cx));
            }
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.wizard.back();
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open != Some(true) {
            return;
        }
        self.open = Some(false);
        if let Some(f) = self.back.take() {
            window.focus(&f, cx);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.open == Some(false) {
                    (this.open, this.fields) = (None, None);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn choice(
        &self,
        id: &str,
        (icon, name, what): (&'static str, &str, String),
        chosen: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Wizard) + 'static,
    ) -> ListItem {
        let c = Theme::colors(cx);
        let color = if chosen { c.on_secondary_container } else { c.primary };
        ListItem::new(format!("wizard-{id}"), tr(name))
            .supporting(what)
            .leading_element(Icon::new(icon).size(px(24.)).color(color))
            .wrap()
            .selected(chosen)
            .on_click(cx.listener(move |this, _, _, cx| {
                pick(&mut this.wizard);
                this.typed_in(cx);
            }))
    }

    fn uses(&self, cx: &mut Context<Self>) -> AnyElement {
        let w = &self.wizard;
        let pc = match (w.pc_can, w.pc.is_empty()) {
            (false, _) => tr("The system proxy cannot be changed here"),
            (true, true) => tr("Set as the PC's proxy while it runs: browsers and most apps go through it"),
            (true, false) => tr("Set as the PC's proxy while it runs, in place of \"{name}\"").replace("{name}", &w.pc),
        };
        let rows = [
            (
                Use::App,
                "login",
                "Apps on this PC",
                tr("A browser or program that you tell its address: everything else stays as it is"),
            ),
            (Use::Pc, "devices", "Whole PC", pc),
            (
                Use::Lan,
                "smartphone",
                "Phone and other devices",
                tr("Devices on the same Wi-Fi or network connect through this PC"),
            ),
        ];
        let rows = rows.map(|(to, icon, name, what)| {
            self.choice(&format!("{to:?}"), (icon, name, what), w.to == to, cx, move |w| w.to = to)
        });
        list(Theme::colors(cx).surface_container_highest, rows).into_any_element()
    }

    fn exits(&self, f: &Fields, cx: &mut Context<Self>) -> AnyElement {
        let w = &self.wizard;
        let mut rows = vec![
            (Exit::Direct, "logout", "Straight out", tr("Through this PC's own connection")),
            (
                Exit::Link,
                "content_copy",
                "A share link",
                "vless://, vmess://, trojan://, ss://, hysteria2://...".to_string(),
            ),
            (Exit::Subscription, "sync", "A subscription", tr("An address from your provider with a list of servers")),
            (Exit::Server, "dns", "A proxy server I know", tr("Its address and port: SOCKS5, HTTP or HTTPS")),
        ];
        if !w.exits.is_empty() {
            rows.push((Exit::Block, "account_tree", "One on the canvas", tr("An exit that is there already")));
        }
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(exit, icon, name, what)| {
                self.choice(&format!("{exit:?}"), (icon, name, what), w.exit == exit, cx, move |w| w.exit = exit)
            })
            .collect();
        let row = || div().flex().gap(px(12.));
        let under = match w.exit {
            Exit::Direct => None,
            Exit::Link => Some(div().child(f.link.clone())),
            Exit::Subscription => Some(div().child(f.url.clone())),
            Exit::Server => {
                let kind = Dropdown::new("wizard-server", tr("Type"), &["SOCKS5", "HTTP", "HTTPS"], w.server).on_pick(
                    cx.listener(|this, i: &usize, _, cx| {
                        this.wizard.server = (*i).min(TYPED.len() - 1);
                        cx.notify();
                    }),
                );
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(kind)
                        .child(
                            row()
                                .child(div().flex_1().min_w_0().child(f.host.clone()))
                                .child(div().w(px(112.)).flex_none().child(f.host_port.clone())),
                        )
                        .child(f.user.clone())
                        .when(!f.user.read(cx).text().is_empty(), |d| d.child(f.pass.clone())),
                )
            }
            Exit::Block => {
                let names: Vec<_> = w.exits.iter().map(|e| e.1.clone()).collect();
                Some(div().child(Dropdown::new("wizard-block", tr("Exit"), &names, w.block).on_pick(cx.listener(
                    |this, i: &usize, _, cx| {
                        this.wizard.block = *i;
                        cx.notify();
                    },
                ))))
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(list(Theme::colors(cx).surface_container_highest, rows))
            .children(under.map(|u| {
                let which = format!("{:?}", w.exit);
                motion::changed(u, "wizard-exit", &which).into_any_element()
            }))
            .into_any_element()
    }

    fn naming(&self, f: &Fields, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        let w = &self.wizard;
        let way = format!("{} → {}", w.usual_name(), w.exit_name(&self.typed(cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().type_style(typescale::TITLE_MEDIUM).text_color(c.on_surface).child(way))
            .child(f.name.clone())
            .child(f.port.clone())
            .when(w.to == Use::Lan, |d| {
                let ask = ListItem::new("wizard-auth", tr("Ask for a username and password"))
                    .supporting(tr("Without them anyone on this network can use it. A phone whose proxy setting has no place for them needs this off"))
                    .wrap()
                    .switch(w.auth, true, cx.listener(|this, on: &bool, _, cx| {
                        this.wizard.auth = *on;
                        cx.notify();
                    }));
                d.child(list(c.surface_container_highest, [ask]))
                    .when(w.auth, |d| d.child(f.lan_user.clone()).child(f.lan_pass.clone()))
            })
            .into_any_element()
    }

    fn done(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = *Theme::colors(cx);
        let (w, a) = (&self.wizard, &self.wizard.address);
        let (mark, title, more) = match &w.health {
            Health::Checking => (None, tr("Checking the connection…"), String::new()),
            Health::Good(s) => (Some(("check", c.primary)), tr("It works"), s.clone()),
            Health::Bad(s) => (Some(("warning", c.error)), tr("Made, but it does not get through yet"), s.clone()),
        };
        let mark = match mark {
            Some((icon, color)) => Icon::new(icon).size(px(24.)).color(color).into_any_element(),
            None => LoadingIndicator::new("wizard-check", title.clone()).size(px(40.)).into_any_element(),
        };
        let status = ListItem::new("wizard-health", title.clone()).leading_element(mark).wrap();
        let status = if more.is_empty() { status } else { status.supporting(more) };
        let how = match w.to {
            Use::App => tr("Enter this in the app's proxy settings, as an HTTP or a SOCKS5 proxy: both work."),
            Use::Pc => tr(
                "The PC's proxy setting points here while it runs. An app with a proxy setting of its own can be given this address.",
            ),
            Use::Lan => tr(
                "On the phone, open the Wi-Fi network's settings, choose a manual proxy and enter these. If it cannot connect, allow RouteDock in this PC's firewall.",
            ),
        };
        let mut rows = vec![(tr("Server address"), a.host.clone()), (tr("Port"), a.port.to_string())];
        if !a.username.is_empty() {
            rows.extend([(tr("Username"), a.username.clone()), (tr("Password"), a.password.clone())]);
        }
        let rows = rows.into_iter().enumerate().map(|(i, (label, value))| {
            let copied = value.clone();
            let copy = IconButton::new(
                SharedString::from(format!("wizard-copy-{i}")),
                "content_copy",
                format!("{}: {label}", tr("Copy")),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
                cx.emit(WizardEvent::Say(tr("Copied")));
            }));
            ListItem::new(format!("wizard-row-{i}"), value).supporting(label).trailing(copy)
        });
        let rows: Vec<_> = rows.collect();
        // (an app on the phone that reads such codes needs nothing typed)
        let qr = (w.to == Use::Lan).then(|| qr_code(&a.url, 160.)).flatten();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(motion::changed(div().child(list(c.surface_container_highest, [status])), "wizard-status", &title))
            .child(how)
            .child(list(c.surface_container_highest, rows))
            .children(qr.map(|q| {
                div().flex().flex_col().items_center().gap(px(8.)).child(q).child(
                    div().type_style(typescale::BODY_SMALL).child(tr("Or scan it with a proxy app on the phone")),
                )
            }))
            .into_any_element()
    }

    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (shown, f) = (self.open?, self.fields.as_ref()?);
        let c = *Theme::colors(cx);
        let w = &self.wizard;
        let (title, content) = match w.step {
            Step::Use => (tr("Where will you use it?"), self.uses(cx)),
            Step::Exit => (tr("Where should it go out?"), self.exits(f, cx)),
            Step::Name => (tr("Name and port"), self.naming(f, cx)),
            Step::Making => {
                let what = if w.exit == Exit::Subscription { "Getting the servers…" } else { "Making it…" };
                let wait = div().flex().flex_col().items_center().gap(px(12.)).py(px(24.));
                (
                    tr("New card"),
                    wait.child(LoadingIndicator::new("wizard-making", tr(what))).child(tr(what)).into_any_element(),
                )
            }
            Step::Done => (w.address.name.clone(), self.done(cx)),
        };
        let nth = (w.step <= Step::Name).then(|| {
            let n = w.step as usize + 1;
            let bar = |i: usize| {
                div().h(px(4.)).flex_1().rounded_full().bg(if i < n { c.primary } else { c.secondary_container })
            };
            let text = tr("Step {n} of {total}").replace("{n}", &n.to_string()).replace("{total}", "3");
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().flex().gap(px(4.)).children((0..3).map(bar)))
                .child(div().type_style(typescale::LABEL_MEDIUM).child(text))
        });
        let error = (!w.error.is_empty()).then(|| div().text_color(c.error).child(w.error.clone()));
        let mut dialog = Dialog::new("wizard", title)
            .page(w.step as usize)
            .child(
                div()
                    .w(px(480.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .children(nth)
                    .child(content)
                    .children(error),
            )
            .shown(shown);
        dialog = match w.step {
            Step::Use => dialog.action(tr("Cancel"), cx.listener(|this, _, window, cx| this.close(window, cx))),
            Step::Done => dialog.action(
                tr("Show on the canvas"),
                cx.listener(|this, _, window, cx| {
                    let id = this.wizard.id.clone();
                    this.close(window, cx);
                    cx.emit(WizardEvent::Show(id));
                }),
            ),
            _ => dialog.action(tr("Back"), cx.listener(|this, _, _, cx| this.back(cx))),
        };
        let next = match w.step {
            Step::Use | Step::Exit => Some(tr("Next")),
            Step::Name => Some(tr("Make and run")),
            Step::Making => None,
            Step::Done => Some(tr("Done")),
        };
        if let Some(next) = next {
            dialog = dialog
                .ready(w.ready(&self.typed(cx)))
                .action(next, cx.listener(|this, _, window, cx| this.next(window, cx)));
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }
                    // (in a field: on to the next step)
                    "enter" if this.in_field(window, cx) => {
                        cx.stop_propagation();
                        this.next(window, cx);
                    }
                    _ => {}
                }))
                .child(dialog)
                .into_any_element(),
        )
    }

    #[cfg(test)]
    pub fn at(&self, step: Step) -> bool {
        self.wizard.step == step
    }

    fn in_field(&self, window: &Window, cx: &gpui::App) -> bool {
        self.fields.as_ref().is_some_and(|f| f.all().iter().any(|e| e.read(cx).focus_handle(cx).is_focused(window)))
    }
}
