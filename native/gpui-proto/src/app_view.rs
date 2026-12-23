//! The window: our own 48px title bar (Windows keeps snap layouts through the caption hit test), then the
//! navigation and the current page, laid out by the window's size class.

use gpui::{
    AnimationExt as _, AnimationPhase, AnyView, App, AppContext, Context, Entity, FocusHandle, IntoElement,
    ParentElement, Render, Role, SharedString, SpringAnimation, Styled, Window, div, prelude::*, px,
};

use proxydock_core::i18n::tr;

use crate::{
    form::sheet::{EditorSheet, SheetClosed},
    layout::{NavKind, SizeClass},
    lock::gate::{LockGate, Refused},
    pages::{
        MAX_CONTENT,
        canvas::CanvasPage,
        conns::ConnsPage,
        gallery::GalleryPage,
        home::HomePage,
        logs::LogsPage,
        network::NetworkPage,
        profiles::ProfilesView,
        routines::RoutinesPage,
        settings::SettingsPage,
        speed::SpeedPage,
        stats::StatsPage,
        theme::ThemePage,
        welcome::{Start, Welcome},
    },
    theme::{Theme, look, motion, typescale},
    ui::{self, Icon, StyledExt, nav::NavItem, nav::Navigation, title},
    win::WindowLook,
    work::metrics,
};

pub struct AppView {
    page: usize,
    home: Entity<HomePage>,
    gallery: Entity<GalleryPage>,
    stats: Entity<StatsPage>,
    conns: Entity<ConnsPage>,
    profiles: Entity<ProfilesView>,
    routines: Entity<RoutinesPage>,
    canvas: Entity<CanvasPage>,
    speed: Entity<SpeedPage>,
    /// the two network tests (the speed test is one)
    network: Entity<NetworkPage>,
    logs: Entity<LogsPage>,
    theme: Entity<ThemePage>,
    settings: Entity<SettingsPage>,
    focus: FocusHandle,
    first_frame: bool,
    /// the message at the bottom (a new `seq` each), and when it goes
    /// (its number, text, error, shown: false while it leaves)
    snack: Option<(u64, SharedString, bool, bool)>,
    /// the message that comes when that one is gone: its text, whether it is an error, its seconds
    next_snack: Option<(SharedString, bool, f32)>,
    /// the editor and the QR dialog are leaving (drawn going away for `motion::EXIT`, then dropped)
    editor_closing: bool,
    qr_closing: bool,
    snack_seq: u64,
    /// the way to the core (the window was started by ProxyDock)
    core: Option<crate::panel::link::Sender>,
    /// the block editor, while one is open
    editor: Option<(Entity<EditorSheet>, gpui::Subscription)>,
    /// what came from the core for the editor, applied when drawing (making the sheet needs the window)
    editor_in: Vec<EditorIn>,
    /// a client's QR code the core asked to show: (title, text)
    qr: Option<(SharedString, SharedString)>,
    /// the dialog holds the keyboard while open (Escape closes it), then gives it back to where it was
    dialog_focus: FocusHandle,
    focus_before: Option<Option<FocusHandle>>,
    /// the app lock's layer over the window; while it is locked nothing under it is drawn
    lock: Entity<LockGate>,
    /// the title bar's opacity popup: shown, or on its way out; and where the keyboard was before it
    opacity: Option<bool>,
    opacity_from: Option<FocusHandle>,
    opacity_focus: FocusHandle,
    /// the core has not said hello yet (whether it is locked is not known: nothing is drawn)
    awaiting_core: bool,
    /// the first-run guide
    welcome: Entity<Welcome>,
    /// a question is over the pages: the keys for them wait
    asking: bool,
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // follow the system's light/dark switch and accent colour
        cx.observe_window_appearance(window, |_, _, cx| Theme::sync_system(cx)).detach();
        // (Windows tells no window that its text size changed: looked at when the user comes back)
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                look::Look::sync_system(cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, |_, _, cx| WindowLook::moved(false, cx)).detach();
        cx.observe_global::<WindowLook>(|_, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let canvas = cx.new(CanvasPage::new);
        let speed = cx.new(SpeedPage::new);
        let network = cx.new(|cx| NetworkPage::new(speed.clone(), cx));
        let logs = cx.new(LogsPage::new);
        cx.subscribe(&logs, |this, _, e: &crate::pages::settings::Tell, cx| this.core_event(&e.0, cx)).detach();
        let core = connect_core(canvas.downgrade(), speed.downgrade(), cx);
        cx.subscribe(&speed, |this, _, _: &crate::pages::speed::Copied, cx| {
            this.snack(proxydock_core::i18n::tr("Copied"), false, 4.0, cx)
        })
        .detach();
        let settings = cx.new(SettingsPage::new);
        if let Some(core) = &core {
            settings.update(cx, |p, cx| p.attach_core(core.clone(), cx));
            speed.update(cx, |p, _| p.attach_core(core.clone()));
            network.read(cx).conn.clone().update(cx, |p, _| p.attach_core(core.clone()));
            logs.update(cx, |p, _| p.attach_core(core.clone()));
        }
        let lock = {
            let (core, home) = (core.clone(), focus.clone());
            cx.new(|cx| LockGate::new(std::rc::Rc::new(move |v| core.iter().for_each(|c| c.send(&v))), home, cx))
        };
        cx.subscribe(&lock, |this, _, e: &Refused, cx| this.snack(e.0.clone(), true, 6.0, cx)).detach();
        cx.subscribe(&settings, |this, _, e: &crate::pages::settings::Tell, cx| this.core_event(&e.0, cx)).detach();
        // (the lock settings' dialogs are drawn by this view, and the page's own question)
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let lock_page = settings.read(cx).lock.clone();
        cx.observe(&lock_page, |_, _, cx| cx.notify()).detach();
        // (locked or open again: what is under it goes or comes back)
        cx.observe(&lock, |_, _, cx| cx.notify()).detach();
        let stats = cx.new(|_| StatsPage::new(core.clone()));
        cx.subscribe(&stats, |this, _, e: &crate::pages::settings::Tell, cx| this.core_event(&e.0, cx)).detach();
        let profiles = cx.new(|_| ProfilesView::new(core.clone()));
        // (its questions are drawn by this view)
        cx.observe(&profiles, |_, _, cx| cx.notify()).detach();
        canvas.update(cx, |p, _| p.attach_profiles(profiles.clone()));
        let routines = cx.new(|cx| RoutinesPage::new(core.clone(), cx));
        cx.observe(&routines, |_, _, cx| cx.notify()).detach();
        let welcome = cx.new(|_| Welcome::default());
        cx.observe(&welcome, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&welcome, window, |this, _, start: &Start, window, cx| {
            this.canvas.update(cx, |p, cx| p.start_with(*start, cx));
            this.page = CANVAS_PAGE;
            window.focus(&this.focus, cx);
            cx.notify();
        })
        .detach();
        let home = cx.new(|_| HomePage::new(core.clone(), profiles.clone()));
        cx.subscribe(&home, |this, _, e: &crate::pages::home::Open, cx| {
            this.page = match e {
                crate::pages::home::Open::Stats => STATS_PAGE,
                crate::pages::home::Open::Conns => CONNS_PAGE,
                crate::pages::home::Open::Routines => ROUTINES_PAGE,
                crate::pages::home::Open::Vms => {
                    this.settings.update(cx, |p, cx| p.show(crate::work::settings::Tab::Bypass, cx));
                    SETTINGS_PAGE
                }
            };
            cx.notify();
        })
        .detach();
        let awaiting_core = core.is_some();
        Self {
            // PROXYDOCK_PROTO_PAGE=n opens at that page (to try those a narrow window has no place for in its bar);
            // PROXYDOCK_PAGE is the tray's
            page: std::env::var("PROXYDOCK_PROTO_PAGE")
                .ok()
                .and_then(|n| n.parse().ok())
                .or_else(|| Some(page_of(std::env::var("PROXYDOCK_PAGE").ok()?.parse().ok()?)))
                .unwrap_or(0),
            home,
            profiles,
            routines,
            network,
            logs,
            gallery: cx.new(GalleryPage::new),
            stats,
            conns: cx.new(|cx| ConnsPage::new(core.clone(), cx)),
            canvas,
            speed,
            theme: cx.new(|_| ThemePage),
            settings,
            focus,
            first_frame: true,
            snack: None,
            next_snack: None,
            editor_closing: false,
            qr_closing: false,
            snack_seq: 0,
            core,
            editor: None,
            editor_in: Vec::new(),
            qr: None,
            dialog_focus: cx.focus_handle(),
            focus_before: None,
            lock,
            opacity: None,
            opacity_from: None,
            opacity_focus: cx.focus_handle(),
            awaiting_core,
            welcome,
            asking: false,
        }
    }

    fn core_profiles(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) {
        self.profiles.update(cx, |p, cx| p.apply(v, cx));
        self.routines.update(cx, |p, cx| p.profiles(v, cx));
    }

    fn core_settings(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) {
        self.settings.update(cx, |p, cx| p.core_settings(v, cx));
        self.routines.update(cx, |p, cx| p.core_settings(v, cx));
        let r = &self.routines.read(cx).routines;
        let (n, active) = (r.list.len(), r.active_names());
        let vms = self.settings.read(cx).direct_lines();
        self.home.update(cx, |p, cx| {
            p.show_routines(n, active, cx);
            p.show_vms(vms, cx);
        });
        if let Some(on) = v["values"]["flow_fins"].as_bool() {
            self.canvas.update(cx, |p, cx| {
                p.set_fins(on);
                cx.notify();
            });
        }
    }

    /// The app lock's news. Locking puts away what was open over the page (an editor stays, unseen, with its
    /// draft).
    fn lock_event(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) {
        let page = self.settings.read(cx).lock.clone();
        // (a refusal goes to what asked: the gate, else the settings' own dialog, else it is told at the bottom)
        let to_page = v["ev"] == "lock_error" && !self.lock.read(cx).asks() && page.read(cx).asks();
        if to_page || v["ev"] != "lock_error" {
            page.update(cx, |p, cx| p.core_event(v, cx));
        }
        let only_state = serde_json::json!({"ev": "lock", "lock": v["lock"]});
        self.lock.update(cx, |l, cx| l.core_event(if to_page { &only_state } else { v }, cx));
        if self.lock.read(cx).locked() {
            self.qr = None;
            self.focus_before = None;
            self.profiles.update(cx, |p, _| p.drop_question());
            self.routines.update(cx, |p, _| p.drop_question());
            self.settings.update(cx, |p, cx| {
                p.answer(false, None, cx);
                p.answer_consent(false, None, cx);
            });
        }
    }

    /// The editor's news from the core: a form opens the sheet (or comes to the open one), errors go to it, a
    /// save closes it.
    fn apply_editor_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for news in std::mem::take(&mut self.editor_in) {
            // (a form while the last sheet leaves: a new sheet)
            if self.editor_closing && matches!(news, EditorIn::Form(_)) {
                self.editor = None;
                self.editor_closing = false;
            }
            match (news, &self.editor) {
                (EditorIn::Form(form), Some((e, _))) => e.update(cx, |e, cx| e.update(form, cx)),
                (EditorIn::Form(form), None) => {
                    let Some(core) = self.core.clone() else { continue };
                    let e = cx.new(|cx| EditorSheet::new(form, core, window, cx));
                    let sub = cx.subscribe(&e, |this, _, _: &SheetClosed, cx| {
                        this.editor_closing = true;
                        this.after_exit(cx, |this| {
                            if this.editor_closing {
                                this.editor = None;
                                this.editor_closing = false;
                            }
                        });
                        cx.notify();
                    });
                    self.editor = Some((e, sub));
                }
                (EditorIn::Errors(errors), Some((e, _))) => e.update(cx, |e, cx| e.errors(errors, cx)),
                // (unsaved changes stay, with the page turned beside or under them)
                (EditorIn::Leave, Some((e, _))) if !e.read(cx).dirty() => e.update(cx, |e, cx| e.close(window, cx)),
                (EditorIn::Saved, Some((e, _))) => e.update(cx, |e, cx| e.done(window, cx)),
                _ => {}
            }
        }
    }

    /// Runs `f` once what is leaving has gone (`motion::EXIT` from now).
    fn after_exit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self) + 'static) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ui::motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                f(this);
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows `text` at the bottom for `secs`. One at a time: the one there leaves first, then the newest comes.
    fn snack(&mut self, text: impl Into<SharedString>, error: bool, secs: f32, cx: &mut Context<Self>) {
        let new = (text.into(), error, secs);
        match self.snack.as_ref().map(|s| s.0) {
            Some(seq) => {
                self.next_snack = Some(new);
                self.unsnack(seq, cx);
            }
            None => self.raise(new, cx),
        }
    }

    fn raise(&mut self, (text, error, secs): (SharedString, bool, f32), cx: &mut Context<Self>) {
        self.snack_seq += 1;
        let seq = self.snack_seq;
        self.snack = Some((seq, text, error, true));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs_f32(secs)).await;
            let _ = this.update(cx, |this, cx| this.unsnack(seq, cx));
        })
        .detach();
    }

    /// The snackbar `seq` leaves (if it is still the one shown), and the one that waits comes.
    fn unsnack(&mut self, seq: u64, cx: &mut Context<Self>) {
        let Some(s) = self.snack.as_mut().filter(|s| s.0 == seq && s.3) else { return };
        s.3 = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ui::motion::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                this.snack = None;
                if let Some(next) = this.next_snack.take() {
                    this.raise(next, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the core tells the window besides the canvas (controller.rs's `ev`s, as the Slint window shows them):
    /// messages at the bottom, text onto the clipboard, a QR code, the blocks' latency badges.
    fn core_event(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) {
        use proxydock_core::i18n::tr;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match v["ev"].as_str().unwrap_or("") {
            "info" => self.snack(s("message"), false, 4.0, cx),
            "error" => {
                // (a save may be what went wrong)
                self.settings.update(cx, |p, _| p.save_refused());
                self.snack(s("message"), true, 5.0, cx)
            }
            // the tray opened this window on a page (it is in front already)
            "go" => {
                self.page = page_of(v["page"].as_u64().unwrap_or(0));
                self.editor_in.push(EditorIn::Leave);
                cx.notify();
            }
            "restart_needed" => self.snack(s("message"), false, 8.0, cx),
            "warn" => self.snack(s("message"), true, 6.0, cx),
            // a short result: a success says what it found, a failure also what failed
            "notice" => {
                let ok = v["ok"] == serde_json::Value::Bool(true);
                let (title, text) = (s("title"), s("text"));
                let msg = match (text.is_empty(), ok) {
                    (true, _) => title,
                    (false, true) => text,
                    (false, false) => format!("{title}\n{text}"),
                };
                self.snack(msg, !ok, if ok { 4.0 } else { 7.0 }, cx);
            }
            // text for another program (a client's address): onto the clipboard
            "show_text" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(s("text")));
                self.snack(tr("Copied"), false, 4.0, cx);
            }
            // a text to keep as a file (an editor's button): where is asked
            "save_file" => {
                let home = std::env::home_dir().unwrap_or_default();
                let (path, text) = (cx.prompt_for_new_path(&home, Some(&s("name"))), s("text"));
                cx.spawn(async move |this, cx| {
                    let Some(path) = path.await.ok().and_then(Result::ok).flatten() else { return };
                    let to = path.clone();
                    let done = cx.background_spawn(async move { std::fs::write(to, text) }).await;
                    let _ = this.update(cx, |this, cx| match done {
                        Ok(()) => this.snack(format!("{}\n{}", tr("Saved"), path.display()), false, 4.0, cx),
                        Err(e) => this.snack(e.to_string(), true, 6.0, cx),
                    });
                })
                .detach();
            }
            "show_qr" => {
                if ui::dialog::qr_code(&s("text"), 1.0).is_some() {
                    self.qr = Some((s("title").into(), s("text").into()));
                    self.qr_closing = false;
                    cx.notify();
                } else {
                    self.snack(tr("Too long for a QR code"), true, 5.0, cx);
                }
            }
            // the block editor: its form (on "edit", after adding a block, and after each change), what is wrong
            // with a save, the save done
            "form" => {
                self.editor_in.push(EditorIn::Form(crate::form::model::parse(v)));
                cx.notify();
            }
            "form_errors" => {
                let errors =
                    v["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str()).map(String::from).collect();
                self.editor_in.push(EditorIn::Errors(errors));
                cx.notify();
            }
            "form_saved" => {
                self.editor_in.push(EditorIn::Saved);
                cx.notify();
            }
            // the speed test: its choices and a run's progress; started from a block's menu here, it comes forward
            "speed_info" | "speed_open" | "speed_start" | "speed_progress" | "speed_result" => {
                if self.speed.update(cx, |p, cx| p.core_event(v, cx)) {
                    self.page = NETWORK_PAGE;
                    self.network.update(cx, |p, cx| p.show_speed(cx));
                    cx.notify();
                }
            }
            "settings" => {
                self.home.update(cx, |p, cx| p.core_event(v, cx));
                self.core_settings(&v["settings"], cx);
            }
            "stats" => {
                self.home.update(cx, |p, cx| p.core_event(v, cx));
                self.stats.update(cx, |p, cx| p.core_event(v, cx));
                // (the open connections are asked for once a second, only while they are shown)
                if self.page == CONNS_PAGE {
                    self.conns.update(cx, |p, _| p.ask());
                }
            }
            "profiles" => self.core_profiles(&v["profiles"], cx),
            "connections" => self.conns.update(cx, |p, cx| p.core_event(v, cx)),
            "usage_series" => self.stats.update(cx, |p, cx| p.core_event(v, cx)),
            // a card started, stopped or failed (the board does not come again for it)
            "card" => {
                self.home.update(cx, |p, cx| p.core_event(v, cx));
                self.canvas.update(cx, |p, cx| p.core_card(&v["card"], cx));
                self.speed.update(cx, |p, cx| p.core_card(&v["card"], cx));
                self.stats.update(cx, |p, cx| p.core_event(v, cx));
                self.conn_event(v, cx);
            }
            // the way a log line's connection took: lit on the canvas, which comes forward
            "route" => {
                let wires: Vec<_> =
                    v["links"].as_array().into_iter().flatten().filter_map(|l| Some(l.as_u64()? as usize)).collect();
                if self.canvas.update(cx, |p, cx| p.show_way(wires, cx)) {
                    self.page = CANVAS_PAGE;
                    self.snack(tr("The connection's way is lit on the canvas"), false, 4.0, cx);
                } else {
                    let why = s("error");
                    let gone =
                        "This connection's way is no longer known (only recent connections of running cards are)";
                    self.snack(if why.is_empty() { tr(gone) } else { why }, true, 5.0, cx);
                }
                cx.notify();
            }
            "log" => self.logs.update(cx, |p, cx| p.core_event(v, cx)),
            "conn_sites" | "conn_start" | "conn_result" | "conn_done" => self.conn_event(v, cx),
            "lock" | "lock_confirm" | "lock_error" | "lock_otp" => self.lock_event(v, cx),
            "lock_phrase" | "lock_otp_new" | "lock_net" => {
                let page = self.settings.read(cx).lock.clone();
                page.update(cx, |p, cx| p.core_event(v, cx));
            }
            "update" | "update_dialog" | "update_progress" | "update_ready" => {
                self.settings.update(cx, |p, cx| p.update_event(v, cx));
            }
            "about" => self.settings.update(cx, |p, cx| p.core_about(&v["about"], cx)),
            "bypass_consent" => self.settings.update(cx, |p, cx| p.vm_consent(v, cx)),
            "web_cert" | "web_acme" => self.settings.update(cx, |p, cx| p.remote_event(v, cx)),
            "flow" => {
                self.canvas.update(cx, |p, cx| {
                    p.core_flow(v);
                    cx.notify();
                });
            }
            "latency" => {
                self.canvas.update(cx, |p, cx| {
                    p.core_latency(&v["latency"]);
                    cx.notify();
                });
            }
            "snippets" => self.canvas.update(cx, |p, _| p.core_snippets(&v["list"])),
            "rule_test" => self.canvas.update(cx, |p, cx| p.rules_answer(v, cx)),
            "undo" => {
                self.canvas.update(cx, |p, cx| {
                    p.core_steps(v);
                    cx.notify();
                });
            }
            _ => {}
        }
    }

    /// The connection test's news (and the cards it can go through).
    fn conn_event(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) {
        let conn = self.network.read(cx).conn.clone();
        conn.update(cx, |p, cx| p.core_event(v, cx));
        // (the speed test's choices come along: at the start only so)
        if v["conn"]["speed"].is_object() {
            let info = serde_json::json!({"ev": "speed_info", "speed": v["conn"]["speed"]});
            self.speed.update(cx, |p, cx| p.core_event(&info, cx));
        }
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.qr_closing {
            return;
        }
        self.qr_closing = true;
        self.after_exit(cx, |this| {
            if this.qr_closing {
                this.qr = None;
                this.qr_closing = false;
            }
        });
        match self.focus_before.take() {
            Some(Some(f)) => window.focus(&f, cx),
            _ => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// The QR dialog over everything, while one is asked for.
    fn qr_dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        use proxydock_core::i18n::tr;
        let (title, text) = self.qr.clone()?;
        let close = cx.listener(|this, _: &gpui::ClickEvent, window, cx| this.close_dialog(window, cx));
        let copy_text = text.clone();
        Some(
            ui::dialog::Dialog::new(
                "qr-dialog",
                if title.is_empty() { tr("QR code for clients").into() } else { title },
            )
            .child(div().flex().justify_center().children(ui::dialog::qr_code(&text, 240.)))
            .child(div().max_w(px(320.)).type_style(typescale::BODY_SMALL).child(text))
            .action(
                tr("Copy"),
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text.to_string()));
                    this.snack(tr("Copied"), false, 4.0, cx);
                }),
            )
            .action(tr("Close"), close)
            .shown(!self.qr_closing)
            .on_dismiss(cx.listener(|this, _: &gpui::ClickEvent, window, cx| this.close_dialog(window, cx))),
        )
    }

    fn open_opacity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opacity = Some(true);
        self.opacity_from = window.focused(cx);
        window.focus(&self.opacity_focus, cx);
        cx.notify();
    }

    fn close_opacity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opacity != Some(true) {
            return;
        }
        self.opacity = Some(false);
        window.focus(&self.opacity_from.take().unwrap_or_else(|| self.focus.clone()), cx);
        self.after_exit(cx, |this| this.opacity = this.opacity.filter(|shown| *shown));
        cx.notify();
    }

    /// The opacity's slider under the title bar's buttons; a press anywhere else closes it.
    fn opacity_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        use crate::pages::settings::window::{opacity_slider, opacity_title};
        let shown = self.opacity?;
        let c = *Theme::colors(cx);
        let popup = div()
            .id("opacity-popup")
            .role(Role::Group)
            .aria_label(proxydock_core::i18n::tr("Opacity"))
            .occlude()
            .w(px(280.))
            .p(px(16.))
            .pb(px(8.))
            .rounded(crate::theme::shape::LARGE)
            .bg(c.surface_container)
            .shadow(ui::elevation(&c, 2))
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if matches!(e.keystroke.key.as_str(), "escape" | "enter" | "tab") {
                    cx.stop_propagation();
                    this.close_opacity(window, cx);
                }
            }))
            .child(opacity_title(cx))
            .child(opacity_slider("title-opacity", cx).focus(&self.opacity_focus));
        let popup = ui::motion::appear(popup, "opacity-popup-in", shown, ui::motion::From::Above(8.));
        let place = div().absolute().top(px(44.)).right(px(16.)).child(popup);
        Some(div().absolute().inset_0().child(place).when(shown, |d| {
            d.occlude().on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| this.close_opacity(window, cx)),
            )
        }))
    }

    /// Whether something is over the pages that the keys belong to.
    fn covered(&self, cx: &App) -> bool {
        self.asking || self.awaiting_core || self.lock.read(cx).locked()
    }

    pub fn items() -> Vec<NavItem> {
        [
            ("Home", "home"),
            ("Components", "tune"),
            ("Statistics", "monitoring"),
            ("Connections", "swap_horiz"),
            ("Canvas", "account_tree"),
            ("Routines", "bolt"),
            ("Network", "speed"),
            ("Logs", "description"),
            ("Theme", "palette"),
            ("Settings", "settings"),
        ]
        .into_iter()
        .map(|(l, i)| NavItem { label: tr(l).into(), icon: i })
        .collect()
    }

    fn page_view(&self) -> AnyView {
        match self.page {
            0 => self.home.clone().into(),
            1 => self.gallery.clone().into(),
            STATS_PAGE => self.stats.clone().into(),
            CONNS_PAGE => self.conns.clone().into(),
            CANVAS_PAGE => self.canvas.clone().into(),
            ROUTINES_PAGE => self.routines.clone().into(),
            NETWORK_PAGE => self.network.clone().into(),
            LOGS_PAGE => self.logs.clone().into(),
            SETTINGS_PAGE => self.settings.clone().into(),
            _ => self.theme.clone().into(),
        }
    }

    fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let width = f32::from(window.viewport_size().width);
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.))
            .w_full()
            .bg(c.surface)
            .child(
                title::drag(div().id("drag"), window, cx)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(12.))
                    .pl(title::start(window))
                    .child(Icon::new("shield").size(px(20.)).color(c.primary))
                    // (in the narrowest windows the buttons leave no room for a name)
                    .when(width >= 420., |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .type_style(typescale::TITLE_SMALL)
                                .text_color(c.on_surface)
                                .child(ui::cut("title", "ProxyDock · GPUI")),
                        )
                    }),
            )
            .when(WindowLook::available(), |d| {
                let pinned = WindowLook::get(cx).pinned;
                d.child(
                    ui::IconButton::new("opacity", "opacity", proxydock_core::i18n::tr("Opacity"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_opacity(window, cx))),
                )
                .child(
                    ui::IconButton::new(
                        "pin",
                        "push_pin",
                        proxydock_core::i18n::tr(if pinned { "Stop keeping on top" } else { "Keep on top" }),
                    )
                    .selected(pinned)
                    .on_click(move |_, _, cx| WindowLook::set_pinned(!pinned, cx)),
                )
            })
            .when(self.lock.read(cx).can_lock(), |d| {
                let lock = self.lock.clone();
                d.child(
                    ui::IconButton::new("lock-now", "lock", proxydock_core::i18n::tr("Lock now"))
                        .on_click(move |_, _, cx| lock.update(cx, |l, _| l.lock_now())),
                )
            })
            .children(title::captions(window, &c))
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = look::frame(window, cx);
        // a dialog just opened: it takes the keyboard
        if self.qr.is_some() && !self.qr_closing && self.focus_before.is_none() {
            self.focus_before = Some(window.focused(cx));
            window.focus(&self.dialog_focus, cx);
        }
        if self.first_frame {
            self.first_frame = false;
            window.on_next_frame(|_, _| eprintln!("first frame: {:.0} ms", metrics::since_start_ms()));
        }
        self.apply_editor_in(window, cx);
        let c = *Theme::colors(cx);
        let hidden = self.awaiting_core || self.lock.read(cx).locked();
        let width = f32::from(window.viewport_size().width);
        let class = SizeClass::of(width);
        let nav_kind = class.nav();
        let margin = class.margin();

        // (a bar holds five at most: the trial's own pages are left out of it, but for the one open, in the logs' place)
        let bar = [0, CANVAS_PAGE, NETWORK_PAGE, SETTINGS_PAGE];
        // (the statistics, the connections and the routines are gone to from the home page: that stays the chosen one)
        let place = match self.page {
            STATS_PAGE | CONNS_PAGE | ROUTINES_PAGE if nav_kind == NavKind::Bar => 0,
            p => p,
        };
        let fifth = if bar.contains(&place) { LOGS_PAGE } else { place };
        let (places, items): (Vec<usize>, Vec<NavItem>) = Self::items()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| nav_kind != NavKind::Bar || bar.contains(i) || *i == fifth)
            .unzip();
        let at = places.iter().position(|p| *p == place).unwrap_or(0);

        let nav = Navigation::new(nav_kind, items, at).on_select(cx.listener(move |this, i: &usize, _, cx| {
            this.page = places[*i];
            cx.notify();
        }));

        // the page fades in, and does not move (M3: between top-level places); keyed by page so each switch replays it
        let page = div().w_full().max_w(px(MAX_CONTENT)).child(self.page_view()).with_spring(
            SharedString::from(format!("page-fade-{}", self.page)),
            SpringAnimation::new(motion::EFFECTS_DEFAULT).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
            |d, p| d.opacity(p.0.clamp(0.0, 1.0)),
        );
        // the canvas fills the space (it pans itself), and the settings, the logs and the connections (what is above their lists stays put); the other pages scroll in a centred column
        let full = matches!(self.page, CONNS_PAGE | CANVAS_PAGE | ROUTINES_PAGE | LOGS_PAGE | SETTINGS_PAGE);
        let content = div()
            .id("content")
            .role(Role::Main)
            .aria_label(tr("Content"))
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .when(full, |d| {
                d.overflow_hidden().child(div().size_full().child(self.page_view()).with_spring(
                    SharedString::from(format!("page-fade-{}", self.page)),
                    SpringAnimation::new(motion::EFFECTS_DEFAULT).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
                    |d, p| d.opacity(p.0.clamp(0.0, 1.0)),
                ))
            })
            .when(!full, |d| {
                d.overflow_y_scroll()
                    .child(div().flex().justify_center().p(px(margin)).pb(px(margin + 24.)).child(page))
            });

        // the editor: a side sheet over the content on the right, the whole content on a compact window
        let content = div().relative().flex().flex_1().min_w(px(0.)).min_h(px(0.)).child(content).when_some(
            self.editor.as_ref().map(|(e, _)| e.clone()),
            |d, e| {
                // (it slides in from the right edge, or rises from below when it is the whole content)
                let w = SHEET_W.min(width - 96.);
                let from =
                    if nav_kind == NavKind::Bar { ui::motion::From::Below(48.) } else { ui::motion::From::Right(w) };
                let sheet = div().absolute().top_0().bottom_0().right_0().child(ui::motion::appear(
                    div().size_full().child(e),
                    "editor-sheet",
                    !self.editor_closing,
                    from,
                ));
                d.child(if nav_kind == NavKind::Bar { sheet.left_0() } else { sheet.w(px(w)) })
            },
        );
        let body = match nav_kind {
            NavKind::Bar => div().flex().flex_col().flex_1().min_h(px(0.)).child(content).child(nav),
            _ => div().flex().flex_1().min_h(px(0.)).child(nav).child(content),
        };

        let body = if hidden { div().flex_1() } else { body };
        let lock_page = self.settings.read(cx).lock.clone();
        let update = if hidden { None } else { self.settings.update(cx, |p, cx| p.update_dialog(cx)) };
        let question = if hidden { None } else { self.settings.update(cx, |p, cx| p.dialog(cx)) };
        let profile = if hidden { None } else { self.profiles.update(cx, |p, cx| p.dialog(cx)) };
        let routine = if hidden { None } else { self.routines.update(cx, |p, cx| p.dialog(cx)) };
        let welcome = if hidden { None } else { self.welcome.update(cx, |w, cx| w.dialog(cx)) };
        let consent = if hidden { None } else { self.settings.update(cx, |p, cx| p.vm_dialog(cx)) };
        let lock_dialog = if hidden { None } else { lock_page.update(cx, |p, cx| p.dialog(window, cx)) };

        // (what is at the page's lower edge, which a message goes over)
        let under = match self.page {
            CANVAS_PAGE => self.canvas.read(cx).bars() + 16.,
            _ if full => 96.,
            _ => 24.,
        };
        let asked = [update.is_some(), question.is_some(), profile.is_some(), routine.is_some()];
        self.asking = asked.contains(&true)
            || welcome.is_some()
            || consent.is_some()
            || lock_dialog.is_some()
            || self.qr.is_some();

        div()
            .id("root")
            .role(Role::Application)
            .aria_label("ProxyDock GPUI")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::Find, window, cx| {
                if this.editor.is_some() || this.covered(cx) {
                    return;
                }
                match this.page {
                    CANVAS_PAGE => this.canvas.update(cx, |p, cx| p.search(window, cx)),
                    SETTINGS_PAGE => this.settings.update(cx, |p, cx| p.search(window, cx)),
                    LOGS_PAGE => this.logs.update(cx, |p, cx| p.search(window, cx)),
                    CONNS_PAGE => this.conns.update(cx, |p, cx| p.search(window, cx)),
                    _ => {}
                }
            }))
            .on_action(cx.listener(|this, _: &crate::SaveNow, window, cx| {
                if this.covered(cx) {
                    return;
                }
                if let Some((e, _)) = &this.editor {
                    return e.clone().update(cx, |e, cx| e.save_now(cx));
                }
                match this.page {
                    SETTINGS_PAGE => this.settings.update(cx, |p, cx| p.save_now(window, cx)),
                    ROUTINES_PAGE => this.routines.update(cx, |p, cx| p.save_now(window, cx)),
                    _ => {}
                }
            }))
            .on_action(cx.listener(|this, to: &crate::GoTo, _, cx| {
                // (the trial's own page of components has no number)
                let page = (0..Self::items().len()).filter(|p| *p != COMPONENTS_PAGE).nth(to.0 - 1);
                if let Some(page) = page.filter(|_| this.editor.is_none() && !this.covered(cx)) {
                    this.page = page;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_, _: &crate::FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &crate::FocusPrev, window, cx| window.focus_prev(cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.surface)
            .text_color(c.on_surface)
            .font_family(font)
            .type_style(typescale::BODY_MEDIUM)
            .child(self.title_bar(window, cx))
            .child(body)
            // (not over the navigation bar's narrow page)
            .children((nav_kind != NavKind::Bar).then(|| {
                // the size class, for checking the breakpoints while resizing
                div()
                    .absolute()
                    .bottom(px(8.))
                    .right(px(12.))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(c.surface_container_highest)
                    .text_color(c.on_surface_variant)
                    .type_style(typescale::LABEL_SMALL)
                    .child(format!("{} · {:.0}px", class.label(), width))
            }))
            .when_some(self.snack.clone(), |d, (seq, text, error, shown)| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        // (above the navigation bar, and above the canvas's toolbar)
                        .bottom(px(under + if nav_kind == NavKind::Bar { ui::nav::BAR_HEIGHT } else { 0. }))
                        .child(ui::snackbar::Snackbar::new(seq, text).error(error).shown(shown).on_close(
                            proxydock_core::i18n::tr("Close"),
                            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.unsnack(seq, cx)),
                        )),
                )
            })
            .children(lock_dialog)
            .children(question)
            .children(profile)
            .children(routine)
            .children(consent)
            .children(update)
            .children(welcome)
            .child(self.lock.clone())
            .children(self.opacity_popup(cx))
            .when_some(self.qr_dialog(cx), |d, dialog| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .when(!self.qr_closing, |d| d.track_focus(&self.dialog_focus))
                        .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                            if e.keystroke.key == "escape" {
                                cx.stop_propagation();
                                this.close_dialog(window, cx);
                            }
                        }))
                        .child(dialog),
                )
            })
            .children(title::edges(window, &c))
    }
}

/// Started by ProxyDock as its window (PROXYDOCK_IPC): says hello as the window and keeps the canvas page fed with
/// the core's canvas. Waiting runs on the background pool, so nothing polls; the core going away closes the app.
fn connect_core(
    canvas: gpui::WeakEntity<CanvasPage>,
    speed: gpui::WeakEntity<SpeedPage>,
    cx: &mut Context<AppView>,
) -> Option<crate::panel::link::Sender> {
    std::env::var_os(crate::panel::link::ENV)?;
    let mut link = match crate::panel::link::Link::connect_as(false) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("no core: {e}");
            return None;
        }
    };
    let mut events = Some(link.take_events());
    let sender = link.sender();
    let _ = canvas.update(cx, |p, _| p.attach_core(sender.clone()));
    cx.spawn(async move |this, cx| {
        // (the link stays here: dropping it would close the connection)
        let _link = link;
        loop {
            let rx = events.take().expect("events");
            let (rx, ev) = cx
                .background_spawn(async move {
                    let ev = rx.recv().ok();
                    (rx, ev)
                })
                .await;
            events = Some(rx);
            let Some(v) = ev else { break };
            let go_on = cx.update(|cx| match v["ev"].as_str().unwrap_or("") {
                "hello" | "graph" => {
                    if v.get("language").is_some() {
                        proxydock_core::i18n::apply(&v);
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.home.update(cx, |p, cx| p.core_event(&v, cx));
                        this.conn_event(&v, cx);
                        this.logs.update(cx, |p, cx| p.core_event(&v, cx));
                        this.stats.update(cx, |p, cx| p.core_event(&v, cx));
                    });
                    // (the speed test measures through the running cards too)
                    let _ = speed.update(cx, |p, cx| p.core_canvas(&v["canvas"], cx));
                    if v["settings"]["values"].is_object() {
                        let _ = this.update(cx, |this, cx| this.core_settings(&v["settings"], cx));
                    }
                    if v["ev"] == "hello" {
                        let _ = this.update(cx, |this, cx| {
                            this.awaiting_core = false;
                            this.core_profiles(&v["profiles"], cx);
                            this.settings.update(cx, |p, cx| {
                                p.update_event(&v, cx);
                                p.core_about(&v["about"], cx);
                            });
                            this.welcome.update(cx, |w, cx| w.due(v["welcome"] == true, cx));
                            this.lock_event(&serde_json::json!({"ev": "lock", "lock": v["lock"]}), cx);
                            cx.notify();
                        });
                    }
                    canvas
                        .update(cx, |p, cx| {
                            p.core_cards(&v["cards"]);
                            p.core_canvas(&v["canvas"], cx);
                            // (what it knew before this window came)
                            if v["ev"] == "hello" {
                                p.core_add_menu(&v["add_menu"]);
                                p.core_latency(&v["latency"]);
                                p.core_steps(&v);
                            }
                            // (the minimap as the user left it)
                            if let Some(on) = v["settings"]["values"]["canvas_minimap"].as_bool() {
                                p.set_minimap(on);
                            }
                            cx.notify();
                        })
                        .is_ok()
                }
                "language" => {
                    proxydock_core::i18n::apply(&v);
                    cx.refresh_windows();
                    true
                }
                "close_window" => false,
                _ => {
                    let _ = this.update(cx, |this, cx| this.core_event(&v, cx));
                    true
                }
            });
            if !go_on {
                break;
            }
        }
        cx.update(|cx| {
            // (its place as it is now: closing this way asks nobody)
            WindowLook::moved(true, cx);
            cx.quit()
        });
    })
    .detach();
    Some(sender)
}

/// What the core sent for the block editor (see `AppView::apply_editor_in`).
enum EditorIn {
    Form(crate::form::model::Form),
    Errors(Vec<String>),
    Saved,
    /// another page was asked for
    Leave,
}

/// the network tests' place in the navigation
const COMPONENTS_PAGE: usize = 1;
const STATS_PAGE: usize = 2;
const CONNS_PAGE: usize = 3;
const CANVAS_PAGE: usize = 4;
const ROUTINES_PAGE: usize = 5;
const NETWORK_PAGE: usize = 6;
const LOGS_PAGE: usize = 7;
const SETTINGS_PAGE: usize = 9;

/// The page the tray means by the number it gives (the Slint window's pages).
fn page_of(tray: u64) -> usize {
    match tray {
        2 => LOGS_PAGE,
        4 | 7..=9 => SETTINGS_PAGE,
        5 => STATS_PAGE,
        6 => NETWORK_PAGE,
        11 => CONNS_PAGE,
        12 => ROUTINES_PAGE,
        _ => 0,
    }
}

/// the editor sheet's width on a window wide enough to keep the canvas beside it
const SHEET_W: f32 = 400.0;

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn one_message_leaves_before_the_newest_comes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        let now = |v: &AppView| v.snack.as_ref().map(|s| (s.1.to_string(), s.3));
        view.update(cx, |v, cx| {
            v.snack("one", false, 4.0, cx);
            v.snack("two", false, 4.0, cx);
            v.snack("three", false, 4.0, cx);
            assert_eq!(now(v), Some(("one".into(), false)));
        });
        cx.executor().advance_clock(ui::motion::EXIT * 2);
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(now(v), Some(("three".into(), true))));
        cx.executor().advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        cx.executor().advance_clock(ui::motion::EXIT * 2);
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(now(v), None));
    }

    #[gpui::test]
    fn the_tray_turns_an_open_window_to_its_page(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        for (tray, page) in [(2, LOGS_PAGE), (4, SETTINGS_PAGE), (0, 0)] {
            view.update(cx, |v, cx| v.core_event(&serde_json::json!({"ev": "go", "page": tray}), cx));
            cx.run_until_parked();
            view.read_with(cx, |v, _| assert_eq!(v.page, page));
        }
    }

    #[gpui::test]
    fn the_keys_go_to_pages_and_their_search(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::bind_keys(cx);
            crate::ui::text_field::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        cx.run_until_parked();
        for (key, page) in [("alt-1", 0), ("alt-2", STATS_PAGE), ("alt-9", SETTINGS_PAGE), ("alt-4", CANVAS_PAGE)] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            view.read_with(cx, |v, _| assert_eq!(v.page, page, "{key}"));
        }
        cx.simulate_keystrokes(secondary!("f"));
        cx.run_until_parked();
        assert!(cx.debug_bounds("find-bar").is_some());
        // (from its box too)
        cx.simulate_keystrokes("alt-7");
        view.read_with(cx, |v, _| assert_eq!(v.page, LOGS_PAGE));
        // a question over the page has the keys
        view.update(cx, |v, _| v.asking = true);
        cx.simulate_keystrokes("alt-1");
        view.read_with(cx, |v, _| assert_eq!(v.page, LOGS_PAGE));
    }

    #[gpui::test]
    fn the_first_run_guide_leads_to_the_canvas(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        view.update(cx, |v, cx| v.welcome.update(cx, |w, cx| w.due(true, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        // (the keys for pages wait for it)
        cx.simulate_keystrokes("alt-2");
        view.read_with(cx, |v, _| assert!(v.page == 0 && v.asking));
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(ui::motion::EXIT * 2);
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!((v.page, v.asking), (CANVAS_PAGE, false)));
        cx.simulate_keystrokes("alt-2");
        view.read_with(cx, |v, _| assert_eq!(v.page, STATS_PAGE));
    }

    #[gpui::test]
    fn another_page_closes_the_editor_unless_it_has_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        view.update(cx, |v, _| v.core = Some(crate::panel::link::Sender::unheard()));
        for dirty in [false, true] {
            let form = serde_json::json!({"ev": "form", "id": "a", "kind": "outbound", "dirty": dirty, "fields": []});
            view.update(cx, |v, cx| v.core_event(&form, cx));
            cx.run_until_parked();
            view.read_with(cx, |v, _| assert!(v.editor.is_some() && !v.editor_closing));
            view.update(cx, |v, cx| v.core_event(&serde_json::json!({"ev": "go", "page": 2}), cx));
            cx.run_until_parked();
            cx.executor().advance_clock(ui::motion::EXIT * 2);
            cx.run_until_parked();
            view.read_with(cx, |v, _| assert_eq!((v.page, v.editor.is_some()), (LOGS_PAGE, dirty)));
        }
    }

    #[gpui::test]
    fn the_hello_brings_the_speed_tests_choices(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        let hello = serde_json::json!({"ev": "hello", "conn": {"sites": [], "speed": {"servers": [
            {"id": "a", "group": "G", "name": "Near"}], "server": "a", "bytes": 5 << 20, "streams": 8, "exits": []}}});
        view.update(cx, |v, cx| v.conn_event(&hello, cx));
        view.read_with(cx, |v, cx| assert_eq!(v.speed.read(cx).choices(), (1, 5 << 20, 8)));
    }

    #[gpui::test]
    fn the_opacity_popup_takes_the_keyboard_and_gives_it_back(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| v.open_opacity(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("left left");
        cx.update(|_, cx| assert_eq!(WindowLook::get(cx).opacity, 0.9));
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |v, window, _| assert!(v.opacity == Some(false) && v.focus.is_focused(window)));
        cx.executor().advance_clock(ui::motion::EXIT * 2);
        cx.run_until_parked();
        view.read_with(cx, |v, _| assert_eq!(v.opacity, None));
    }
}
