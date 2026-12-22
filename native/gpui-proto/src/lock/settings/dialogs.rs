//! The lock settings' dialogs: how each looks, and which fields it has.

use super::*;

impl LockSettings {
    // ---- the dialogs ----

    /// The open dialog over the window (none while it is locked: the window does not draw it).
    pub fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(i) = self.to_field.take() {
            if self.open == Some(Open::Off) {
                self.off.update(cx, |f, cx| f.focus(window, cx));
            } else {
                let field = self.fields[i].read(cx).focus_handle(cx);
                window.focus(&field, cx);
            }
        }
        if self.closing
            && let Some(before) = self.before.take()
        {
            window.focus(&before, cx);
        }
        let open = self.open.clone()?;
        let c = *Theme::colors(cx);
        let page = cx.entity().downgrade();
        let press = move |f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let page = page.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |p, cx| f(p, window, cx));
            }
        };
        let (title, main) = match &open {
            Open::Setup { .. } => (tr("App lock"), tr("Turn on")),
            Open::Phrase { checking, .. } => {
                (tr("Your recovery phrase"), if *checking { tr("Done") } else { tr("I wrote it down") })
            }
            Open::Add { kind, .. } => (
                tr("Add a way"),
                match *kind {
                    "keyfile" => tr("Use a file..."),
                    "hello" => with_hello("Use {name}"),
                    "fido2" | "yubikey" | "passkey" => tr("Use the key"),
                    _ => tr("Add"),
                },
            ),
            Open::Rename(_) => (tr("Rename"), tr("Rename")),
            Open::Remove(..) => (tr("Remove"), tr("Remove")),
            Open::Renew(_) => (tr("Recovery phrase"), tr("Make a new phrase")),
            Open::Otp { .. } => (tr("Two-step code"), tr("Turn on")),
            Open::Admin => (tr("Admin lock"), tr("Turn on")),
            Open::Pause { .. } => (tr("Pause the lock"), tr("Pause")),
            Open::Off => (tr("Turn off the lock"), String::new()),
        };
        let body = self.body(&open, cx);
        let once = matches!(open, Open::Phrase { .. });
        let mut dialog = Dialog::new(format!("lock-{title}"), title).shown(!self.closing).child(
            div()
                .w(px(420.))
                .max_w_full()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(motion::shake(body, "lock-settings", self.refused))
                .when_some(self.asking.clone(), |d, t| d.child(note(t, &c)))
                .when_some(self.error.clone(), |d, t| {
                    d.child(div().type_style(typescale::BODY_MEDIUM).text_color(c.error).child(t))
                }),
        );
        // (the phrase is shown this once: only its own button goes on)
        if !once {
            dialog = dialog.on_dismiss(press(|p, _, cx| p.close(cx)));
        }
        if open != Open::Off {
            if !once {
                dialog = dialog.action(tr("Cancel"), press(|p, _, cx| p.close(cx)));
            }
            if matches!(open, Open::Add { kind: "keyfile", .. }) {
                dialog = dialog.action(tr("Make a key file..."), press(|p, _, cx| p.key_file(true, cx)));
            }
            if matches!(open, Open::Phrase { checking: true, .. }) {
                // (a word missed: the phrase again)
                dialog = dialog.action(
                    tr("Back"),
                    press(|p, _, cx| {
                        if let Some(Open::Phrase { checking, .. }) = &mut p.open {
                            *checking = false;
                        }
                        p.start(cx);
                    }),
                );
            }
            dialog = dialog.action(main, press(Self::submit));
        }
        let layer = div()
            .absolute()
            .inset_0()
            .on_key_down(cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                let typing = this.fields.iter().any(|f| f.read(cx).is_focused(window));
                match e.keystroke.key.as_str() {
                    // (Enter in a field; a focused button takes its own)
                    "enter" if typing => this.submit(window, cx),
                    "escape" if !once => this.close(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(dialog);
        Some(layer.into_any_element())
    }

    fn body(&mut self, open: &Open, cx: &mut Context<Self>) -> gpui::Div {
        let c = *Theme::colors(cx);
        let page = cx.entity().downgrade();
        // a choice in the dialog: what it does to `open`
        let change = move |f: fn(&mut Open, usize)| {
            let page = page.clone();
            move |i: &usize, _: &mut Window, cx: &mut gpui::App| {
                let i = *i;
                let _ = page.update(cx, |p, cx| {
                    if let Some(open) = &mut p.open {
                        f(open, i);
                    }
                    cx.notify();
                });
            }
        };
        let words = |now: usize, f: fn(&mut Open, usize)| {
            let mut g = ButtonGroup::new("phrase-words", tr("Recovery phrase"), now).on_select(change(f));
            for n in WORDS {
                g = g.item(manage::words(n), None);
            }
            g
        };
        let out = div().w_full().flex().flex_col().gap(px(16.));
        let fields = labels(open).into_iter().map(|l| self.fields[l.0].clone());
        match open {
            Open::Setup { pin, words: n } => {
                let strength = manage::strength(self.fields[1].read(cx).text());
                let typed = !self.fields[1].read(cx).text().is_empty() && !*pin;
                self.fields[1].update(cx, |f, _| f.set_supporting(typed.then(|| strength.into()), false));
                let page = cx.entity().downgrade();
                out.child(
                    ButtonGroup::new("setup-kind", tr("Way to unlock"), usize::from(*pin))
                        .item(tr("Password"), Some("password"))
                        .item(tr("PIN"), Some("pin"))
                        .on_select(move |i, _, cx| {
                            let pin = *i == 1;
                            let _ = page.update(cx, |p, cx| {
                                if let Some(Open::Setup { pin: now, .. }) = &mut p.open {
                                    *now = pin;
                                }
                                p.start(cx);
                            });
                        }),
                )
                .children(fields)
                .child(note(
                    tr("Words that open the settings when every other way is lost. More words are harder to guess"),
                    &c,
                ))
                .child(words(*n, |o, i| {
                    if let Open::Setup { words, .. } = o {
                        *words = i;
                    }
                }))
            }
            Open::Phrase { phrase, checking: false } => out
                .child(note(
                    tr("Write these words down in order and keep them somewhere safe. They are shown only now"),
                    &c,
                ))
                .child(div().flex().flex_wrap().gap(px(8.)).children(phrase.words.iter().enumerate().map(|(i, w)| {
                    div()
                        .w(px(132.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(crate::theme::shape::SMALL)
                        .bg(c.surface_container_highest)
                        .type_style(typescale::BODY_LARGE)
                        .text_color(c.on_surface)
                        .child(format!("{}. {w}", i + 1))
                }))),
            Open::Phrase { .. } => out.child(note(tr("Type two of the words to check"), &c)).children(fields),
            Open::Add { kind, net } => {
                let kinds = add_kinds(self.has.0, self.has.1);
                let names: Vec<_> =
                    kinds.iter().map(|k| if *k == "pin" { tr("PIN (6-12 digits)") } else { kind_title(k) }).collect();
                let now = kinds.iter().position(|k| k == kind).unwrap_or(0);
                let page = cx.entity().downgrade();
                let what = match *kind {
                    "os" => tr("A password, PIN, key file or {name} opens it. \"This OS account\" and a trusted network open only the data, with nobody there: the proxies start, the window still asks")
                        .replace("{name}", &tr(proxydock_core::hello::name())),
                    "network" => tr("Opens the data by itself while this PC is on a network that meets every condition given (an office, say). Anyone on that network can fake these, so use it where a locked window is enough"),
                    "tang" => tr("A company's Tang server (as Clevis uses for disks) opens the data by itself while this PC can reach it; the window still asks. Ask the administrator for the server's address and its signing key's thumbprint, and check that Look up shows the same one"),
                    _ => String::new(),
                };
                out.child(
                    Dropdown::new("add-kind", tr("Way to unlock"), &names, now)
                        .disabled(self.asking.is_some())
                        .on_pick(move |i, _, cx| {
                            let kind = kinds[*i];
                            let _ = page.update(cx, |p, cx| p.choose_kind(kind, cx));
                        }),
                )
                .when(!what.is_empty(), |d| d.child(note(what, &c)))
                .when(!net.is_empty(), |d| d.child(note(net.clone(), &c)))
                .children(fields)
                .when(*kind == "network", |d| {
                    d.child(
                        div().flex().child(
                            Button::new("net-look", tr("Use this network"))
                                .style(ButtonStyle::Tonal)
                                .icon("network_check")
                                .on_click(cx.listener(|this, _, _, _| this.send(json!({"cmd": "lock_net_look"})))),
                        ),
                    )
                })
                .when(*kind == "tang", |d| {
                    d.child(
                        div().flex().child(
                            Button::new("tang-look", tr("Look up"))
                                .style(ButtonStyle::Tonal)
                                .icon("network_check")
                                .disabled(self.asking.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.look_up(cx))),
                        ),
                    )
                })
            }
            Open::Rename(_) => out.children(fields),
            Open::Remove(_, title) => out.child(note(title.clone(), &c)),
            Open::Renew(n) => out
                .child(note(
                    tr("Words that open the settings when every other way is lost. More words are harder to guess"),
                    &c,
                ))
                .child(words(*n, |o, i| {
                    if let Open::Renew(n) = o {
                        *n = i;
                    }
                })),
            Open::Otp { uri, secret, when } => {
                // (in groups of four, easier to type)
                let groups: Vec<String> =
                    secret.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
                let mut times = ButtonGroup::new("otp-when", tr("Ask for it"), *when).on_select(change(|o, i| {
                    if let Open::Otp { when, .. } = o {
                        *when = i;
                    }
                }));
                for t in manage::otp_times() {
                    times = times.item(t, None);
                }
                out.child(note(tr("Scan this with an authenticator app (Google Authenticator, Microsoft Authenticator, 1Password, Aegis...), then type the code it shows"), &c))
                    .children(crate::ui::dialog::qr_code(uri, 180.).map(|q| div().flex().justify_center().child(q)))
                    .child(note(tr("Or type this key into the app by hand"), &c))
                    .child(div().type_style(typescale::BODY_LARGE).text_color(c.on_surface).child(groups.join(" ")))
                    .children(fields)
                    .child(note(tr("Ask for it"), &c))
                    .child(times)
            }
            Open::Admin => out
                .child(note(tr("A new password only the admin knows. The ways there are now only open ProxyDock"), &c))
                .children(fields),
            Open::Pause { timed, on } => {
                let modes = ButtonGroup::new("pause-mode", tr("Pause the lock"), usize::from(!*timed))
                    .item(tr("For a time"), None)
                    .item(tr("Until I turn it back on"), None)
                    .on_select(change(|o, i| {
                        if let Open::Pause { timed, .. } = o {
                            *timed = i == 0;
                        }
                    }));
                let chips = PAUSES.iter().zip(on).enumerate().map(|(i, (min, on))| {
                    FilterChip::new(format!("pause-{min}"), manage::pause_label(*min), *on).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(Open::Pause { on, .. }) = &mut this.open {
                                on[i] = !on[i];
                            }
                            cx.notify();
                        },
                    ))
                });
                let chips: Vec<_> = chips.collect();
                out.child(modes).when(*timed, |d| {
                    d.child(div().flex().flex_wrap().gap(px(8.)).children(chips))
                        .child(note(manage::pause_text(manage::pause_minutes(on)), &c))
                })
            }
            Open::Off => out
                .child(note(tr("Decrypts the settings again. The admin's way is asked again"), &c))
                .child(self.off.clone()),
        }
    }
}

/// The fields a dialog shows: (which, its label, dots).
pub(super) fn labels(open: &Open) -> Vec<(usize, String, bool)> {
    let name = (NAME, tr("Name (optional)"), false);
    match open {
        Open::Setup { pin, .. } => vec![
            (1, if *pin { tr("PIN (6-12 digits)") } else { tr("Password (at least 8 characters)") }, true),
            (2, tr("Type it again"), true),
        ],
        Open::Phrase { phrase, checking: true } => {
            let word = |i: usize| tr("Word {n}").replace("{n}", &(i + 1).to_string());
            vec![(1, word(phrase.ask.0), false), (2, word(phrase.ask.1), false)]
        }
        Open::Add { kind, .. } => {
            let mut out = match *kind {
                "password" => vec![(1, tr("Password (at least 8 characters)"), true)],
                "pin" => vec![(1, tr("PIN (6-12 digits)"), true)],
                "network" => vec![
                    (1, tr("Gateway MAC"), false),
                    (2, tr("IP range"), false),
                    (3, tr("Wi-Fi name"), false),
                    (4, tr("DNS suffix"), false),
                ],
                "tang" => vec![(1, tr("Server address"), false), (2, tr("Signing key thumbprint"), false)],
                _ => Vec::new(),
            };
            out.push(name);
            out
        }
        Open::Rename(_) => vec![name],
        Open::Otp { .. } => vec![(1, tr("Code"), false)],
        Open::Admin => vec![(1, tr("The admin's password"), true), (2, tr("Type it again"), true)],
        _ => Vec::new(),
    }
}

/// The fields that may not be empty (a network needs any one: the core says so).
pub(super) fn needed(open: &Open) -> Vec<usize> {
    match open {
        Open::Rename(_) | Open::Add { kind: "network", .. } => Vec::new(),
        _ => labels(open).into_iter().map(|l| l.0).filter(|i| *i != NAME).collect(),
    }
}
